"""PVT DC, line/load regulation, dropout, AC stability, and transient verification of the LDO."""

import math
from itertools import pairwise

from eda import TECH, display, limit_findings, require, run_ngspice_jobs, trace, within

TEMPS = (-40, 27, 85)
CORNERS = ("tt", "ff", "ss")
VDD_NOM = 1.8
VREF_NOM = 0.8
VOUT_TARGET = 1.2
VDD_LR_MIN = 1.65
VDD_LR_MAX = 1.95
VDD_LR_STEP = 0.03
VDD_LR_POINTS = 11
VDD_DO_START = 1.65
VDD_DO_STOP = 1.25
VDD_DO_STEP = -0.01
VDD_DO_POINTS = 41
ILOAD_LIGHT_A = 10e-6
ILOAD_FULL_A = 5e-3
LOAD_RES_OHMS = (120000, 2400, 1200, 600, 400, 300, 240)
AC_POINTS = 451  # dec 50 from 1 Hz to 1 GHz (9 decades * 50 + 1)

# Fixed acceptance limits across all 9 PVT corners (-40/27/85 C x TT/FF/SS).
LIMITS = {
    "vout_v": (1.185, 1.215),
    "vout_err_mv": (0.0, 5.0),
    "iq_ua": (10.0, 60.0),
    "line_reg_abs_mv_per_v": (0.0, 5.0),
    "load_reg_abs_mv": (0.0, 5.0),
    "dropout_mv": (50.0, 415.0),
    "gain_lo_db": (60.0, None),
    "gain_hi_db": (60.0, None),
    "pm_lo_deg": (45.0, None),
    "pm_hi_deg": (45.0, None),
    "pm_min_deg": (45.0, None),
    "undershoot_mv": (0.0, 350.0),
    "overshoot_mv": (0.0, 380.0),
    "settle_ripple_mv": (0.0, 1.0),
    "settle_err_mv": (0.0, 2.0),
    "startup_err_mv": (0.0, 2.0),
}

# Report rounding only: limits are judged on the raw values.
DIGITS = {
    "vout_mv": 3,
    "vout_err_mv": 3,
    "iq_ua": 3,
    "line_reg_mv_per_v": 3,
    "line_reg_abs_mv_per_v": 3,
    "vout_full_mv": 3,
    "load_reg_mv": 3,
    "load_reg_abs_mv": 3,
    "load_reg_mv_per_ma": 4,
    "dropout_mv": 2,
    "gain_lo_db": 2,
    "ugb_lo_khz": 2,
    "pm_lo_deg": 2,
    "gain_hi_db": 2,
    "ugb_hi_khz": 2,
    "pm_hi_deg": 2,
    "pm_min_deg": 2,
    "undershoot_mv": 2,
    "overshoot_mv": 2,
    "settle_ripple_mv": 4,
    "settle_err_mv": 4,
    "startup_err_mv": 4,
}


def unity(samples):
    """Extract DC gain (dB), UGB (Hz), and phase margin (deg) from open-loop AC response."""
    require(
        len(samples) == AC_POINTS
        and all(
            math.isclose(f, 10 ** (i / 50), rel_tol=1e-6)
            and math.isfinite(db)
            and math.isfinite(phase)
            for i, (f, db, phase) in enumerate(samples)
        ),
        "invalid or incomplete LDO AC sweep",
    )
    # Loop gain T(s) = -V(vout)/V(vsense); V(vout) starts near +/-pi rad at 1 Hz.
    shift = -math.pi if samples[0][2] > 0 else math.pi
    pts = [(f, db, phase + shift) for f, db, phase in samples]
    crossings = [(a, b) for a, b in pairwise(pts) if (a[1] > 0) != (b[1] > 0)]
    require(len(crossings) == 1 and pts[0][1] > 0, "expected one falling unity crossing")
    (f, db, phase), (g, end_db, end_phase) = crossings[0]
    fraction = db / (db - end_db)
    ugb_hz = f * (g / f) ** fraction
    pm_deg = 180.0 + math.degrees(phase + fraction * (end_phase - phase))
    return pts[0][1], ugb_hz, pm_deg


def measure_corner(op_rows, lr_rows, ld_rows, do_rows, aclo_rows, achi_rows, tr_rows, su_rows, corner=None):
    """Parse DC, line/load reg, dropout, dual-load AC stability, load-step, and startup data."""
    require(len(op_rows) == len(TEMPS), "incomplete LDO operating-point temperatures")
    pts = {}

    for temp, line in zip(TEMPS, op_rows, strict=True):
        cols = [float(x) for x in line.split()]
        require(len(cols) == 4 and all(math.isfinite(c) for c in cols), "invalid LDO OP data")
        _, vout, idd, iload = cols
        require(0.5 < vout < 1.8 and -idd > 0 and iload > 0, f"out-of-range LDO OP at {temp} C")
        pts[temp] = {
            "vout_v": vout,
            "vout_mv": vout * 1e3,
            "vout_err_mv": abs(vout - VOUT_TARGET) * 1e3,
            "iq_ua": (-idd - iload) * 1e6,
        }

    label = f"LDO ({corner})" if corner else "LDO"
    measure_regulation(pts, lr_rows, ld_rows, do_rows, aclo_rows, achi_rows, tr_rows, label)
    for temp, rows in zip(TEMPS, su_rows, strict=True):
        pts[temp] |= measure_startup(rows, pts[temp]["vout_v"], label, temp)
    return pts


def measure_startup(rows, vout_v, label, temp, end_s=119e-6):
    """Final-value error of one power-up transient against the settled DC output."""
    parsed = trace(rows, 2, end_s, f"invalid or incomplete {label} startup at {temp} C", at_least=20)
    within(parsed, (1,), -0.2, VDD_NOM + 0.2, f"non-physical {label} startup transient at {temp} C")
    final_v = parsed[-1][1]
    return {"startup_v": final_v, "startup_err_mv": abs(final_v - vout_v) * 1e3}


def measure_regulation(pts, lr_rows, ld_rows, do_rows, aclo_rows, achi_rows, tr_rows, label="LDO"):
    """Add line/load regulation, dropout, dual-load AC stability, and load-step metrics to `pts[temp]`."""
    for temp, rows in zip(TEMPS, lr_rows, strict=True):
        parsed = [tuple(map(float, r.split())) for r in rows]
        require(
            len(parsed) == VDD_LR_POINTS
            and math.isclose(parsed[0][0], VDD_LR_MIN, abs_tol=1e-9)
            and math.isclose(parsed[-1][0], VDD_LR_MAX, abs_tol=1e-9)
            and all(math.isfinite(v) and 0.8 < v < 1.6 for _, v in parsed),
            f"invalid {label} line-regulation sweep at {temp} C",
        )
        lr = (parsed[-1][1] - parsed[0][1]) / (parsed[-1][0] - parsed[0][0]) * 1e3
        pts[temp]["line_reg_mv_per_v"] = lr
        pts[temp]["line_reg_abs_mv_per_v"] = abs(lr)

    for temp, rows in zip(TEMPS, ld_rows, strict=True):
        parsed = [tuple(map(float, r.split())) for r in rows]
        require(
            len(parsed) == len(LOAD_RES_OHMS)
            and all(
                len(p) == 3 and all(math.isfinite(x) for x in p) and 0.8 < p[1] < 1.6 and p[2] > 0
                for p in parsed
            ),
            f"invalid {label} load-regulation data at {temp} C",
        )
        v_lo, i_lo = parsed[0][1], parsed[0][2]
        v_hi, i_hi = parsed[-1][1], parsed[-1][2]
        require(i_hi > 4.5e-3 and i_lo < 20e-6, f"incomplete {label} load range at {temp} C")
        dv_mv = (v_hi - v_lo) * 1e3
        di_ma = (i_hi - i_lo) * 1e3
        pts[temp]["vout_full_mv"] = v_hi * 1e3
        pts[temp]["load_reg_mv"] = dv_mv
        pts[temp]["load_reg_abs_mv"] = abs(dv_mv)
        pts[temp]["load_reg_mv_per_ma"] = dv_mv / di_ma

    for temp, rows in zip(TEMPS, do_rows, strict=True):
        parsed = [tuple(map(float, r.split())) for r in rows]
        require(
            len(parsed) == VDD_DO_POINTS
            and math.isclose(parsed[0][0], VDD_DO_START, abs_tol=1e-9)
            and math.isclose(parsed[-1][0], VDD_DO_STOP, abs_tol=1e-9)
            and all(math.isfinite(v) and 0.0 < v < 1.6 for _, v in parsed),
            f"invalid {label} dropout sweep at {temp} C",
        )
        v_thresh = 0.98 * pts[temp]["vout_full_mv"] * 1e-3
        vdo_mv = None
        for (v1, o1), (v2, o2) in pairwise(parsed):
            if o1 >= v_thresh >= o2:
                frac = (o1 - v_thresh) / (o1 - o2) if o1 != o2 else 0.0
                vdd_do = v1 + frac * (v2 - v1)
                vdo_mv = (vdd_do - v_thresh) * 1e3
                break
        require(vdo_mv is not None and math.isfinite(vdo_mv), f"missing {label} 2% dropout crossing at {temp} C")
        pts[temp]["dropout_mv"] = vdo_mv

    for temp, lo_rows, hi_rows in zip(TEMPS, aclo_rows, achi_rows, strict=True):
        lo_samples = [tuple(map(float, r.split())) for r in lo_rows]
        hi_samples = [tuple(map(float, r.split())) for r in hi_rows]
        a0_lo, ugb_lo, pm_lo = unity(lo_samples)
        a0_hi, ugb_hi, pm_hi = unity(hi_samples)
        pts[temp]["gain_lo_db"] = a0_lo
        pts[temp]["ugb_lo_khz"] = ugb_lo / 1e3
        pts[temp]["pm_lo_deg"] = pm_lo
        pts[temp]["gain_hi_db"] = a0_hi
        pts[temp]["ugb_hi_khz"] = ugb_hi / 1e3
        pts[temp]["pm_hi_deg"] = pm_hi
        pts[temp]["pm_min_deg"] = min(pm_lo, pm_hi)

    for temp, rows in zip(TEMPS, tr_rows, strict=True):
        parsed = trace(rows, 2, 49.9e-6, f"incomplete {label} load-step transient at {temp} C", at_least=50)
        within(parsed, (1,), -0.2, VDD_NOM + 0.2, f"non-physical {label} load-step transient at {temp} C")
        v0 = pts[temp]["vout_v"]
        vs_up = [v for ts, v in parsed if 5e-6 <= ts <= 25e-6]
        vs_dn = [v for ts, v in parsed if 25e-6 <= ts <= 50e-6]
        tail_up = [v for ts, v in parsed if 20e-6 <= ts <= 25e-6]
        tail_dn = [v for ts, v in parsed if 45e-6 <= ts <= 50e-6]
        require(vs_up and vs_dn and tail_up and tail_dn, f"invalid {label} load-step waveform at {temp} C")
        pts[temp]["undershoot_mv"] = max(0.0, v0 - min(vs_up)) * 1e3
        pts[temp]["overshoot_mv"] = max(0.0, max(vs_dn) - v0) * 1e3
        pts[temp]["settle_ripple_mv"] = max(max(tail_up) - min(tail_up), max(tail_dn) - min(tail_dn)) * 1e3
        pts[temp]["settle_err_mv"] = abs(parsed[-1][1] - v0) * 1e3


def collect_data(data):
    """Measure every corner from `data[(corner, temp)] = (op, lr, ld, do, aclo, achi, tr, su)` simulator rows."""
    sweeps, findings = [], []
    for corner in CORNERS:
        rows = list(zip(*(data[(corner, t)] for t in TEMPS), strict=True))
        pts = measure_corner(*rows, corner=corner)
        for temp in TEMPS:
            point = {"corner": corner, "temp_c": temp} | pts[temp]
            findings += limit_findings(point, LIMITS, corner=corner, temp_c=temp)
            sweeps.append(display(point, DIGITS))
    return {"status": "fail" if findings else "pass", "sweeps": sweeps, "findings": findings, "limits": LIMITS}


def simulate(extracted):
    netlist, cell = ("pex.spice", "flat") if extracted else ("ldo.spice", "ldo")
    load_cmds = "\n".join(
        f"alter Rload = {rl}\nop\nwrdata ld-{rl} v(vout) i(Vload)"
        for rl in LOAD_RES_OHMS
    )
    g_lo = ILOAD_LIGHT_A / VOUT_TARGET
    g_hi = ILOAD_FULL_A / VOUT_TARGET

    dc_opt = ".options klu noopiter" if extracted else ".options gminsteps=0"
    ac_opt = ".options klu noopiter" if extracted else ".options gminsteps=0"
    jobs = []
    for corner in CORNERS:
        for temp in TEMPS:
            # 1. Closed-loop DC: OP, Line Reg (1.65..1.95 V @ 1 mA), Load Reg (10 uA..5 mA), Dropout (@ 5 mA).
            dc_deck = f"""SKY130 LDO DC, Line/Load Regulation, and Dropout ({corner}, {temp}C)
.lib {TECH}/ngspice/sky130.lib.spice {corner}
.include {netlist}
{dc_opt}
Vdd vdd 0 {VDD_NOM}
Vref vref 0 {VREF_NOM}
Xldo vref vout vout vdd 0 {cell}
Vload vout vload_n 0
Rload vload_n 0 120000
.nodeset v(vout)={VOUT_TARGET}
.control
set num_threads=1
set wr_singlescale
set numdgt=12
set temp={temp}
alter Vdd = {VDD_NOM}
alter Rload = 120000
op
wrdata op v(vout) i(Vdd) i(Vload)
alter Rload = 1200
dc Vdd {VDD_LR_MIN} {VDD_LR_MAX} {VDD_LR_STEP}
wrdata lr v(vout)
alter Vdd = {VDD_NOM}
{load_cmds}
alter Rload = 240
dc Vdd {VDD_DO_START} {VDD_DO_STOP} {VDD_DO_STEP}
wrdata do v(vout)
quit
.endc
.end
"""
            jobs.append(
                {
                    "name": f"ldo-{corner}-dc-{temp}",
                    "deck": dc_deck,
                    "message": f"ngspice LDO DC failed: {corner} {temp}C",
                    "temps": (temp,),
                    "at_least": 3,
                    "collect": lambda d, _log, c=corner, t=temp: (
                        "dc",
                        c,
                        t,
                        (d / "op").read_text().strip(),
                        (d / "lr").read_text().splitlines(),
                        [(d / f"ld-{rl}").read_text().strip() for rl in LOAD_RES_OHMS],
                        (d / "do").read_text().splitlines(),
                    ),
                }
            )

            # 2. Open-loop AC stability at light (10 uA, 120 kOhm) & full (5 mA, 240 Ohm) load
            ac_deck = f"""SKY130 LDO Open-Loop AC Stability ({corner}, {temp}C)
.lib {TECH}/ngspice/sky130.lib.spice {corner}
.include {netlist}
{ac_opt}
Vdd vdd 0 {VDD_NOM}
Vref vref 0 {VREF_NOM}
Lloop vout vsense 1T
Cinj vsense vinj 1
Vinj vinj 0 0 AC 1
Xldo vref vsense vout vdd 0 {cell}
Cl vout 0 100p
Rload vout 0 120000
.nodeset v(vout)={VOUT_TARGET} v(vsense)={VOUT_TARGET}
.control
set num_threads=1
set wr_singlescale
set numdgt=12
set temp={temp}
alter Rload = 120000
ac dec 50 1 1g
wrdata aclo vdb(vout) cph(vout)
alter Rload = 240
ac dec 50 1 1g
wrdata achi vdb(vout) cph(vout)
quit
.endc
.end
"""
            jobs.append(
                {
                    "name": f"ldo-{corner}-ac-{temp}",
                    "deck": ac_deck,
                    "message": f"ngspice LDO AC failed: {corner} {temp}C",
                    "temps": (temp,),
                    "at_least": 2,
                    "collect": lambda d, _log, c=corner, t=temp: (
                        "ac",
                        c,
                        t,
                        (d / "aclo").read_text().splitlines(),
                        (d / "achi").read_text().splitlines(),
                    ),
                }
            )

            # 3. Load-step transient (10 uA -> 5 mA -> 10 uA, 1 us edges, 100 pF on-chip load)
            tr_deck = f"""SKY130 LDO Load-Step Transient ({corner}, {temp}C)
.lib {TECH}/ngspice/sky130.lib.spice {corner}
.include {netlist}
.options klu
Vdd vdd 0 {VDD_NOM}
Vref vref 0 {VREF_NOM}
Xldo vref vout vout vdd 0 {cell}
Cl vout 0 100p
Vgctl g_ctl 0 PWL(0 {g_lo:.9e} 5u {g_lo:.9e} 6u {g_hi:.9e} 25u {g_hi:.9e} 26u {g_lo:.9e} 50u {g_lo:.9e})
Bload vout 0 I = v(g_ctl) * v(vout)
.nodeset v(vout)={VOUT_TARGET}
.control
set num_threads=1
set wr_singlescale
set numdgt=12
set temp={temp}
tran 0.1u 50u
wrdata tr v(vout)
quit
.endc
.end
"""
            jobs.append(
                {
                    "name": f"ldo-{corner}-tr-{temp}",
                    "deck": tr_deck,
                    "message": f"ngspice LDO load-step transient failed: {corner} {temp}C",
                    "temps": (temp,),
                    "at_least": 1,
                    "collect": lambda d, _log, c=corner, t=temp: (
                        "tr",
                        c,
                        t,
                        (d / "tr").read_text().splitlines(),
                    ),
                }
            )

            # 4. Power-up startup transient (VDD 0 -> 1.8 V, VREF 0 -> 0.8 V in 10 us, uic)
            su_deck = f"""SKY130 LDO Power-Up Startup ({corner}, {temp}C)
.lib {TECH}/ngspice/sky130.lib.spice {corner}
.include {netlist}
.options klu
Vdd vdd 0 PWL(0 0 10u {VDD_NOM}) DC {VDD_NOM}
Vref vref 0 PWL(0 0 10u {VREF_NOM}) DC {VREF_NOM}
Xldo vref vout vout vdd 0 {cell}
Cl vout 0 100p
Rload vout 0 120000
.control
set num_threads=1
set wr_singlescale
set numdgt=12
set temp={temp}
tran 0.5u 120u uic
wrdata su v(vout)
quit
.endc
.end
"""
            jobs.append(
                {
                    "name": f"ldo-{corner}-su-{temp}",
                    "deck": su_deck,
                    "message": f"ngspice LDO startup transient failed: {corner} {temp}C",
                    "temps": (temp,),
                    "at_least": 1,
                    "collect": lambda d, _log, c=corner, t=temp: (
                        "su",
                        c,
                        t,
                        (d / "su").read_text().splitlines(),
                    ),
                }
            )

    raw = run_ngspice_jobs(jobs)
    by_kind = {"dc": {}, "ac": {}, "tr": {}, "su": {}}
    for item in raw:
        by_kind[item[0]][(item[1], item[2])] = item[3:]
    return collect_data({key: sum((by_kind[kind][key] for kind in by_kind), ()) for key in by_kind["dc"]})
