"""9-corner transient verification of the SKY130 StrongARM clocked comparator."""

import math
from itertools import pairwise

from eda import SWING_V, TECH, display, limit_findings, require, run_ngspice_jobs, trace, within

TEMPS = (-40, 27, 85)
CORNERS = ("tt", "ff", "ss")
VDD_NOM = 1.8
VCM = 0.9
VDIFF = 5e-3
CLK_RISE_START_S = 2.0e-9
CLK_RISE_TIME_S = 50e-12

# Fixed acceptance limits across all 9 PVT corners (-40/27/85 C x TT/FF/SS).
LIMITS = {
    "td_max_ps": (0.0, 1000.0),
    "voh_min_v": (1.75, 1.85),
    "vol_max_v": (-0.05, 0.05),
    "v_reset_max_v": (-0.05, 0.05),
    "offset_abs_mv": (0.0, 2.0),
    "kickback_cm_mv": (0.0, 150.0),
}

# Report rounding only: limits are judged on the raw values.
DIGITS = {
    "td_pos_ps": 2,
    "td_neg_ps": 2,
    "td_max_ps": 2,
    "voh_min_v": 4,
    "vol_max_v": 4,
    "v_reset_max_v": 4,
    "kickback_cm_mv": 3,
    "kickback_diff_mv": 3,
    "offset_mv": 4,
    "offset_abs_mv": 4,
}


def crossing_time(samples, threshold):
    """Return linearly interpolated time of first rising crossing above threshold."""
    for (t0, y0), (t1, y1) in pairwise(samples):
        if y0 < threshold <= y1 and y1 > y0:
            frac = (threshold - y0) / (y1 - y0)
            return t0 + frac * (t1 - t0)
    raise ValueError(f"missing rising crossing at {threshold} V")


def measure_waveforms(pos_rows, neg_rows, vos_v):
    """Extract delay, rail-to-rail swing, reset level, kickback, and offset."""

    def parse(rows):
        parsed = trace(rows, 6, 4.9e-9, "incomplete comparator transient waveform", at_least=50)
        # A diverged solver spike on OUTP/OUTN would fake an early decision.
        within(parsed, range(1, 6), -SWING_V, VDD_NOM + SWING_V, "non-physical comparator transient waveform")
        return parsed

    pos = parse(pos_rows)
    neg = parse(neg_rows)
    require(math.isfinite(vos_v), "invalid comparator offset")

    # Columns: t, v(clk), v(inp), v(inn), v(outp), v(outn)
    t_clk_pos = crossing_time([(r[0], r[1]) for r in pos], 0.5 * VDD_NOM)
    t_clk_neg = crossing_time([(r[0], r[1]) for r in neg], 0.5 * VDD_NOM)
    t_dec_pos = crossing_time([(r[0], r[4] - r[5]) for r in pos], 0.5 * VDD_NOM)
    t_dec_neg = crossing_time([(r[0], r[5] - r[4]) for r in neg], 0.5 * VDD_NOM)

    td_pos_ps = (t_dec_pos - t_clk_pos) * 1e12
    td_neg_ps = (t_dec_neg - t_clk_neg) * 1e12
    require(td_pos_ps > 0 and td_neg_ps > 0, "non-causal decision delay")

    # Reset state right before CLK rises (1.7 ns .. 1.95 ns)
    reset_pos = [max(r[4], r[5]) for r in pos if 1.7e-9 <= r[0] <= 1.95e-9]
    reset_neg = [max(r[4], r[5]) for r in neg if 1.7e-9 <= r[0] <= 1.95e-9]
    require(bool(reset_pos) and bool(reset_neg), "missing reset phase samples")
    v_reset_max_v = max(max(reset_pos), max(reset_neg))

    # Settled outputs at end of evaluation (t >= 4.8 ns)
    voh_pos_v = pos[-1][4]
    vol_pos_v = pos[-1][5]
    voh_neg_v = neg[-1][5]
    vol_neg_v = neg[-1][4]

    # Kickback noise on INP/INN during evaluation edge (1.95 ns .. 3.5 ns) with 1 kOhm source R
    kb_cm_mv = max(
        abs(0.5 * (r[2] + r[3]) - VCM) * 1e3
        for r in pos
        if 1.95e-9 <= r[0] <= 3.5e-9
    )
    kb_diff_mv = max(
        abs((r[2] - r[3]) - VDIFF) * 1e3
        for r in pos
        if 1.95e-9 <= r[0] <= 3.5e-9
    )

    return {
        "td_pos_ps": td_pos_ps,
        "td_neg_ps": td_neg_ps,
        "td_max_ps": max(td_pos_ps, td_neg_ps),
        "voh_min_v": min(voh_pos_v, voh_neg_v),
        "vol_max_v": max(vol_pos_v, vol_neg_v),
        "v_reset_max_v": v_reset_max_v,
        "kickback_cm_mv": kb_cm_mv,
        "kickback_diff_mv": kb_diff_mv,
        "offset_mv": vos_v * 1e3,
        "offset_abs_mv": abs(vos_v) * 1e3,
    }


def bench(clk):
    """Clock edge, +/-VDIFF/2 inputs behind 1 kOhm sources, and 20 fF output loads."""
    return f"""Vclk {clk} 0 PULSE(0 {VDD_NOM} {CLK_RISE_START_S} {CLK_RISE_TIME_S} {CLK_RISE_TIME_S} 3n 6n)
Vcm vcm 0 {VCM}
Vdp in_src_p vcm {0.5 * VDIFF}
Vdn in_src_n vcm {-0.5 * VDIFF}
Rsrcp in_src_p inp 1k
Rsrcn in_src_n inn 1k
Clp outp 0 20f
Cln outn 0 20f"""


def evaluate(clk, prefix, temp):
    """+5 mV and -5 mV transients, then an 8-step bisection for input-referred offset (31 uV)."""
    probes = f"v({clk}) v(inp) v(inn) v(outp) v(outn)"
    return f"""set temp={temp}
alter Vdp dc = {0.5 * VDIFF}
alter Vdn dc = {-0.5 * VDIFF}
tran 10p 5n
wrdata {prefix}-pos-{temp} {probes}

alter Vdp dc = {-0.5 * VDIFF}
alter Vdn dc = {0.5 * VDIFF}
tran 10p 5n
wrdata {prefix}-neg-{temp} {probes}

set lo = -0.004
set hi = 0.004
foreach iter 1 2 3 4 5 6 7 8
  let mid = 0.5 * ( $lo + $hi )
  let half_mid = 0.5 * mid
  let neg_half = -0.5 * mid
  set mid_s = $&mid
  alter Vdp dc = $&half_mid
  alter Vdn dc = $&neg_half
  tran 25p 4.5n
  let dv = v(outp)[length(v(outp))-1] - v(outn)[length(v(outn))-1]
  if $&dv > 0
    set hi = $mid_s
  else
    set lo = $mid_s
  end
end
let vos = 0.5 * ( $lo + $hi )
echo $&vos > {prefix}-vos-{temp}"""


def collect_data(data):
    """Measure every corner from in-memory `data[(corner, temp)] = (pos_lines, neg_lines, vos_v)`."""
    sweeps, findings = [], []
    for corner in CORNERS:
        for temp in TEMPS:
            pos, neg, vos_v = data[(corner, temp)]
            values = measure_waveforms(pos, neg, vos_v)
            findings += limit_findings(values, LIMITS, corner=corner, temp_c=temp)
            sweeps.append(display({"corner": corner, "temp_c": temp} | values, DIGITS))
    return {"status": "fail" if findings else "pass", "sweeps": sweeps, "findings": findings, "limits": LIMITS}


def simulate(extracted):
    netlist, cell = ("pex.spice", "flat") if extracted else ("comparator.spice", "comparator")

    jobs = []
    for corner in CORNERS:
        for temp in TEMPS:
            deck = f"""SKY130 StrongARM Clocked Comparator ({corner}, {temp}C)
.lib {TECH}/ngspice/sky130.lib.spice {corner}
.include {netlist}
.options klu
Vdd vdd 0 {VDD_NOM}
{bench("clk")}
Xcmp clk inp inn outp outn vdd 0 {cell}
.control
set num_threads=1
set wr_singlescale
set numdgt=12
{evaluate("clk", "cmp", temp)}
quit
.endc
.end
"""
            jobs.append(
                {
                    "name": f"cmp-{corner}-{temp}",
                    "deck": deck,
                    "message": f"comparator ngspice failed: {corner} {temp}C",
                    "temps": (temp,),
                    "at_least": 1,
                    "collect": lambda d, _log, c=corner, t=temp: (
                        (c, t),
                        (
                            (d / f"cmp-pos-{t}").read_text().splitlines(),
                            (d / f"cmp-neg-{t}").read_text().splitlines(),
                            float((d / f"cmp-vos-{t}").read_text().strip()),
                        ),
                    ),
                }
            )

    data = dict(run_ngspice_jobs(jobs))
    return collect_data(data)
