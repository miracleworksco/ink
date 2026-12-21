#!/usr/bin/env python3
"""Minimal stdio MCP server exposing ink-silicon with structured JSON diagnostics."""

import json
import math
import os
import subprocess
import sys
from pathlib import Path

from eda import PINS

ROOT = Path(__file__).resolve().parent
INK_SILICON = ROOT / "ink-silicon"
PROTOCOL_VERSION = "2025-03-26"
SERVER_INFO = {"name": "ink-silicon", "version": "0.8.0"}

DESIGN_PRESETS = {
    "mirror": ROOT / "mirror.toml",
    "opamp": ROOT / "opamp.toml",
    "bandgap": ROOT / "bandgap.toml",
    "comparator": ROOT / "comparator.toml",
    "sar_adc": ROOT / "sar_adc.toml",
    "ldo": ROOT / "ldo.toml",
    "osc": ROOT / "osc.toml",
    "shuttle": ROOT / "shuttle.toml",
}

BLOCK_CATALOG = [
    {
        "name": "mirror",
        "config": "mirror.toml",
        "kind": "analog_block",
        "pins": PINS["mirror"].split(),
        "summary": "1:2 SKY130A precision NMOS current mirror (20 uA output from 10 uA ref).",
    },
    {
        "name": "opamp",
        "config": "opamp.toml",
        "kind": "analog_block",
        "pins": PINS["opamp"].split(),
        "summary": "Two-stage Miller-compensated SKY130A op-amp (75 dB, 8.6 MHz UGB, 58 deg PM).",
    },
    {
        "name": "bandgap",
        "config": "bandgap.toml",
        "kind": "analog_block",
        "pins": PINS["bandgap"].split(),
        "summary": "Kuijk CMOS-BJT bandgap voltage reference (~1.214 V, 23 ppm/C, 3x3 common-centroid PNP).",
    },
    {
        "name": "comparator",
        "config": "comparator.toml",
        "kind": "mixed_signal_block",
        "pins": PINS["comparator"].split(),
        "summary": "Sub-ns StrongARM dynamic clocked comparator (<750 ps PEX delay, <1 mV offset).",
    },
    {
        "name": "sar_adc",
        "config": "sar_adc.toml",
        "kind": "mixed_signal_block",
        "pins": PINS["sar_adc"].split(),
        "summary": "6-bit 1.25 MSPS charge-redistribution SAR ADC (5.53-bit PEX ENOB, 0 missing codes).",
    },
    {
        "name": "ldo",
        "config": "ldo.toml",
        "kind": "power_management_block",
        "pins": PINS["ldo"].split(),
        "summary": "Bandgap-referenced cap-less folded-cascode LDO regulator (1.8 V -> 1.200 V, 10 uA..5 mA, >=56 deg PEX PM).",
    },
    {
        "name": "osc",
        "config": "osc.toml",
        "kind": "clocking_block",
        "pins": PINS["osc"].split(),
        "summary": "Bandgap-biased ping-pong RC relaxation oscillator (~7.1 MHz PEX, 50.1% duty, 0.46%/V supply sens, <0.25 uA standby).",
    },
    {
        "name": "shuttle",
        "config": "shuttle.toml",
        "kind": "shuttle_tile",
        "pins": PINS["tt_um_miracleworks_analog"].split(),
        "summary": (
            "19/19 Tiny Tapeout 2x2 mixed-signal shuttle tile integrating all 6 verified macros: "
            "Bandgap + Bandgap-fed LDO PMU, Bandgap-biased RC Relaxation Oscillator, Two-Stage Miller Op-Amp, "
            "StrongARM Comparator, and 6-Bit SAR ADC."
        ),
    },
]

TOOLS = [
    {
        "name": "silicon_list_blocks",
        "description": "List all available verified SKY130A analog/mixed-signal/power-management silicon blocks and presets.",
        "inputSchema": {
            "type": "object",
            "properties": {},
        },
    },
    {
        "name": "silicon_check",
        "description": (
            "Run full SKY130 silicon verification (schematic, layout, Magic DRC, KLayout DRC, "
            "Netgen LVS, extracted RC PEX, and Tiny Tapeout 19/19 precheck for shuttle)."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "design": {
                    "type": "string",
                    "description": "Preset name (mirror, opamp, bandgap, comparator, sar_adc, ldo, osc, shuttle) or path to a .toml config.",
                    "default": "mirror",
                },
                "fault": {
                    "type": "string",
                    "enum": ["none", "spacing", "open", "ratio"],
                    "default": "none",
                },
                "fresh": {"type": "boolean", "default": False},
            },
        },
    },
    {
        "name": "silicon_drc",
        "description": "Run Magic full DRC and KLayout FEOL/BEOL/off-grid DRC on a SKY130 macro.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "design": {"type": "string", "default": "mirror"},
                "fault": {"type": "string", "enum": ["none", "spacing", "open", "ratio"], "default": "none"},
                "fresh": {"type": "boolean", "default": False},
            },
        },
    },
    {
        "name": "silicon_lvs",
        "description": "Extract layout in Magic and run Netgen LVS against the independent SPICE reference.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "design": {"type": "string", "default": "mirror"},
                "fault": {"type": "string", "enum": ["none", "spacing", "open", "ratio"], "default": "none"},
                "fresh": {"type": "boolean", "default": False},
            },
        },
    },
    {
        "name": "silicon_corners",
        "description": "Run 9-corner PVT simulation (schematic only or full schematic + extracted PEX).",
        "inputSchema": {
            "type": "object",
            "properties": {
                "design": {"type": "string", "default": "mirror"},
                "mode": {
                    "type": "string",
                    "enum": ["schematic", "full"],
                    "default": "schematic",
                    "description": "'schematic' runs fast pre-layout corners; 'full' runs full check including extracted PEX.",
                },
                "fault": {"type": "string", "enum": ["none", "spacing", "open", "ratio"], "default": "none"},
                "fresh": {"type": "boolean", "default": False},
            },
        },
    },
    {
        "name": "silicon_precheck",
        "description": "Run the unmodified 19-check upstream Tiny Tapeout analog precheck on tt_um_miracleworks_analog.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "design": {"type": "string", "default": "shuttle"},
                "fresh": {"type": "boolean", "default": False},
            },
        },
    },
    {
        "name": "silicon_render_3d",
        "description": "Export 3D Ink geometry (stack.ink + overlay.json) and optionally render a high-res PNG via ink render.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "design": {"type": "string", "default": "shuttle"},
                "out_dir": {"type": "string", "description": "Directory for stack.ink and overlay.json outputs."},
                "png_path": {"type": "string", "description": "Optional output PNG path for `ink render`."},
                "view": {"type": "string", "default": "[0.32,-0.85,0.85]"},
                "size": {"type": "integer", "default": 2048},
                "res": {"type": "number", "default": 0.14},
                "fault": {"type": "string", "enum": ["none", "spacing", "open", "ratio"], "default": "none"},
                "fresh": {"type": "boolean", "default": False},
            },
            "required": ["out_dir"],
        },
    },
]


TOOL_SCHEMAS = {tool["name"]: tool["inputSchema"] for tool in TOOLS}


class InvalidArguments(ValueError):
    pass


def tool_arguments(name, args):
    """Apply the advertised defaults and reject malformed calls before starting EDA."""
    if not isinstance(name, str) or name not in TOOL_SCHEMAS:
        raise InvalidArguments(f"Unknown tool: {name}")
    if not isinstance(args, dict):
        raise InvalidArguments("arguments must be an object")
    schema = TOOL_SCHEMAS[name]
    result = {}
    types = {"string": (str,), "boolean": (bool,), "integer": (int,), "number": (int, float)}
    for key, spec in schema["properties"].items():
        if key not in args:
            if key in schema.get("required", ()):
                raise InvalidArguments(f"{name} requires '{key}'")
            if "default" in spec:
                result[key] = spec["default"]
            continue
        value = args[key]
        if type(value) not in types[spec["type"]] or (isinstance(value, str) and not value.strip()):
            raise InvalidArguments(f"Invalid {key}, expected {spec['type']}")
        if "enum" in spec and value not in spec["enum"]:
            raise InvalidArguments(f"Invalid {key}, expected one of {spec['enum']}")
        result[key] = value
    return result


def resolve_design(name):
    if name in DESIGN_PRESETS:
        return DESIGN_PRESETS[name]
    path = Path(name)
    if not path.is_absolute() and (ROOT / path).exists():
        return ROOT / path
    # Absolute, so a name like "--fresh" reaches ink-silicon as a path, never as an option.
    return path.absolute()


def _center_um(bbox):
    return [round(0.5 * (bbox[0] + bbox[2]), 4), round(0.5 * (bbox[1] + bbox[3]), 4)]


UIO_METRICS = {
    "oe_out_min_v",
    "tie_low_max_v",
    "pad_mismatch_pct",
    "pad_voh_min_v",
    "pad_vol_max_v",
    "pad_osc_edges",
    "contention_max_ua",
}


def _metric_repair_hint(metric, actual, minimum, maximum, block=None):
    """Repair hint for one limit finding; `block` names the circuit when metric names are shared."""
    if actual is None or not math.isfinite(actual):
        if metric.endswith("settle_us"):
            return f"{metric} did not settle within the simulation window (limit {minimum}..{maximum})."
        return f"{metric} could not be measured (got {actual}, limit {minimum}..{maximum}); inspect the stage logs."
    if block == "ldo" and metric == "tc_ppm_per_c":
        return (
            f"LDO output tempco is {actual:.2f} ppm/C (max {maximum} ppm/C); VOUT follows BG_VREF, so check the "
            "bandgap's own tempco and the error amplifier's offset drift."
        )
    if block == "ldo" and metric == "line_reg_abs_mv_per_v":
        return (
            f"LDO line regulation is {actual:.3f} mV/V (max {maximum} mV/V); raise error-amp loop gain or "
            "supply rejection at the pass-device gate."
        )
    if block == "osc" and metric in ("voh_min_v", "vol_max_v"):
        return (
            f"Oscillator output level {metric}={actual:.4f} V violated limit; "
            "check the output inverter and its rail straps."
        )
    if metric in UIO_METRICS:
        return (
            f"Bidirectional pad check {metric}={actual:.4g} out of spec; check the uio_oe/uio_out tie devices "
            "(PMOS to VDPWR for uio_oe[1:0], NMOS to VGND for the rest) and their routing."
        )
    if metric == "phase_margin_deg":
        return (
            f"Phase margin is {actual:.2f} deg (min {minimum} deg); increase Miller compensation "
            "capacitor size (miller_side_um) or reduce second-stage load."
        )
    if metric == "gain_db":
        return f"Open-loop gain is {actual:.2f} dB (min {minimum} dB); increase channel length or tail bias impedance."
    if metric == "ugb_hz":
        return f"Unity-gain bandwidth is {actual / 1e6:.2f} MHz (min {minimum / 1e6:.2f} MHz); increase input gm or reduce Cc."
    if metric == "tc_ppm_per_c":
        return f"Bandgap tempco is {actual:.2f} ppm/C (max {maximum} ppm/C); trim R2/R1 ratio to balance PTAT and CTAT slopes."
    if metric == "line_reg_abs_mv_per_v":
        return f"Bandgap line regulation is {actual:.3f} mV/V (max {maximum} mV/V); strengthen OTA cascode or mirror PSRR."
    if metric == "td_max_ps":
        return f"Comparator decision delay is {actual:.1f} ps (max {maximum} ps); widen tail/input devices or reduce latch load."
    if metric == "offset_abs_mv":
        return f"Comparator systematic offset is {actual:.3f} mV (max {maximum} mV); check mirror symmetry on FN/FP and QN/QP."
    if metric in ("voh_min_v", "vol_max_v", "v_reset_max_v"):
        return f"Output rail level {metric}={actual:.4f} V violated limit; verify reset switches and CMOS output buffers."
    if metric == "missing_codes":
        return f"SAR ADC had {actual} missing codes (target 0); check CDAC unit ratio matching and sample-window settling."
    if metric in ("inl_max_abs_lsb", "dnl_max_abs_lsb"):
        return f"SAR ADC linearity {metric}={actual:.3f} LSB exceeds {maximum} LSB; check MIM cap symmetry, VCM settling, and kickback."
    if metric in ("enob_bits", "sndr_db"):
        return f"SAR ADC dynamic accuracy {metric}={actual:.3f} below min {minimum}; check comparator kickback and switch settling."
    if metric == "conversion_time_ns":
        return f"SAR ADC conversion time {actual:.1f} ns exceeded {maximum} ns; verify clock buffer and comparator decision delay."
    if metric in ("pm_lo_deg", "pm_hi_deg", "pm_min_deg"):
        return (
            f"LDO phase margin {metric}={actual:.2f} deg (min {minimum} deg); increase Miller capacitor "
            "(miller_side_um) or tune nulling resistor Rz for light/full load stability."
        )
    if metric in ("gain_lo_db", "gain_hi_db"):
        return f"LDO open-loop gain {metric}={actual:.2f} dB (min {minimum} dB); increase folded-cascode channel length or bias impedance."
    if metric in ("vout_v", "vout_err_mv", "track_err_mv"):
        return f"LDO output voltage accuracy {metric}={actual:.4g} out of spec; check feedback/Kelvin VSENSE routing and error-amp offset."
    if metric == "load_reg_abs_mv":
        return f"LDO load regulation {actual:.3f} mV exceeds {maximum} mV; check error-amp loop gain and Kelvin VSENSE routing."
    if metric == "dropout_mv":
        return f"LDO dropout voltage {actual:.1f} mV out of spec (max {maximum} mV); widen PMOS pass device fingers or widen VDD/VOUT metal trunks."
    if metric in ("undershoot_mv", "overshoot_mv", "settle_ripple_mv", "settle_err_mv"):
        return f"LDO load-step transient {metric}={actual:.3f} mV exceeded {maximum} mV; check loop UGB, phase margin, and load capacitance."
    if metric in ("freq_mhz", "duty_pct", "period_spread_pct", "supply_sens_pct_per_v", "temp_drift_ppm_per_c"):
        return (
            f"Relaxation oscillator {metric}={actual:.4g} out of spec; check V-to-I PMOS headroom, "
            "MIM cap matching, comparator tail bias, or M2 parasitic stubs."
        )
    if minimum is not None and actual < minimum:
        return f"{metric}={actual} is below minimum {minimum} by {minimum - actual:.4g}."
    if maximum is not None and actual > maximum:
        return f"{metric}={actual} exceeds maximum {maximum} by {actual - maximum:.4g}."
    return f"Investigate {metric}={actual} against specification limits."


def _finding_diagnostics(stage, findings, block=None):
    """One diagnostic per limit finding, with the signed margin to the violated limit."""
    diagnostics = []
    for f in findings:
        actual = f["actual"]
        lo, hi = f.get("minimum"), f.get("maximum")
        if actual is None or not math.isfinite(actual):
            margin = None
        elif lo is not None and actual < lo:
            margin = round(actual - lo, 6)
        elif hi is not None and actual > hi:
            margin = round(hi - actual, 6)
        else:
            margin = 0.0
        diagnostics.append(
            {
                "stage": stage,
                "severity": "error",
                "rule": f"{stage}.{f['metric']}",
                **({"block": block} if block else {}),
                "corner": f["corner"],
                "temp_c": f["temp_c"],
                "metric": f["metric"],
                "actual": actual,
                "minimum": lo,
                "maximum": hi,
                "margin": margin,
                "repair_hint": _metric_repair_hint(f["metric"], actual, lo, hi, block),
            }
        )
    return diagnostics


def extract_diagnostics(report):
    """Turn a raw silicon.v1 report into crisp agent-actionable JSON diagnostics."""
    stages = report.get("stages", {})
    diagnostics = []

    klayout = stages.get("klayout_drc", {})
    if klayout.get("status") == "fail":
        for f in klayout.get("findings", []):
            bbox = f["bbox_um"]
            center = _center_um(bbox)
            margin = f.get("margin_um")
            if margin is not None:
                hint = (
                    f"Rule {f['rule']} violated at ({center[0]}, {center[1]}) um: actual {f['actual_um']} um "
                    f"< min {f['minimum_um']} um (margin {margin} um). Retract or widen metal spacing by at least "
                    f"{abs(margin):.3f} um."
                )
            else:
                hint = f"Fix KLayout DRC rule {f['rule']} ({f['description']}) inside bbox {bbox} um."
            diagnostics.append(
                {
                    "stage": "klayout_drc",
                    "severity": "error",
                    "rule": f["rule"],
                    "description": f["description"],
                    "bbox_um": bbox,
                    "center_um": center,
                    "actual_um": f.get("actual_um"),
                    "minimum_um": f.get("minimum_um"),
                    "margin_um": margin,
                    "net": f.get("net"),
                    "repair_hint": hint,
                }
            )

    magic = stages.get("magic_drc", {})
    if magic.get("status") == "fail":
        for f in magic.get("findings", []):
            bbox = f["bbox_um"]
            center = _center_um(bbox)
            diagnostics.append(
                {
                    "stage": "magic_drc",
                    "severity": "error",
                    "rule": f["rule"],
                    "description": f["description"],
                    "bbox_um": bbox,
                    "center_um": center,
                    "margin_um": None,
                    "net": f.get("net"),
                    "repair_hint": f"Resolve Magic DRC {f['rule']} at ({center[0]}, {center[1]}) um ({f['description']}).",
                }
            )

    lvs = stages.get("lvs", {})
    if lvs.get("status") == "fail":
        unmatched = lvs.get("unmatched_nodes", [])
        if unmatched:
            for node in unmatched:
                x, y = node["at_um"]
                diagnostics.append(
                    {
                        "stage": "lvs",
                        "severity": "error",
                        "rule": "lvs.open_or_mismatch",
                        "description": f"Floating/unmatched layout net {node['net']} on layer {node['layer']}",
                        "at_um": [x, y],
                        "layer": node["layer"],
                        "net": node["net"],
                        "margin_um": None,
                        "repair_hint": (
                            f"Connect floating {node['layer']} node {node['net']} at ({x}, {y}) um "
                            "with the missing contact/via or metal strap."
                        ),
                    }
                )
        else:
            diagnostics.append(
                {
                    "stage": "lvs",
                    "severity": "error",
                    "rule": "lvs.mismatch",
                    "description": f"Netgen LVS mismatch (layout vs schematic nets: {lvs.get('nets')})",
                    "nets": lvs.get("nets"),
                    "repair_hint": "Inspect Netgen lvs.log in the evidence directory for badnets or property errors.",
                }
            )

    for sim_stage in ("schematic", "pex"):
        sim = stages.get(sim_stage, {})
        if sim.get("status") != "fail":
            continue
        # Mirror-style sweep failure (margin_ua < 0)
        if "margin_ua" in sim and sim["margin_ua"] < 0:
            worst = min(sim["sweeps"], key=lambda s: s["margin_ua"])
            lo, hi = sim["allowed_ua"]
            diagnostics.append(
                {
                    "stage": sim_stage,
                    "severity": "error",
                    "rule": f"{sim_stage}.current_ratio",
                    "corner": worst["corner"],
                    "temp_c": worst["temp_c"],
                    "net": worst.get("net"),
                    "actual": round(worst["actual_ua"], 6),
                    "allowed": [lo, hi],
                    "margin": round(worst["margin_ua"], 6),
                    "unit": "uA",
                    "repair_hint": (
                        f"Worst current {worst['actual_ua']:.4f} uA at {worst['corner'].upper()} {worst['temp_c']} C "
                        f"(allowed {lo}..{hi} uA, margin {worst['margin_ua']:.4f} uA). Restore device width ratio."
                    ),
                }
            )
        # Standalone block metric findings
        diagnostics += _finding_diagnostics(sim_stage, sim.get("findings", []), report.get("design"))
        # Shuttle multi-block PEX failures, one diagnostic per corner finding
        for block_name, block in sim.get("blocks", {}).items():
            if block.get("status") != "fail":
                continue
            found = _finding_diagnostics(f"{sim_stage}.{block_name}", block.get("findings", []), block_name)
            diagnostics += found or [
                {
                    "stage": f"{sim_stage}.{block_name}",
                    "severity": "error",
                    "rule": f"shuttle.{block_name}",
                    "description": f"Integrated shuttle block '{block_name}' failed extracted corner verification",
                    "repair_hint": f"Inspect stages.{sim_stage}.blocks.{block_name} sweeps and findings.",
                }
            ]

    pre = stages.get("precheck", {})
    if pre.get("status") == "fail":
        for name, check in pre.get("checks", {}).items():
            if check.get("status") == "fail":
                diagnostics.append(
                    {
                        "stage": "precheck",
                        "severity": "error",
                        "rule": f"tt_precheck.{name}",
                        "description": check.get("reason", "Tiny Tapeout precheck failed"),
                        "repair_hint": f"Fix upstream Tiny Tapeout precheck '{name}': {check.get('reason', '')}",
                    }
                )

    for stage_name, stage_data in stages.items():
        if stage_data.get("status") == "error":
            diagnostics.append(
                {
                    "stage": stage_name,
                    "severity": "error",
                    "rule": f"{stage_name}.error",
                    "description": stage_data.get("error", "stage execution error"),
                    "repair_hint": "Check tool log in evidence directory or rerun with fresh=true.",
                }
            )

    return diagnostics


def summarize_metrics(report):
    """Extract compact headline metrics from a silicon.v1 report."""
    stages = report.get("stages", {})
    metrics = {}
    for key in ("magic_drc", "klayout_drc"):
        if stages.get(key, {}).get("status") in ("pass", "fail"):
            metrics[key + "_errors"] = stages[key]["count"]
    lvs = stages.get("lvs", {})
    if lvs.get("status") in ("pass", "fail"):
        metrics["lvs_unique_match"] = lvs["unique_match"]
        metrics["lvs_nets"] = lvs["nets"]
        metrics["extracted_resistors"] = lvs.get("resistors")
        metrics["extracted_capacitors"] = lvs.get("capacitors")
    pre = stages.get("precheck", {})
    if pre.get("status") in ("pass", "fail"):
        total = len(pre.get("checks", {}))
        passed = total - pre.get("failed", 0)
        metrics["precheck_passed"] = f"{passed}/{total}"
    for sim_name in ("schematic", "pex"):
        sim = stages.get(sim_name, {})
        if sim.get("status") in ("pass", "fail"):
            if "sweeps" in sim:
                metrics[sim_name + "_corners"] = len(sim["sweeps"])
                if "margin_ua" in sim:
                    metrics[sim_name + "_margin_ua"] = round(sim["margin_ua"], 6)
                if "tempco_ppm_per_c" in sim:
                    metrics[sim_name + "_tempco_ppm_per_c"] = sim["tempco_ppm_per_c"]
                if sim["sweeps"] and "td_max_ps" in sim["sweeps"][0]:
                    metrics[sim_name + "_worst_td_ps"] = max(s["td_max_ps"] for s in sim["sweeps"])
                    metrics[sim_name + "_worst_offset_mv"] = max(s["offset_abs_mv"] for s in sim["sweeps"])
                if sim["sweeps"] and "phase_margin_deg" in sim["sweeps"][0]:
                    metrics[sim_name + "_min_pm_deg"] = round(
                        min(s["phase_margin_deg"] for s in sim["sweeps"]), 2
                    )
                    metrics[sim_name + "_min_gain_db"] = round(min(s["gain_db"] for s in sim["sweeps"]), 2)
                if sim["sweeps"] and "pm_min_deg" in sim["sweeps"][0]:
                    metrics[sim_name + "_min_pm_deg"] = round(
                        min(s["pm_min_deg"] for s in sim["sweeps"]), 2
                    )
                    metrics[sim_name + "_max_vout_err_mv"] = round(
                        max(s["vout_err_mv"] for s in sim["sweeps"]), 3
                    )
                    metrics[sim_name + "_max_line_reg_mv_per_v"] = round(
                        max(s["line_reg_abs_mv_per_v"] for s in sim["sweeps"]), 3
                    )
                    metrics[sim_name + "_max_load_reg_mv"] = round(
                        max(s["load_reg_abs_mv"] for s in sim["sweeps"]), 3
                    )
                    metrics[sim_name + "_max_dropout_mv"] = round(
                        max(s["dropout_mv"] for s in sim["sweeps"]), 2
                    )
                    metrics[sim_name + "_max_iq_ua"] = round(max(s["iq_ua"] for s in sim["sweeps"]), 2)
                    metrics[sim_name + "_max_ripple_mv"] = round(
                        max(s["settle_ripple_mv"] for s in sim["sweeps"]), 4
                    )
                if sim["sweeps"] and "freq_mhz" in sim["sweeps"][0]:
                    metrics[sim_name + "_freq_tt_27_mhz"] = next(
                        (s["freq_mhz"] for s in sim["sweeps"] if s["corner"] == "tt" and s["temp_c"] == 27), None
                    )
                    metrics[sim_name + "_max_supply_sens_pct_per_v"] = max(
                        s["supply_sens_pct_per_v"] for s in sim["sweeps"]
                    )
                    metrics[sim_name + "_max_period_spread_pct"] = max(
                        s["period_spread_pct"] for s in sim["sweeps"]
                    )
                    if "temp_drift_ppm_per_c" in sim:
                        metrics[sim_name + "_temp_drift_ppm_per_c"] = sim["temp_drift_ppm_per_c"]
            elif "headline" in sim:
                h = sim["headline"]
                metrics[sim_name + "_missing_codes"] = h["missing_codes"]
                metrics[sim_name + "_inl_max_abs_lsb"] = h["inl_max_abs_lsb"]
                metrics[sim_name + "_dnl_max_abs_lsb"] = h["dnl_max_abs_lsb"]
                metrics[sim_name + "_enob_bits"] = h["enob_bits"]
                metrics[sim_name + "_sndr_db"] = h["sndr_db"]
                metrics[sim_name + "_conversion_time_ns"] = h["conversion_time_ns"]
            elif "blocks" in sim:
                metrics[sim_name + "_blocks"] = {k: v["status"] for k, v in sim["blocks"].items()}
    return metrics


class SiliconMCPServer:
    def __init__(self, runner=None, render_runner=None):
        self.runner = runner or self._default_runner
        self.render_runner = render_runner or self._default_render_runner

    def _default_runner(self, cli_args):
        proc = subprocess.run(
            [str(INK_SILICON), *cli_args],
            capture_output=True,
            text=True,
            check=False,
            env=os.environ,
        )
        if not proc.stdout.strip():
            raise RuntimeError(proc.stderr.strip() or f"ink-silicon exited {proc.returncode}")
        return json.loads(proc.stdout)

    def _default_render_runner(self, ink_file, png_path, view, size, res):
        Path(png_path).parent.mkdir(parents=True, exist_ok=True)
        cmd = [
            "ink",
            "render",
            str(ink_file),
            "--out",
            str(png_path),
            "--view",
            str(view),
            "--size",
            str(size),
            "--res",
            str(res),
            "--clean",
        ]
        proc = subprocess.run(cmd, capture_output=True, text=True, check=False)
        if proc.returncode != 0:
            raise RuntimeError(proc.stderr.strip() or proc.stdout.strip() or "ink render failed")
        return str(Path(png_path).resolve())

    def call_tool(self, name, arguments):
        args = tool_arguments(name, arguments)
        if name == "silicon_list_blocks":
            blocks = [
                dict(b, config_path=str((ROOT / b["config"]).resolve()), exists=(ROOT / b["config"]).exists())
                for b in BLOCK_CATALOG
            ]
            return {
                "schema": "silicon.mcp.v1",
                "tool": name,
                "status": "pass",
                "count": len(blocks),
                "blocks": blocks,
            }
        if name == "silicon_check":
            return self._run_silicon(name, "check", args)
        if name == "silicon_drc":
            return self._run_silicon(name, "drc", args)
        if name == "silicon_lvs":
            return self._run_silicon(name, "lvs", args)
        if name == "silicon_corners":
            design_path = resolve_design(args["design"])
            action = "check" if args["mode"] == "full" or design_path.name == "shuttle.toml" else "sim"
            return self._run_silicon(name, action, args)
        if name == "silicon_precheck":
            return self._run_silicon(name, "precheck", args)
        if name == "silicon_render_3d":
            payload = self._run_silicon(name, "view", args, extra=["--out", str(args["out_dir"])])
            if args.get("png_path") and payload["files"].get("ink"):
                rendered = self.render_runner(
                    payload["files"]["ink"],
                    args["png_path"],
                    args["view"],
                    args["size"],
                    args["res"],
                )
                payload["files"]["png"] = rendered
            return payload
        raise KeyError(f"Unknown tool: {name}")

    def _run_silicon(self, tool_name, action, args, extra=()):
        design_path = resolve_design(args["design"])
        cli = [action, str(design_path)]
        fault = args.get("fault", "none")
        if fault and fault != "none":
            cli += ["--fault", fault]
        if args.get("fresh"):
            cli.append("--fresh")
        cli += list(extra)
        cli.append("--compact")
        report = self.runner(cli)
        diagnostics = extract_diagnostics(report)
        return {
            "schema": "silicon.mcp.v1",
            "tool": tool_name,
            "action": action,
            "design": str(design_path),
            "status": report.get("status", "error"),
            **({"error": report["error"]} if "error" in report else {}),
            "diagnostics": diagnostics,
            "metrics": summarize_metrics(report),
            "files": report.get("files", {}),
            "cache": report.get("cache"),
            "stages": report.get("stages", {}),
        }

    def handle_request(self, message):
        """Process one JSON-RPC 2.0 message and return response dict (or None for notifications)."""
        if not isinstance(message, dict):
            return {"jsonrpc": "2.0", "id": None, "error": {"code": -32600, "message": "Invalid Request: expected an object"}}
        req_id = message.get("id")
        method = message.get("method")
        params = message.get("params", {})
        if not isinstance(params, dict):
            return {"jsonrpc": "2.0", "id": req_id, "error": {"code": -32602, "message": "params must be an object"}}

        if method == "notifications/initialized":
            return None
        if method == "initialize":
            client_version = params.get("protocolVersion") or PROTOCOL_VERSION
            return {
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "protocolVersion": client_version,
                    "capabilities": {"tools": {"listChanged": False}},
                    "serverInfo": SERVER_INFO,
                },
            }
        if method == "ping":
            return {"jsonrpc": "2.0", "id": req_id, "result": {}}
        if method == "tools/list":
            return {"jsonrpc": "2.0", "id": req_id, "result": {"tools": TOOLS}}
        if method == "tools/call":
            tool_name = params.get("name")
            arguments = params.get("arguments", {})
            try:
                payload = self.call_tool(tool_name, arguments)
                return {
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "content": [{"type": "text", "text": json.dumps(payload, indent=2)}],
                        "structuredContent": payload,
                        "isError": payload["status"] == "error",
                    },
                }
            except InvalidArguments as e:
                return {
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": {"code": -32602, "message": str(e)},
                }
            except Exception as e:  # noqa: BLE001
                err_payload = {"schema": "silicon.mcp.v1", "tool": tool_name, "status": "error", "error": str(e)}
                return {
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "content": [{"type": "text", "text": json.dumps(err_payload, indent=2)}],
                        "structuredContent": err_payload,
                        "isError": True,
                    },
                }
        if req_id is None:
            return None
        return {
            "jsonrpc": "2.0",
            "id": req_id,
            "error": {"code": -32601, "message": f"Method not found: {method}"},
        }

    def serve_stdio(self, stdin=None, stdout=None):
        inp = stdin or sys.stdin
        out = stdout or sys.stdout
        for raw in inp:
            line = raw.strip()
            if not line:
                continue
            try:
                msg = json.loads(line)
            except (ValueError, RecursionError) as e:
                resp = {"jsonrpc": "2.0", "id": None, "error": {"code": -32700, "message": str(e)}}
            else:
                # A batch (MCP 2025-03-26) gets one array of replies; notifications produce none.
                if isinstance(msg, list) and msg:
                    resp = [r for r in map(self.handle_request, msg) if r is not None] or None
                else:
                    resp = self.handle_request(msg)
            if resp is not None:
                out.write(json.dumps(resp, separators=(",", ":")) + "\n")
                out.flush()


if __name__ == "__main__":
    SiliconMCPServer().serve_stdio()
