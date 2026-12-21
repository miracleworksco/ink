"""Full-tile extracted RC verification of all six blocks on tt_um_miracleworks_analog."""

import math
from pathlib import Path

import bandgap
import comparator
import ldo
import opamp
import osc
import sar_adc
from eda import SWING_V, TECH, display, limit_findings, require, run_ngspice_jobs, trace, within

CORNERS = ("tt", "ff", "ss")

# Standby pin bindings: hold SAR ADC in reset (<60 nA), comparator in precharge (CLK=0),
# op-amp off (IBIAS=0), relaxation oscillator off (OSC_EN=0), and leave every driven output on its own node
# (a tie-driven uio_oe or uio_out pin shorted to ground would hide a stuck driver behind supply current).
TILE_STANDBY_PINS = {
    "ua[0]": "ldo_stby",
    "ua[1]": "ldo_stby",
    "ua[2]": "bg_stby",
    "ua[3]": "0",
    "ua[4]": "0",
    "ua[5]": "opout_nc",
    "ua[6]": "0",
    "ua[7]": "0",
    "clk": "0",
    "rst_n": "0",
    "ui_in[0]": "0",
    "ui_in[1]": "0",
    "ui_in[2]": "0",
    "uo_out[0]": "uo0_nc",
    "uo_out[1]": "uo1_nc",
    "uo_out[2]": "uo2_nc",
    "uo_out[3]": "uo3_nc",
    "uo_out[4]": "uo4_nc",
    "uo_out[5]": "uo5_nc",
    "uo_out[6]": "uo6_nc",
    "uo_out[7]": "cmp_p_nc",
    "uio_out[0]": "cmp_n_nc",
    "uio_out[1]": "osc_out_nc",
    **{f"uio_out[{k}]": f"out{k}" for k in range(2, 8)},
    **{f"uio_oe[{k}]": f"oe{k}" for k in range(8)},
    "VDPWR": "vdd",
    "VGND": "0",
}

# Bandgap-biased relaxation oscillator limits on the integrated 6-block shuttle tile
# (biased directly by on-chip Kuijk Bandgap BG_VREF on ua[2]; idd_osc_ua excludes tile PMU baseline).
PMU_OSC_LIMITS = {
    "freq_mhz": (5.0, 12.0),
    "duty_pct": (45.0, 55.0),
    "period_spread_pct": (0.0, 1.0),
    "startup_ns": (0.0, 500.0),
    "voh_min_v": (1.75, 1.85),
    "vol_max_v": (-0.05, 0.05),
    "supply_sens_pct_per_v": (0.0, 10.0),
    "temp_drift_ppm_per_c": (0.0, 1500.0),
    "idd_osc_ua": (20.0, 200.0),
    "vout_standby_v": (-0.05, 0.05),
}

PMU_BG_LIMITS = {
    "vref_v": (1.15, 1.28),
    "tc_ppm_per_c": (0.0, 50.0),
    "line_reg_abs_mv_per_v": (0.0, 25.0),
    "iq_pmu_ua": (15.0, 80.0),
    "startup_err_mv": (0.0, 1.0),
    "startup_ripple_mv": (0.0, 0.2),
    "startup_settle_us": (0.0, 10.0),
    "startup_peak_v": (0.0, 1.40),
}

# Bandgap-fed LDO limits on the integrated 6-block shuttle tile:
# VOUT tracks on-chip BG_VREF (~1.218 V) at 1.000x across 10 uA..5 mA and -40..85 C.
PMU_LDO_LIMITS = {
    "vout_v": (1.15, 1.28),
    "track_err_mv": (0.0, 5.0),
    "tc_ppm_per_c": (0.0, 50.0),
    "iq_pmu_ua": (15.0, 80.0),
    "line_reg_abs_mv_per_v": (0.0, 25.0),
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


# Tiny Tapeout bidirectional pad model for uio[k]: a tri-state buffer drives the pad from uio_out[k]
# with 10 mS while uio_oe[k] is above the VDD/2 CMOS threshold (20 mV wide) and is high-Z below it.
# Every tile-side uio_out/uio_oe node also carries 5 fF of mux input and 1 GOhm to mid-rail, so an
# undriven pin floats to an unknown 0.9 V instead of passing for a tie.
UIO_OUTPUTS = (0, 1)  # uio_out[0] = CMP_OUTN, uio_out[1] = OSC_OUT (uio_oe[1:0] must be 1)
UIO_INPUTS = tuple(range(2, 8))  # uio_oe[7:2] = 0 and uio_out[7:2] = 0: pads stay external inputs
UIO_EXT_OHMS = 1e3
UIO_TRAN_STOP_S = 1.6e-6
UIO_EDGE_START_S = 0.4e-6
UIO_PROBES = (
    [f"oe{k}" for k in range(8)]
    + [f"out{k}" for k in range(8)]
    + [f"pad{k}" for k in range(8)]
    + [f"ext{k}" for k in UIO_INPUTS]
)
UIO_LIMITS = {
    "oe_out_min_v": (1.75, None),
    "tie_low_max_v": (-0.05, 0.05),
    "pad_mismatch_pct": (0.0, 1.0),
    "pad_voh_min_v": (1.75, None),
    "pad_vol_max_v": (-0.05, 0.05),
    "pad_osc_edges": (6, None),
    "contention_max_ua": (0.0, 1.0),
}
UIO_DIGITS = dict.fromkeys(UIO_LIMITS.keys() - {"pad_osc_edges"}, 4)


def uio_bench():
    """Pad models, loads, external input drivers and tile stimulus for the uio[7:0] check."""
    vdd = osc.VDD_NOM
    lines = [f"Vmid vmid 0 {vdd / 2}"]
    for k in range(8):
        for node in (f"oe{k}", f"out{k}"):
            lines += [f"Rflt_{node} {node} vmid 1G", f"Cmux_{node} {node} 0 5f"]
        lines.append(
            f"Bpad{k} 0 pad{k} I = 10m / (1 + exp(-(v(oe{k}) - {vdd / 2}) / 0.02)) * (v(out{k}) - v(pad{k}))"
        )
    for k in UIO_OUTPUTS:
        lines += [f"Cpad{k} pad{k} 0 1p", f"Rpad{k} pad{k} vmid 1G"]
    for k in UIO_INPUTS:
        delay_ns = 100 + 100 * (k - 2)
        lines += [
            f"Vext{k} ext{k} 0 PULSE(0 {vdd} {delay_ns}n 1n 1n 200n 400n)",
            f"Rext{k} ext{k} pad{k} {UIO_EXT_OHMS:g}",
        ]
    lines += [
        f"Vosc_en osc_en 0 PWL(0 0 {osc.EN_RISE_S * 1e9:.1f}n 0 {(osc.EN_RISE_S + 1e-9) * 1e9:.1f}n {vdd}) DC 0",
        f"Vclk cmp_clk 0 PULSE(0 {vdd} 20n 0.1n 0.1n 40n 80n)",
        f"Vinp inp 0 PWL(0 {comparator.VCM + 0.01} 800n {comparator.VCM + 0.01} 801n {comparator.VCM - 0.01})",
        f"Vinn inn 0 {comparator.VCM}",
        "Clp outp 0 20f",
    ]
    return "\n".join(lines)


def measure_uio(rows):
    """Measure `wrdata` of time + UIO_PROBES: output enables, ties, pad tracking and input contention."""
    parsed = trace(rows, 1 + len(UIO_PROBES), UIO_TRAN_STOP_S - 20e-9, "incomplete uio pad transient", at_least=100)
    within(parsed, range(1, 1 + len(UIO_PROBES)), -SWING_V, osc.VDD_NOM + SWING_V, "non-physical uio pad transient")
    t = [r[0] for r in parsed]
    v = {name: [r[i + 1] for r in parsed] for i, name in enumerate(UIO_PROBES)}
    vth = osc.VDD_NOM / 2
    span = t[-1] - t[0]

    def mismatch_pct(k):
        a, b = v[f"pad{k}"], v[f"out{k}"]
        bad = sum(t1 - t0 for t0, t1, x, y in zip(t, t[1:], a, b) if (x > vth) != (y > vth))
        return bad / span * 100

    rises, _ = osc._edges(list(zip(t, v["pad1"])), vth)
    return {
        "oe_out_min_v": min(min(v[f"oe{k}"]) for k in UIO_OUTPUTS),
        "tie_low_max_v": max(max(v[f"{n}{k}"]) for n in ("oe", "out") for k in UIO_INPUTS),
        "pad_mismatch_pct": max(mismatch_pct(k) for k in UIO_OUTPUTS),
        "pad_voh_min_v": min(max(v[f"pad{k}"]) for k in UIO_OUTPUTS),
        "pad_vol_max_v": max(min(v[f"pad{k}"]) for k in UIO_OUTPUTS),
        "pad_osc_edges": sum(r >= UIO_EDGE_START_S for r in rises),
        "contention_max_ua": max(
            abs(e - q) for k in UIO_INPUTS for e, q in zip(v[f"ext{k}"], v[f"pad{k}"])
        ) / UIO_EXT_OHMS * 1e6,
    }


def subckt_pins(pex_path="pex.spice", cell="flat"):
    """Return ordered pin list of `.subckt <cell> ...` from an extracted netlist."""
    unfolded = Path(pex_path).read_text().replace("\n+ ", " ")
    prefix = f".subckt {cell} "
    header = next((line for line in unfolded.splitlines() if line.startswith(prefix)), "")
    require(bool(header), f"missing {prefix} header in {pex_path}")
    return header.split()[2:]


def instance_line(pins, mapping, name="Xtile", cell="flat"):
    # Tie unused isolated DEF pin pads to ground (0) so DC op has no floating nodes.
    nodes = [mapping.get(pin, "0") for pin in pins]
    return f"{name} " + " ".join(nodes) + f" {cell}"


# Report rounding only: limits are judged on the raw values.
PMU_LDO_DIGITS = ldo.DIGITS | dict.fromkeys(("vbg_mv", "track_err_mv", "iq_pmu_ua"), 3) | {"tc_ppm_per_c": 2}


def _measure_pmu_ldo_corner(op_rows, lr_rows, ld_rows, do_rows, aclo_rows, achi_rows, tr_rows, su_rows, corner=None):
    """Parse Bandgap-fed LDO full-tile PEX metrics across -40/27/85 C; `su_rows[i]` maps ramp_us to startup rows."""
    require(len(op_rows) == len(ldo.TEMPS), "incomplete shuttle LDO operating-point temperatures")
    pts = {}

    for temp, line in zip(ldo.TEMPS, op_rows, strict=True):
        cols = [float(x) for x in line.split()]
        require(len(cols) == 5 and all(math.isfinite(c) for c in cols), "invalid shuttle LDO OP data")
        _, vbg, vout, idd, iload = cols
        require(0.8 < vbg < 1.6 and 0.8 < vout < 1.6 and -idd > 0 and iload > 0, f"out-of-range shuttle LDO OP at {temp} C")
        pts[temp] = {
            "vbg_v": vbg,
            "vbg_mv": vbg * 1e3,
            "vout_v": vout,
            "vout_mv": vout * 1e3,
            "track_err_mv": abs(vout - vbg) * 1e3,
            "iq_pmu_ua": (-idd - iload) * 1e6,
        }

    vs = [pts[t]["vout_v"] for t in ldo.TEMPS]
    tc_ppm = (max(vs) - min(vs)) / pts[27]["vout_v"] / (max(ldo.TEMPS) - min(ldo.TEMPS)) * 1e6
    for temp in ldo.TEMPS:
        pts[temp]["tc_ppm_per_c"] = tc_ppm

    label = f"shuttle LDO ({corner})" if corner else "shuttle LDO"
    ldo.measure_regulation(pts, lr_rows, ld_rows, do_rows, aclo_rows, achi_rows, tr_rows, label)
    for temp, ramps in zip(ldo.TEMPS, su_rows, strict=True):
        ctx = f"{corner}, {temp} C" if corner else f"{temp} C"
        require(
            sorted(ramps) == sorted(bandgap.RAMPS_US),
            f"shuttle LDO startup ramps at {ctx} must be exactly {bandgap.RAMPS_US} us",
        )
        runs = []
        for ramp in bandgap.RAMPS_US:
            ctx = f"{corner}, {ramp:g} us ramp" if corner else f"{ramp:g} us ramp"
            runs.append(ldo.measure_startup(ramps[ramp], pts[temp]["vout_v"], f"shuttle LDO ({ctx})", temp, 199e-6))
        pts[temp] |= max(runs, key=lambda run: run["startup_err_mv"])
    return pts, tc_ppm


def opamp_point(base_text, dc_text, ac_text):
    """Op-amp metrics on the tile; supply excludes the tile's Ib = 0 baseline current."""
    values = opamp.measure(dc_text, ac_text)
    cols = [float(x) for x in base_text.split()]
    require(len(cols) == 2 and all(map(math.isfinite, cols)), "invalid shuttle op-amp baseline current")
    values["tile_supply_ua"] = values["supply_ua"]
    values["supply_ua"] -= -cols[1] * 1e6
    return values


def simulate(extracted=True):
    require(extracted, "shuttle simulation runs on extracted PEX netlist")
    pins = subckt_pins("pex.spice", "flat")

    inst_pmu_cl = instance_line(pins, TILE_STANDBY_PINS | {"ua[0]": "vout", "ua[1]": "vout", "ua[2]": "vbg"})
    inst_pmu_ol = instance_line(pins, TILE_STANDBY_PINS | {"ua[0]": "vout", "ua[1]": "vsense", "ua[2]": "vbg"})
    inst_opamp = instance_line(
        pins,
        TILE_STANDBY_PINS | {"ua[3]": "plus", "ua[4]": "minus", "ua[5]": "out", "ua[6]": "bias"},
    )
    inst_cmp = instance_line(
        pins,
        TILE_STANDBY_PINS
        | {
            "ua[3]": "inp",
            "ua[4]": "inn",
            "ui_in[1]": "cmp_clk",
            "uo_out[7]": "outp",
            "uio_out[0]": "outn",
        },
    )
    inst_sar = instance_line(
        pins,
        TILE_STANDBY_PINS
        | {
            "ua[7]": "vin",
            "clk": "clk",
            "rst_n": "rst_n",
            "ui_in[0]": "start",
            "uo_out[0]": "d0",
            "uo_out[1]": "d1",
            "uo_out[2]": "d2",
            "uo_out[3]": "d3",
            "uo_out[4]": "d4",
            "uo_out[5]": "d5",
            "uo_out[6]": "done",
        },
    )
    inst_osc = instance_line(
        pins,
        TILE_STANDBY_PINS
        | {
            "ui_in[2]": "osc_en",
            "uio_out[1]": "osc_out",
        },
    )

    inst_uio = instance_line(
        pins,
        TILE_STANDBY_PINS
        | {f"uio_out[{k}]": f"out{k}" for k in UIO_OUTPUTS}
        | {"ua[3]": "inp", "ua[4]": "inn", "ui_in[1]": "cmp_clk", "uo_out[7]": "outp", "ui_in[2]": "osc_en"},
    )

    # Schedule longest jobs first (LPT order: SAR -> CMP -> PMU DC/SU/TR/AC -> OpAmp)
    # with every multi-temperature sweep split into independent single-temp jobs.
    jobs = []

    # 4. 6-Bit SAR ADC (24 parallel 2-code chunks across TT 27C, FF 0C, SS 85C)
    codes = sar_adc.CORNER_CODES
    voltages = [(c + 0.5) * sar_adc.LSB_V for c in codes]
    chunk = 2
    corner_specs = (("tt", 27), ("ff", 0), ("ss", 85))
    n_w = len(codes) // chunk
    for ci, (cname, temp_c) in enumerate(corner_specs):
        for w in range(n_w):
            tag = f"{cname}_{w}"
            v_list = voltages[w * chunk : (w + 1) * chunk]
            pwl_str, t_end = sar_adc._pwl_for_voltages(v_list)
            deck = f"""Shuttle tile SAR ADC PEX ({tag}, {cname} {temp_c}C)
.lib {TECH}/ngspice/sky130.lib.spice {cname}
.include pex.spice
.options klu method=gear reltol=1e-3 trtol=2
Vdd vdd 0 {sar_adc.VDD_NOM}
Rldo_stby ldo_stby 0 120k
Cldo_stby ldo_stby 0 100p
Vclk clk 0 PULSE(0 {sar_adc.VDD_NOM} 120n 0.2n 0.2n 50n 100n)
Vrst rst_n 0 PWL(0 0 20n 0 21n {sar_adc.VDD_NOM}) DC 0
Vstart start 0 PWL(0 0 80n 0 81n {sar_adc.VDD_NOM}) DC 0
Vvin vin 0 PWL(
+ {pwl_str}
+ )
Cd0 d0 0 20f
Cd1 d1 0 20f
Cd2 d2 0 20f
Cd3 d3 0 20f
Cd4 d4 0 20f
Cd5 d5 0 20f
Cdn done 0 20f
{inst_sar}
.nodeset v(bg_stby)=1.218 v(ldo_stby)=1.218
.control
set num_threads=1
set wr_singlescale
set numdgt=8
set temp={temp_c}
tran 2n {t_end * 1e9:.1f}n
wrdata sar.txt v(done) v(d5) v(d4) v(d3) v(d2) v(d1) v(d0)
quit
.endc
.end
"""
            jobs.append(
                {
                    "name": f"tile_sar_{tag}",
                    "deck": deck,
                    "message": f"shuttle sar_adc failed: {tag}",
                    "temps": (temp_c,),
                    "collect": lambda d, _log, ci=ci, w=w, nv=len(v_list), te=t_end: (
                        "sar",
                        (ci, w),
                        sar_adc.decode(d / "sar.txt", nv, te),
                    ),
                }
            )

    # 6. Bandgap-Biased Ping-Pong RC Relaxation Oscillator (9 PVT corners x nom/vlo/vhi,
    #    biased live on-chip by Kuijk Bandgap BG_VREF on ua[2])
    for corner in CORNERS:
        for temp in osc.TEMPS:
            for tag, vdd in (("nom", osc.VDD_NOM), ("vlo", osc.VDD_LO), ("vhi", osc.VDD_HI)):
                stby_block = "alter Vosc_en dc = 0\nop\nwrdata stby v(osc_out) i(Vdd)\n" if tag == "nom" else ""
                at_least = 2 if tag == "nom" else 1
                deck = f"""Shuttle tile Bandgap-Biased Relaxation Oscillator PEX ({corner}, {temp}C, {tag})
.lib {TECH}/ngspice/sky130.lib.spice {corner}
.include pex.spice
.options klu noopiter method=gear reltol=1e-3
Vdd vdd 0 {vdd}
Rldo_stby ldo_stby 0 120k
Cldo_stby ldo_stby 0 100p
Cbg_stby bg_stby 0 2p
Vosc_en osc_en 0 PWL(0 0 {osc.EN_RISE_S * 1e9:.1f}n 0 {(osc.EN_RISE_S + 1e-9) * 1e9:.1f}n {vdd}) DC 0
Cosc osc_out 0 20f
{inst_osc}
.nodeset v(bg_stby)=1.218 v(ldo_stby)=1.218
.control
set num_threads=1
set wr_singlescale
set numdgt=10
set temp={temp}
{stby_block}tran 2n {osc.TRAN_STOP_S * 1e9:.1f}n
wrdata tr v(osc_out) i(Vdd)
quit
.endc
.end
"""
                jobs.append(
                    {
                        "name": f"tile-osc-{corner}-{temp}-{tag}",
                        "deck": deck,
                        "message": f"shuttle osc failed: {corner} {temp}C {tag}",
                        "temps": (temp,),
                        "at_least": at_least,
                        "collect": lambda d, _log, c=corner, t=temp, tg=tag: (
                            "osc",
                            (c, t, tg),
                            (
                                (d / "tr").read_text().splitlines(),
                                (d / "stby").read_text().strip() if tg == "nom" else None,
                            ),
                        ),
                    }
                )

    # 7. Bidirectional pads uio[7:0] (9 PVT): comparator OUTN and oscillator OUT must reach their pads
    #    through tie-driven uio_oe[1:0]=1 while uio_oe[7:2]=0 leaves the other pads to external drivers.
    probes = " ".join(f"v({n})" for n in UIO_PROBES)
    for corner in CORNERS:
        for temp in osc.TEMPS:
            deck = f"""Shuttle tile bidirectional uio pads PEX ({corner}, {temp}C)
.lib {TECH}/ngspice/sky130.lib.spice {corner}
.include pex.spice
.options klu noopiter method=gear reltol=1e-3
Vdd vdd 0 {osc.VDD_NOM}
Rldo_stby ldo_stby 0 120k
Cldo_stby ldo_stby 0 100p
Cbg_stby bg_stby 0 2p
{uio_bench()}
{inst_uio}
.nodeset v(bg_stby)=1.218 v(ldo_stby)=1.218
.control
set num_threads=1
set wr_singlescale
set numdgt=8
set temp={temp}
tran 2n {UIO_TRAN_STOP_S * 1e9:.1f}n
wrdata uio {probes}
quit
.endc
.end
"""
            jobs.append(
                {
                    "name": f"tile-uio-{corner}-{temp}",
                    "deck": deck,
                    "message": f"shuttle uio pads failed: {corner} {temp}C",
                    "temps": (temp,),
                    "at_least": 1,
                    "collect": lambda d, _log, c=corner, t=temp: ("uio", (c, t), (d / "uio").read_text().splitlines()),
                }
            )

    # 3. Standalone StrongARM Comparator (9 independent per-(corner, temp) jobs)
    for corner in CORNERS:
        for temp in comparator.TEMPS:
            deck = f"""Shuttle tile StrongARM Comparator PEX ({corner}, {temp}C)
.lib {TECH}/ngspice/sky130.lib.spice {corner}
.include pex.spice
.options klu noopiter
Vdd vdd 0 {comparator.VDD_NOM}
Rldo_stby ldo_stby 0 120k
Cldo_stby ldo_stby 0 100p
{comparator.bench("cmp_clk")}
{inst_cmp}
.nodeset v(bg_stby)=1.218 v(ldo_stby)=1.218
.control
set num_threads=1
set wr_singlescale
set numdgt=12
{comparator.evaluate("cmp_clk", "cmp", temp)}
quit
.endc
.end
"""
            jobs.append(
                {
                    "name": f"tile-cmp-{corner}-{temp}",
                    "deck": deck,
                    "message": f"shuttle comparator failed: {corner} {temp}C",
                    "temps": (temp,),
                    "at_least": 1,
                    "collect": lambda d, _log, c=corner, t=temp: (
                        "cmp",
                        (c, t),
                        (
                            (d / f"cmp-pos-{t}").read_text().splitlines(),
                            (d / f"cmp-neg-{t}").read_text().splitlines(),
                            float((d / f"cmp-vos-{t}").read_text().strip()),
                        ),
                    ),
                }
            )

    # 1. PMU (Bandgap + Bandgap-fed LDO): DC, startup, load-step transient, and AC (all split per temp!)
    g_lo = ldo.ILOAD_LIGHT_A / 1.218
    g_hi = ldo.ILOAD_FULL_A / 1.218
    load_cmds = "\n".join(
        f"alter Rload = {rl}\nop\nwrdata ld-{rl} v(vout) i(Vload)"
        for rl in ldo.LOAD_RES_OHMS
    )
    for corner in CORNERS:
        for temp in ldo.TEMPS:
            dc_deck = f"""Shuttle tile Bandgap+LDO DC/LR/Load/Dropout PEX ({corner}, {temp}C)
.lib {TECH}/ngspice/sky130.lib.spice {corner}
.include pex.spice
.options klu noopiter
Vdd vdd 0 {ldo.VDD_NOM}
{inst_pmu_cl}
Vload vout vload_n 0
Rload vload_n 0 120000
.control
set num_threads=1
set wr_singlescale
set numdgt=12
set temp={temp}
alter Vdd = {ldo.VDD_NOM}
alter Rload = 120000
op
wrdata bg-op v(vbg) i(Vdd)
wrdata ldo-op v(vbg) v(vout) i(Vdd) i(Vload)
dc Vdd {bandgap.VDD_MIN} {bandgap.VDD_MAX} {bandgap.VDD_STEP}
wrdata bg-lr v(vbg)
alter Rload = 1200
dc Vdd {ldo.VDD_LR_MIN} {ldo.VDD_LR_MAX} {ldo.VDD_LR_STEP}
wrdata ldo-lr v(vout)
alter Vdd = {ldo.VDD_NOM}
{load_cmds}
alter Rload = 240
dc Vdd {ldo.VDD_DO_START} {ldo.VDD_DO_STOP} {ldo.VDD_DO_STEP}
wrdata ldo-do v(vout)
quit
.endc
.end
"""
            jobs.append(
                {
                    "name": f"tile-pmu-{corner}-dc-{temp}",
                    "deck": dc_deck,
                    "message": f"shuttle PMU DC failed: {corner} {temp}C",
                    "temps": (temp,),
                    "at_least": 4,
                    "collect": lambda d, _log, c=corner, t=temp: (
                        "pmu_dc",
                        (c, t),
                        (
                            (d / "bg-op").read_text().strip(),
                            (d / "bg-lr").read_text().splitlines(),
                            (d / "ldo-op").read_text().strip(),
                            (d / "ldo-lr").read_text().splitlines(),
                            [(d / f"ld-{rl}").read_text().strip() for rl in ldo.LOAD_RES_OHMS],
                            (d / "ldo-do").read_text().splitlines(),
                        ),
                    ),
                }
            )

            # Simultaneous cold power-up of Bandgap + LDO, one job per supply ramp time
            for ramp in bandgap.RAMPS_US:
                su_deck = f"""Shuttle tile Bandgap+LDO Cold Startup PEX ({corner}, {temp}C, {ramp:g} us ramp)
.lib {TECH}/ngspice/sky130.lib.spice {corner}
.include pex.spice
.options klu
{bandgap.supply_ramp(ramp)}
{inst_pmu_cl}
Cbg vbg 0 2p
Cl vout 0 100p
Rload vout 0 120000
.control
set num_threads=1
set wr_singlescale
set numdgt=12
set temp={temp}
tran 0.5u {bandgap.STARTUP_STOP_S * 1e6:g}u 0 0.1u uic
wrdata bg-tr v(vbg)
wrdata ldo-su v(vout)
quit
.endc
.end
"""
                jobs.append(
                    {
                        "name": f"tile-pmu-{corner}-su-{temp}-{ramp:g}",
                        "deck": su_deck,
                        "message": f"shuttle PMU startup failed: {corner} {temp}C {ramp:g} us ramp",
                        "temps": (temp,),
                        "at_least": 1,
                        "collect": lambda d, _log, c=corner, t=temp, r=ramp: (
                            "pmu_su",
                            (c, t, r),
                            (
                                (d / "bg-tr").read_text().splitlines(),
                                (d / "ldo-su").read_text().splitlines(),
                            ),
                        ),
                    }
                )

            tr_deck = f"""Shuttle tile Bandgap+LDO Load-Step Transient PEX ({corner}, {temp}C)
.lib {TECH}/ngspice/sky130.lib.spice {corner}
.include pex.spice
.options klu noopiter
Vdd vdd 0 {ldo.VDD_NOM}
{inst_pmu_cl}
Cl vout 0 100p
Vgctl g_ctl 0 PWL(0 {g_lo:.9e} 5u {g_lo:.9e} 6u {g_hi:.9e} 25u {g_hi:.9e} 26u {g_lo:.9e} 50u {g_lo:.9e})
Bload vout 0 I = v(g_ctl) * v(vout)
.control
set num_threads=1
set wr_singlescale
set numdgt=12
set temp={temp}
tran 0.1u 50u
wrdata ldo-tr v(vout)
quit
.endc
.end
"""
            jobs.append(
                {
                    "name": f"tile-ldo-{corner}-tr-{temp}",
                    "deck": tr_deck,
                    "message": f"shuttle LDO load-step failed: {corner} {temp}C",
                    "temps": (temp,),
                    "at_least": 1,
                    "collect": lambda d, _log, c=corner, t=temp: (
                        "ldo_tr",
                        (c, t),
                        (d / "ldo-tr").read_text().splitlines(),
                    ),
                }
            )

            ac_deck = f"""Shuttle tile Bandgap+LDO Open-Loop AC Stability PEX ({corner}, {temp}C)
.lib {TECH}/ngspice/sky130.lib.spice {corner}
.include pex.spice
.options klu noopiter
Vdd vdd 0 {ldo.VDD_NOM}
Lloop vout vsense 1T
Cinj vsense vinj 1
Vinj vinj 0 0 AC 1
{inst_pmu_ol}
Cl vout 0 100p
Rload vout 0 120000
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
                    "name": f"tile-ldo-{corner}-ac-{temp}",
                    "deck": ac_deck,
                    "message": f"shuttle LDO AC failed: {corner} {temp}C",
                    "temps": (temp,),
                    "at_least": 2,
                    "collect": lambda d, _log, c=corner, t=temp: (
                        "ldo_ac",
                        (c, t),
                        (
                            (d / "aclo").read_text().splitlines(),
                            (d / "achi").read_text().splitlines(),
                        ),
                    ),
                }
            )

        # 2. Op-Amp DC/AC (split per temperature)
        for temp in opamp.TEMPS:
            op_deck = f"""Shuttle tile op-amp DC/AC PEX ({corner}, {temp}C)
.lib {TECH}/ngspice/sky130.lib.spice {corner}
.include pex.spice
.options klu noopiter
Vdd vdd 0 1.8
Rldo_stby ldo_stby 0 120k
Ib vdd bias 10u
Vin plus 0 0.9 AC 1
Lfb out minus 1T
Cfb minus 0 1
Cl out 0 2p
{inst_opamp}
.nodeset v(bg_stby)=1.218 v(ldo_stby)=1.218
.control
set num_threads=1
set wr_singlescale
set numdgt=12
set temp={temp}
alter Ib dc = 0
op
wrdata base i(Vdd)
alter Ib dc = 10u
op
wrdata dc v(out) v(bias) i(Vdd)
ac dec 100 1 1g
wrdata ac vdb(out) cph(out)
quit
.endc
.end
"""
            jobs.append(
                {
                    "name": f"opamp-{corner}-{temp}",
                    "deck": op_deck,
                    "message": f"shuttle opamp failed: {corner} {temp}C",
                    "temps": (temp,),
                    "at_least": 3,
                    "collect": lambda d, _log, c=corner, t=temp: (
                        "opamp",
                        (c, t),
                        (
                            (d / "base").read_text(),
                            (d / "dc").read_text(),
                            (d / "ac").read_text(),
                        ),
                    ),
                }
            )

    # Execute all independent single-threaded ngspice jobs concurrently across bounded workers.
    raw = run_ngspice_jobs(jobs)
    results = {}
    for kind, key, payload in raw:
        results.setdefault(kind, {})[key] = payload

    # --- Block 1: Bandgap (its 120 kOhm LDO standby load current is removed from the PMU Iq) ---
    def pmu_iq(point):
        point["iq_pmu_ua"] = point["iq_ua"] - point["vref_v"] / 120e3 * 1e6

    bg_data = {
        (c, t): (
            results["pmu_dc"][(c, t)][0],
            results["pmu_dc"][(c, t)][1],
            {r: results["pmu_su"][(c, t, r)][0] for r in bandgap.RAMPS_US},
        )
        for c in CORNERS
        for t in bandgap.TEMPS
    }
    bg_res = bandgap.collect_data(bg_data, PMU_BG_LIMITS, pmu_iq, bandgap.DIGITS | {"iq_pmu_ua": 3})

    # --- Block 2: Bandgap-fed LDO ---
    ldo_sweeps, ldo_findings, ldo_tempco = [], [], {}
    for corner in CORNERS:
        op_rows = [results["pmu_dc"][(corner, t)][2] for t in ldo.TEMPS]
        lr_rows = [results["pmu_dc"][(corner, t)][3] for t in ldo.TEMPS]
        ld_rows = [results["pmu_dc"][(corner, t)][4] for t in ldo.TEMPS]
        do_rows = [results["pmu_dc"][(corner, t)][5] for t in ldo.TEMPS]
        aclo_rows = [results["ldo_ac"][(corner, t)][0] for t in ldo.TEMPS]
        achi_rows = [results["ldo_ac"][(corner, t)][1] for t in ldo.TEMPS]
        tr_rows = [results["ldo_tr"][(corner, t)] for t in ldo.TEMPS]
        su_rows = [{r: results["pmu_su"][(corner, t, r)][1] for r in bandgap.RAMPS_US} for t in ldo.TEMPS]
        pts, ldo_tempco[corner] = _measure_pmu_ldo_corner(
            op_rows, lr_rows, ld_rows, do_rows, aclo_rows, achi_rows, tr_rows, su_rows, corner=corner
        )
        for temp in ldo.TEMPS:
            point = {"corner": corner, "temp_c": temp} | pts[temp]
            ldo_findings += limit_findings(point, PMU_LDO_LIMITS, corner=corner, temp_c=temp)
            ldo_sweeps.append(display(point, PMU_LDO_DIGITS))
    ldo_res = {
        "status": "fail" if ldo_findings else "pass",
        "sweeps": ldo_sweeps,
        "tempco_ppm_per_c": {corner: round(tc, 2) for corner, tc in ldo_tempco.items()},
        "findings": ldo_findings,
        "limits": PMU_LDO_LIMITS,
    }

    # --- Block 3: Two-Stage Miller Op-Amp (supply excludes the tile's Ib = 0 baseline) ---
    op_sweeps, op_findings = [], []
    for corner in CORNERS:
        for temp in opamp.TEMPS:
            point = {"corner": corner, "temp_c": temp}
            values = opamp_point(*results["opamp"][(corner, temp)])
            op_findings += limit_findings(values, opamp.LIMITS, **point)
            op_sweeps.append(point | display(values, {"tile_supply_ua": 3, "supply_ua": 3}))
    op_res = {"status": "fail" if op_findings else "pass", "sweeps": op_sweeps, "findings": op_findings, "limits": opamp.LIMITS}

    # --- Block 4: Standalone StrongARM Clocked Comparator ---
    cmp_res = comparator.collect_data(results["cmp"])

    # --- Block 5: 6-Bit 1.25 MSPS SAR ADC ---
    sar_corners = []
    for ci, (cname, temp_c) in enumerate(corner_specs):
        sub = [results["sar"][(ci, w)] for w in range(n_w)]
        errs = [abs(g - e) for g, e in zip([c for s in sub for c in s["codes"]], codes, strict=True)]
        sar_corners.append(
            {
                "corner": cname,
                "temp_c": temp_c,
                "tested_codes": len(codes),
                "exact_matches": sum(e == 0 for e in errs),
                "max_code_err": max(errs),
                "conversion_time_ns": max(s["t_conv_ns"] for s in sub),
                "voh_min_v": min(s["voh_min_v"] for s in sub),
                "vol_max_v": max(s["vol_max_v"] for s in sub),
            }
        )
    sar_findings = sar_adc.corner_findings(sar_corners)
    sar_res = {
        "status": "fail" if sar_findings else "pass",
        "clock_mhz": round(1e-6 / sar_adc.TCLK_S, 2),
        "sample_rate_msps": round(1e-6 / sar_adc.TCONV_S, 3),
        "corners": [display(c, sar_adc.DIGITS) for c in sar_corners],
        "findings": sar_findings,
    }

    # --- Block 6: Bandgap-Biased Ping-Pong RC Relaxation Oscillator ---
    # Subtract tile standby PMU baseline current (idd_standby_ua at OSC_EN=0) to isolate osc active draw.
    def osc_draw(point):
        point["tile_active_ua"] = point["idd_active_ua"]
        point["idd_osc_ua"] = point["idd_active_ua"] - point["idd_standby_ua"]

    osc_data = {
        (c, t): (
            results["osc"][(c, t, "nom")][0],
            results["osc"][(c, t, "vlo")][0],
            results["osc"][(c, t, "vhi")][0],
            results["osc"][(c, t, "nom")][1],
        )
        for c in CORNERS
        for t in osc.TEMPS
    }
    osc_res = osc.collect_data(
        osc_data, PMU_OSC_LIMITS, osc_draw, osc.DIGITS | dict.fromkeys(("tile_active_ua", "idd_osc_ua"), 3)
    )

    # --- Block 7: Bidirectional pads (uio_oe ties through the Tiny Tapeout pad model) ---
    uio_sweeps, uio_findings = [], []
    for corner in CORNERS:
        for temp in osc.TEMPS:
            point = {"corner": corner, "temp_c": temp} | measure_uio(results["uio"][(corner, temp)])
            uio_findings += limit_findings(point, UIO_LIMITS, corner=corner, temp_c=temp)
            uio_sweeps.append(display(point, UIO_DIGITS))
    uio_res = {
        "status": "fail" if uio_findings else "pass",
        "sweeps": uio_sweeps,
        "findings": uio_findings,
        "limits": UIO_LIMITS,
    }

    blocks = {
        "bandgap": bg_res,
        "ldo": ldo_res,
        "opamp": op_res,
        "comparator": cmp_res,
        "sar_adc": sar_res,
        "osc": osc_res,
        "uio": uio_res,
    }
    failed = [name for name, res in blocks.items() if res["status"] != "pass"]
    return {
        "status": "fail" if failed else "pass",
        "failed_blocks": failed,
        "blocks": blocks,
    }
