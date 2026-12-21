"""Feedback trial for the op-amp layout family. No access to a clean layout."""

import json
import subprocess
import sys
import tomllib
from pathlib import Path


def propose(layout, stages):
    update = layout.copy()
    for point in stages["lvs"]["unmatched_nodes"]:
        if point["layer"] == "ndif":
            # The drop is centered in the 700 nm drain diffusion.
            x = round(1000 * point["at_um"][0]) + 350
            update["sink_vias_nm"] = sorted(set(update["sink_vias_nm"]) | {x})
    for pair in stages["klayout_drc"]["findings"]:
        # Delete a redundant tab only if its tip is the reported edge.
        if (
            pair["rule"] == "m2.2"
            and pair.get("margin_um", 0) < 0
            and round(1000 * pair["bbox_um"][1]) == 4250 + layout["stub_nm"]
        ):
            update["stub_nm"] = 0
    for stage in ("schematic", "pex"):
        if any(f["metric"] == "phase_margin_deg" for f in stages[stage].get("findings", [])):
            update["miller_side_um"] = min(30, layout["miller_side_um"] * 3 // 2)
    return update


def trial(candidate, directory):
    config = tomllib.loads(candidate.read_text())
    if config["design"] != "opamp":
        raise ValueError("expected opamp")
    layout = config["layout"]
    directory.mkdir(parents=True, exist_ok=False)
    for step in range(6):
        path = directory / f"{step}.toml"
        path.write_text('design = "opamp"\n\n[layout]\n' + "".join(f"{k} = {v}\n" for k, v in layout.items()))
        proc = subprocess.run(
            [Path(__file__).with_name("ink-silicon").resolve(), "check", path],
            capture_output=True,
            text=True,
            check=False,
        )
        path.with_suffix(".json").write_text(proc.stdout)
        report = json.loads(proc.stdout)
        if report["schema"] != "silicon.v1" or proc.returncode not in (0, 1):
            raise RuntimeError(f"verification error in {path}: {proc.stderr or proc.stdout}")
        if report["status"] == "pass":
            return path
        update = propose(layout, report["stages"])
        if update == layout:
            break
        layout = update
    raise RuntimeError(f"unresolved failures, see {directory}")


if __name__ == "__main__":
    print(trial(Path(sys.argv[1]), Path(sys.argv[2])))
