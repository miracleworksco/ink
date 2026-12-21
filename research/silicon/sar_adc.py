"""RC-extracted & schematic transient verification of the SKY130A 6-bit SAR ADC."""

import math
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from eda import SWING_V, TECH, display, limit_findings, max_workers, require, run_ngspice_job, trace, within

VDD_NOM = 1.8
N_BITS = 6
N_CODES = 1 << N_BITS
LSB_V = VDD_NOM / N_CODES
TCLK_S = 100e-9  # 10 MHz clock -> 800 ns/conversion (1.25 MSPS)
TCONV_S = 8 * TCLK_S
RAMP_POINTS = 256  # 4 samples per ideal code (0.25 LSB resolution)
SINE_POINTS = 64
SINE_BIN = 7
SINE_AMP_V = 0.88  # 97.8% full-scale coherent sine around 0.90 V
CORNER_CODES = (0, 4, 8, 12, 16, 20, 24, 28, 32, 36, 40, 44, 48, 52, 56, 63)

# Fixed honest acceptance limits for 6-bit charge-redistribution SAR ADC.
LIMITS = {
    "missing_codes": (0, 0),
    "inl_max_abs_lsb": (0.0, 0.75),
    "dnl_max_abs_lsb": (0.0, 0.75),
    "enob_bits": (5.2, 6.1),
    "sndr_db": (33.0, 40.0),
    "conversion_time_ns": (500.0, 850.0),
    "standby_idd_ua": (0.0, 1.0),
    "corner_max_code_err": (0, 1),
}

# Report rounding only: limits are judged on the raw values.
DIGITS = {
    "dnl_min_lsb": 4,
    "dnl_max_lsb": 4,
    "dnl_max_abs_lsb": 4,
    "inl_min_lsb": 4,
    "inl_max_lsb": 4,
    "inl_max_abs_lsb": 4,
    "inl_endpoint_max_abs_lsb": 4,
    "sndr_db": 2,
    "sfdr_db": 2,
    "enob_bits": 3,
    "t_conv_ns": 2,
    "conversion_time_ns": 2,
    "standby_idd_ua": 5,
    "voh_min_v": 4,
    "vol_max_v": 4,
}


def measure_ramp(codes):
    """Compute missing codes, DNL, and INL from a uniform 256-point full-scale ramp."""
    require(len(codes) == RAMP_POINTS, f"expected {RAMP_POINTS} ramp samples, got {len(codes)}")
    require(all(0 <= c < N_CODES for c in codes), "out-of-range SAR code")
    hist = [0] * N_CODES
    for c in codes:
        hist[c] += 1
    samples_per_code = RAMP_POINTS / N_CODES
    missing = sum(1 for h in hist if h == 0)

    # Interior DNL[k] for k = 1..62 (endpoint codes 0 and 63 include rail clamping)
    dnl = [hist[k] / samples_per_code - 1.0 for k in range(1, N_CODES - 1)]
    # Transition edges T[k] (in LSB) from cumulative histogram for k = 1..63
    cum = 0
    transitions_lsb = []
    for k in range(N_CODES - 1):
        cum += hist[k]
        transitions_lsb.append(cum / samples_per_code)
    # Ideal transitions are at k = 1..63 LSB
    inl = [t - (k + 1) for k, t in enumerate(transitions_lsb)]
    # Endpoint-corrected INL (removes tiny static offset/gain error)
    t0, t1 = transitions_lsb[0], transitions_lsb[-1]
    span = max(t1 - t0, 1e-9)
    inl_ep = [
        (t - (t0 + (k / (N_CODES - 2)) * span)) for k, t in enumerate(transitions_lsb)
    ]
    non_monotonic = sum(1 for a, b in zip(codes, codes[1:]) if b < a)
    return {
        "ramp_points": RAMP_POINTS,
        "missing_codes": missing,
        "non_monotonic_steps": non_monotonic,
        "dnl_min_lsb": min(dnl),
        "dnl_max_lsb": max(dnl),
        "dnl_max_abs_lsb": max(abs(x) for x in dnl),
        "inl_min_lsb": min(inl),
        "inl_max_lsb": max(inl),
        "inl_max_abs_lsb": max(abs(x) for x in inl),
        "inl_endpoint_max_abs_lsb": max(abs(x) for x in inl_ep),
        "histogram": hist,
    }


def measure_sine_fft(codes):
    """Compute true IEEE-1241 coherent DFT SNDR, SFDR, and ENOB from 64 sine samples."""
    n = len(codes)
    require(n == SINE_POINTS and all(0 <= c < N_CODES for c in codes), "invalid sine sample vector")
    mean = sum(codes) / n
    centered = [c - mean for c in codes]
    mags2 = []
    for k in range(n // 2 + 1):
        re = sum(centered[i] * math.cos(2.0 * math.pi * k * i / n) for i in range(n))
        im = -sum(centered[i] * math.sin(2.0 * math.pi * k * i / n) for i in range(n))
        mags2.append(re * re + im * im)

    # Single-sided power weights: bins 1..n/2-1 carry 2x power (pos+neg freq), Nyquist bin n/2 carries 1x
    p_sig = 2.0 * mags2[SINE_BIN]
    p_nd = sum(2.0 * mags2[k] for k in range(1, n // 2) if k != SINE_BIN) + mags2[n // 2]
    require(p_sig > 0 and p_nd > 0, "degenerate sine FFT spectrum")
    sndr_db = 10.0 * math.log10(p_sig / p_nd)
    enob_bits = (sndr_db - 1.76) / 6.02
    spur_max = max(mags2[k] for k in range(1, n // 2 + 1) if k != SINE_BIN)
    sfdr_db = 10.0 * math.log10(mags2[SINE_BIN] / max(spur_max, 1e-30))
    return {
        "sine_points": n,
        "sine_bin": SINE_BIN,
        "sndr_db": sndr_db,
        "sfdr_db": sfdr_db,
        "enob_bits": enob_bits,
    }


def _pwl_for_voltages(voltages):
    """Build PWL stimulus updating VIN 90 ns before each conversion's S_SMP window."""
    pts = [f"0 {voltages[0]:.6f}"]
    for m, v_cur in enumerate(voltages[:-1]):
        t_sw = 730e-9 + m * TCONV_S
        pts.append(f"{t_sw * 1e9:.1f}n {v_cur:.6f} {(t_sw + 1e-9) * 1e9:.1f}n {voltages[m + 1]:.6f}")
    t_end = 820e-9 + len(voltages) * TCONV_S
    pts.append(f"{t_end * 1e9:.1f}n {voltages[-1]:.6f}")
    return "\n+ ".join(pts), t_end


def _run_chunk(tag, netlist, cell, corner, temp_c, voltages, measure_op=False, reltol=1e-4):
    pwl_str, t_end = _pwl_for_voltages(voltages)
    op_block = 'op\necho "STANDBY_IDD:" $&i(Vdd)\n' if measure_op else ""
    deck = f"""SKY130A 6-Bit SAR ADC ({tag}, {corner} {temp_c}C)
.lib {TECH}/ngspice/sky130.lib.spice {corner}
.include {netlist}
.options klu method=gear reltol={reltol}
Vdd vdd 0 {VDD_NOM}
Vclk clk 0 PULSE(0 {VDD_NOM} 120n 0.2n 0.2n 50n 100n)
Vrst rst_n 0 PWL(0 0 20n 0 21n {VDD_NOM}) DC 0
Vstart start 0 PWL(0 0 80n 0 81n {VDD_NOM}) DC 0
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
Xdut clk rst_n start vin d0 d1 d2 d3 d4 d5 done vdd 0 {cell}
.control
set num_threads=1
set wr_singlescale
set numdgt=8
set temp={temp_c}
{op_block}tran 2n {t_end * 1e9:.1f}n
wrdata {tag}.txt v(done) v(d5) v(d4) v(d3) v(d2) v(d1) v(d0)
quit
.endc
.end
"""

    def collect(job_dir, log):
        standby_ua = None
        if measure_op:
            for line in log.splitlines():
                if line.startswith("STANDBY_IDD:"):
                    standby_ua = abs(float(line.split()[1])) * 1e6
                    break
            require(standby_ua is not None and math.isfinite(standby_ua), f"missing STANDBY_IDD in {tag}.log")
        result = decode(job_dir / f"{tag}.txt", len(voltages), t_end)
        result["standby_idd_ua"] = standby_ua
        return result

    return run_ngspice_job(
        tag,
        deck,
        f"sar_adc ngspice failed ({tag}): see {tag}.log",
        collect,
        temps=(temp_c,),
        at_least=2 if measure_op else 1,
    )


def decode(path, conversions, t_end):
    """Read `wrdata v(done) v(d5)..v(d0)` output: first conversion time, each sampled code, and output levels."""
    rows = trace(Path(path).read_text().splitlines(), 8, t_end - 10e-9, f"incomplete transient in {path}", at_least=50)
    # A NaN bit used to read as 0 and a diverged DONE as high; neither is a conversion.
    within(rows, range(1, 8), -SWING_V, VDD_NOM + SWING_V, f"non-physical transient in {path}")

    # First DONE rising crossing after the first conversion's bit trials.
    t_done_rise = None
    for (t0, d0, *_), (t1, d1, *_) in zip(rows, rows[1:]):
        if t0 >= 500e-9 and d0 < 0.9 <= d1 and d1 > d0:
            t_done_rise = t0 + (0.9 - d0) / (d1 - d0) * (t1 - t0)
            break
    require(t_done_rise is not None, f"missing DONE pulse in {path}")
    # Full conversion time = 1 sample cycle (100 ns) + 6 SAR bit trials -> DONE rising (~700 ns)
    t_conv_ns = (t_done_rise - 20e-9) * 1e9  # from S_SMP start (rst_n release at 20 ns) to DONE rising

    codes = []
    voh_min = VDD_NOM
    vol_max = 0.0
    for m in range(conversions):
        t_s = 770e-9 + m * TCONV_S
        r = min(rows, key=lambda x: abs(x[0] - t_s))
        require(r[1] >= 1.5, f"DONE not high at conversion {m} in {path} (v={r[1]:.3f}V)")
        voh_min = min(voh_min, r[1])
        bits = []
        for k in range(2, 8):
            if r[k] > 0.9:
                bits.append(1)
                voh_min = min(voh_min, r[k])
            else:
                bits.append(0)
                vol_max = max(vol_max, r[k])
        codes.append(sum(b << (5 - i) for i, b in enumerate(bits)))

    return {
        "codes": codes,
        "t_conv_ns": t_conv_ns,
        "voh_min_v": voh_min,
        "vol_max_v": vol_max,
    }


# Checked at every corner, not only the worst one (a corner may convert too fast while another is slow).
CORNER_LIMITS = {
    "max_code_err": LIMITS["corner_max_code_err"],
    "conversion_time_ns": LIMITS["conversion_time_ns"],
    "standby_idd_ua": LIMITS["standby_idd_ua"],
}


def corner_findings(corners):
    """Findings for each corner's code error, conversion time, and (when measured) standby current."""
    return [
        finding
        for c in corners
        for finding in limit_findings(
            c, {k: v for k, v in CORNER_LIMITS.items() if k in c}, corner=c["corner"], temp_c=c["temp_c"]
        )
    ]


def simulate(extracted=False):
    netlist, cell = ("pex.spice", "flat") if extracted else ("sar_adc.spice", "sar_adc")
    reltol = 1e-3 if extracted else 1e-4
    chunk = 4 if extracted else 8

    # Unified job pool: 256-pt TT 27C linear ramp + 64-pt coherent sine FFT + FF 0C & SS 85C corners.
    # Submitting all independent chunks together eliminates the wave barrier and amortizes PDK load.
    ramp_voltages = [(i + 0.5) * (VDD_NOM / RAMP_POINTS) for i in range(RAMP_POINTS)]
    sine_voltages = [
        0.5 * VDD_NOM + SINE_AMP_V * math.sin(2.0 * math.pi * SINE_BIN * i / SINE_POINTS)
        for i in range(SINE_POINTS)
    ]
    corner_voltages = [(c + 0.5) * LSB_V for c in CORNER_CODES]

    n_ramp_w = RAMP_POINTS // chunk
    n_sine_w = SINE_POINTS // chunk
    n_corn_w = len(CORNER_CODES) // chunk

    all_jobs = [
        (f"ramp_{w:02d}", netlist, cell, "tt", 27, ramp_voltages[w * chunk : (w + 1) * chunk], w == 0, reltol)
        for w in range(n_ramp_w)
    ]
    all_jobs += [
        (f"sine_{w:02d}", netlist, cell, "tt", 27, sine_voltages[w * chunk : (w + 1) * chunk], False, reltol)
        for w in range(n_sine_w)
    ]
    for corner, temp_c in (("ff", 0), ("ss", 85)):
        for w in range(n_corn_w):
            all_jobs.append(
                (f"{corner}_{w}", netlist, cell, corner, temp_c, corner_voltages[w * chunk : (w + 1) * chunk], w == 0, reltol)
            )

    n_workers = max_workers(len(all_jobs))
    if n_workers == 1:
        all_out = [_run_chunk(*j) for j in all_jobs]
    else:
        with ThreadPoolExecutor(max_workers=n_workers) as pool:
            all_out = list(pool.map(lambda j: _run_chunk(*j), all_jobs))

    ramp_out = all_out[:n_ramp_w]
    sine_out = all_out[n_ramp_w : n_ramp_w + n_sine_w]
    ff_res = all_out[n_ramp_w + n_sine_w : n_ramp_w + n_sine_w + n_corn_w]
    ss_res = all_out[n_ramp_w + n_sine_w + n_corn_w :]

    ramp_codes = [c for res in ramp_out for c in res["codes"]]
    ramp_metrics = measure_ramp(ramp_codes)
    tt_standby_ua = ramp_out[0]["standby_idd_ua"]
    tt_tconv_ns = ramp_out[0]["t_conv_ns"]

    sine_codes = [c for res in sine_out for c in res["codes"]]
    fft_metrics = measure_sine_fft(sine_codes)
    tt_16_codes = [ramp_codes[c * 4 + 2] for c in CORNER_CODES]

    corners = []
    for cname, temp_c, got_codes, t_conv, idd_ua, voh, vol in (
        ("tt", 27, tt_16_codes, tt_tconv_ns, tt_standby_ua, min(r["voh_min_v"] for r in ramp_out), max(r["vol_max_v"] for r in ramp_out)),
        ("ff", 0, [c for r in ff_res for c in r["codes"]], ff_res[0]["t_conv_ns"], ff_res[0]["standby_idd_ua"], min(r["voh_min_v"] for r in ff_res), max(r["vol_max_v"] for r in ff_res)),
        ("ss", 85, [c for r in ss_res for c in r["codes"]], ss_res[0]["t_conv_ns"], ss_res[0]["standby_idd_ua"], min(r["voh_min_v"] for r in ss_res), max(r["vol_max_v"] for r in ss_res)),
    ):
        errs = [abs(g - e) for g, e in zip(got_codes, CORNER_CODES, strict=True)]
        corners.append(
            {
                "corner": cname,
                "temp_c": temp_c,
                "tested_codes": len(CORNER_CODES),
                "exact_matches": sum(e == 0 for e in errs),
                "max_code_err": max(errs),
                "conversion_time_ns": t_conv,
                "standby_idd_ua": idd_ua,
                "voh_min_v": voh,
                "vol_max_v": vol,
            }
        )

    headline = {
        "missing_codes": ramp_metrics["missing_codes"],
        "inl_max_abs_lsb": ramp_metrics["inl_max_abs_lsb"],
        "dnl_max_abs_lsb": ramp_metrics["dnl_max_abs_lsb"],
        "enob_bits": fft_metrics["enob_bits"],
        "sndr_db": fft_metrics["sndr_db"],
        "conversion_time_ns": max(c["conversion_time_ns"] for c in corners),
        "standby_idd_ua": max(c["standby_idd_ua"] for c in corners),
        "corner_max_code_err": max(c["max_code_err"] for c in corners),
    }

    # Ramp and sine metrics come from TT 27 C; the corner metrics are judged per corner.
    tt_limits = {k: v for k, v in LIMITS.items() if k not in ("conversion_time_ns", "standby_idd_ua", "corner_max_code_err")}
    findings = limit_findings(headline, tt_limits, corner="tt", temp_c=27) + corner_findings(corners)

    return {
        "status": "fail" if findings else "pass",
        "clock_mhz": round(1e-6 / TCLK_S, 2),
        "sample_rate_msps": round(1e-6 / TCONV_S, 3),
        "ramp": display({k: v for k, v in ramp_metrics.items() if k != "histogram"}, DIGITS),
        "fft": display(fft_metrics, DIGITS),
        "corners": [display(c, DIGITS) for c in corners],
        "headline": display(headline, DIGITS),
        "findings": findings,
        "limits": LIMITS,
    }
