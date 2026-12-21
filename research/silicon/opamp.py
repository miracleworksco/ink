"""DC follower bias and small-signal open-loop verification of the amplifier."""

import math
from itertools import pairwise

from eda import TECH, limit_findings, require, run_ngspice_jobs

TEMPS = (0, 27, 85)
CORNERS = ("tt", "ff", "ss")


def measure(dc, ac):
    supply, out, bias, current = map(float, dc.split())
    samples = [tuple(map(float, line.split())) for line in ac.splitlines()]
    require(
        len(samples) == 901
        and all(
            math.isclose(f, 10 ** (i / 100)) and math.isfinite(db) and math.isfinite(phase)
            for i, (f, db, phase) in enumerate(samples)
        )
        and supply == 1.8
        and all(map(math.isfinite, (out, bias, current))),
        "invalid or incomplete operating point or AC sweep",
    )
    hz, margin = unity(samples)
    return {
        "out_v": out,
        "bias_v": bias,
        "supply_ua": -current * 1e6,
        "gain_db": samples[0][1],
        "ugb_hz": hz,
        "phase_margin_deg": margin,
    }


def unity(samples):
    # Interpolate continuous phase and log frequency at the falling 0 dB crossing.
    crossings = [(a, b) for a, b in pairwise(samples) if (a[1] > 0) != (b[1] > 0)]
    require(len(crossings) == 1 and samples[0][1] > 0, "expected one falling unity crossing")
    (f, db, phase), (g, end_db, end_phase) = crossings[0]
    fraction = db / (db - end_db)
    return f * (g / f) ** fraction, 180 + math.degrees(phase + fraction * (end_phase - phase))


# Fixed research acceptance limits, independent of the candidate dimensions.
LIMITS = {
    "out_v": (0.89, 0.91),
    "bias_v": (0, 1.8),
    "supply_ua": (10, 100),
    "gain_db": (60, None),
    "ugb_hz": (5e6, None),
    "phase_margin_deg": (45, None),
}


def simulate(extracted):
    netlist, cell = ("pex.spice", "flat") if extracted else ("opamp.spice", "opamp")

    jobs = []
    for corner in CORNERS:
        for temp in TEMPS:
            dc_file = f"{corner}-dc-{temp}"
            ac_file = f"{corner}-ac-{temp}"
            deck = f"""Two-stage amplifier, DC feedback closed and AC feedback open ({corner}, {temp}C)
.lib {TECH}/ngspice/sky130.lib.spice {corner}
.include {netlist}
.options klu
Vdd vdd 0 1.8
Ib vdd bias 10u
Vin plus 0 0.9 AC 1
Lfb out minus 1T
Cfb minus 0 1
Cl out 0 2p
Xd plus minus bias out vdd 0 {cell}
.control
set num_threads=1
set wr_singlescale
set numdgt=12
set temp={temp}
op
wrdata {dc_file} v(out) v(bias) i(Vdd)
ac dec 100 1 1g
wrdata {ac_file} vdb(out) cph(out)
quit
.endc
.end
"""
            jobs.append(
                {
                    "name": f"opamp-{corner}-{temp}",
                    "deck": deck,
                    "message": f"ngspice failed: {corner} {temp}C",
                    "temps": (temp,),
                    "at_least": 2,
                    "collect": lambda d, _log, df=dc_file, af=ac_file: (
                        (d / df).read_text(),
                        (d / af).read_text(),
                    ),
                }
            )

    raw = run_ngspice_jobs(jobs)
    sweeps, findings = [], []
    idx = 0
    for corner in CORNERS:
        for temp in TEMPS:
            dc_text, ac_text = raw[idx]
            idx += 1
            point = {"corner": corner, "temp_c": temp}
            values = measure(dc_text, ac_text)
            sweeps.append(point | values)
            findings += limit_findings(values, LIMITS, **point)
    return {
        "status": "fail" if findings else "pass",
        "sweeps": sweeps,
        "findings": findings,
        "limits": LIMITS,
    }
