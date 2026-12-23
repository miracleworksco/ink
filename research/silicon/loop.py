"""Content-addressed stages inside the offline EDA image."""

import contextlib
import fcntl
import hashlib
import json
import os
import shutil
import sys
import tempfile
import time
from pathlib import Path

import bandgap
import comparator
import eda
import ldo
import opamp
import osc
import sar_adc
import shuttle

SRC = Path(__file__).parent
ROOT = Path.cwd()
PDK = eda.TECH.resolve().parents[1].name
TOOLS = {
    "image": os.environ["SILICON_IMAGE"],
    # An OCI index identifies multiple builds. Keep their cached evidence separate.
    "machine": os.uname().machine,
    "sky130A": PDK,
    "magic": "8.3.715",
    "klayout": "0.30.14",
    "ngspice": "47",
    "netgen": "1.5.336",
}
STAGES = ("schematic", "layout", "magic_drc", "klayout_drc", "lvs", "pex", "view")


def digest(data):
    return hashlib.sha256(data).hexdigest()


def hashes(folder):
    return {
        str(p.relative_to(folder)): digest(p.read_bytes())
        for p in folder.rglob("*")
        if p.is_file() and p.name != "manifest.json"
    }


def strict_json(result):
    """A stage answer must be standard JSON: a NaN or infinity errors that stage, not the whole report."""
    try:
        return json.dumps(result, allow_nan=False).encode()
    except ValueError:
        raise ValueError("non-finite number in stage result") from None


def execute(action, config, fault, fresh, external, support=None):
    stages = {name: {"status": "skipped"} for name in STAGES}
    files = {}
    sources = [digest((SRC / f).read_bytes()) for f in ("eda.py", "loop.py")]

    def stage(name, fn, inputs=None, params=None, scripts=()):
        started = time.perf_counter()
        inputs = inputs or {}
        key = [
            name,
            TOOLS,
            sources,
            params,
            [digest((SRC / f).read_bytes()) for f in scripts],
            {k: digest(v) for k, v in inputs.items()},
        ]
        address = digest(json.dumps(key, sort_keys=True).encode())
        folder = ROOT / address
        hit = folder.exists() and not fresh
        tmp = folder
        try:
            if hit:
                record = json.loads((folder / "manifest.json").read_text())
                eda.require(
                    record["key"] == address and hashes(folder) == record["files"],
                    "missing or stale cached evidence, rerun with --fresh",
                )
                result = record["result"]
                eda.require(digest(strict_json(result)) == record["result_hash"], "corrupt cached answer")
            else:
                tmp = Path(tempfile.mkdtemp(prefix=name + "-", dir=ROOT))
                with contextlib.chdir(tmp):
                    for k, v in inputs.items():
                        Path(k).write_bytes(v)
                    result = {"status": "pass"} | fn()
                record = {
                    "key": address,
                    "result": result,
                    "files": hashes(tmp),
                    "result_hash": digest(strict_json(result)),
                }
                (tmp / "manifest.json").write_text(json.dumps(record))
                if folder.exists():
                    shutil.rmtree(folder)
                tmp.rename(folder)
            stages[name] = dict(result, cached=hit, evidence=address)
        except Exception as e:  # noqa: BLE001 - preserve independent stages on any tool failure
            stages[name] = {"status": "error", "error": str(e), "evidence": tmp.name}
        stages[name]["seconds"] = round(time.perf_counter() - started, 6)
        return folder if stages[name]["status"] in ("pass", "fail") else None

    design = config.get("design", "mirror")
    cell = "tt_um_miracleworks_analog" if design == "shuttle" else design
    params = config["layout"]
    if cell == "opamp":
        side = params["miller_side_um"]
        eda.require(type(side) is int and 6 <= side <= 30, "Miller plate side must be 6..30 um")
        ref = (SRC / "opamp.spice.in").read_text().format(side=side)
        schematic = {cell + ".spice": ref.encode()}
    elif cell == "bandgap":
        schematic = {"bandgap.spice": (SRC / "bandgap.spice").read_bytes()}
    elif cell == "comparator":
        schematic = {"comparator.spice": (SRC / "comparator.spice").read_bytes()}
    elif cell == "sar_adc":
        schematic = {
            "sar_adc.spice": (SRC / "sar_adc.spice").read_bytes(),
            "comparator.spice": (SRC / "comparator.spice").read_bytes(),
        }
    elif cell == "ldo":
        schematic = {"ldo.spice": (SRC / "ldo.spice").read_bytes()}
    elif cell == "osc":
        schematic = {"osc.spice": (SRC / "osc.spice").read_bytes()}
    elif cell == "tt_um_miracleworks_analog":
        side = params.get("miller_side_um", 22)
        eda.require(type(side) is int and 6 <= side <= 30, "Miller plate side must be 6..30 um")
        opamp_ref = (SRC / "opamp.spice.in").read_text().format(side=side).encode()
        schematic = {
            "tt_um_miracleworks_analog.spice": (SRC / "tt_um_miracleworks_analog.spice").read_bytes(),
            "bandgap.spice": (SRC / "bandgap.spice").read_bytes(),
            "opamp.spice": opamp_ref,
            "sar_adc.spice": (SRC / "sar_adc.spice").read_bytes(),
            "comparator.spice": (SRC / "comparator.spice").read_bytes(),
            "osc.spice": (SRC / "osc.spice").read_bytes(),
        }
    else:
        ref = (SRC / "mirror.spice").read_text()
        if fault == "ratio":
            ref = "".join(
                line.replace("W=4", "W=2") if line.startswith(("Xleft ", "Xright ")) else line
                for line in ref.splitlines(keepends=True)
            )
        schematic = {cell + ".spice": ref.encode()}
    dc = config.get("dc")
    scripts = {
        "opamp": ["opamp.py"],
        "bandgap": ["bandgap.py"],
        "comparator": ["comparator.py"],
        "sar_adc": ["sar_adc.py"],
        "ldo": ["ldo.py"],
        "osc": ["osc.py"],
        "tt_um_miracleworks_analog": [
            "shuttle.py",
            "bandgap.py",
            "ldo.py",
            "opamp.py",
            "comparator.py",
            "sar_adc.py",
            "osc.py",
        ],
    }.get(cell, [])

    def simulate(extracted):
        modules = {
            "opamp": opamp,
            "bandgap": bandgap,
            "comparator": comparator,
            "sar_adc": sar_adc,
            "ldo": ldo,
            "osc": osc,
            "tt_um_miracleworks_analog": shuttle,
        }
        return modules[cell].simulate(extracted) if cell in modules else eda.simulate(dc, extracted)

    if action in ("sim", "check") and cell != "tt_um_miracleworks_analog":
        stage("schematic", lambda: simulate(False), schematic, dc, scripts)
    gds = None
    filename = cell + ".gds"
    if external:
        gds = {filename: Path("/input.gds").read_bytes()}
    elif action != "sim":
        layout_inputs = {"support.tar": Path("/support.tar").read_bytes()} if cell == "tt_um_miracleworks_analog" else {}
        layout_scripts = (
            [
                "tt_um_miracleworks_analog.tcl",
                "bandgap.tcl",
                "ldo.tcl",
                "osc.tcl",
                "opamp.tcl",
                "sar_adc.tcl",
                "comparator.tcl",
            ]
            if cell == "tt_um_miracleworks_analog"
            else (["sar_adc.tcl", "comparator.tcl"] if cell == "sar_adc" else [cell + ".tcl"])
        )
        layout = stage(
            "layout",
            lambda: eda.layout(cell, params, fault),
            inputs=layout_inputs,
            params=[cell, params, fault, support if cell == "tt_um_miracleworks_analog" else None],
            scripts=layout_scripts,
        )
        if layout:
            gds = {filename: (layout / filename).read_bytes()}
            if action == "gds":
                files["gds"] = layout.name + "/" + filename
    if gds and (action == "precheck" or (action == "check" and cell == "tt_um_miracleworks_analog")):
        inputs = gds | {
            cell + ".lef": (layout / (cell + ".lef")).read_bytes(),
            cell + ".v": (SRC / (cell + ".v")).read_bytes(),
            "info.yaml": (SRC / "info.yaml").read_bytes(),
            "support.tar": Path("/support.tar").read_bytes(),
        }
        stage("precheck", lambda: eda.precheck(cell), inputs, support)
        stages["precheck"]["revision"] = support
    if gds and not external and action in ("drc", "check", "view"):
        stage("magic_drc", lambda: eda.magic_drc(cell), gds, scripts=["verify.tcl"])
        stage("klayout_drc", lambda: eda.klayout_drc(cell), gds)
    if gds and action in ("lvs", "check"):
        extracted = stage("lvs", lambda: eda.lvs(cell), gds | schematic, scripts=["verify.tcl"])
        if action == "check" and stages["lvs"]["status"] == "pass":
            stage(
                "pex",
                lambda: simulate(True),
                {"pex.spice": (extracted / "pex.spice").read_bytes()},
                dc,
                scripts,
            )
    if action == "view" and gds and stages["klayout_drc"]["status"] != "error":
        import stack

        findings = stages["klayout_drc"].get("findings", [])
        model = stage("view", lambda: stack.convert(filename, findings), gds, findings, ["stack.py"])
        if model:
            files.update(ink=model.name + "/stack.ink", overlay=model.name + "/overlay.json")
    states = {s["status"] for s in stages.values()}
    status = next(s for s in ("error", "fail", "pass") if s in states)
    return {"schema": "silicon.v1", "status": status, "design": design, "tools": TOOLS, "stages": stages, "files": files}


if __name__ == "__main__":
    with open(".lock", "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        print(json.dumps(execute(**json.load(sys.stdin)), allow_nan=False))
