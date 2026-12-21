"""Native SKY130 reports. All commands operate in a fresh stage directory."""

import json
import math
import os
import re
import shutil
import subprocess
import tempfile
import xml.etree.ElementTree as ET
from concurrent.futures import ThreadPoolExecutor
from itertools import pairwise
from pathlib import Path

TECH = Path("/foss/pdks/sky130A/libs.tech")
SRC = Path(__file__).parent


def require(condition, message):
    if not condition:
        raise ValueError(message)


def run(log, *args, cwd=None, **env):
    with open(log, "w") as out:
        subprocess.run(
            args,
            stdout=out,
            stderr=subprocess.STDOUT,
            check=True,
            timeout=360,
            cwd=cwd,
            env=os.environ | env,
            stdin=subprocess.DEVNULL,
        )


def max_workers(limit=None):
    """Bounded worker count for parallel ngspice corner runs (overridable via SILICON_WORKERS)."""
    env = os.environ.get("SILICON_WORKERS")
    if env is not None:
        try:
            workers = int(env)
        except ValueError:
            raise ValueError("SILICON_WORKERS must be a positive integer") from None
        require(workers >= 1, "SILICON_WORKERS must be >= 1")
    else:
        cpus = os.cpu_count() or 4
        workers = min(24, max(1, (cpus * 3) // 4))
    return min(workers, limit) if limit is not None else workers


def ngspice(log, deck, message, temps=(), at_least=1, cwd=None, **env):
    """Run one batch deck; fail unless it finished cleanly with each temperature logged at least `at_least` times."""
    run(log, "ngspice", "-b", deck, cwd=cwd, **env)
    text = Path(log).read_text()
    require(
        "error" not in text.lower()
        and "ngspice-47 done" in text
        and all(text.count(f"TEMP = {t}.000000") >= at_least for t in temps),
        message,
    )
    return text


def run_ngspice_job(name, deck, message, collect, temps=(), at_least=1, stage_dir=None):
    """Run one ngspice deck inside an isolated temp dir with symlinks to stage `.spice` files."""
    root = Path(stage_dir).resolve() if stage_dir is not None else Path.cwd()
    spice_files = [p for p in root.iterdir() if p.is_file() and p.suffix == ".spice"]
    with tempfile.TemporaryDirectory(prefix=f"ng-{name}-", dir=root) as tmp_str:
        job_dir = Path(tmp_str)
        for src in spice_files:
            (job_dir / src.name).symlink_to(src)
        deck_path = job_dir / f"{name}.cir"
        log_path = job_dir / f"{name}.log"
        deck_path.write_text(deck)
        try:
            text = ngspice(
                log_path,
                deck_path.name,
                message,
                temps=temps,
                at_least=at_least,
                cwd=job_dir,
                OMP_NUM_THREADS="1",
            )
            return collect(job_dir, text)
        finally:
            if log_path.exists():
                shutil.copyfile(log_path, root / f"{name}.log")


def run_ngspice_jobs(jobs, workers=None):
    """Execute independent ngspice jobs in parallel with isolated temp dirs and deterministic order."""
    if not jobs:
        return []
    stage_dir = Path.cwd()
    n_workers = max_workers(len(jobs)) if workers is None else min(workers, len(jobs))
    require(n_workers >= 1, "workers must be >= 1")

    def execute_one(job):
        return run_ngspice_job(
            job["name"],
            job["deck"],
            job["message"],
            job["collect"],
            temps=job.get("temps", ()),
            at_least=job.get("at_least", 1),
            stage_dir=stage_dir,
        )

    if n_workers == 1 or len(jobs) == 1:
        return [execute_one(j) for j in jobs]
    with ThreadPoolExecutor(max_workers=n_workers) as pool:
        return list(pool.map(execute_one, jobs))


def trace(rows, width, end, message, at_least=2):
    """Parse `wrdata` rows: `width` finite columns each, the first never decreasing and reaching `end`."""
    try:
        parsed = [tuple(map(float, row.split())) for row in rows if row.strip()]
    except ValueError:
        raise ValueError(message) from None
    require(
        len(parsed) >= at_least
        and all(len(p) == width and all(map(math.isfinite, p)) for p in parsed)
        and all(a[0] <= b[0] for a, b in pairwise(parsed))
        and parsed[-1][0] >= end,
        message,
    )
    return parsed


# Junction diodes clamp a real node within a diode drop of its rails, so a switching node sampled 1 V
# outside them is a diverged solver. Such nodes do ring past the rails: on the tile, CMP_OUTN's 5 fF pin
# reaches -0.203 V (SS 85 C) and 1.901 V (SS -40 C) from clock feedthrough.
SWING_V = 1.0


def within(parsed, columns, low, high, message):
    """Reject a trace whose `columns` leave (low, high): a diverged solver is not a circuit verdict."""
    require(all(low < p[c] < high for p in parsed for c in columns), message)


def display(values, digits):
    """Round each metric in `digits` for the report. Limits are judged on the raw values, never these."""
    return {k: round(v, digits[k]) if k in digits and v is not None else v for k, v in values.items()}


def limit_findings(values, limits, **where):
    """One finding per metric outside its fixed (minimum, maximum) window; None means unbounded."""
    return [
        where | {"metric": metric, "actual": values[metric], "minimum": low, "maximum": high}
        for metric, (low, high) in limits.items()
        if values[metric] is None
        or not math.isfinite(values[metric])
        or values[metric] < low
        or (high is not None and values[metric] > high)
    ]


PINS = {
    "mirror": "REF OUT VGND",
    "opamp": "PLUS MINUS BIAS OUT VDD VGND",
    "bandgap": "VREF VDD VGND",
    "comparator": "CLK INP INN OUTP OUTN VDD VGND",
    "sar_adc": "CLK RST_N START VIN D0 D1 D2 D3 D4 D5 DONE VDD VGND",
    "ldo": "VREF VSENSE VOUT VDD VGND",
    "osc": "EN VREF OUT VDD VGND",
    "tt_um_miracleworks_analog": (
        "ua[0] ua[1] ua[2] ua[3] ua[4] ua[5] ua[6] ua[7] "
        "clk rst_n ui_in[0] ui_in[1] ui_in[2] "
        "uo_out[0] uo_out[1] uo_out[2] uo_out[3] uo_out[4] uo_out[5] uo_out[6] uo_out[7] "
        "uio_out[0] uio_out[1] uio_out[2] uio_out[3] uio_out[4] uio_out[5] uio_out[6] uio_out[7] "
        "uio_oe[0] uio_oe[1] uio_oe[2] uio_oe[3] uio_oe[4] uio_oe[5] uio_oe[6] uio_oe[7] VDPWR VGND"
    ),
}
NET_COUNTS = {
    "mirror": [3, 3],
    "opamp": [9, 9],
    "bandgap": [12, 12],
    "comparator": [12, 12],
    "sar_adc": [228, 228],
    "ldo": [21, 21],
    "osc": [30, 30],
}


def magic(mode, cell, **env):
    script = cell + ".tcl" if mode == "layout" else "verify.tcl"
    run(
        "magic.log",
        "magic",
        "-dnull",
        "-noconsole",
        "-rcfile",
        TECH / "magic/sky130A.magicrc",
        SRC / script,
        MODE=mode,
        CELL=cell,
        PINS=PINS[cell],
        **env,
    )
    log = Path("magic.log").read_text().splitlines()
    require("COMPLETE" in log, "Magic did not finish, see magic.log")
    if mode == "drc":
        require('DRC style is now "drc(full)"' in log, "full Magic DRC was not enabled")


def layout(cell, params, fault):
    import klayout.db as k

    if cell == "opamp":
        side, stub, vias = (params[key] for key in ("miller_side_um", "stub_nm", "sink_vias_nm"))
        require(type(stub) is int and 0 <= stub < 500 and stub % 5 == 0, "invalid M2 extension")
        require(
            all(type(x) is int for x in vias) and set(vias) <= {14850, 17850, 20850, 23850},
            "invalid sink via site",
        )
        magic("layout", cell, SIDE=str(side * 1000), STUB=str(stub), VIAS=" ".join(map(str, vias)))
    elif cell == "bandgap":
        res_len = params["res_length_um"]
        require(type(res_len) is int and res_len == 20, "res_length_um must be 20")
        magic("layout", cell, RES_LEN=str(res_len))
    elif cell == "comparator":
        l_nm = params["l_nm"]
        require(type(l_nm) is int and l_nm == 150, "l_nm must be 150")
        magic("layout", cell, L_NM=str(l_nm))
    elif cell == "sar_adc":
        l_nm = params["l_nm"]
        require(type(l_nm) is int and l_nm == 150, "l_nm must be 150")
        magic("layout", cell, L_NM=str(l_nm))
    elif cell == "ldo":
        side = params["miller_side_um"]
        res_len = params["res_length_um"]
        require(type(side) is int and side == 32, "miller_side_um must be 32")
        require(type(res_len) is int and res_len == 20, "res_length_um must be 20")
        magic("layout", cell, MILLER_SIDE=str(side), RES_LEN=str(res_len))
    elif cell == "osc":
        side = params["cap_side_um"]
        res_len = params["res_length_um"]
        require(type(side) is int and side == 22, "cap_side_um must be 22")
        require(type(res_len) is int and res_len == 20, "res_length_um must be 20")
        magic("layout", cell, CAP_SIDE=str(side), RES_LEN=str(res_len))
    elif cell == "tt_um_miracleworks_analog":
        import tarfile

        side = params.get("miller_side_um", 22)
        ldo_side = params.get("ldo_miller_side_um", 32)
        require(type(side) is int and 6 <= side <= 30, "miller_side_um must be 6..30")
        require(type(ldo_side) is int and ldo_side == 32, "ldo_miller_side_um must be 32")
        with tarfile.open("support.tar") as source:
            source.extractall(filter="data")
        def_file = Path.cwd() / "tech/sky130A/def/analog/tt_analog_2x2.def"
        magic(
            "layout",
            cell,
            SIDE=str(side * 1000),
            MILLER_SIDE=str(ldo_side),
            STUB="0",
            VIAS="14850 17850 20850 23850",
            L_NM="150",
            DEF_FILE=str(def_file),
        )
    else:
        pitch = params["pitch_nm"]
        require(
            type(pitch) is int and 4000 <= pitch <= 4400 and pitch % 5 == 0,
            "pitch_nm must be 4000..4400 on the 5 nm grid",
        )
        magic("layout", cell, PITCH=str(pitch), FAULT=fault)
    require(not Path("feedback.txt").read_text().strip(), "GDS export feedback, see feedback.txt")
    gds = k.Layout()
    gds.read(cell + ".gds")
    top = gds.top_cell()
    require(top.name == cell and gds.dbu == 0.001, "unexpected top or DBU")
    box = top.bbox()
    bounds = {"dbu_um": gds.dbu, "bbox_dbu": [box.left, box.bottom, box.right, box.top]}
    if cell in ("opamp", "bandgap", "comparator", "sar_adc", "ldo", "osc"):
        return bounds
    if cell == "tt_um_miracleworks_analog":
        # tt-support-tools tech/sky130A/def/analog/tt_analog_2x2.def, 1000 DBU/um
        die_2x2 = k.Box(0, 0, 334880, 225760)
        require(box == die_2x2, "shuttle tile bbox must match tt_analog_2x2 exactly")
        return bounds | {"template": "tt_analog_2x2"}
    # tt-support-tools tech/sky130A/def/analog/tt_analog_1x2.def, 1000 DBU/um
    die = k.Box(0, 0, 161000, 225760)
    require(not box.empty() and die.contains(box.p1) and die.contains(box.p2), "outside tt_analog_1x2")
    pads = k.Region(top.begin_shapes_rec(gds.layer(71, 20)))
    for x in [152260, 132940]:
        require((k.Region(k.Box(x - 450, 0, x + 450, 1000)) - pads).is_empty(), "missing M4 pad")
    return bounds | {"template": "tt_analog_1x2"}


def magic_drc(cell):
    magic("drc", cell)
    return parse_magic(Path("magic.txt").read_text())


def parse_magic(text):
    lines = text.splitlines()
    require(lines and lines[-1].startswith("END "), "incomplete Magic report")
    scale = round(float(lines.pop().split()[1]), 8)
    require(scale == 0.005, "unexpected Magic grid")
    findings = []
    for line in lines:
        description, raw = line.split("\t")
        box = [round(int(i) * scale, 6) for i in raw.split()]
        require(len(box) == 4, "invalid Magic rectangle")
        match = re.search(r"\(([^()]+)\)$", description)
        findings.append(
            {
                "rule": match[1] if match else description,
                "description": description,
                "bbox_um": box,
                "net": None,
            }
        )
    return verdict(findings)


def verdict(findings):
    return {"status": "fail" if findings else "pass", "count": len(findings), "findings": findings}


def klayout_drc(cell):
    run(
        "klayout.log",
        "klayout",
        "-b",
        "-r",
        TECH / "klayout/drc/sky130A_mr.drc",
        "-rd",
        f"input={cell}.gds",
        "-rd",
        "report=report.xml",
        "-rd",
        f"top_cell={cell}",
        "-rd",
        "feol=true",
        "-rd",
        "beol=true",
        "-rd",
        "offgrid=true",
    )
    return parse_klayout(ET.parse("report.xml"), cell)


def parse_klayout(doc, cell="mirror"):
    rules = {e.findtext("name"): e.findtext("description") for e in doc.findall("categories/category")}
    items = doc.find("items")
    require(
        doc.findtext("top-cell") == cell
        and items is not None
        and {"m2.2", "nwell.1", "areaid_re_OFFGRID"} <= rules.keys(),
        "incomplete KLayout deck/report",
    )
    findings = []
    for item in items:
        rule = item.findtext("category").strip("'")
        raw = item.findtext("values/value")
        points = re.findall(r"(-?[\d.]+),(-?[\d.]+)", raw)
        xs, ys = zip(*[(float(x), float(y)) for x, y in points])
        description = rules[rule]
        finding = {
            "rule": rule,
            "description": description,
            "cell": item.findtext("cell"),
            "bbox_um": [min(xs), min(ys), max(xs), max(ys)],
            "geometry": raw,
            "net": None,
        }
        # For facing horizontal edges the Y separation is the actual gap,
        # independent of the deck's end extensions.
        if rule == "m2.2" and len(ys) == 4 and ys[0] == ys[1] and ys[2] == ys[3]:
            gap = round(abs(ys[0] - ys[2]), 6)
            limit = float(re.search(r"([\d.]+)um", description)[1])
            finding.update(actual_um=gap, minimum_um=limit, margin_um=round(gap - limit, 6))
        findings.append(finding)
    return verdict(findings)


def lvs(cell):
    magic("extract", cell)
    pex = Path("pex.spice").read_text()
    unfolded = pex.replace("\n+ ", " ")
    header = next((line for line in unfolded.splitlines() if line.startswith(".subckt flat ")), "")
    header_pins = set(header.split()[2:])
    require(
        (
            set(PINS[cell].split()) <= header_pins
            if cell == "tt_um_miracleworks_analog"
            else header == f".subckt flat {PINS[cell]}"
        )
        and "\nC0 " in pex
        and ".ends" in pex,
        "missing pins or parasitics",
    )
    run(
        "netgen.log",
        "netgen",
        "-batch",
        "lvs",
        "layout.spice flat",
        f"{cell}.spice {cell}",
        TECH / "netgen/sky130A_setup.tcl",
        "lvs.log",
        "-json",
    )
    report = json.loads(Path("lvs.json").read_text())[-1]
    log = Path("lvs.log").read_text()
    require(
        report["name"] == ["flat", cell]
        and "Final result:" in log
        and "LVS Done." in Path("netgen.log").read_text(),
        "incomplete Netgen result",
    )
    require("match" in log.split("Final result:")[-1], "unrecognized Netgen result")
    expected_pins = set(PINS[cell].split())
    pins_ok = (
        expected_pins <= set(report["pins"][0]) and set(report["pins"][1]) == expected_pins
        if cell == "tt_um_miracleworks_analog"
        else report["pins"][0] == report["pins"][1] and set(report["pins"][0]) == expected_pins
    )
    nets_ok = True if cell == "tt_um_miracleworks_analog" else report["nets"] == NET_COUNTS[cell]
    match = (
        "Final result: Circuits match uniquely." in log
        and "Property errors" not in log
        and not report.get("properties")
        and not report["badnets"]
        and not report["badelements"]
        and pins_ok
        and nets_ok
    )
    if match and cell == "opamp":
        require(
            "Nets output: 9 " in Path("magic.log").read_text() and "\nR0 " in pex, "incomplete RC extraction"
        )
    if match and cell in ("bandgap", "comparator", "sar_adc", "ldo", "osc", "tt_um_miracleworks_analog"):
        require("\nR0 " in pex and "\nC0 " in pex, f"incomplete {cell} RC extraction")
    # Magic .ext records the extracted node's representative point in grid units.
    nodes = {}
    for line in Path("flat.ext").read_text().splitlines():
        if line.startswith("scale "):
            require(line.split()[-1] == "500000", "unexpected extraction grid")
        if line.startswith('node "'):
            _, name, _, _, x, y, layer, *_ = line.split()
            nodes[name.strip('"')] = {"at_um": [int(x) / 200, int(y) / 200], "layer": layer}
    bad = {name for left, right in report["badnets"] for name, _ in left}
    floating = [dict(net=n, **nodes[n]) for n in sorted(bad) if n in nodes and n.endswith("#")]
    return {
        "status": "pass" if match else "fail",
        "unique_match": match,
        "nets": report["nets"],
        "unmatched_nodes": floating,
        "netgen": report,
        "resistors": pex.count("\nR"),
        "capacitors": pex.count("\nC"),
    }


def simulate(dc, extracted):
    corners, temps = dc["corners"], dc["temperatures_c"]
    require(corners == ["tt", "ff", "ss"] and temps == [0, 27, 85], "incomplete corner matrix")
    start, stop, step = (dc[k + "_mv"] for k in ("start", "stop", "step"))
    ref = dc["reference_ua"]
    target = dc["target_ratio"] * ref
    tol = target * dc["tolerance_pct"] / 100
    require(
        0 < step <= stop - start and (stop - start) % step == 0 and 0 < tol < target and ref > 0,
        "invalid DC sweep or limits",
    )
    netlist, cell = ("pex.spice", "flat") if extracted else ("mirror.spice", "mirror")

    jobs = []
    for corner in corners:
        for temp in temps:
            out_name = f"{corner}-{temp}"
            deck = f"""1:2 current mirror ({corner}, {temp}C)
.lib {TECH}/ngspice/sky130.lib.spice {corner}
.include {netlist}
.options klu
Iin 0 ref {float(ref)}u
Vo out 0 1
Xd ref out 0 {cell}
.control
set num_threads=1
set wr_singlescale
set numdgt=12
set temp={temp}
dc Vo {start}m {stop}m {step}m
wrdata {out_name} v(ref) i(Vo)
quit
.endc
.end
"""
            jobs.append(
                {
                    "name": f"mirror-{corner}-{temp}",
                    "deck": deck,
                    "message": f"ngspice failed: {corner} {temp}C",
                    "temps": (temp,),
                    "at_least": 1,
                    "collect": lambda d, _log, fn=out_name: (d / fn).read_text().splitlines(),
                }
            )

    raw_rows = run_ngspice_jobs(jobs)
    results = []
    idx = 0
    for corner in corners:
        for temp in temps:
            rows = raw_rows[idx]
            idx += 1
            points = []
            for mv, row in zip(range(start, stop + 1, step), rows, strict=True):
                v, gate, i = map(float, row.split())
                require(
                    abs(v - mv / 1000) < 1e-9 and math.isfinite(i) and math.isfinite(gate),
                    "incomplete DC data",
                )
                points.append((mv / 1000, -i * 1e6, gate))
            voltage, current, gate = max(points, key=lambda p: abs(p[1] - target))
            currents = [p[1] for p in points]
            results.append(
                {
                    "corner": corner,
                    "temp_c": temp,
                    "samples": len(points),
                    "net": "OUT",
                    "min_ua": min(currents),
                    "max_ua": max(currents),
                    "worst_v": voltage,
                    "ref_v": gate,
                    "actual_ua": current,
                    "margin_ua": tol - abs(current - target),
                }
            )
    margin = min(r["margin_ua"] for r in results)
    return {
        "status": "pass" if margin >= 0 else "fail",
        "margin_ua": margin,
        "allowed_ua": [target - tol, target + tol],
        "sweeps": results,
    }


def precheck(cell="tt_um_miracleworks_analog"):
    """Run upstream unchanged, including its relative DEF paths and reports."""
    import tarfile

    with tarfile.open("support.tar") as source:
        source.extractall(filter="data")
    with open("precheck.log", "w") as log:
        proc = subprocess.run(
            ["python3", "-B", "precheck.py", "--tech", "sky130A", "--gds", Path.cwd() / (cell + ".gds")],
            cwd="precheck",
            stdout=log,
            stderr=subprocess.STDOUT,
            timeout=360,
            check=False,
        )
    checks = {}
    for case in ET.parse("precheck/reports/results.xml").iter("testcase"):
        error = case.find("error")
        checks[case.attrib["name"]] = (
            {"status": "pass"} if error is None else {"status": "fail", "reason": error.attrib["message"]}
        )
    failed = sum(c["status"] == "fail" for c in checks.values())
    require(
        len(checks) == 19 and "Analog pin check" in checks and proc.returncode == int(failed > 0),
        "incomplete Tiny Tapeout precheck",
    )
    return {"status": "fail" if failed else "pass", "checks": checks, "failed": failed}
