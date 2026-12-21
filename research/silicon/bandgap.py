"""PVT DC, line regulation, and transient startup verification of the bandgap."""

import math

from eda import TECH, display, limit_findings, require, run_ngspice_jobs, trace, within

TEMPS = (-40, 27, 85)
CORNERS = ("tt", "ff", "ss")
VDD_NOM = 1.8
VDD_MIN = 1.62
VDD_MAX = 1.98
VDD_STEP = 0.03
VDD_POINTS = 13

# Cold start: 0 -> VDD_NOM supply ramps, each simulated for STARTUP_STOP_S. A start-up that only lands on the
# good side of a race passes one ramp by luck, so every ramp must pass and the worst one is reported.
RAMPS_US = (5.0, 8.0, 10.0, 15.0, 20.0)
STARTUP_STOP_S = 200e-6
STARTUP_TAIL_S = 180e-6
SETTLE_BAND_MV = 1.0

# Fixed acceptance limits across all 9 PVT corners (-40/27/85 C x TT/FF/SS), startup on the worst ramp.
LIMITS = {
    "vref_v": (1.15, 1.28),
    "tc_ppm_per_c": (0.0, 50.0),
    "line_reg_abs_mv_per_v": (0.0, 25.0),
    "iq_ua": (5.0, 50.0),
    "startup_err_mv": (0.0, 1.0),
    "startup_ripple_mv": (0.0, 0.2),
    # Time after the ramp ends until VREF stays within 1 mV. A starved amplifier that rides the supply
    # and slews back can still meet the 200 us error limit; this cannot be met that way.
    "startup_settle_us": (0.0, 10.0),
    # The LDO output follows VREF, so a reference that rides the supply puts ~1.7 V on the 1.2 V rail.
    "startup_peak_v": (0.0, 1.40),
}

# Report rounding only: limits are judged on the raw values.
DIGITS = {
    "vref_mv": 3,
    "line_reg_mv_per_v": 3,
    "line_reg_abs_mv_per_v": 3,
    "tc_ppm_per_c": 2,
    "startup_err_mv": 4,
    "startup_ripple_mv": 4,
    "startup_settle_us": 2,
    "startup_peak_v": 4,
}


def supply_ramp(ramp_us):
    return f"Vdd vdd 0 PWL(0 0 {ramp_us:g}u {VDD_NOM}) DC {VDD_NOM}"


def measure_startup(rows, vref_v, ramp_us, label):
    """Error and ripple at the end of the window, time after the ramp to stay within 1 mV, and peak."""
    parsed = trace(rows, 2, STARTUP_STOP_S - 1e-6, f"incomplete startup transient at {label}", at_least=10)
    # A diverged solver (seen once in 41 extracted tile ramps: VREF at -566 V) is not a circuit verdict.
    within(parsed, (1,), -0.2, VDD_NOM + 0.2, f"non-physical startup transient at {label}")
    tail = [v for t_s, v in parsed if t_s >= STARTUP_TAIL_S]
    require(len(tail) >= 2, f"invalid startup tail at {label}")
    final_v = parsed[-1][1]
    outside = [i for i, (_, v) in enumerate(parsed) if abs(v - vref_v) * 1e3 > SETTLE_BAND_MV]
    if not outside:
        settle_us = 0.0
    elif outside[-1] + 1 < len(parsed):
        # Conservative settling bound: first in-band sample after the last violation.
        settle_us = max(parsed[outside[-1] + 1][0] * 1e6 - ramp_us, 0.0)
    else:
        # No subsequent in-band sample exists; leave unsettled so limit_findings always rejects it.
        settle_us = None
    return {
        "startup_v": final_v,
        "startup_err_mv": abs(final_v - vref_v) * 1e3,
        "startup_ripple_mv": (max(tail) - min(tail)) * 1e3,
        "startup_settle_us": settle_us,
        "startup_peak_v": max(v for _, v in parsed),
    }


def _settle_rank(run):
    return math.inf if run["startup_settle_us"] is None else run["startup_settle_us"]


def worst_startup(ramps, vref_v, label):
    """Measure every ramp in `ramps = {ramp_us: rows}` and keep the worst of each metric."""
    require(sorted(ramps) == sorted(RAMPS_US), f"startup ramps at {label} must be exactly {RAMPS_US} us")
    runs = {r: measure_startup(ramps[r], vref_v, r, f"{label}, {r:g} us ramp") for r in RAMPS_US}
    worst = max(RAMPS_US, key=lambda r: (_settle_rank(runs[r]), runs[r]["startup_err_mv"]))
    merged = {"startup_v": runs[worst]["startup_v"]}
    for m in runs[worst]:
        if m == "startup_v":
            continue
        if m == "startup_settle_us":
            vals = [run[m] for run in runs.values()]
            merged[m] = None if any(v is None for v in vals) else max(vals)
        else:
            merged[m] = max(run[m] for run in runs.values())
    merged["startup_worst_ramp_us"] = worst
    return merged


def measure_corner(op_rows, lr_rows, tran_rows, corner=None):
    """Parse DC operating points, line-regulation sweeps, and per-temperature `{ramp_us: rows}` startups."""
    require(len(op_rows) == len(TEMPS), "incomplete operating-point temperatures")
    pts = {}
    for temp, line in zip(TEMPS, op_rows, strict=True):
        cols = [float(x) for x in line.split()]
        require(len(cols) == 3 and all(math.isfinite(c) for c in cols), "invalid OP data")
        _, vref, idd = cols
        pts[temp] = {"vref_v": vref, "vref_mv": vref * 1e3, "iq_ua": -idd * 1e6}

    vs = [pts[t]["vref_v"] for t in TEMPS]
    span_t = max(TEMPS) - min(TEMPS)
    tc_ppm = (max(vs) - min(vs)) / pts[27]["vref_v"] / span_t * 1e6

    for temp, rows in zip(TEMPS, lr_rows, strict=True):
        parsed = [tuple(map(float, r.split())) for r in rows]
        require(
            len(parsed) == VDD_POINTS
            and math.isclose(parsed[0][0], VDD_MIN, abs_tol=1e-9)
            and math.isclose(parsed[-1][0], VDD_MAX, abs_tol=1e-9)
            and all(math.isfinite(v) and 0.5 < v < 1.8 for _, v in parsed),
            f"invalid line-regulation sweep at {temp} C",
        )
        lr = (parsed[-1][1] - parsed[0][1]) / (parsed[-1][0] - parsed[0][0]) * 1e3
        pts[temp]["line_reg_mv_per_v"] = lr
        pts[temp]["line_reg_abs_mv_per_v"] = abs(lr)
        pts[temp]["tc_ppm_per_c"] = tc_ppm

    for temp, ramps in zip(TEMPS, tran_rows, strict=True):
        loc = f"{corner}, {temp} C" if corner else f"{temp} C"
        pts[temp] |= worst_startup(ramps, pts[temp]["vref_v"], loc)

    return pts, tc_ppm


def collect_data(data, limits=LIMITS, extend=lambda point: None, digits=DIGITS):
    """Measure every corner from in-memory `data[(corner, temp)] = (op_line, lr_lines, {ramp_us: tr_lines})`."""
    sweeps, findings, tempco = [], [], {}
    for corner in CORNERS:
        op = [data[(corner, t)][0] for t in TEMPS]
        lr = [data[(corner, t)][1] for t in TEMPS]
        tr = [data[(corner, t)][2] for t in TEMPS]
        pts, tempco[corner] = measure_corner(op, lr, tr, corner=corner)
        for temp in TEMPS:
            extend(pts[temp])
            point = {"corner": corner, "temp_c": temp} | pts[temp]
            findings += limit_findings(point, limits, corner=corner, temp_c=temp)
            sweeps.append(display(point, digits))
    return {
        "status": "fail" if findings else "pass",
        "sweeps": sweeps,
        "tempco_ppm_per_c": {corner: round(tc, 2) for corner, tc in tempco.items()},
        "findings": findings,
        "limits": limits,
    }


def simulate(extracted):
    netlist, cell = ("pex.spice", "flat") if extracted else ("bandgap.spice", "bandgap")

    jobs = []
    for corner in CORNERS:
        for temp in TEMPS:
            # Separate per-(corner, temp) DC/OP and startup transient jobs for maximum parallelism
            # while keeping UIC strictly isolated from DC operating points.
            dc_deck = f"""SKY130 Bandgap DC and Line Regulation ({corner}, {temp}C)
.lib {TECH}/ngspice/sky130.lib.spice {corner}
.include {netlist}
.options klu noopiter
Vdd vdd 0 {VDD_NOM}
Xbg vref vdd 0 {cell}
.control
set num_threads=1
set wr_singlescale
set numdgt=12
set temp={temp}
op
wrdata op v(vref) i(Vdd)
dc Vdd {VDD_MIN} {VDD_MAX} {VDD_STEP}
wrdata lr v(vref)
quit
.endc
.end
"""
            jobs.append(
                {
                    "name": f"bg-{corner}-dc-{temp}",
                    "deck": dc_deck,
                    "message": f"ngspice DC failed: {corner} {temp}C",
                    "temps": (temp,),
                    "at_least": 2,
                    "collect": lambda d, _log, c=corner, t=temp: (
                        "dc",
                        c,
                        t,
                        (d / "op").read_text().strip(),
                        (d / "lr").read_text().splitlines(),
                    ),
                }
            )

            for ramp in RAMPS_US:
                tr_deck = f"""SKY130 Bandgap Power-Up Startup ({corner}, {temp}C, {ramp:g} us ramp)
.lib {TECH}/ngspice/sky130.lib.spice {corner}
.include {netlist}
.options klu
{supply_ramp(ramp)}
Cl vref 0 2p
Xbg vref vdd 0 {cell}
.control
set num_threads=1
set wr_singlescale
set numdgt=12
set temp={temp}
tran 0.5u {STARTUP_STOP_S * 1e6:g}u 0 0.1u uic
wrdata tr v(vref)
quit
.endc
.end
"""
                jobs.append(
                    {
                        "name": f"bg-{corner}-tr-{temp}-{ramp:g}",
                        "deck": tr_deck,
                        "message": f"ngspice startup transient failed: {corner} {temp}C {ramp:g} us ramp",
                        "temps": (temp,),
                        "at_least": 1,
                        "collect": lambda d, _log, c=corner, t=temp, r=ramp: (
                            "tr",
                            c,
                            t,
                            r,
                            (d / "tr").read_text().splitlines(),
                        ),
                    }
                )

    raw = run_ngspice_jobs(jobs)
    dc_map, tr_map = {}, {}
    for item in raw:
        if item[0] == "dc":
            _, c, t, op_line, lr_lines = item
            dc_map[(c, t)] = (op_line, lr_lines)
        else:
            _, c, t, r, tr_lines = item
            tr_map.setdefault((c, t), {})[r] = tr_lines

    data = {(c, t): (*dc_map[(c, t)], tr_map[(c, t)]) for c in CORNERS for t in TEMPS}
    return collect_data(data)
