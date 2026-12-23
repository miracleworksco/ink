"""Report regressions plus offline end-to-end checks with real tool outputs."""

import contextlib
import io
import json
import math
import os
import runpy
import subprocess
import sys
import tempfile
import tomllib
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path
from unittest.mock import patch

import bandgap
import comparator
import eda
import ldo
import mcp_server
import opamp
import osc
import repair
import sar_adc
import shuttle


# Healthy synthetic simulator rows for each block; a regression changes one value at a time.


def bandgap_data(vrefs=(1.222076388473, 1.218396144900, 1.219507312434), lr_mv_per_v=3.0):
    """`bandgap.collect_data` input: every corner gets these OP, line-regulation, and clean start-up rows."""

    def startup(vref, ramp_us):
        points = [(0.0, 0.0), (ramp_us, 1.24), (ramp_us + 0.5, vref), *((t, vref) for t in range(30, 201, 10))]
        return [f"{t_us * 1e-6:.9e} {v:.12f}" for t_us, v in points]

    def sweep(vref):
        step = bandgap.VDD_STEP
        return [
            f"{bandgap.VDD_MIN + step * i:.2f} {vref + lr_mv_per_v * 1e-3 * step * (i - 6):.12f}"
            for i in range(bandgap.VDD_POINTS)
        ]

    return {
        (corner, temp): (f"1.8 {vref:.12e} -1.4e-05", sweep(vref), {r: startup(vref, r) for r in bandgap.RAMPS_US})
        for corner in bandgap.CORNERS
        for temp, vref in zip(bandgap.TEMPS, vrefs, strict=True)
    }


def ldo_rows(vout=(1.200360, 1.200461, 1.200529), pm_lo_deg=60.4):
    """`ldo.measure_corner` input for one healthy corner: [op, lr, ld, do, aclo, achi, tr, su] across TEMPS."""

    def ac(a0_db, ugb_hz, pm_deg):
        # dB and phase both linear in log f, so interpolation at the unity crossing is exact.
        span = math.log10(ugb_hz)
        return [
            f"{10 ** (i / 50):.12e} {a0_db * (1 - i / 50 / span):.9f} "
            f"{math.pi - math.radians(180.0 - pm_deg) * i / 50 / span:.12f}"
            for i in range(ldo.AC_POINTS)
        ]

    def dropout(v, i):
        vdd = 1.65 - 0.01 * i
        return f"{vdd:.2f} {v - 3.18e-4 if vdd >= 1.54 else max(0.15, vdd - 0.34):.9f}"

    return [
        [f"1.8 {v:.12e} -3.879e-05 1.0e-05" for v in vout],
        [[f"{1.65 + 0.03 * i:.2f} {v + 2.5e-5 * i:.9f}" for i in range(11)] for v in vout],
        [[f"1.8 {v - 3.18e-4 * (120000 / r - 1) / 499:.12f} {1.2 / r:.12e}" for r in ldo.LOAD_RES_OHMS] for v in vout],
        [[dropout(v, i) for i in range(41)] for v in vout],
        [ac(94.8, 402e3, pm_lo_deg) for _ in vout],
        [ac(73.2, 390e3, 96.2) for _ in vout],
        [[f"{i * 1e-6:.6e} {v:.9f}" for i in range(51)] for v in vout],
        [[f"{i * 10e-6:.6e} {v if i >= 2 else 0.6 * i:.9f}" for i in range(21)] for v in vout],
    ]


def comparator_rows(polarity, t_dec=2.455e-9):
    """StrongARM transient rows: 50 ps CLK edge at 2.0 ns, 85 mV kickback, decision crossing at t_dec."""
    rows = []
    for i in range(101):
        t = i * 50e-12
        clk = min(1.8, max(0.0, 1.8 * (t - 2.0e-9) / 50e-12))
        kb, kb_d = (-0.085, 0.005) if 2.1e-9 <= t <= 2.2e-9 else (0.0, 0.0)
        inp = 0.9 + 0.0025 * polarity + kb + 0.5 * kb_d
        inn = 0.9 - 0.0025 * polarity + kb - 0.5 * kb_d
        rise = 1.8 * min(1.0, max(0.0, (t - (t_dec - 50e-12)) / 100e-12))
        outp, outn = (rise, 0.0) if polarity > 0 else (0.0, rise)
        rows.append(f"{t:.6e} {clk:.6f} {inp:.6f} {inn:.6f} {outp:.6f} {outn:.6f}")
    return rows


def osc_wave(freq_hz, vdd=1.8, duty=0.502, idd_ua=59.5):
    """Oscillator `t v(out) i(Vdd)` rows: 1 ns steps, trapezoid edges, running from 25 ns after EN."""
    rows = []
    for i in range(2801):
        t = i * 1e-9
        phase = ((t - (osc.EN_RISE_S + 25e-9)) % (1.0 / freq_hz)) * freq_hz
        if t < osc.EN_RISE_S + 25e-9:
            v = 0.0
        elif phase < 0.02:
            v = vdd * phase / 0.02
        elif phase < duty:
            v = vdd
        elif phase < duty + 0.02:
            v = vdd * (1.0 - (phase - duty) / 0.02)
        else:
            v = 0.0
        rows.append(f"{t:.9e} {v:.6f} {-idd_ua * 1e-6:.9e}")
    return rows


def uio_rows(oe_out=1.8, pull=0.0):
    """Pad-model rows over UIO_PROBES: enables high, ties low, pads 0/1 follow CMP_OUTN/OSC_OUT."""
    out = []
    for i in range(1601):
        t = i * 1e-9
        ext = {k: 1.8 * (((t * 1e9 - 100 * (k - 1)) // 200) % 2) for k in shuttle.UIO_INPUTS}
        cmp_n = 1.8 * (t > 800e-9 and (t * 1e9 // 40) % 2)
        osc_out = 1.8 * ((t * 7.1e6) % 1 < 0.5)
        v = dict(oe0=oe_out, oe1=oe_out, out0=cmp_n, out1=osc_out, pad0=cmp_n, pad1=osc_out)
        v |= {f"oe{k}": 0.0 for k in shuttle.UIO_INPUTS} | {f"out{k}": 0.0 for k in shuttle.UIO_INPUTS}
        v |= {f"ext{k}": ext[k] for k in shuttle.UIO_INPUTS}
        v |= {f"pad{k}": ext[k] + pull * (0.9 - ext[k]) for k in shuttle.UIO_INPUTS}
        out.append(" ".join(f"{x:.6e}" for x in [t] + [v[n] for n in shuttle.UIO_PROBES]))
    return out


def sar_rows(code=0b101010, done_rise_s=600e-9, t_end=1620e-9):
    """SAR `t done d5..d0` rows for one conversion: DONE crosses 0.9 V at done_rise_s, bits hold `code`."""
    bits = [1.8 * ((code >> (5 - k)) & 1) for k in range(6)]
    edge = [(done_rise_s - 2e-12, 0.0), (done_rise_s + 2e-12, 1.8)]
    grid = [(i * 2e-9, 1.8 * (i * 2e-9 > done_rise_s)) for i in range(round(t_end / 2e-9) + 1)]
    grid = [(t, done) for t, done in grid if abs(t - done_rise_s) > 1e-9]
    return [" ".join(f"{x:.12e}" for x in (t, done, *bits)) for t, done in sorted(grid + edge)]


class Launcher(unittest.TestCase):
    root = Path(__file__).resolve().parent
    image = "hpretl/iic-osic-tools@sha256:2a21dd4f866df8b10a2ec1754348306339087e0315be6b7915a699a2aa869c19"

    def launch(self, system, machine, response, expected=2):
        uid, gid = (501, 20) if system == "darwin" else (1001, 1002)
        with (
            tempfile.TemporaryDirectory() as tmp,
            patch.dict(os.environ, SILICON_CACHE=tmp, SILICON_WORKERS="3"),
            patch.object(sys, "argv", ["ink-silicon", "check"]),
            patch.object(sys, "platform", system),
            patch("platform.machine", return_value=machine),
            patch("os.getuid", return_value=uid),
            patch("os.getgid", return_value=gid),
            patch("subprocess.run", side_effect=[response]) as docker,
            contextlib.redirect_stdout(io.StringIO()) as output,
            self.assertRaises(SystemExit) as exit_status,
        ):
            runpy.run_path(str(self.root / "ink-silicon"), run_name="__main__")
        self.assertEqual(exit_status.exception.code, expected, output.getvalue())
        docker.assert_called_once()
        command = docker.call_args.args[0]
        report = json.loads(output.getvalue())
        if expected == 2:
            self.assertEqual((report["schema"], report["status"]), ("silicon.v1", "error"))
        return command, report

    def test_native_docker_run(self):
        success = subprocess.CompletedProcess([], 0, '{"status":"pass","files":{}}', "")
        for system, machine, arch, user in (
            ("linux", "x86_64", "amd64", "1001:1002"),
            ("linux", "amd64", "amd64", "1001:1002"),
            ("linux", "aarch64", "arm64", "1001:1002"),
            ("linux", "arm64", "arm64", "1001:1002"),
            ("darwin", "arm64", "arm64", "501:20"),
        ):
            with self.subTest(system=system, machine=machine):
                cmd, report = self.launch(system, machine, success, expected=0)
                self.assertEqual(cmd[:2], ["docker", "run"])
                self.assertEqual(cmd[-3:-1], [self.image, "-c"])
                self.assertEqual(cmd[cmd.index("--user") + 1], user)
                self.assertIn(f"--platform=linux/{arch}", cmd)
                self.assertIn("--network=none", cmd)
                self.assertIn("--pull=never", cmd)
                self.assertIn(f"{self.root}:/src:ro", cmd)
                self.assertIn(f"{report['cache']}:/work", cmd)
                env = [cmd[i + 1] for i, arg in enumerate(cmd) if arg == "-e"]
                self.assertCountEqual(env, [
                    "HOME=/work", "TMPDIR=/work/tmp", "PDK=sky130A", "SILICON_WORKERS=3", "SILICON_IMAGE=" + self.image,
                ])

    def test_shared_cache_separates_native_builds(self):
        config = tomllib.loads((self.root / "mirror.toml").read_text())
        with (
            tempfile.TemporaryDirectory() as tmp,
            contextlib.chdir(tmp),
            patch.dict(os.environ, SILICON_IMAGE=self.image),
            patch.object(eda, "simulate", return_value={}),
            patch("os.uname") as uname,
        ):
            for machine, cached in (("x86_64", False), ("aarch64", False), ("x86_64", True)):
                uname.return_value.machine = machine
                execute = runpy.run_path(str(self.root / "loop.py"))["execute"]
                report = execute("sim", config, "none", False, False)
                self.assertEqual(report["stages"]["schematic"]["cached"], cached)

    def test_docker_setup_errors(self):
        for system, machine, runtime in (("linux", "x86_64", "Docker Engine"), ("darwin", "arm64", "OrbStack")):
            with self.subTest(system=system):
                _, report = self.launch(system, machine, FileNotFoundError())
                self.assertIn("Docker CLI", report["error"])
                self.assertIn(runtime, report["error"])
                for message in ("Cannot connect to the Docker daemon", "failed to connect to the docker API"):
                    _, report = self.launch(system, machine, subprocess.CompletedProcess([], 125, "", message))
                    self.assertIn(runtime, report["error"])
                    self.assertIn("docker info", report["error"])
                for message in ("No such image", "Unable to find image", "does not provide the specified platform"):
                    _, report = self.launch(system, machine, subprocess.CompletedProcess([], 125, "", message))
                    self.assertIn(f"docker pull {self.image}", report["error"])
        _, report = self.launch("linux", "x86_64", subprocess.CompletedProcess([], 1, "", "EDA tool failed"))
        self.assertEqual(report["error"], "EDA tool failed")

    def test_public_quickstart(self):
        lines = (self.root / "README.md").read_text().splitlines()
        banner = " ".join(line[2:] for line in lines[:15] if line.startswith("> "))
        for phrase in (
            "Public alpha", "experimental", "not available on Ink Cloud",
            "not bundled in the default `ink` binary", "Linux", "arm64", "macOS (Apple Silicon)",
        ):
            self.assertIn(phrase, banner)
        self.assertEqual([line for line in lines if line.startswith("docker pull ")], [f"docker pull {self.image}"])


class Reports(unittest.TestCase):
    def test_tt_checkout_default_override_and_missing_commit(self):
        # Precheck fails on the checkout before Docker runs, so this needs only git.
        clone = "git clone https://github.com/TinyTapeout/tt-support-tools.git "
        with tempfile.TemporaryDirectory() as tmp:
            env = {k: v for k, v in os.environ.items() if not k.startswith("SILICON_")} | {"HOME": tmp}

            def precheck(**extra):
                proc = subprocess.run(
                    [Path(__file__).resolve().parent / "ink-silicon", "precheck"],
                    text=True, capture_output=True, check=False, env=env | extra,
                )
                self.assertEqual(proc.returncode, 2, proc.stderr)
                report = json.loads(proc.stdout)
                self.assertEqual((report["schema"], report["status"]), ("silicon.v1", "error"))
                return report["error"]

            default = Path(tmp) / ".cache/ink-silicon/tt"
            self.assertEqual(
                precheck(),
                f"shuttle and precheck need tt-support-tools: {clone}{default} (or set SILICON_TT)",
            )
            self.assertTrue((Path(tmp) / ".cache/ink-silicon/stages").is_dir())
            custom = Path(tmp) / "elsewhere/tt"
            self.assertIn(clone + str(custom), precheck(SILICON_TT=str(custom)))
            subprocess.run(["git", "init", "-q", custom], check=True)
            error = precheck(SILICON_TT=str(custom))
            self.assertTrue(error.startswith(f"tt-support-tools at {custom} cannot export a329b99e ("), error)
            self.assertTrue(error.endswith(f"): git -C {custom} fetch origin"), error)

    # Reduced records from the spacing run, retaining the native coordinates.
    def test_magic_units(self):
        result = eda.parse_magic(
            "Metal2 spacing < 0.14um (met2.2)\t27780 766 28000 778\nEND 0.004999999888241291\n"
        )
        self.assertEqual(result["status"], "fail")
        self.assertEqual(result["findings"][0]["bbox_um"], [138.9, 3.83, 140, 3.89])

    def test_klayout_edges(self):
        result = eda.parse_klayout(
            ET.fromstring("""
            <report-database><top-cell>mirror</top-cell><categories>
            <category><name>nwell.1</name></category>
            <category><name>areaid_re_OFFGRID</name></category>
            <category><name>m2.2</name><description>m2.2 : min. m2 spacing : 0.14um</description></category>
            </categories><items><item><category>'m2.2'</category><cell>mirror</cell>
            <values><value>edge-pair: (138.785,3.75;140.115,3.75)/(140,3.83;138.9,3.83)</value></values>
            </item></items></report-database>""")
        )
        self.assertEqual(result["findings"][0]["margin_um"], -0.06)
        self.assertEqual(result["findings"][0]["bbox_um"], [138.785, 3.75, 140.115, 3.83])

    def test_unity(self):
        # Adjacent TT 27 C samples from the extracted 22 um amplifier.
        points = [
            (8.511380382024e6, 8.051725202803e-2, -2.121551941616),
            (8.709635899561e6, -1.395370366805e-1, -2.133568752978),
        ]
        hz, phase = opamp.unity(points)
        self.assertAlmostEqual(hz, 8583392.497, places=2)
        self.assertAlmostEqual(phase, 58.192103, places=5)
        for bad in (points[:1], points[::-1], points * 2):
            with self.assertRaisesRegex(ValueError, "unity crossing"):
                opamp.unity(bad)

    def test_bandgap_metrics(self):
        # Measured TT extracted corner numbers from bandgap.toml.
        op_rows = [
            "1.800000000000e+00 1.222076388473e+00 -9.099213404751e-06",
            "1.800000000000e+00 1.218396144900e+00 -1.392268791559e-05",
            "1.800000000000e+00 1.219507312434e+00 -2.020459141097e-05",
        ]
        lr_rows = [
            [f"{1.62 + 0.03 * i:.2f} {1.21850 + (1.21523 - 1.21850) * i / 12:.6f}" for i in range(13)],
            [f"{1.62 + 0.03 * i:.2f} {1.21780 + (1.21905 - 1.21780) * i / 12:.6f}" for i in range(13)],
            [f"{1.62 + 0.03 * i:.2f} {1.21700 + (1.22186 - 1.21700) * i / 12:.6f}" for i in range(13)],
        ]
        finals = (1.222076388, 1.218396145, 1.219507312)

        def startup(final, ramp_us, peak_v, recover_us):
            # Rise with the supply to peak_v, then fall linearly to the final value over recover_us.
            rows = []
            for i in range(401):
                t_us = i * 0.5
                if t_us <= ramp_us:
                    v = peak_v * t_us / ramp_us
                else:
                    v = max(final, peak_v - (peak_v - final) * (t_us - ramp_us) / recover_us)
                rows.append(f"{t_us * 1e-6:.6e} {v:.9f}")
            return rows

        def healthy(final):
            return {r: startup(final, r, 1.24, 1.0) for r in bandgap.RAMPS_US}

        tr_rows = [healthy(v) for v in finals]
        pts, tc = bandgap.measure_corner(op_rows, lr_rows, tr_rows)
        self.assertAlmostEqual(tc, 24.16, places=2)
        self.assertAlmostEqual(pts[27]["vref_mv"], 1218.396, places=3)
        self.assertAlmostEqual(pts[27]["iq_ua"], 13.922688, places=4)
        self.assertAlmostEqual(pts[27]["line_reg_mv_per_v"], 3.472, places=2)
        # Raw error is 1e-7 mV (the trace's 9th decimal); the report rounds it to 0.0.
        self.assertEqual(eda.display(pts[27], bandgap.DIGITS)["startup_err_mv"], 0.0)
        self.assertEqual(pts[27]["startup_settle_us"], 1.0)
        self.assertEqual(pts[27]["startup_peak_v"], 1.24)
        self.assertEqual(eda.limit_findings(pts[27], bandgap.LIMITS), [])

        # One bad ramp among five decides the corner. Riding the supply and recovering in 57 us (the shape the old
        # amplifier showed at FF -40 C) still meets the 1 mV error at 200 us; only settle time and peak catch it.
        for recover_us, failing in (
            (57.0, {"startup_settle_us", "startup_peak_v"}),
            (300.0, {"startup_err_mv", "startup_ripple_mv", "startup_settle_us", "startup_peak_v"}),
        ):
            lucky = [healthy(v) for v in finals]
            lucky[1][10.0] = startup(finals[1], 10.0, 1.70, recover_us)
            pts, _ = bandgap.measure_corner(op_rows, lr_rows, lucky)
            self.assertEqual(pts[27]["startup_worst_ramp_us"], 10.0)
            self.assertEqual(pts[27]["startup_peak_v"], 1.7)
            self.assertEqual({f["metric"] for f in eda.limit_findings(pts[27], bandgap.LIMITS)}, failing)
            self.assertEqual(eda.limit_findings(pts[-40], bandgap.LIMITS), [])

        diverged = [healthy(v) for v in finals]
        diverged[2][5.0] = [row.rsplit(" ", 1)[0] + " -566.0" if i > 10 else row for i, row in enumerate(diverged[2][5.0])]
        with self.assertRaisesRegex(ValueError, "non-physical startup transient at 85 C, 5 us ramp"):
            bandgap.measure_corner(op_rows, lr_rows, diverged)
        missing = [healthy(v) for v in finals]
        del missing[0][15.0]
        with self.assertRaisesRegex(ValueError, "startup ramps at -40 C must be exactly"):
            bandgap.measure_corner(op_rows, lr_rows, missing)
        with self.assertRaisesRegex(ValueError, "incomplete operating-point"):
            bandgap.measure_corner(op_rows[:2], lr_rows, tr_rows)
        with self.assertRaisesRegex(ValueError, "invalid line-regulation"):
            bandgap.measure_corner(op_rows, [lr_rows[0][:5], lr_rows[1], lr_rows[2]], tr_rows)

    def test_bandgap_startup_raw_limits_and_conservative_settle(self):
        op_rows = [
            "1.800000000000e+00 1.222076388473e+00 -9.099213404751e-06",
            "1.800000000000e+00 1.218396144900e+00 -1.392268791559e-05",
            "1.800000000000e+00 1.219507312434e+00 -2.020459141097e-05",
        ]
        lr_rows = [
            [f"{1.62 + 0.03 * i:.2f} {1.21850 + (1.21523 - 1.21850) * i / 12:.6f}" for i in range(13)],
            [f"{1.62 + 0.03 * i:.2f} {1.21780 + (1.21905 - 1.21780) * i / 12:.6f}" for i in range(13)],
            [f"{1.62 + 0.03 * i:.2f} {1.21700 + (1.22186 - 1.21700) * i / 12:.6f}" for i in range(13)],
        ]
        vrefs = (1.222076388473, 1.218396144900, 1.219507312434)

        def trace(points):
            return [f"{t_us * 1e-6:.9e} {v:.9f}" for t_us, v in points]

        def clean_ramps(vref):
            return {
                r: trace([(0.0, 0.0), (r, 1.24), (r + 0.5, vref), *((t, vref) for t in range(30, 201, 10))])
                for r in bandgap.RAMPS_US
            }

        def build_data(override_27_5us):
            data = {}
            for corner in bandgap.CORNERS:
                for idx, temp in enumerate(bandgap.TEMPS):
                    ramps = clean_ramps(vrefs[idx])
                    if corner == "tt" and temp == 27 and override_27_5us is not None:
                        ramps[5.0] = override_27_5us
                    data[(corner, temp)] = (op_rows[idx], lr_rows[idx], ramps)
            return data

        v27 = vrefs[1]

        # 1. Audit #4 settling violation: 2 mV out-of-band at 15.001 us on 5 us ramp, then in-band from 15.101 us.
        settle_audit = trace(
            [(0.0, 0.0), (5.0, 1.24), (15.001, v27 + 0.002), (15.101, v27), *((t, v27) for t in range(30, 201, 10))]
        )
        res = bandgap.collect_data(build_data(settle_audit))
        self.assertEqual(res["status"], "fail")
        (finding,) = res["findings"]
        self.assertEqual((finding["corner"], finding["temp_c"], finding["metric"]), ("tt", 27, "startup_settle_us"))
        self.assertAlmostEqual(finding["actual"], 10.101, places=6)

        # 1b. Raw unrounded 10.001 us (first in-band sample at 15.001 us on 5 us ramp) must fail even though
        # round(10.001, 2) == 10.00; display sweep keeps rounded value.
        settle_sub_centi = trace(
            [(0.0, 0.0), (5.0, 1.24), (14.999, v27 + 0.002), (15.001, v27), *((t, v27) for t in range(30, 201, 10))]
        )
        res = bandgap.collect_data(build_data(settle_sub_centi))
        self.assertEqual(res["status"], "fail")
        (finding,) = res["findings"]
        self.assertEqual(finding["metric"], "startup_settle_us")
        self.assertAlmostEqual(finding["actual"], 10.001, places=6)
        tt27 = next(s for s in res["sweeps"] if s["corner"] == "tt" and s["temp_c"] == 27)
        self.assertEqual(tt27["startup_settle_us"], 10.0)

        # 2. Audit #4 peak violation: 1.40004 V rounds to 1.4000 V, but must fail raw check against 1.40 V.
        peak_audit = trace([(0.0, 0.0), (5.0, 1.40004), (5.5, v27), *((t, v27) for t in range(30, 201, 10))])
        res = bandgap.collect_data(build_data(peak_audit))
        self.assertEqual(res["status"], "fail")
        (finding,) = res["findings"]
        self.assertEqual((finding["corner"], finding["temp_c"], finding["metric"]), ("tt", 27, "startup_peak_v"))
        self.assertAlmostEqual(finding["actual"], 1.40004, places=6)
        tt27 = next(s for s in res["sweeps"] if s["corner"] == "tt" and s["temp_c"] == 27)
        self.assertEqual(tt27["startup_peak_v"], 1.4)

        # 3. Exact-limit behavior: first in-band sample at exact ramp + 10.0 us and peak at exact 1.40 V pass.
        exact_pass = trace(
            [(0.0, 0.0), (5.0, 1.40), (14.9, v27 + 0.002), (15.0, v27), *((t, v27) for t in range(30, 201, 10))]
        )
        exact_data = build_data(exact_pass)
        # Also verify exact ramp + 10.0 us on 10 us ramp (20.0 us) avoids binary float noise.
        exact_data[("tt", 27)][2][10.0] = trace(
            [(0.0, 0.0), (10.0, 1.40), (19.9, v27 + 0.002), (20.0, v27), *((t, v27) for t in range(30, 201, 10))]
        )
        res = bandgap.collect_data(exact_data)
        self.assertEqual(res["status"], "pass")
        self.assertEqual(res["findings"], [])

        # Out-of-band AT exact ramp + 10.0 us (15.0 us) with first in-band at 15.001 us must fail.
        exact_fail = trace(
            [(0.0, 0.0), (5.0, 1.40), (15.0, v27 + 0.002), (15.001, v27), *((t, v27) for t in range(30, 201, 10))]
        )
        res = bandgap.collect_data(build_data(exact_fail))
        self.assertEqual(res["status"], "fail")
        self.assertEqual([f["metric"] for f in res["findings"]], ["startup_settle_us"])

        # 4. No subsequent in-band sample: final sample out-of-band is rejected as unsettled even under loose limits.
        no_good_after = trace([(0.0, 0.0), (5.0, 1.24), *((t, v27) for t in range(20, 200, 10)), (200.0, v27 + 0.002)])
        m = bandgap.measure_startup(no_good_after, v27, 195.0, "test")
        self.assertIsNone(m["startup_settle_us"])
        self.assertEqual(
            [f["metric"] for f in eda.limit_findings(m, {"startup_settle_us": bandgap.LIMITS["startup_settle_us"]})],
            ["startup_settle_us"],
        )
        res = bandgap.collect_data(build_data(no_good_after))
        self.assertEqual(res["status"], "fail")
        self.assertIn("startup_settle_us", {f["metric"] for f in res["findings"]})

    def test_comparator_metrics(self):
        # Synthetic StrongARM waveforms with +5 mV / -5 mV, 50 ps CLK rise at 2.0 ns, 430 ps decision delay.
        def build_rows(polarity):
            rows = []
            for i in range(101):
                t = i * 50e-12
                if t <= 2.0e-9:
                    clk = 0.0
                elif t >= 2.05e-9:
                    clk = 1.8
                else:
                    clk = 1.8 * (t - 2.0e-9) / 50e-12
                # Inject a clean 85 mV CM / 5 mV diff kickback pulse near t = 2.15 ns
                kb = -0.085 if 2.1e-9 <= t <= 2.2e-9 else 0.0
                kb_d = 0.005 if 2.1e-9 <= t <= 2.2e-9 else 0.0
                inp = 0.9 + 0.0025 * polarity + kb + 0.5 * kb_d
                inn = 0.9 - 0.0025 * polarity + kb - 0.5 * kb_d
                t_dec = 2.455e-9
                if t < t_dec - 50e-12:
                    outp, outn = 0.0, 0.0
                elif t >= t_dec + 50e-12:
                    outp, outn = (1.8, 0.0) if polarity > 0 else (0.0, 1.8)
                else:
                    frac = (t - (t_dec - 50e-12)) / 100e-12
                    outp, outn = (1.8 * frac, 0.0) if polarity > 0 else (0.0, 1.8 * frac)
                rows.append(f"{t:.6e} {clk:.6f} {inp:.6f} {inn:.6f} {outp:.6f} {outn:.6f}")
            return rows

        m = comparator.measure_waveforms(build_rows(+1), build_rows(-1), -0.00039)
        self.assertAlmostEqual(m["td_pos_ps"], 430.0, places=1)
        self.assertAlmostEqual(m["td_neg_ps"], 430.0, places=1)
        self.assertAlmostEqual(m["voh_min_v"], 1.8, places=4)
        self.assertAlmostEqual(m["vol_max_v"], 0.0, places=4)
        self.assertAlmostEqual(m["v_reset_max_v"], 0.0, places=4)
        self.assertAlmostEqual(m["kickback_cm_mv"], 85.0, places=2)
        self.assertAlmostEqual(m["kickback_diff_mv"], 5.0, places=2)
        self.assertAlmostEqual(m["offset_mv"], -0.39, places=4)
        with self.assertRaisesRegex(ValueError, "incomplete comparator"):
            comparator.measure_waveforms(build_rows(+1)[:10], build_rows(-1), 0.0)

    def test_sar_adc_metrics(self):
        # Ideal 256-point ramp (4 samples per code across 0..63)
        ideal_ramp = [min(63, i // 4) for i in range(256)]
        r = sar_adc.measure_ramp(ideal_ramp)
        self.assertEqual(r["missing_codes"], 0)
        self.assertEqual(r["non_monotonic_steps"], 0)
        self.assertEqual(r["dnl_max_abs_lsb"], 0.0)
        self.assertEqual(r["inl_max_abs_lsb"], 0.0)

        # Ramp with one missing code (code 32 skipped -> code 31 gets 8 samples)
        bad_ramp = [31 if c == 32 else c for c in ideal_ramp]
        rb = sar_adc.measure_ramp(bad_ramp)
        self.assertEqual(rb["missing_codes"], 1)
        self.assertEqual(rb["dnl_max_abs_lsb"], 1.0)

        # Ideal 64-sample coherent sine wave (bin 7, 97.8% FS) for floor & mid-tread quantizers
        import math

        ideal_floor = [
            min(63, max(0, int((0.9 + 0.88 * math.sin(2.0 * math.pi * 7 * i / 64)) / 1.8 * 64)))
            for i in range(64)
        ]
        ff = sar_adc.measure_sine_fft(ideal_floor)
        self.assertAlmostEqual(ff["sndr_db"], 35.74, places=2)
        self.assertAlmostEqual(ff["enob_bits"], 5.644, places=3)
        self.assertAlmostEqual(ff["sfdr_db"], 37.63, places=2)

        ideal_round = [
            min(63, max(0, round((0.9 + 0.88 * math.sin(2.0 * math.pi * 7 * i / 64)) / 1.8 * 63)))
            for i in range(64)
        ]
        fr = sar_adc.measure_sine_fft(ideal_round)
        self.assertGreater(fr["sndr_db"], 36.5)
        self.assertGreater(fr["enob_bits"], 5.75)

        with self.assertRaisesRegex(ValueError, "expected 256 ramp"):
            sar_adc.measure_ramp(ideal_ramp[:100])
        with self.assertRaisesRegex(ValueError, "invalid sine"):
            sar_adc.measure_sine_fft(ideal_floor[:16])

    def test_sar_adc_limits_every_corner(self):
        # Ideal codes everywhere, but FF converts in 490 ns, under the 500 ns floor. The slow
        # TT/SS corners used to hide it because only the worst (maximum) time was checked.
        def chunk(tag, netlist, cell, corner, temp_c, voltages, measure_op=False, reltol=1e-4):
            return {
                "codes": [min(63, int(v / sar_adc.LSB_V)) for v in voltages],
                "t_conv_ns": 490.0 if corner == "ff" else 700.0,
                "standby_idd_ua": 0.01 if measure_op else None,
                "voh_min_v": 1.8,
                "vol_max_v": 0.0,
            }

        with patch.object(sar_adc, "_run_chunk", chunk):
            result = sar_adc.simulate(extracted=True)
        self.assertEqual(result["headline"]["conversion_time_ns"], 700.0)
        self.assertEqual(result["status"], "fail")
        (finding,) = result["findings"]
        self.assertEqual(
            (finding["corner"], finding["temp_c"], finding["metric"], finding["actual"]),
            ("ff", 0, "conversion_time_ns", 490.0),
        )
        # The shuttle tile's corners (no standby measurement) share the same per-corner check.
        tile = {"corner": "ss", "temp_c": 85, "max_code_err": 1, "conversion_time_ns": 495.0}
        self.assertEqual([f["metric"] for f in sar_adc.corner_findings([tile])], ["conversion_time_ns"])
        self.assertEqual(sar_adc.corner_findings([tile | {"conversion_time_ns": 703.4}]), [])

    def test_ldo_metrics(self):
        import math

        op_rows = [
            "1.800000000000e+00 1.200360000000e+00 -3.339000000000e-05 1.000300000000e-05",
            "1.800000000000e+00 1.200461000000e+00 -3.879400000000e-05 1.000400000000e-05",
            "1.800000000000e+00 1.200529000000e+00 -4.412400000000e-05 1.000400000000e-05",
        ]
        lr_rows = [
            [f"{1.65 + 0.03 * i:.2f} {1.20030 + 0.00025 * i / 10:.6f}" for i in range(11)],
            [f"{1.65 + 0.03 * i:.2f} {1.20031 + 0.000175 * i / 10:.6f}" for i in range(11)],
            [f"{1.65 + 0.03 * i:.2f} {1.20035 + 0.000144 * i / 10:.6f}" for i in range(11)],
        ]
        ld_rows = [
            [
                f"1.8 {1.200461 - 0.000318 * (120000 / r - 1) / (120000 / 240 - 1):.9f} {1.2 / r:.9e}"
                for r in ldo.LOAD_RES_OHMS
            ]
            for _ in ldo.TEMPS
        ]
        do_rows = [
            [
                f"{1.65 - 0.01 * i:.2f} {1.20014 if (1.65 - 0.01 * i) >= 1.54 else max(0.15, (1.65 - 0.01 * i) - 0.34):.6f}"
                for i in range(41)
            ]
            for _ in ldo.TEMPS
        ]

        def synth_ac(a0_db, ugb_hz, pm_deg):
            rows = []
            # Single-pole + excess phase model matching unity() at ugb_hz
            for i in range(ldo.AC_POINTS):
                f = 10 ** (i / 50)
                if i == 0:
                    db = a0_db
                    ph = math.pi
                else:
                    # Simple exact-crossing curve: linear dB vs log10(f) from a0_db at 1 Hz to 0 dB at ugb_hz
                    slope = a0_db / math.log10(ugb_hz)
                    db = a0_db - slope * math.log10(f)
                    # Phase goes from +pi at 1 Hz toward +pi - (180 - pm_deg) at ugb_hz
                    frac = math.log10(f) / math.log10(ugb_hz)
                    ph = math.pi - math.radians(180.0 - pm_deg) * frac
                rows.append(f"{f:.12e} {db:.6f} {ph:.9f}")
            return rows

        aclo_rows = [synth_ac(94.8, 402e3, 60.4) for _ in ldo.TEMPS]
        achi_rows = [synth_ac(73.2, 390e3, 96.2) for _ in ldo.TEMPS]
        tr_rows = [
            [
                f"{i * 1e-6:.6e} {1.200461 - (0.224 if i == 7 else 0.0) + (0.302 if i == 27 else 0.0):.6f}"
                for i in range(51)
            ]
            for _ in ldo.TEMPS
        ]
        su_rows = [[f"{i * 5e-6:.6e} {1.200461 if i >= 5 else 0.2 * i:.6f}" for i in range(25)] for _ in ldo.TEMPS]

        pts = ldo.measure_corner(op_rows, lr_rows, ld_rows, do_rows, aclo_rows, achi_rows, tr_rows, su_rows)
        self.assertAlmostEqual(pts[27]["vout_mv"], 1200.461, places=3)
        self.assertAlmostEqual(pts[27]["iq_ua"], 28.79, places=2)
        self.assertAlmostEqual(pts[27]["line_reg_mv_per_v"], 0.583, places=2)
        self.assertAlmostEqual(pts[27]["load_reg_mv"], -0.318, places=3)
        self.assertAlmostEqual(pts[27]["dropout_mv"], 340.0, places=0)
        self.assertAlmostEqual(pts[27]["pm_lo_deg"], 60.4, places=1)
        self.assertAlmostEqual(pts[27]["pm_hi_deg"], 96.2, places=1)
        self.assertAlmostEqual(pts[27]["undershoot_mv"], 224.0, places=1)
        self.assertAlmostEqual(pts[27]["overshoot_mv"], 302.0, places=1)
        self.assertEqual(pts[27]["settle_ripple_mv"], 0.0)
        self.assertEqual(pts[27]["startup_err_mv"], 0.0)
        with self.assertRaisesRegex(ValueError, "incomplete LDO operating-point"):
            ldo.measure_corner(op_rows[:2], lr_rows, ld_rows, do_rows, aclo_rows, achi_rows, tr_rows, su_rows)
        with self.assertRaisesRegex(ValueError, "invalid LDO line-regulation"):
            ldo.measure_corner(op_rows, [lr_rows[0][:4], lr_rows[1], lr_rows[2]], ld_rows, do_rows, aclo_rows, achi_rows, tr_rows, su_rows)

    def test_ldo_startup_rejects_diverged_and_nan_traces(self):
        import math

        op_rows = [
            "1.800000000000e+00 1.200360000000e+00 -3.339000000000e-05 1.000300000000e-05",
            "1.800000000000e+00 1.200461000000e+00 -3.879400000000e-05 1.000400000000e-05",
            "1.800000000000e+00 1.200529000000e+00 -4.412400000000e-05 1.000400000000e-05",
        ]
        shuttle_op_rows = [
            "1.800000000000e+00 1.200360000000e+00 1.200360000000e+00 -3.339000000000e-05 1.000300000000e-05",
            "1.800000000000e+00 1.200461000000e+00 1.200461000000e+00 -3.879400000000e-05 1.000400000000e-05",
            "1.800000000000e+00 1.200529000000e+00 1.200529000000e+00 -4.412400000000e-05 1.000400000000e-05",
        ]
        lr_rows = [[f"{1.65 + 0.03 * i:.2f} {1.20030 + 0.00025 * i / 10:.6f}" for i in range(11)] for _ in ldo.TEMPS]
        ld_rows = [
            [
                f"1.8 {1.200461 - 0.000318 * (120000 / r - 1) / (120000 / 240 - 1):.9f} {1.2 / r:.9e}"
                for r in ldo.LOAD_RES_OHMS
            ]
            for _ in ldo.TEMPS
        ]
        do_rows = [
            [
                f"{1.65 - 0.01 * i:.2f} {1.20014 if (1.65 - 0.01 * i) >= 1.54 else max(0.15, (1.65 - 0.01 * i) - 0.34):.6f}"
                for i in range(41)
            ]
            for _ in ldo.TEMPS
        ]

        def synth_ac(a0_db, ugb_hz, pm_deg):
            rows = []
            for i in range(ldo.AC_POINTS):
                f = 10 ** (i / 50)
                if i == 0:
                    db, ph = a0_db, math.pi
                else:
                    slope = a0_db / math.log10(ugb_hz)
                    db = a0_db - slope * math.log10(f)
                    ph = math.pi - math.radians(180.0 - pm_deg) * (math.log10(f) / math.log10(ugb_hz))
                rows.append(f"{f:.12e} {db:.6f} {ph:.9f}")
            return rows

        aclo_rows = [synth_ac(94.8, 402e3, 60.4) for _ in ldo.TEMPS]
        achi_rows = [synth_ac(73.2, 390e3, 96.2) for _ in ldo.TEMPS]
        tr_rows = [
            [f"{i * 1e-6:.6e} {1.200461:.6f}" for i in range(51)]
            for _ in ldo.TEMPS
        ]
        finals = (1.200360, 1.200461, 1.200529)

        def clean_su(final_v):
            return [f"{i * 10e-6:.6e} {final_v if i >= 2 else 0.6 * i:.6f}" for i in range(21)]

        # Clean shuttle 5-ramp startup passes with zero final error.
        shuttle_su = [{r: clean_su(v) for r in bandgap.RAMPS_US} for v in finals]
        pts, _ = shuttle._measure_pmu_ldo_corner(
            shuttle_op_rows, lr_rows, ld_rows, do_rows, aclo_rows, achi_rows, tr_rows, shuttle_su, corner="ss"
        )
        self.assertEqual(pts[85]["startup_err_mv"], 0.0)

        # Diverged (-566 V) intermediate row with valid final voltage must be rejected with corner, temp, and ramp.
        diverged = [{r: list(rows) for r, rows in ramps.items()} for ramps in shuttle_su]
        diverged[2][10.0][8] = f"{80e-6:.6e} -566.000000"
        with self.assertRaisesRegex(ValueError, r"ss.*10 us ramp.*85 C"):
            shuttle._measure_pmu_ldo_corner(
                shuttle_op_rows, lr_rows, ld_rows, do_rows, aclo_rows, achi_rows, tr_rows, diverged, corner="ss"
            )

        # Intermediate NaN row with valid final voltage must be rejected with corner, temp, and ramp.
        nan_su = [{r: list(rows) for r, rows in ramps.items()} for ramps in shuttle_su]
        nan_su[0][20.0][10] = f"{100e-6:.6e} nan"
        with self.assertRaisesRegex(ValueError, r"ff.*20 us ramp.*-40 C"):
            shuttle._measure_pmu_ldo_corner(
                shuttle_op_rows, lr_rows, ld_rows, do_rows, aclo_rows, achi_rows, tr_rows, nan_su, corner="ff"
            )

        # Decreasing timestamp in LDO startup trace must be rejected with corner, temp, and ramp.
        non_mono = [{r: list(rows) for r, rows in ramps.items()} for ramps in shuttle_su]
        non_mono[1][5.0][6] = f"{49e-6:.6e} {finals[1]:.6f}"
        with self.assertRaisesRegex(ValueError, r"tt.*5 us ramp.*27 C"):
            shuttle._measure_pmu_ldo_corner(
                shuttle_op_rows, lr_rows, ld_rows, do_rows, aclo_rows, achi_rows, tr_rows, non_mono, corner="tt"
            )

        # Standalone LDO startup guard rejects both corruptions with corner and temp context.
        standalone_su = [clean_su(v) for v in finals]
        bad_div = [list(r) for r in standalone_su]
        bad_div[1][8] = f"{80e-6:.6e} -566.000000"
        with self.assertRaisesRegex(ValueError, r"ff.*27 C"):
            ldo.measure_corner(op_rows, lr_rows, ld_rows, do_rows, aclo_rows, achi_rows, tr_rows, bad_div, corner="ff")
        bad_nan = [list(r) for r in standalone_su]
        bad_nan[2][8] = f"{80e-6:.6e} nan"
        with self.assertRaisesRegex(ValueError, r"ss.*85 C"):
            ldo.measure_corner(op_rows, lr_rows, ld_rows, do_rows, aclo_rows, achi_rows, tr_rows, bad_nan, corner="ss")

    def test_osc_metrics(self):
        # Synthetic 7.1 MHz smooth-edge transient waveforms across -40/27/85 C and 1.62/1.80/1.98 V
        def synth_wave(freq_hz, vdd=1.8, duty=0.502, idd_ua=59.5):
            period = 1.0 / freq_hz
            rows = []
            # 1 ns steps with smooth cosine-blended edges (0.2 ns rise/fall, exact linear interpolation)
            for i in range(2801):
                t = i * 1e-9
                if t < osc.EN_RISE_S + 25e-9:
                    v = 0.0
                else:
                    phase = ((t - (osc.EN_RISE_S + 25e-9)) % period) / period
                    # Smooth 4-segment trapezoid so linear edge interpolation hits exact period
                    tr = 0.02
                    if phase < tr:
                        v = vdd * (phase / tr)
                    elif phase < duty:
                        v = vdd
                    elif phase < duty + tr:
                        v = vdd * (1.0 - (phase - duty) / tr)
                    else:
                        v = 0.0
                rows.append(f"{t:.9e} {v:.6f} {-idd_ua * 1e-6:.9e}")
            return rows

        nom = {-40: synth_wave(6.95e6), 27: synth_wave(7.07e6), 85: synth_wave(7.06e6)}
        vlo = {-40: synth_wave(6.93e6, 1.62), 27: synth_wave(7.06e6, 1.62), 85: synth_wave(7.05e6, 1.62)}
        vhi = {-40: synth_wave(6.97e6, 1.98), 27: synth_wave(7.08e6, 1.98), 85: synth_wave(7.07e6, 1.98)}
        stby = {-40: "0 0.0000 -1.0e-9", 27: "0 0.0000 -1.2e-9", 85: "0 0.0000 -5.0e-9"}

        pts, tc = osc.measure_corner(nom, vlo, vhi, stby)
        self.assertAlmostEqual(pts[27]["freq_mhz"], 7.07, places=1)
        self.assertTrue(49.0 <= pts[27]["duty_pct"] <= 51.5)
        self.assertLess(pts[27]["period_spread_pct"], 0.1)
        self.assertLess(pts[27]["supply_sens_pct_per_v"], 2.0)
        self.assertAlmostEqual(pts[27]["idd_active_ua"], 59.5, places=1)
        self.assertAlmostEqual(pts[27]["idd_standby_ua"], 0.0012, places=4)
        self.assertGreater(tc, 0.0)
        self.assertLess(tc, 300.0)

        data = {(c, t): (nom[t], vlo[t], vhi[t], stby[t]) for c in osc.CORNERS for t in osc.TEMPS}
        coll = osc.collect_data(data)
        self.assertEqual(coll["status"], "pass")
        self.assertEqual(len(coll["sweeps"]), 9)
        with self.assertRaisesRegex(ValueError, "incomplete oscillator"):
            osc.measure_waveform(nom[27][:20])
        # A valid burst followed by a stuck clock still has enough clean periods to measure.
        stopped = nom[27][:2100] + [f"{i}e-9 0 -59.5e-6" for i in range(2100, 2801)]
        with self.assertRaisesRegex(ValueError, "oscillator"):
            osc.measure_waveform(stopped)

    def test_uio_pads_driven_and_measured(self):
        # Every Tiny Tapeout digital output is a tile pin. Each tied one touches exactly one device, as its
        # drain: PMOS from VDPWR for uio_oe[1:0] (output pads), NMOS to VGND for uio_oe[7:2] and uio_out[7:2].
        tile = "tt_um_miracleworks_analog"
        pins = shuttle.subckt_pins(mcp_server.ROOT / f"{tile}.spice", tile)
        netlist = (mcp_server.ROOT / f"{tile}.spice").read_text().split(f".subckt {tile} ")[1]
        devices = [line.split() for line in netlist.splitlines()[1:] if line.startswith("X")]
        for port in ("uo_out", "uio_out", "uio_oe"):
            for k in range(8):
                pin = f"{port}[{k}]"
                self.assertIn(pin, pins)
                if port == "uio_oe" or k >= 2 and port == "uio_out":
                    with self.subTest(pin=pin):
                        (fet,) = [d for d in devices if pin in d]
                        rail, kind = ("VDPWR", "pfet") if pin in ("uio_oe[0]", "uio_oe[1]") else ("VGND", "nfet")
                        self.assertEqual((fet[1], fet[3], fet[4], kind in fet[5]), (pin, rail, rail, True))
                        self.assertNotIn(fet[2], pins)

        # Pad model waveform: enables high, ties low, pads 0/1 follow CMP_OUTN/OSC_OUT, inputs untouched.
        def rows(oe_out=1.8, pull=0.0):
            out = []
            for i in range(1601):
                t = i * 1e-9
                ext = {k: 1.8 * (((t * 1e9 - 100 * (k - 1)) // 200) % 2) for k in shuttle.UIO_INPUTS}
                cmp_n = 1.8 * (t > 800e-9 and (t * 1e9 // 40) % 2)
                osc_out = 1.8 * ((t * 7.1e6) % 1 < 0.5)
                v = dict(oe0=oe_out, oe1=oe_out, out0=cmp_n, out1=osc_out, pad0=cmp_n, pad1=osc_out)
                v |= {f"oe{k}": 0.0 for k in shuttle.UIO_INPUTS} | {f"out{k}": 0.0 for k in shuttle.UIO_INPUTS}
                v |= {f"ext{k}": ext[k] for k in shuttle.UIO_INPUTS}
                v |= {f"pad{k}": ext[k] + pull * (0.9 - ext[k]) for k in shuttle.UIO_INPUTS}
                out.append(" ".join(f"{x:.6e}" for x in [t] + [v[n] for n in shuttle.UIO_PROBES]))
            return out

        good = shuttle.measure_uio(rows())
        self.assertEqual(eda.limit_findings(good, shuttle.UIO_LIMITS), [])
        self.assertEqual(good["pad_mismatch_pct"], 0.0)
        self.assertGreaterEqual(good["pad_osc_edges"], 8)
        # An undriven enable floats to mid-rail and half-enables every pad driver.
        floating = eda.limit_findings(shuttle.measure_uio(rows(oe_out=0.9, pull=0.5)), shuttle.UIO_LIMITS)
        self.assertEqual({f["metric"] for f in floating}, {"oe_out_min_v", "contention_max_ua"})
        with self.assertRaisesRegex(ValueError, "incomplete uio"):
            shuttle.measure_uio(rows()[:50])

    def test_sar_requires_requested_temperature(self):
        def wrong_temp(log, *args, **kwargs):
            Path(log).write_text("TEMP = 27.000000\nngspice-47 done\n")

        with tempfile.TemporaryDirectory() as tmp, contextlib.chdir(tmp), patch.object(eda, "run", wrong_temp):
            with self.subTest("standalone"), patch.object(sar_adc, "decode", return_value={}):
                with self.assertRaisesRegex(ValueError, "ff_0"):
                    sar_adc._run_chunk("ff_0", "pex.spice", "flat", "ff", 0, [0.1])
            Path("pex.spice").write_text(".subckt flat " + eda.PINS["tt_um_miracleworks_analog"])
            with self.subTest("shuttle"), patch.object(sar_adc, "decode"), patch.dict(os.environ, SILICON_WORKERS="1"):
                with self.assertRaisesRegex(ValueError, "sar_adc failed: ff_0"):
                    shuttle.simulate()

    def test_relative_stage_includes(self):
        with tempfile.TemporaryDirectory() as tmp, contextlib.chdir(tmp):
            stage = Path("stage")
            stage.mkdir()
            (stage / "pex.spice").write_text("netlist")
            with patch.object(eda, "ngspice"):
                data = eda.run_ngspice_job(
                    "test", "", "failed", lambda d, _: (d / "pex.spice").read_text(), stage_dir=stage
                )
            self.assertEqual(data, "netlist")

    def test_parallel_ngspice_failure_keeps_log_and_removes_scratch(self):
        jobs = [dict(name=name, deck="", message=name, collect=lambda d, log: log) for name in ("ok", "bad")]
        for error in (subprocess.CalledProcessError(-9, "ngspice"), subprocess.TimeoutExpired("ngspice", 360)):
            def run(log, *args, **kwargs):
                if log.stem == "bad":
                    log.write_text("partial output")
                    raise error
                log.write_text("ngspice-47 done")

            with self.subTest(error=error), tempfile.TemporaryDirectory() as tmp, contextlib.chdir(tmp):
                with patch.object(eda, "run", run), self.assertRaises(type(error)):
                    eda.run_ngspice_jobs(jobs, workers=2)
                self.assertEqual(Path("bad.log").read_text(), "partial output")
                self.assertEqual(list(Path.cwd().glob("ng-*")), [])

    def test_parallel_ngspice_runner_determinism(self):
        import time

        with patch.dict(os.environ, {"SILICON_WORKERS": "6"}):
            self.assertEqual(eda.max_workers(), 6)
            self.assertEqual(eda.max_workers(3), 3)
        for value in ("0", "-1", "1.5", "many"):
            with self.subTest(value=value), patch.dict(os.environ, SILICON_WORKERS=value):
                with self.assertRaisesRegex(ValueError, "SILICON_WORKERS"):
                    eda.max_workers()
        with patch.dict(os.environ, SILICON_WORKERS="9" * 100):
            self.assertEqual(eda.max_workers(9), 9)

        with tempfile.TemporaryDirectory() as tmp:
            stage = Path(tmp)
            (stage / "pex.spice").write_text("* mock pex\n")
            seen_dirs = []

            def fake_ngspice(log, deck, message, temps=(), at_least=1, cwd=None, **env):
                job_dir = Path(cwd)
                # Isolated per-job temp dir must symlink stage *.spice and pass OMP_NUM_THREADS=1
                self.assertTrue((job_dir / "pex.spice").is_symlink())
                self.assertEqual(env.get("OMP_NUM_THREADS"), "1")
                idx = int(Path(deck).stem.split("_")[1])
                # Reverse completion order to verify deterministic input-order assembly
                time.sleep((3 - idx) * 0.015)
                (job_dir / "out.txt").write_text(f"val={idx * 10}\n")
                Path(log).write_text(f"ngspice-47 done idx={idx}\n")
                seen_dirs.append(job_dir)
                return Path(log).read_text()

            jobs = [
                {
                    "name": f"job_{i}",
                    "deck": f"* deck {i}\n",
                    "message": f"fail {i}",
                    "collect": lambda d, log, i=i: (i, (d / "out.txt").read_text().strip(), log.strip()),
                }
                for i in range(4)
            ]
            old_cwd = Path.cwd()
            try:
                os.chdir(stage)
                with patch.object(eda, "ngspice", side_effect=fake_ngspice):
                    seq = eda.run_ngspice_jobs(jobs, workers=1)
                    par = eda.run_ngspice_jobs(jobs, workers=4)
            finally:
                os.chdir(old_cwd)

            self.assertEqual(seq, par)
            self.assertEqual([r[0] for r in par], [0, 1, 2, 3])
            self.assertEqual(len(set(seen_dirs)), 8)
            for i in range(4):
                self.assertTrue((stage / f"job_{i}.log").exists())
                self.assertIn(f"idx={i}", (stage / f"job_{i}.log").read_text())

    def test_incomplete(self):
        with self.assertRaisesRegex(ValueError, "incomplete Magic"):
            eda.parse_magic("")
        with self.assertRaisesRegex(ValueError, "incomplete KLayout"):
            eda.parse_klayout(ET.fromstring("<report-database><items/></report-database>"))

    # Audit W7: every block judged limits on report-rounded values, so a value just outside a limit
    # rounded onto it and passed. Limits now see the raw value; only the report is rounded.
    def test_limits_judge_raw_values_not_report_rounding(self):
        def failing(points, limits):
            return {(f["metric"], round(f["actual"], 6)) for p in points for f in eda.limit_findings(p, limits)}

        with self.subTest("bandgap tempco 50.004 ppm/C"):
            v85 = 1.2 + 50.004e-6 * 125 * 1.2
            res = bandgap.collect_data(bandgap_data(vrefs=(1.2, 1.2, v85)))
            actual = {(f["metric"], round(f["actual"], 6)) for f in res["findings"]}
            self.assertEqual(actual, {("tc_ppm_per_c", 50.004)})
            self.assertEqual(res["sweeps"][0]["tc_ppm_per_c"], 50.0)
            self.assertEqual(res["tempco_ppm_per_c"]["tt"], 50.0)
        with self.subTest("bandgap line regulation 25.0004 mV/V"):
            res = bandgap.collect_data(bandgap_data(lr_mv_per_v=25.0004))
            self.assertEqual({f["metric"] for f in res["findings"]}, {"line_reg_abs_mv_per_v"})
            self.assertEqual(res["sweeps"][0]["line_reg_abs_mv_per_v"], 25.0)
        with self.subTest("LDO phase margin 44.996 deg"):
            pts = ldo.measure_corner(*ldo_rows(pm_lo_deg=44.996))
            self.assertEqual(failing([pts[27]], ldo.LIMITS), {("pm_lo_deg", 44.996), ("pm_min_deg", 44.996)})
        with self.subTest("LDO output error 5.0004 mV"):
            pts = ldo.measure_corner(*ldo_rows(vout=(1.200360, 1.2050004, 1.200529)))
            self.assertEqual(failing(pts.values(), ldo.LIMITS), {("vout_err_mv", 5.0004)})
        with self.subTest("comparator offset 2.00004 mV"):
            clean = (comparator_rows(1), comparator_rows(-1), -0.00039)
            data = {(c, t): clean for c in comparator.CORNERS for t in comparator.TEMPS}
            data[("ss", 85)] = data[("ss", 85)][:2] + (-0.00200004,)
            res = comparator.collect_data(data)
            (finding,) = res["findings"]
            self.assertEqual((finding["corner"], finding["temp_c"], finding["metric"]), ("ss", 85, "offset_abs_mv"))
            self.assertAlmostEqual(finding["actual"], 2.00004, places=9)
            self.assertEqual(res["sweeps"][-1]["offset_abs_mv"], 2.0)
        with self.subTest("SAR conversion 499.996 ns"), tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "sar.txt"
            path.write_text("\n".join(sar_rows(done_rise_s=519.996e-9)))
            t_conv = sar_adc.decode(path, 1, 1620e-9)["t_conv_ns"]
            corner = {"corner": "ff", "temp_c": 0, "max_code_err": 0, "conversion_time_ns": t_conv}
            (finding,) = sar_adc.corner_findings([corner])
            self.assertEqual((finding["metric"], round(finding["actual"], 6)), ("conversion_time_ns", 499.996))
        with self.subTest("oscillator standby 1.000004 uA"):
            waves = {t: osc_wave(7.07e6) for t in osc.TEMPS}
            data = {(c, t): (waves[t], waves[t], waves[t], "0 0.0 -1.2e-9") for c in osc.CORNERS for t in osc.TEMPS}
            data[("tt", 27)] = data[("tt", 27)][:3] + ("0 0.0 -1.000004e-6",)
            res = osc.collect_data(data)
            where = {(f["corner"], f["temp_c"], f["metric"]) for f in res["findings"]}
            self.assertEqual(where, {("tt", 27, "idd_standby_ua")})
            self.assertEqual(res["sweeps"][1]["idd_standby_ua"], 1.0)
        with self.subTest("uio output enable 1.74996 V"):
            pads = shuttle.measure_uio(uio_rows(oe_out=1.74996))
            self.assertEqual(failing([pads], shuttle.UIO_LIMITS), {("oe_out_min_v", 1.74996)})

        # Raw values reach the report only through display(); the old rounding is kept there.
        pts = ldo.measure_corner(*ldo_rows(pm_lo_deg=44.996))
        self.assertEqual(eda.display(pts[27], ldo.DIGITS)["pm_lo_deg"], 45.0)
        rows = ldo_rows(pm_lo_deg=44.996)
        data = {(c, t): tuple(r[i] for r in rows) for c in ldo.CORNERS for i, t in enumerate(ldo.TEMPS)}
        res = ldo.collect_data(data)
        self.assertEqual(len(res["findings"]), 18)
        self.assertEqual({s["pm_lo_deg"] for s in res["sweeps"]}, {45.0})

    # Audit W7: traces were parsed without checking every row, so corrupt simulator output measured as a circuit.
    def test_corrupt_traces_are_rejected_not_measured(self):
        with self.subTest("LDO load-step undershoot hidden behind a NaN timestamp"):
            rows = ldo_rows()
            rows[6][1][7] = f"nan {1.200461 - 0.4:.9f}"
            with self.assertRaisesRegex(ValueError, "incomplete LDO load-step transient at 27 C"):
                ldo.measure_corner(*rows)
            rows[6][1][7] = f"{7e-6:.6e} {1.200461 - 0.4:.9f}"
            pts = ldo.measure_corner(*rows)
            self.assertEqual({f["metric"] for f in eda.limit_findings(pts[27], ldo.LIMITS)}, {"undershoot_mv"})
        with self.subTest("LDO load-step diverged solver"):
            rows = ldo_rows()
            rows[6][2][30] = f"{30e-6:.6e} -566.0"
            with self.assertRaisesRegex(ValueError, "non-physical LDO .*load-step transient at 85 C"):
                ldo.measure_corner(*rows, corner="ss")

        with self.subTest("comparator spike faked an early decision"):
            # A 1225 ps comparator (over the 1000 ps limit) used to pass on a diverged solver spike.
            slow_pos, slow_neg = comparator_rows(1, 3.25e-9), comparator_rows(-1, 3.25e-9)
            self.assertGreater(comparator.measure_waveforms(slow_pos, slow_neg, 0.0)["td_max_ps"], 1000.0)
            slow_pos[42] = f"{42 * 50e-12:.6e} 1.8 0.8175 0.8125 566.0 0.0"
            slow_neg[42] = f"{42 * 50e-12:.6e} 1.8 0.8125 0.8175 0.0 566.0"
            with self.assertRaisesRegex(ValueError, "non-physical comparator"):
                comparator.measure_waveforms(slow_pos, slow_neg, 0.0)
        with self.subTest("comparator timestamps out of order"):
            swapped = comparator_rows(1)
            swapped[20], swapped[21] = swapped[21], swapped[20]
            with self.assertRaisesRegex(ValueError, "incomplete comparator"):
                comparator.measure_waveforms(swapped, comparator_rows(-1), 0.0)

        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "sar.txt"
            for name, row, error in (
                ("NaN bit used to decode as 0", "7.70e-07 1.8 nan 0 1.8 0 1.8 0", "incomplete transient"),
                ("diverged DONE passed as high", "7.70e-07 566.0 1.8 0 1.8 0 1.8 0", "non-physical transient"),
                ("short row away from the sample was ignored", "3.00e-07 0", "incomplete transient"),
            ):
                with self.subTest(name):
                    rows = sar_rows()
                    at = float(row.split()[0])
                    rows[next(i for i, r in enumerate(rows) if abs(float(r.split()[0]) - at) < 1e-12)] = row
                    path.write_text("\n".join(rows))
                    with self.assertRaisesRegex(ValueError, error):
                        sar_adc.decode(path, 1, 1620e-9)

        wave = osc_wave(7.07e6)
        for name, rows, error in (
            ("oscillator timestamps out of order", [*wave[:10], wave[11], wave[10], *wave[12:]], "incomplete oscillator"),
            ("oscillator diverged solver", [*wave[:15], "1.5e-08 -566.0 -5.95e-05", *wave[16:]], "non-physical oscillator"),
        ):
            with self.subTest(name), self.assertRaisesRegex(ValueError, error):
                osc.measure_waveform(rows)

        good = uio_rows()
        with self.subTest("uio clock feedthrough measured on the real tile is a circuit, not a divergence"):
            col = 1 + shuttle.UIO_PROBES.index("out0")
            ringing = [r.split() for r in good]
            ringing[10][col], ringing[850][col] = "-2.028e-01", "1.9014e+00"  # out0 is low at 10 ns, high at 850 ns
            ringing = [" ".join(r) for r in ringing]
            self.assertEqual(eda.limit_findings(shuttle.measure_uio(ringing), shuttle.UIO_LIMITS), [])
        for name, rows, error in (
            ("uio timestamps out of order", good[:10] + [good[11], good[10]] + good[12:], "incomplete uio"),
            ("uio diverged pad", [*good[:10], good[10].rsplit(" ", 1)[0] + " -5.66e+02", *good[11:]], "non-physical uio"),
        ):
            with self.subTest(name), self.assertRaisesRegex(ValueError, error):
                shuttle.measure_uio(rows)

    def test_shuttle_opamp_rejects_invalid_baseline(self):
        span = math.log10(8.6e6)
        ac = "\n".join(
            f"{10 ** (i / 100):.12e} {75 * (1 - i / 100 / span):.9f} "
            f"{-math.pi / 2 - math.radians(32) * i / 100 / span:.12f}"
            for i in range(901)
        )
        values = shuttle.opamp_point("1.8 -2.0e-06", "1.8 0.9 0.9 -5.0e-05", ac)
        self.assertAlmostEqual(values["tile_supply_ua"], 50.0, places=9)
        self.assertAlmostEqual(values["supply_ua"], 48.0, places=9)
        # A NaN baseline used to become a NaN supply finding that crashed the final strict-JSON report.
        for base in ("1.8 nan", "1.8", ""):
            with self.subTest(base=base), self.assertRaisesRegex(ValueError, "baseline"):
                shuttle.opamp_point(base, "1.8 0.9 0.9 -5.0e-05", ac)

    def test_nonfinite_stage_result_errors_that_stage(self):
        with patch.dict(os.environ, SILICON_IMAGE="test"):
            import loop
        nan = float("nan")
        finding = {"corner": "tt", "temp_c": 27, "metric": "supply_ua", "actual": nan, "minimum": 10, "maximum": 100}
        result = {"status": "fail", "findings": [finding]}
        with (
            tempfile.TemporaryDirectory() as tmp,
            patch.object(loop, "ROOT", Path(tmp)),
            patch.object(opamp, "simulate", return_value=result),
        ):
            config = {"design": "opamp", "layout": {"miller_side_um": 22}}
            report = loop.execute("sim", config, "none", True, False)
        # Previously the stage passed through as "fail" and the final strict json.dumps raised, losing every stage.
        json.dumps(report, allow_nan=False)
        self.assertEqual((report["status"], report["design"]), ("error", "opamp"))
        self.assertEqual(report["stages"]["schematic"]["error"], "non-finite number in stage result")


class MCPServer(unittest.TestCase):
    def _send(self, server, messages):
        stdin = io.StringIO("".join(json.dumps(m) + "\n" for m in messages))
        stdout = io.StringIO()
        server.serve_stdio(stdin, stdout)
        return [json.loads(line) for line in stdout.getvalue().splitlines() if line.strip()]

    def test_handshake_and_tool_catalog(self):
        server = mcp_server.SiliconMCPServer(runner=lambda cli: {"status": "pass", "stages": {}, "files": {}})
        responses = self._send(
            server,
            [
                {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}},
                {"jsonrpc": "2.0", "method": "notifications/initialized"},
                {"jsonrpc": "2.0", "id": 2, "method": "ping"},
                {"jsonrpc": "2.0", "id": 3, "method": "tools/list"},
            ],
        )
        self.assertEqual(len(responses), 3)
        self.assertEqual(responses[0]["result"]["serverInfo"]["name"], "ink-silicon")
        self.assertEqual(responses[1]["result"], {})
        names = [t["name"] for t in responses[2]["result"]["tools"]]
        self.assertEqual(
            names,
            [
                "silicon_list_blocks",
                "silicon_check",
                "silicon_drc",
                "silicon_lvs",
                "silicon_corners",
                "silicon_precheck",
                "silicon_render_3d",
            ],
        )

    def test_drc_lvs_corners_precheck_diagnostics(self):
        seen_cli = []

        def fake_runner(cli):
            seen_cli.append(cli)
            action = cli[0]
            if action == "drc":
                return {
                    "status": "fail",
                    "files": {},
                    "cache": "/tmp/cache",
                    "stages": {
                        "magic_drc": {
                            "status": "fail",
                            "count": 1,
                            "findings": [
                                {
                                    "rule": "met2.2",
                                    "description": "Metal2 spacing < 0.14um (met2.2)",
                                    "bbox_um": [138.9, 3.83, 140.0, 3.89],
                                    "net": None,
                                }
                            ],
                        },
                        "klayout_drc": {
                            "status": "fail",
                            "count": 1,
                            "findings": [
                                {
                                    "rule": "m2.2",
                                    "description": "m2.2 : min. m2 spacing : 0.14um",
                                    "bbox_um": [138.785, 3.75, 140.115, 3.83],
                                    "actual_um": 0.08,
                                    "minimum_um": 0.14,
                                    "margin_um": -0.06,
                                    "net": None,
                                }
                            ],
                        },
                    },
                }
            if action == "lvs":
                return {
                    "status": "fail",
                    "files": {},
                    "stages": {
                        "lvs": {
                            "status": "fail",
                            "unique_match": False,
                            "nets": [4, 3],
                            "unmatched_nodes": [
                                {"net": "a_29580_500#", "at_um": [147.9, 2.5], "layer": "ndif"}
                            ],
                        }
                    },
                }
            if action == "sim":
                return {
                    "status": "fail",
                    "files": {},
                    "stages": {
                        "schematic": {
                            "status": "fail",
                            "sweeps": [
                                {"corner": "ss", "temp_c": -40, "phase_margin_deg": 24.46, "gain_db": 74.0}
                            ],
                            "findings": [
                                {
                                    "corner": "ss",
                                    "temp_c": -40,
                                    "metric": "phase_margin_deg",
                                    "actual": 24.46,
                                    "minimum": 45.0,
                                    "maximum": None,
                                }
                            ],
                        }
                    },
                }
            if action == "precheck":
                return {
                    "status": "pass",
                    "files": {},
                    "stages": {
                        "precheck": {
                            "status": "pass",
                            "failed": 0,
                            "checks": {f"Check {i}": {"status": "pass"} for i in range(19)},
                        }
                    },
                }
            if action == "view":
                return {
                    "status": "pass",
                    "files": {"ink": "/tmp/out/stack.ink", "overlay": "/tmp/out/overlay.json"},
                    "stages": {"klayout_drc": {"status": "pass", "count": 0, "findings": []}},
                }
            return {"status": "pass", "files": {}, "stages": {}}

        rendered_calls = []

        def fake_render(ink_file, png_path, view, size, res):
            rendered_calls.append((ink_file, png_path, view, size, res))
            return png_path

        server = mcp_server.SiliconMCPServer(runner=fake_runner, render_runner=fake_render)
        responses = self._send(
            server,
            [
                {
                    "jsonrpc": "2.0",
                    "id": 10,
                    "method": "tools/call",
                    "params": {"name": "silicon_drc", "arguments": {"design": "mirror", "fault": "spacing"}},
                },
                {
                    "jsonrpc": "2.0",
                    "id": 11,
                    "method": "tools/call",
                    "params": {"name": "silicon_lvs", "arguments": {"design": "mirror", "fault": "open"}},
                },
                {
                    "jsonrpc": "2.0",
                    "id": 12,
                    "method": "tools/call",
                    "params": {"name": "silicon_corners", "arguments": {"design": "opamp", "mode": "schematic"}},
                },
                {
                    "jsonrpc": "2.0",
                    "id": 13,
                    "method": "tools/call",
                    "params": {"name": "silicon_precheck", "arguments": {"design": "shuttle"}},
                },
                {
                    "jsonrpc": "2.0",
                    "id": 14,
                    "method": "tools/call",
                    "params": {
                        "name": "silicon_render_3d",
                        "arguments": {
                            "design": "shuttle",
                            "out_dir": "/tmp/out",
                            "png_path": "/tmp/out/tile.png",
                        },
                    },
                },
            ],
        )

        # DRC diagnostic has rule, coordinates, signed margin, and repair hint
        drc = responses[0]["result"]["structuredContent"]
        self.assertEqual(drc["status"], "fail")
        self.assertFalse(responses[0]["result"]["isError"])
        kl = next(d for d in drc["diagnostics"] if d["stage"] == "klayout_drc")
        self.assertEqual((kl["rule"], kl["margin_um"], kl["center_um"]), ("m2.2", -0.06, [139.45, 3.79]))
        self.assertIn("0.060 um", kl["repair_hint"])

        # LVS diagnostic has exact floating coordinates and layer
        lvs = responses[1]["result"]["structuredContent"]
        self.assertEqual(lvs["diagnostics"][0]["at_um"], [147.9, 2.5])
        self.assertEqual(lvs["diagnostics"][0]["layer"], "ndif")
        self.assertIn("147.9, 2.5", lvs["diagnostics"][0]["repair_hint"])

        # Corner diagnostic gives signed margin and Miller repair hint
        corners = responses[2]["result"]["structuredContent"]
        self.assertEqual(corners["diagnostics"][0]["metric"], "phase_margin_deg")
        self.assertAlmostEqual(corners["diagnostics"][0]["margin"], -20.54, places=2)
        self.assertIn("miller_side_um", corners["diagnostics"][0]["repair_hint"])

        # Precheck reports 19/19
        pre = responses[3]["result"]["structuredContent"]
        self.assertEqual(pre["metrics"]["precheck_passed"], "19/19")

        # 3D render calls view --out and ink render hook
        render = responses[4]["result"]["structuredContent"]
        self.assertEqual(render["files"]["png"], "/tmp/out/tile.png")
        self.assertEqual(len(rendered_calls), 1)
        self.assertEqual(seen_cli[0][0], "drc")
        self.assertIn("--fault", seen_cli[0])

    def test_sar_adc_mcp_preset_and_summary(self):
        self.assertEqual(mcp_server.resolve_design("sar_adc").name, "sar_adc.toml")
        report = {
            "status": "fail",
            "files": {},
            "stages": {
                "pex": {
                    "status": "fail",
                    "headline": {
                        "missing_codes": 1,
                        "inl_max_abs_lsb": 0.85,
                        "dnl_max_abs_lsb": 1.0,
                        "enob_bits": 4.9,
                        "sndr_db": 31.2,
                        "conversion_time_ns": 703.0,
                    },
                    "findings": [
                        {
                            "corner": "tt",
                            "temp_c": 27,
                            "metric": "missing_codes",
                            "actual": 1,
                            "minimum": 0,
                            "maximum": 0,
                        }
                    ],
                }
            },
        }
        metrics = mcp_server.summarize_metrics(report)
        self.assertEqual(metrics["pex_missing_codes"], 1)
        self.assertEqual(metrics["pex_enob_bits"], 4.9)
        diags = mcp_server.extract_diagnostics(report)
        self.assertEqual(diags[0]["rule"], "pex.missing_codes")
        self.assertIn("CDAC", diags[0]["repair_hint"])

    def test_ldo_mcp_list_blocks_preset_and_summary(self):
        self.assertEqual(mcp_server.resolve_design("ldo").name, "ldo.toml")
        server = mcp_server.SiliconMCPServer(runner=lambda cli: {"status": "pass", "stages": {}, "files": {}})
        resp = self._send(
            server,
            [{"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": "silicon_list_blocks", "arguments": {}}}],
        )[0]["result"]["structuredContent"]
        self.assertEqual(resp["status"], "pass")
        block_names = [b["name"] for b in resp["blocks"]]
        self.assertEqual(block_names, ["mirror", "opamp", "bandgap", "comparator", "sar_adc", "ldo", "osc", "shuttle"])
        self.assertTrue(all(b["exists"] for b in resp["blocks"]))
        shuttle_entry = next(b for b in resp["blocks"] if b["name"] == "shuttle")
        self.assertEqual(len(shuttle_entry["pins"]), 39)
        self.assertEqual(shuttle_entry["pins"], list(shuttle.TILE_STANDBY_PINS))
        tile = "tt_um_miracleworks_analog"
        self.assertEqual(shuttle_entry["pins"], shuttle.subckt_pins(mcp_server.ROOT / f"{tile}.spice", tile))
        self.assertIn("2x2", shuttle_entry["summary"])

        report = {
            "status": "fail",
            "files": {},
            "stages": {
                "pex": {
                    "status": "fail",
                    "sweeps": [
                        {
                            "corner": "ff",
                            "temp_c": 85,
                            "vout_err_mv": 0.606,
                            "line_reg_abs_mv_per_v": 0.551,
                            "load_reg_abs_mv": 0.34,
                            "dropout_mv": 283.1,
                            "iq_ua": 34.29,
                            "pm_min_deg": 41.2,
                            "settle_ripple_mv": 0.0,
                        }
                    ],
                    "findings": [
                        {
                            "corner": "ff",
                            "temp_c": 85,
                            "metric": "pm_lo_deg",
                            "actual": 41.2,
                            "minimum": 45.0,
                            "maximum": None,
                        }
                    ],
                }
            },
        }
        metrics = mcp_server.summarize_metrics(report)
        self.assertEqual(metrics["pex_min_pm_deg"], 41.2)
        self.assertEqual(metrics["pex_max_dropout_mv"], 283.1)
        diags = mcp_server.extract_diagnostics(report)
        self.assertEqual(diags[0]["rule"], "pex.pm_lo_deg")
        self.assertIn("miller_side_um", diags[0]["repair_hint"])

    def test_osc_mcp_preset_and_summary(self):
        self.assertEqual(mcp_server.resolve_design("osc").name, "osc.toml")
        report = {
            "status": "fail",
            "files": {},
            "stages": {
                "pex": {
                    "status": "fail",
                    "temp_drift_ppm_per_c": {"tt": 1337.7, "ff": 1344.2, "ss": 1327.0},
                    "sweeps": [
                        {
                            "corner": "tt",
                            "temp_c": 27,
                            "freq_mhz": 7.0712,
                            "duty_pct": 50.15,
                            "period_spread_pct": 0.145,
                            "supply_sens_pct_per_v": 12.4,
                        }
                    ],
                    "findings": [
                        {
                            "corner": "tt",
                            "temp_c": 27,
                            "metric": "supply_sens_pct_per_v",
                            "actual": 12.4,
                            "minimum": 0.0,
                            "maximum": 10.0,
                        }
                    ],
                }
            },
        }
        metrics = mcp_server.summarize_metrics(report)
        self.assertEqual(metrics["pex_freq_tt_27_mhz"], 7.0712)
        self.assertEqual(metrics["pex_max_supply_sens_pct_per_v"], 12.4)
        self.assertEqual(metrics["pex_max_period_spread_pct"], 0.145)
        self.assertEqual(metrics["pex_temp_drift_ppm_per_c"]["tt"], 1337.7)
        diags = mcp_server.extract_diagnostics(report)
        self.assertEqual(diags[0]["rule"], "pex.supply_sens_pct_per_v")
        self.assertIn("headroom", diags[0]["repair_hint"].lower())

    def test_design_never_becomes_a_cli_option(self):
        seen = []
        server = mcp_server.SiliconMCPServer(runner=lambda cli: seen.append(cli) or {"status": "pass", "stages": {}})
        result = server.call_tool("silicon_check", {"design": "--fresh"})
        # Previously this ran `check --fresh --compact`: the default mirror, reported as design "--fresh".
        self.assertEqual(seen[0][:2], ["check", str(Path("--fresh").absolute())])
        self.assertNotIn("--fresh", seen[0])
        self.assertEqual(result["design"], str(Path("--fresh").absolute()))
        server.call_tool("silicon_drc", {"design": "mirror.toml"})
        self.assertEqual(seen[1][1], str(mcp_server.ROOT / "mirror.toml"))

    def test_malformed_and_batched_messages_keep_serving(self):
        server = mcp_server.SiliconMCPServer(runner=lambda cli: {"status": "pass", "stages": {}})
        ping = {"jsonrpc": "2.0", "id": 1, "method": "ping"}
        responses = self._send(
            server,
            [
                5,
                [],
                [ping, {"jsonrpc": "2.0", "method": "notifications/initialized"}, {"jsonrpc": "2.0", "id": 2, "method": "ping"}],
                {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": ["silicon_check"]},
                {"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "silicon_check", "arguments": "x"}},
                ping,
            ],
        )
        self.assertEqual([r["error"]["code"] for r in responses[:2]], [-32600, -32600])
        self.assertEqual([r["id"] for r in responses[2]], [1, 2])
        self.assertEqual([(r["id"], r["error"]["code"]) for r in responses[3:5]], [(3, -32602), (4, -32602)])
        self.assertEqual(responses[5], {"jsonrpc": "2.0", "id": 1, "result": {}})

    def test_invalid_arguments_never_launch_default_design(self):
        seen = []
        server = mcp_server.SiliconMCPServer(runner=lambda cli: seen.append(cli) or {"status": "pass"})
        invalid = [[], False, None, {"design": []}, {"design": ""}, {"design": "osc", "fresh": "false"}]
        responses = self._send(server, [
            {"id": i, "method": "tools/call", "params": {"name": "silicon_check", "arguments": args}}
            for i, args in enumerate(invalid)
        ])
        self.assertEqual(seen, [])
        self.assertEqual([r["error"]["code"] for r in responses], [-32602] * len(invalid))

    def test_render_default_and_cli_error(self):
        server = mcp_server.SiliconMCPServer(runner=lambda cli: {"status": "error", "error": "EDA container failed"})
        result = server.call_tool("silicon_render_3d", {"out_dir": "out"})
        with self.subTest("default"):
            self.assertEqual(result["design"], str(mcp_server.ROOT / "shuttle.toml"))
        with self.subTest("error"):
            self.assertEqual(result["error"], "EDA container failed")

    def test_stdio_subprocess_and_error_codes(self):
        script = Path(__file__).resolve().parent / "mcp_server.py"
        payload = (
            json.dumps({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}) + "\n"
            + json.dumps({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}) + "\n"
            + json.dumps({"jsonrpc": "2.0", "id": 3, "method": "unknown/method"}) + "\n"
            + json.dumps({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "no_such_tool"}}) + "\n"
            + "{not-json\n"
            # Deeper than any Python's JSON decoder allows (3.14 bounds the C stack, not a 1000 recursion limit).
            + "[" * 1_000_000 + "]" * 1_000_000 + "\n"
            + '{"id":5,"method":"ping"}\n'
        )
        proc = subprocess.run(
            [sys.executable, "-B", str(script)],
            input=payload,
            text=True,
            capture_output=True,
            check=True,
        )
        lines = [json.loads(line) for line in proc.stdout.splitlines() if line.strip()]
        self.assertEqual(len(lines), 7)
        self.assertEqual(lines[0]["result"]["serverInfo"]["name"], "ink-silicon")
        self.assertEqual(len(lines[1]["result"]["tools"]), 7)
        self.assertEqual(lines[2]["error"]["code"], -32601)
        self.assertEqual(lines[3]["error"]["code"], -32602)
        self.assertEqual(lines[4]["error"]["code"], -32700)
        self.assertEqual(lines[5]["error"]["code"], -32700)
        self.assertEqual(lines[6]["result"], {})

    # Audit W7: diagnostics must not misreport unmeasured values, shared metric names, or shuttle corners.
    def test_unmeasured_findings_have_no_margin(self):
        findings = [
            {"corner": "tt", "temp_c": 27, "metric": "supply_ua", "actual": float("nan"), "minimum": 10, "maximum": 100},
            {"corner": "ff", "temp_c": 0, "metric": "standby_idd_ua", "actual": None, "minimum": 0.0, "maximum": 1.0},
            {"corner": "ss", "temp_c": 85, "metric": "startup_settle_us", "actual": None, "minimum": 0.0, "maximum": 10},
        ]
        report = {"status": "fail", "stages": {"pex": {"status": "fail", "findings": findings}}}
        nan, none, settle = mcp_server.extract_diagnostics(report)
        # A NaN used to report margin 0.0, as if it sat exactly on the limit.
        self.assertEqual([d["margin"] for d in (nan, none, settle)], [None, None, None])
        self.assertIn("could not be measured", nan["repair_hint"])
        self.assertIn("could not be measured", none["repair_hint"])
        self.assertIn("did not settle", settle["repair_hint"])

    def test_shared_metric_names_get_their_block_hint(self):
        def hint(design, metric, actual, maximum):
            finding = {"corner": "tt", "temp_c": 27, "metric": metric, "actual": actual, "minimum": 0, "maximum": maximum}
            report = {"design": design, "stages": {"pex": {"status": "fail", "findings": [finding]}}}
            (diag,) = mcp_server.extract_diagnostics(report)
            return diag["repair_hint"]

        # An LDO line-regulation failure used to be told to fix the bandgap.
        self.assertIn("LDO line regulation", hint("ldo", "line_reg_abs_mv_per_v", 5.2, 5.0))
        self.assertNotIn("Bandgap", hint("ldo", "line_reg_abs_mv_per_v", 5.2, 5.0))
        self.assertIn("Bandgap line regulation", hint("bandgap", "line_reg_abs_mv_per_v", 26.0, 25.0))
        self.assertIn("Oscillator output", hint("osc", "vol_max_v", 0.06, 0.05))
        self.assertIn("reset switches", hint("comparator", "vol_max_v", 0.06, 0.05))

    def test_shuttle_block_findings_name_corner_and_metric(self):
        finding = {"corner": "ss", "temp_c": 85, "metric": "tc_ppm_per_c", "actual": 52.5, "minimum": 0, "maximum": 50}
        report = {
            "design": "shuttle",
            "status": "fail",
            "stages": {
                "pex": {
                    "status": "fail",
                    "failed_blocks": ["ldo", "osc"],
                    "blocks": {
                        "ldo": {"status": "fail", "findings": [finding]},
                        "osc": {"status": "fail"},
                        "opamp": {"status": "pass", "findings": []},
                    },
                }
            },
        }
        ldo_diag, osc_diag = mcp_server.extract_diagnostics(report)
        # Previously one generic "block failed" entry per block, with no corner, metric or margin.
        self.assertEqual(
            {k: ldo_diag[k] for k in ("stage", "block", "corner", "temp_c", "metric", "margin")},
            {"stage": "pex.ldo", "block": "ldo", "corner": "ss", "temp_c": 85, "metric": "tc_ppm_per_c", "margin": -2.5},
        )
        self.assertIn("LDO output tempco", ldo_diag["repair_hint"])
        self.assertEqual((osc_diag["stage"], osc_diag["rule"]), ("pex.osc", "shuttle.osc"))

    def test_summary_never_labels_another_corner_tt_27(self):
        report = {"stages": {"pex": {"status": "pass", "sweeps": [
            {"corner": "ff", "temp_c": -40, "freq_mhz": 9.1, "supply_sens_pct_per_v": 1.0, "period_spread_pct": 0.1}
        ]}}}
        self.assertIsNone(mcp_server.summarize_metrics(report)["pex_freq_tt_27_mhz"])


class Offline(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        base = Path.home() / ".cache/ink-silicon"
        base.mkdir(exist_ok=True, parents=True)
        tmp = tempfile.TemporaryDirectory(dir=base)
        cls.addClassCleanup(tmp.cleanup)
        cls.cache = Path(tmp.name)

    def invoke(self, *args, expect="pass"):
        proc = subprocess.run(
            ["./ink-silicon", *args],
            text=True,
            capture_output=True,
            check=False,
            env=os.environ | {"SILICON_CACHE": str(self.cache)},
        )
        self.assertEqual(
            proc.returncode, {"pass": 0, "fail": 1, "error": 2}[expect], proc.stdout + proc.stderr
        )
        report = json.loads(proc.stdout)
        self.assertEqual(report["schema"], "silicon.v1")
        self.assertEqual(report["status"], expect)
        return report


class Mirror(Offline):
    def test_clean(self):
        stages = self.invoke("check")["stages"]
        self.assertEqual([stages[d]["count"] for d in ["magic_drc", "klayout_drc"]], [0, 0])
        self.assertTrue(stages["lvs"]["unique_match"])
        self.assertEqual(stages["lvs"]["capacitors"], 3)
        for name in ("schematic", "pex"):
            sweeps = stages[name]["sweeps"]
            self.assertEqual(len(sweeps), 9)
            self.assertTrue(all(s["samples"] == 10 and 19 < s["min_ua"] <= s["max_ua"] < 21 for s in sweeps))
            self.assertGreater(stages[name]["margin_ua"], 0)
        repeat = self.invoke("check")["stages"]
        self.assertTrue(all(s["cached"] for s in repeat.values() if s["status"] != "skipped"))

    def test_open(self):
        self.invoke("sim")
        stages = self.invoke("check", "--fault", "open", expect="fail")["stages"]
        self.assertTrue(stages["schematic"]["cached"])
        self.assertEqual(stages["lvs"]["nets"], [4, 3])
        self.assertEqual(
            stages["lvs"]["unmatched_nodes"],
            [{"net": "a_29580_500#", "at_um": [147.9, 2.5], "layer": "ndif"}],
        )
        self.assertEqual(stages["pex"]["status"], "skipped")
        self.assertTrue(self.invoke("lvs")["stages"]["lvs"]["unique_match"])

    def test_ratio(self):
        stages = self.invoke("check", "--fault", "ratio", expect="fail")["stages"]
        for stage in ("magic_drc", "klayout_drc", "lvs"):
            self.assertEqual(stages[stage]["status"], "pass")
        for stage in ("schematic", "pex"):
            self.assertEqual(stages[stage]["status"], "fail")
            sweeps = stages[stage]["sweeps"]
            self.assertTrue(all(s["margin_ua"] < 0 for s in sweeps))
            worst = min(sweeps, key=lambda s: s["margin_ua"])
            self.assertEqual((worst["corner"], worst["temp_c"], worst["worst_v"]), ("ss", 0, 0.6))
            self.assertAlmostEqual(worst["actual_ua"], 9.074555, places=5)
        self.assertGreater(self.invoke("check")["stages"]["pex"]["margin_ua"], 0)

    def test_spacing_and_view(self):
        report = self.invoke("view", "--fault", "spacing", expect="fail")
        stages = report["stages"]
        self.assertEqual(stages["magic_drc"]["count"], 4)
        self.assertEqual({f["rule"] for f in stages["magic_drc"]["findings"]}, {"met2.2"})
        (finding,) = stages["klayout_drc"]["findings"]
        self.assertEqual((finding["rule"], finding["net"], finding["margin_um"]), ("m2.2", None, -0.06))
        overlay = json.loads(Path(report["files"]["overlay"]).read_text())
        self.assertEqual(overlay["witnesses"][0]["geometry"]["a_mm"], [138.785, 3.75, 2.3661])
        clean = self.invoke("view")
        self.assertEqual(clean["stages"]["view"]["witnesses"], 0)
        view = clean["stages"]["view"]
        self.assertEqual((view["instances"], view["emitted_shapes"], view["flat_shapes"]), (3, 141, 229))
        for model in (report, clean):
            check = json.loads(subprocess.check_output(["ink", "check", model["files"]["ink"]]))
            self.assertTrue(check["ok"])
            self.assertEqual(check["warnings"], [])

    def test_stale_or_missing(self):
        clean = self.invoke("drc")["stages"]
        bad = self.invoke("drc", "--fault", "spacing", expect="fail")["stages"]
        magic = self.cache / clean["magic_drc"]["evidence"] / "magic.txt"
        xml = self.cache / clean["klayout_drc"]["evidence"] / "report.xml"
        previous = (magic.read_bytes(), xml.read_bytes())
        try:
            magic.unlink()
            xml.write_bytes((self.cache / bad["klayout_drc"]["evidence"] / "report.xml").read_bytes())
            stages = self.invoke("drc", expect="error")["stages"]
            for stage in ("magic_drc", "klayout_drc"):
                self.assertEqual(stages[stage]["status"], "error")
                self.assertIn("missing or stale", stages[stage]["error"])
        finally:
            magic.write_bytes(previous[0])
            xml.write_bytes(previous[1])


class Amplifier(Offline):
    def test_extracted_failure_drives_repair(self):
        # Replay the held-out draw. At 16 um only PEX detects the instability.
        folder = self.cache / "holdout"
        candidate = self.cache / "heldout.toml"
        candidate.write_text("""design = "opamp"
[layout]
miller_side_um = 11
stub_nm = 435
sink_vias_nm = [14850, 17850, 23850]
""")
        with patch.dict(os.environ, SILICON_CACHE=str(self.cache)):
            path = repair.trial(candidate, folder)
        initial = json.loads((folder / "0.json").read_text())["stages"]
        self.assertEqual(initial["lvs"]["unmatched_nodes"][0]["at_um"], [20.5, 11])
        self.assertEqual(initial["klayout_drc"]["findings"][0]["actual_um"], 0.065)
        middle = json.loads((folder / "1.json").read_text())["stages"]
        self.assertEqual(middle["schematic"]["status"], "pass")
        self.assertEqual(len(middle["pex"]["findings"]), 8)
        self.assertEqual(middle["pex"]["status"], "fail")
        final = json.loads(path.with_suffix(".json").read_text())["stages"]
        self.assertEqual(final["pex"]["status"], "pass")
        self.assertEqual(tomllib.loads(path.read_text())["layout"]["miller_side_um"], 24)

    def test_repair(self):
        folder = self.cache / "trial"
        with patch.dict(os.environ, SILICON_CACHE=str(self.cache)):
            path = repair.trial(Path("candidate.toml"), folder)
        self.assertEqual(tomllib.loads(path.read_text()), tomllib.loads(Path("opamp.toml").read_text()))
        initial = json.loads((folder / "0.json").read_text())["stages"]
        findings = initial["schematic"]["findings"]
        self.assertEqual(len(findings), 9)
        self.assertTrue(all(f["metric"] == "phase_margin_deg" and f["actual"] < 45 for f in findings))
        self.assertEqual(initial["magic_drc"]["count"], 4)
        (gap,) = initial["klayout_drc"]["findings"]
        self.assertEqual((gap["rule"], gap["actual_um"], gap["minimum_um"]), ("m2.2", 0.08, 0.14))
        self.assertEqual(initial["lvs"]["nets"], [10, 9])
        self.assertEqual(initial["lvs"]["unmatched_nodes"][0]["at_um"], [17.5, 11])
        self.assertEqual(initial["pex"]["status"], "skipped")
        middle = json.loads((folder / "1.json").read_text())["stages"]
        self.assertEqual(middle["lvs"]["status"], "pass")
        self.assertEqual(middle["pex"]["status"], "fail")

        final = json.loads(path.with_suffix(".json").read_text())["stages"]
        self.assertEqual([final[d]["count"] for d in ("magic_drc", "klayout_drc")], [0, 0])
        self.assertTrue(final["lvs"]["unique_match"])
        self.assertEqual(final["lvs"]["nets"], [9, 9])
        self.assertGreater(final["lvs"]["resistors"], 0)
        self.assertGreater(final["lvs"]["capacitors"], 0)
        for stage in ("schematic", "pex"):
            sweeps = final[stage]["sweeps"]
            self.assertEqual(
                [(s["corner"], s["temp_c"]) for s in sweeps],
                [(c, t) for c in ("tt", "ff", "ss") for t in (0, 27, 85)],
            )
            for s in sweeps:
                self.assertTrue(0.89 <= s["out_v"] <= 0.91 and 10 <= s["supply_ua"] <= 100)
                self.assertGreaterEqual(s["gain_db"], 60)
                self.assertGreaterEqual(s["ugb_hz"], 5e6)
                self.assertGreaterEqual(s["phase_margin_deg"], 45)
        self.assertAlmostEqual(final["pex"]["sweeps"][1]["phase_margin_deg"], 58.1921, places=3)

        for config, status, count in ((folder / "0.toml", "fail", 1), (path, "pass", 0)):
            view = self.invoke("view", config, expect=status)
            overlay = json.loads(Path(view["files"]["overlay"]).read_text())
            self.assertEqual(len(overlay["witnesses"]), count)
            if count:
                self.assertEqual(overlay["witnesses"][0]["geometry"]["a_mm"], [*gap["bbox_um"][:2], 2.3661])
            model = Path(view["files"]["ink"])
            self.assertIn("-mimcap", model.read_text())
            check = json.loads(subprocess.check_output(["ink", "check", model]))
            self.assertTrue(check["ok"])
            self.assertEqual(check["warnings"], [])


class Bandgap(Offline):
    def test_clean_bandgap(self):
        stages = self.invoke("check", "bandgap.toml")["stages"]
        self.assertEqual([stages[d]["count"] for d in ("magic_drc", "klayout_drc")], [0, 0])
        self.assertTrue(stages["lvs"]["unique_match"])
        self.assertEqual(stages["lvs"]["nets"], [12, 12])
        self.assertGreater(stages["lvs"]["resistors"], 0)
        self.assertGreater(stages["lvs"]["capacitors"], 0)
        for stage in ("schematic", "pex"):
            sweeps = stages[stage]["sweeps"]
            self.assertEqual(
                [(s["corner"], s["temp_c"]) for s in sweeps],
                [(c, t) for c in ("tt", "ff", "ss") for t in (-40, 27, 85)],
            )
            for s in sweeps:
                self.assertTrue(1.15 <= s["vref_v"] <= 1.28)
                self.assertLess(s["tc_ppm_per_c"], 50.0)
                self.assertLess(s["line_reg_abs_mv_per_v"], 25.0)
                self.assertTrue(5.0 <= s["iq_ua"] <= 50.0)
                self.assertLess(s["startup_err_mv"], 1.0)
                self.assertLess(s["startup_ripple_mv"], 0.2)
                self.assertLess(s["startup_settle_us"], 10.0)
                self.assertLess(s["startup_peak_v"], 1.40)
        self.assertAlmostEqual(stages["pex"]["sweeps"][1]["vref_mv"], 1214.238, places=2)
        self.assertLess(stages["pex"]["tempco_ppm_per_c"]["tt"], 30.0)

        view = self.invoke("view", "bandgap.toml")
        self.assertEqual(view["stages"]["view"]["witnesses"], 0)
        model = Path(view["files"]["ink"])
        self.assertIn("-mimcap", model.read_text())
        check = json.loads(subprocess.check_output(["ink", "check", model]))
        self.assertTrue(check["ok"])
        self.assertEqual(check["warnings"], [])


class Comparator(Offline):
    def test_clean_comparator(self):
        stages = self.invoke("check", "comparator.toml")["stages"]
        self.assertEqual([stages[d]["count"] for d in ("magic_drc", "klayout_drc")], [0, 0])
        self.assertTrue(stages["lvs"]["unique_match"])
        self.assertEqual(stages["lvs"]["nets"], [12, 12])
        self.assertGreater(stages["lvs"]["resistors"], 0)
        self.assertGreater(stages["lvs"]["capacitors"], 0)
        for stage in ("schematic", "pex"):
            sweeps = stages[stage]["sweeps"]
            self.assertEqual(
                [(s["corner"], s["temp_c"]) for s in sweeps],
                [(c, t) for c in ("tt", "ff", "ss") for t in (-40, 27, 85)],
            )
            for s in sweeps:
                self.assertLess(s["td_max_ps"], 1000.0)
                self.assertGreaterEqual(s["voh_min_v"], 1.75)
                self.assertLessEqual(s["vol_max_v"], 0.05)
                self.assertLessEqual(s["v_reset_max_v"], 0.05)
                self.assertLess(s["offset_abs_mv"], 2.0)
                self.assertLess(s["kickback_cm_mv"], 150.0)

        view = self.invoke("view", "comparator.toml")
        self.assertEqual(view["stages"]["view"]["witnesses"], 0)
        check = json.loads(subprocess.check_output(["ink", "check", view["files"]["ink"]]))
        self.assertTrue(check["ok"])
        self.assertEqual(check["warnings"], [])


class SarAdc(Offline):
    def test_clean_sar_adc(self):
        stages = self.invoke("check", "sar_adc.toml")["stages"]
        self.assertEqual([stages[d]["count"] for d in ("magic_drc", "klayout_drc")], [0, 0])
        self.assertTrue(stages["lvs"]["unique_match"])
        self.assertEqual(stages["lvs"]["nets"], [228, 228])
        self.assertGreater(stages["lvs"]["resistors"], 0)
        self.assertGreater(stages["lvs"]["capacitors"], 0)
        for stage in ("schematic", "pex"):
            self.assertEqual(stages[stage]["status"], "pass")
            h = stages[stage]["headline"]
            self.assertEqual(h["missing_codes"], 0)
            self.assertLessEqual(h["inl_max_abs_lsb"], 0.75)
            self.assertLessEqual(h["dnl_max_abs_lsb"], 0.75)
            self.assertGreaterEqual(h["enob_bits"], 5.2)
            self.assertGreaterEqual(h["sndr_db"], 33.0)
            self.assertLessEqual(h["conversion_time_ns"], 850.0)
            self.assertLessEqual(h["standby_idd_ua"], 1.0)
            self.assertLessEqual(h["corner_max_code_err"], 1)
            self.assertEqual([c["corner"] for c in stages[stage]["corners"]], ["tt", "ff", "ss"])
            self.assertGreaterEqual(stages[stage]["corners"][0]["exact_matches"], 12)

        view = self.invoke("view", "sar_adc.toml")
        self.assertEqual(view["stages"]["view"]["witnesses"], 0)
        model = Path(view["files"]["ink"])
        self.assertIn("-mimcap", model.read_text())
        check = json.loads(subprocess.check_output(["ink", "check", model]))
        self.assertTrue(check["ok"])
        self.assertEqual(check["warnings"], [])


class Ldo(Offline):
    def test_clean_ldo(self):
        stages = self.invoke("check", "ldo.toml")["stages"]
        self.assertEqual([stages[d]["count"] for d in ("magic_drc", "klayout_drc")], [0, 0])
        self.assertTrue(stages["lvs"]["unique_match"])
        self.assertEqual(stages["lvs"]["nets"], [21, 21])
        self.assertGreater(stages["lvs"]["resistors"], 1000)
        self.assertGreater(stages["lvs"]["capacitors"], 200)
        for stage in ("schematic", "pex"):
            self.assertEqual(stages[stage]["status"], "pass")
            sweeps = stages[stage]["sweeps"]
            self.assertEqual(
                [(s["corner"], s["temp_c"]) for s in sweeps],
                [(c, t) for c in ("tt", "ff", "ss") for t in (-40, 27, 85)],
            )
            for s in sweeps:
                self.assertTrue(1.185 <= s["vout_v"] <= 1.215)
                self.assertLessEqual(s["vout_err_mv"], 5.0)
                self.assertTrue(10.0 <= s["iq_ua"] <= 60.0)
                self.assertLessEqual(s["line_reg_abs_mv_per_v"], 5.0)
                self.assertLessEqual(s["load_reg_abs_mv"], 5.0)
                self.assertLessEqual(s["dropout_mv"], 415.0)
                self.assertGreaterEqual(s["gain_lo_db"], 60.0)
                self.assertGreaterEqual(s["gain_hi_db"], 60.0)
                self.assertGreaterEqual(s["pm_lo_deg"], 45.0)
                self.assertGreaterEqual(s["pm_hi_deg"], 45.0)
                self.assertLessEqual(s["settle_ripple_mv"], 1.0)
                self.assertLessEqual(s["settle_err_mv"], 2.0)
                self.assertLessEqual(s["startup_err_mv"], 2.0)
        self.assertAlmostEqual(stages["pex"]["sweeps"][1]["vout_mv"], 1200.461, places=1)
        self.assertGreaterEqual(min(s["pm_min_deg"] for s in stages["pex"]["sweeps"]), 55.0)

        view = self.invoke("view", "ldo.toml")
        self.assertEqual(view["stages"]["view"]["witnesses"], 0)
        model = Path(view["files"]["ink"])
        self.assertIn("-mimcap", model.read_text())
        check = json.loads(subprocess.check_output(["ink", "check", model]))
        self.assertTrue(check["ok"])
        self.assertEqual(check["warnings"], [])


class Osc(Offline):
    def test_clean_osc(self):
        stages = self.invoke("check", "osc.toml")["stages"]
        self.assertEqual([stages[d]["count"] for d in ("magic_drc", "klayout_drc")], [0, 0])
        self.assertTrue(stages["lvs"]["unique_match"])
        self.assertEqual(stages["lvs"]["nets"], [30, 30])
        self.assertGreater(stages["lvs"]["resistors"], 500)
        self.assertGreater(stages["lvs"]["capacitors"], 200)
        for stage in ("schematic", "pex"):
            self.assertEqual(stages[stage]["status"], "pass")
            sweeps = stages[stage]["sweeps"]
            self.assertEqual(
                [(s["corner"], s["temp_c"]) for s in sweeps],
                [(c, t) for c in ("tt", "ff", "ss") for t in (-40, 27, 85)],
            )
            for s in sweeps:
                self.assertTrue(5.0 <= s["freq_mhz"] <= 12.0)
                self.assertTrue(45.0 <= s["duty_pct"] <= 55.0)
                self.assertLessEqual(s["period_spread_pct"], 0.5)
                self.assertLessEqual(s["startup_ns"], 500.0)
                self.assertGreaterEqual(s["voh_min_v"], 1.75)
                self.assertLessEqual(s["vol_max_v"], 0.05)
                self.assertLessEqual(s["supply_sens_pct_per_v"], 10.0)
                self.assertTrue(20.0 <= s["idd_active_ua"] <= 200.0)
                self.assertLessEqual(s["idd_standby_ua"], 1.0)
                self.assertLessEqual(abs(s["vout_standby_v"]), 0.05)
            self.assertTrue(all(v <= 1500.0 for v in stages[stage]["temp_drift_ppm_per_c"].values()))
        # Process stability across TT/FF/SS at 27 C within +/-3%
        f27 = {s["corner"]: s["freq_mhz"] for s in stages["pex"]["sweeps"] if s["temp_c"] == 27}
        self.assertLess(abs(f27["ff"] - f27["tt"]) / f27["tt"], 0.03)
        self.assertLess(abs(f27["ss"] - f27["tt"]) / f27["tt"], 0.03)

        view = self.invoke("view", "osc.toml")
        self.assertEqual(view["stages"]["view"]["witnesses"], 0)
        model = Path(view["files"]["ink"])
        self.assertIn("-mimcap", model.read_text())
        check = json.loads(subprocess.check_output(["ink", "check", model]))
        self.assertTrue(check["ok"])
        self.assertEqual(check["warnings"], [])


class Shuttle(Offline):
    def test_precheck(self):
        stages = self.invoke("check", "shuttle.toml")["stages"]
        self.assertEqual(stages["layout"]["bbox_dbu"], [0, 0, 334880, 225760])
        self.assertEqual(stages["layout"]["template"], "tt_analog_2x2")
        self.assertEqual([stages[d]["count"] for d in ("magic_drc", "klayout_drc")], [0, 0])
        self.assertTrue(stages["lvs"]["unique_match"])
        self.assertEqual(stages["lvs"]["nets"], [313, 313])
        self.assertEqual(stages["pex"]["status"], "pass")
        self.assertEqual(stages["pex"]["failed_blocks"], [])
        blocks = stages["pex"]["blocks"]
        self.assertEqual(set(blocks.keys()), {"bandgap", "ldo", "opamp", "comparator", "sar_adc", "osc", "uio"})
        self.assertLess(blocks["bandgap"]["tempco_ppm_per_c"]["tt"], 30.0)
        self.assertEqual(blocks["ldo"]["status"], "pass")
        self.assertLess(blocks["ldo"]["tempco_ppm_per_c"]["tt"], 30.0)
        self.assertTrue(
            all(
                1.15 <= s["vout_v"] <= 1.28
                and s["track_err_mv"] <= 1.0
                and s["load_reg_abs_mv"] <= 1.0
                and s["pm_min_deg"] >= 55.0
                and s["settle_ripple_mv"] <= 0.1
                and s["startup_err_mv"] <= 0.5
                for s in blocks["ldo"]["sweeps"]
            )
        )
        self.assertTrue(
            all(
                s["gain_db"] >= 60 and s["phase_margin_deg"] >= 45 and 10 <= s["supply_ua"] <= 100
                for s in blocks["opamp"]["sweeps"]
            )
        )
        self.assertEqual(blocks["comparator"]["status"], "pass")
        self.assertTrue(
            all(
                s["td_max_ps"] < 1000.0
                and s["offset_abs_mv"] < 2.0
                and s["voh_min_v"] >= 1.75
                and s["vol_max_v"] <= 0.05
                for s in blocks["comparator"]["sweeps"]
            )
        )
        self.assertEqual(blocks["sar_adc"]["status"], "pass")
        self.assertEqual(blocks["sar_adc"]["corners"][0]["exact_matches"], 16)
        self.assertTrue(all(c["max_code_err"] <= 1 for c in blocks["sar_adc"]["corners"]))
        self.assertEqual(blocks["osc"]["status"], "pass")
        self.assertTrue(
            all(
                5.0 <= s["freq_mhz"] <= 12.0
                and 45.0 <= s["duty_pct"] <= 55.0
                and s["period_spread_pct"] <= 1.0
                and s["supply_sens_pct_per_v"] <= 10.0
                and 20.0 <= s["idd_osc_ua"] <= 200.0
                and abs(s["vout_standby_v"]) <= 0.05
                for s in blocks["osc"]["sweeps"]
            )
        )
        self.assertTrue(all(v <= 1500.0 for v in blocks["osc"]["temp_drift_ppm_per_c"].values()))
        self.assertEqual(blocks["uio"]["status"], "pass")
        self.assertEqual(len(blocks["uio"]["sweeps"]), 9)
        self.assertTrue(
            all(
                s["oe_out_min_v"] >= 1.75
                and abs(s["tie_low_max_v"]) <= 0.05
                and s["pad_mismatch_pct"] <= 1.0
                and s["pad_voh_min_v"] >= 1.75
                and abs(s["pad_vol_max_v"]) <= 0.05
                and s["pad_osc_edges"] >= 6
                and s["contention_max_ua"] <= 1.0
                for s in blocks["uio"]["sweeps"]
            )
        )
        result = stages["precheck"]
        self.assertEqual(len(result["checks"]), 19)
        self.assertEqual(result["failed"], 0)
        self.assertTrue(all(check["status"] == "pass" for check in result["checks"].values()))

        # Bare `ink silicon precheck` defaults to shuttle.toml and passes 19/19.
        pre = self.invoke("precheck")["stages"]["precheck"]
        self.assertEqual(pre["failed"], 0)
        self.assertTrue(pre["cached"])

        view = self.invoke("view", "shuttle.toml")
        self.assertEqual(view["stages"]["view"]["witnesses"], 0)
        check = json.loads(subprocess.check_output(["ink", "check", view["files"]["ink"]]))
        self.assertTrue(check["ok"])
        self.assertEqual(check["warnings"], [])


class MCPIntegration(Offline):
    def test_live_agent_loop(self):
        with patch.dict(os.environ, SILICON_CACHE=str(self.cache)):
            server = mcp_server.SiliconMCPServer()
            # 1. Agent detects spacing fault with exact rule, coordinates, margin, and hint
            bad = server.handle_request(
                {
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": {"name": "silicon_drc", "arguments": {"design": "mirror", "fault": "spacing"}},
                }
            )["result"]["structuredContent"]
            self.assertEqual(bad["status"], "fail")
            kl = next(d for d in bad["diagnostics"] if d["stage"] == "klayout_drc")
            self.assertEqual((kl["rule"], kl["margin_um"]), ("m2.2", -0.06))
            # 2. Agent verifies clean mirror DRC + LVS + comparator full check
            clean = server.handle_request(
                {
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": {"name": "silicon_lvs", "arguments": {"design": "mirror"}},
                }
            )["result"]["structuredContent"]
            self.assertEqual(clean["status"], "pass")
            self.assertTrue(clean["metrics"]["lvs_unique_match"])
            cmp_res = server.handle_request(
                {
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": {"name": "silicon_check", "arguments": {"design": "comparator"}},
                }
            )["result"]["structuredContent"]
            self.assertEqual(cmp_res["status"], "pass")
            self.assertLess(cmp_res["metrics"]["pex_worst_td_ps"], 1000.0)
            # 3. Agent lists blocks and checks the SKY130A LDO macro
            blocks_res = server.handle_request(
                {
                    "jsonrpc": "2.0",
                    "id": 4,
                    "method": "tools/call",
                    "params": {"name": "silicon_list_blocks", "arguments": {}},
                }
            )["result"]["structuredContent"]
            self.assertEqual(blocks_res["status"], "pass")
            self.assertIn("ldo", [b["name"] for b in blocks_res["blocks"]])
            self.assertIn("osc", [b["name"] for b in blocks_res["blocks"]])
            ldo_res = server.handle_request(
                {
                    "jsonrpc": "2.0",
                    "id": 5,
                    "method": "tools/call",
                    "params": {"name": "silicon_check", "arguments": {"design": "ldo"}},
                }
            )["result"]["structuredContent"]
            self.assertEqual(ldo_res["status"], "pass")
            self.assertGreaterEqual(ldo_res["metrics"]["pex_min_pm_deg"], 55.0)
            self.assertLess(ldo_res["metrics"]["pex_max_vout_err_mv"], 2.0)
            osc_res = server.handle_request(
                {
                    "jsonrpc": "2.0",
                    "id": 6,
                    "method": "tools/call",
                    "params": {"name": "silicon_check", "arguments": {"design": "osc"}},
                }
            )["result"]["structuredContent"]
            self.assertEqual(osc_res["status"], "pass")
            self.assertTrue(5.0 <= osc_res["metrics"]["pex_freq_tt_27_mhz"] <= 12.0)
            self.assertLessEqual(osc_res["metrics"]["pex_max_supply_sens_pct_per_v"], 10.0)


if __name__ == "__main__":
    unittest.main()
