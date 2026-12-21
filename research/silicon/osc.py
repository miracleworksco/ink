"""9-corner PVT transient & supply-sensitivity verification of the SKY130A relaxation oscillator."""

import math
from itertools import pairwise

from eda import SWING_V, TECH, display, limit_findings, require, run_ngspice_jobs, trace, within

TEMPS = (-40, 27, 85)
CORNERS = ("tt", "ff", "ss")
VDD_NOM = 1.8
VDD_LO = 1.62
VDD_HI = 1.98
VREF_NOM = 1.218
EN_RISE_S = 50e-9
SETTLE_START_S = 1.2e-6
TRAN_STOP_S = 2.8e-6

# Fixed acceptance limits across all 9 PVT corners (-40/27/85 C x TT/FF/SS).
LIMITS = {
    "freq_mhz": (5.0, 12.0),
    "duty_pct": (45.0, 55.0),
    "period_spread_pct": (0.0, 0.5),
    "startup_ns": (0.0, 500.0),
    "voh_min_v": (1.75, 1.85),
    "vol_max_v": (-0.05, 0.05),
    "supply_sens_pct_per_v": (0.0, 10.0),
    "temp_drift_ppm_per_c": (0.0, 1500.0),
    "idd_active_ua": (20.0, 200.0),
    "idd_standby_ua": (0.0, 1.0),
    "vout_standby_v": (-0.05, 0.05),
}

# Report rounding only: limits are judged on the raw values.
DIGITS = {
    "freq_mhz": 4,
    "period_ns": 3,
    "duty_pct": 2,
    "period_spread_pct": 4,
    "startup_ns": 2,
    "voh_min_v": 4,
    "vol_max_v": 4,
    "idd_active_ua": 3,
    "freq_vlo_mhz": 4,
    "freq_vhi_mhz": 4,
    "supply_sens_pct_per_v": 3,
    "idd_standby_ua": 5,
    "vout_standby_v": 4,
    "temp_drift_ppm_per_c": 1,
}


def _edges(samples, threshold):
    """Return linearly interpolated (rising, falling) crossing times."""
    rises, falls = [], []
    for (t0, y0), (t1, y1) in pairwise(samples):
        if y0 < threshold <= y1 and y1 > y0:
            rises.append(t0 + (threshold - y0) / (y1 - y0) * (t1 - t0))
        elif y0 >= threshold > y1 and y0 > y1:
            falls.append(t0 + (y0 - threshold) / (y0 - y1) * (t1 - t0))
    return rises, falls


def measure_waveform(rows, vdd=VDD_NOM, en_rise_s=EN_RISE_S, settle_s=SETTLE_START_S):
    """Parse `wrdata t v(out) i(Vdd)` transient output for frequency, duty, jitter, levels, and current."""
    parsed = trace(rows, 3, TRAN_STOP_S - 20e-9, "incomplete oscillator transient waveform", at_least=100)
    within(parsed, (1,), -SWING_V, vdd + SWING_V, "non-physical oscillator transient waveform")
    out_pts = [(r[0], r[1]) for r in parsed]
    rises, falls = _edges(out_pts, 0.5 * vdd)
    post_en_rises = [t for t in rises if t > en_rise_s]
    require(len(post_en_rises) >= 6, f"too few oscillator rising edges ({len(post_en_rises)})")
    startup_ns = (post_en_rises[0] - en_rise_s) * 1e9

    s_rises = [t for t in rises if t >= settle_s]
    require(len(s_rises) >= 5, f"too few settled oscillator cycles ({len(s_rises)})")
    # Complete periods alone can hide a stalled clock at either end of the window.
    max_period_s = 1e-6 / LIMITS["freq_mhz"][0]
    require(
        s_rises[0] - settle_s <= max_period_s and parsed[-1][0] - s_rises[-1] <= max_period_s,
        "missing oscillator edges in settled window",
    )
    periods = [b - a for a, b in pairwise(s_rises)]
    t_mean = sum(periods) / len(periods)
    freq_mhz = 1e-6 / t_mean
    spread_pct = (max(periods) - min(periods)) / t_mean * 100.0

    # Duty cycle and settled rail-to-rail output levels sampled at mid-phase of each settled cycle.
    duties, vohs, vols = [], [], []
    for r0, r1 in pairwise(s_rises):
        mid_falls = [f for f in falls if r0 < f < r1]
        require(len(mid_falls) == 1, "non-clean oscillator cycle in settled window")
        f0 = mid_falls[0]
        duties.append((f0 - r0) / (r1 - r0) * 100.0)
        t_hi = 0.5 * (r0 + f0)
        t_lo = 0.5 * (f0 + r1)
        vohs.append(min(parsed, key=lambda r: abs(r[0] - t_hi))[1])
        vols.append(min(parsed, key=lambda r: abs(r[0] - t_lo))[1])
    duty_pct = sum(duties) / len(duties)

    settled = [r for r in parsed if r[0] >= settle_s]
    voh_min_v = min(vohs)
    vol_max_v = max(vols)

    # Trapezoidal time-averaged active supply current over settled window
    area = 0.0
    for a, b in pairwise(settled):
        area += 0.5 * (-a[2] + -b[2]) * (b[0] - a[0])
    idd_active_ua = area / (settled[-1][0] - settled[0][0]) * 1e6

    return {
        "freq_mhz": freq_mhz,
        "period_ns": t_mean * 1e9,
        "duty_pct": duty_pct,
        "period_spread_pct": spread_pct,
        "startup_ns": startup_ns,
        "voh_min_v": voh_min_v,
        "vol_max_v": vol_max_v,
        "idd_active_ua": idd_active_ua,
        "settled_cycles": len(periods),
    }


def measure_corner(nom_by_temp, vlo_by_temp, vhi_by_temp, stby_by_temp):
    """Assemble 3-temperature corner metrics including temperature drift and supply sensitivity."""
    pts = {}
    for temp in TEMPS:
        m = measure_waveform(nom_by_temp[temp], VDD_NOM)
        m_lo = measure_waveform(vlo_by_temp[temp], VDD_LO)
        m_hi = measure_waveform(vhi_by_temp[temp], VDD_HI)
        cols = [float(x) for x in stby_by_temp[temp].split()]
        require(len(cols) == 3 and all(math.isfinite(c) for c in cols), f"invalid oscillator standby OP at {temp} C")
        _, vout_stby, idd_stby = cols
        sens = abs(m_hi["freq_mhz"] - m_lo["freq_mhz"]) / m["freq_mhz"] / (VDD_HI - VDD_LO) * 100.0
        pts[temp] = m | {
            "freq_vlo_mhz": m_lo["freq_mhz"],
            "freq_vhi_mhz": m_hi["freq_mhz"],
            "supply_sens_pct_per_v": sens,
            "idd_standby_ua": abs(idd_stby) * 1e6,
            "vout_standby_v": vout_stby,
        }

    fs = [pts[t]["freq_mhz"] for t in TEMPS]
    tc_ppm = (max(fs) - min(fs)) / pts[27]["freq_mhz"] / (max(TEMPS) - min(TEMPS)) * 1e6
    for temp in TEMPS:
        pts[temp]["temp_drift_ppm_per_c"] = tc_ppm
    return pts, tc_ppm


def collect_data(data, limits=LIMITS, extend=lambda point: None, digits=DIGITS):
    """Measure all 9 PVT corners from in-memory `data[(corner, temp)] = (nom, vlo, vhi, stby)`."""
    sweeps, findings, drift = [], [], {}
    for corner in CORNERS:
        nom = {t: data[(corner, t)][0] for t in TEMPS}
        vlo = {t: data[(corner, t)][1] for t in TEMPS}
        vhi = {t: data[(corner, t)][2] for t in TEMPS}
        stby = {t: data[(corner, t)][3] for t in TEMPS}
        pts, drift[corner] = measure_corner(nom, vlo, vhi, stby)
        for temp in TEMPS:
            extend(pts[temp])
            point = {"corner": corner, "temp_c": temp} | pts[temp]
            findings += limit_findings(point, limits, corner=corner, temp_c=temp)
            sweeps.append(display(point, digits))
    return {
        "status": "fail" if findings else "pass",
        "sweeps": sweeps,
        "temp_drift_ppm_per_c": {corner: round(tc, 1) for corner, tc in drift.items()},
        "findings": findings,
        "limits": limits,
    }


def simulate(extracted=False):
    netlist, cell = ("pex.spice", "flat") if extracted else ("osc.spice", "osc")
    reltol = 1e-3 if extracted else 1e-4

    jobs = []
    for corner in CORNERS:
        for temp in TEMPS:
            for tag, vdd in (("nom", VDD_NOM), ("vlo", VDD_LO), ("vhi", VDD_HI)):
                stby_block = "alter Ven dc = 0\nop\nwrdata stby v(out) i(Vdd)\n" if tag == "nom" else ""
                at_least = 2 if tag == "nom" else 1
                deck = f"""SKY130A Bandgap-Biased Relaxation Oscillator ({corner}, {temp}C, {tag} VDD={vdd}V)
.lib {TECH}/ngspice/sky130.lib.spice {corner}
.include {netlist}
.options klu noopiter method=gear reltol={reltol}
Vdd vdd 0 {vdd}
Vref vref 0 {VREF_NOM}
Ven en 0 PWL(0 0 {EN_RISE_S * 1e9:.1f}n 0 {(EN_RISE_S + 1e-9) * 1e9:.1f}n {vdd}) DC 0
Cl out 0 20f
Xosc en vref out vdd 0 {cell}
.control
set num_threads=1
set wr_singlescale
set numdgt=10
set temp={temp}
{stby_block}tran 2n {TRAN_STOP_S * 1e9:.1f}n
wrdata tr v(out) i(Vdd)
quit
.endc
.end
"""
                jobs.append(
                    {
                        "name": f"osc-{corner}-{temp}-{tag}",
                        "deck": deck,
                        "message": f"osc ngspice failed: {corner} {temp}C {tag}",
                        "temps": (temp,),
                        "at_least": at_least,
                        "collect": lambda d, _log, c=corner, t=temp, tg=tag: (
                            (c, t, tg),
                            (
                                (d / "tr").read_text().splitlines(),
                                (d / "stby").read_text().strip() if tg == "nom" else None,
                            ),
                        ),
                    }
                )

    raw = dict(run_ngspice_jobs(jobs))
    data = {
        (c, t): (
            raw[(c, t, "nom")][0],
            raw[(c, t, "vlo")][0],
            raw[(c, t, "vhi")][0],
            raw[(c, t, "nom")][1],
        )
        for c in CORNERS
        for t in TEMPS
    }
    return collect_data(data)
