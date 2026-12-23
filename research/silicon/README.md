# Silicon

> **Public alpha: experimental.** This is a research experiment, not part of
> ink's stable surface. It is not available on Ink Cloud or the hosted Ink
> MCP server, and it is not bundled in the default `ink` binary: you load it
> as a plugin from this folder. Run it locally with Docker on Linux (x86_64
> or arm64) or macOS (Apple Silicon). Its commands, report format and file
> formats may change between releases. Nothing here has been fabricated.
> The Tiny Tapeout tile passes the upstream precheck, and foundry signoff
> is out of scope (see [Limits](#limits)).

SKY130A analog and mixed-signal macros with independent SPICE and Magic
sources, offline verification with bounded parallel multi-corner KLU
RC-PEX execution, 3D GDS inspection in Ink, a stdio MCP server
(`mcp_server.py`), and a Tiny Tapeout 2x2 mixed-signal
test chip (`tt_um_miracleworks_analog`) integrating all six verified
macros — **Kuijk Bandgap Reference + Bandgap-Fed Cap-Less Folded-Cascode
LDO PMU + Bandgap-Biased Ping-Pong RC Relaxation Oscillator + Two-Stage
Miller Op-Amp + Standalone StrongARM Clocked Comparator + 6-Bit 1.25 MSPS
Charge-Redistribution SAR ADC** — and passing **19 of 19** upstream Tiny
Tapeout prechecks. All macros are verified before and after Magic RC
extraction (`extresist`).

## Run

Install Python 3.11 or later and the Docker CLI.

- **Linux (x86_64 or arm64)** — Start Docker Engine and make sure your
  user can run `docker info`.
- **macOS (Apple Silicon)** — Start Docker Desktop, OrbStack or Colima
  (`colima start`). Use native arm64 Python and an arm64 Linux VM. Keep
  the checkout and cache in folders shared with Docker, such as your home
  directory. Check that `docker info` can reach the server.

From this directory, pull the pinned image once and run the current mirror
check. Docker selects the native build from the same digest on both platforms.
If you set `DOCKER_DEFAULT_PLATFORM` for other projects, unset it before
pulling. The amd64 image occupies about 17 GB on disk.

```sh
docker pull hpretl/iic-osic-tools@sha256:2a21dd4f866df8b10a2ec1754348306339087e0315be6b7915a699a2aa869c19
./ink-silicon check
```

The tools run offline with your user and group IDs. A successful check
returns JSON with `"status": "pass"`. To run the other designs through
Ink, load this folder as a plugin. Only the shuttle, precheck and full
integration suite need the additional Tiny Tapeout checkout.

```sh
# Once for shuttle layout, precheck, and the full integration suite
# (or clone anywhere and set SILICON_TT to that path)
git clone https://github.com/TinyTapeout/tt-support-tools.git "$HOME/.cache/ink-silicon/tt"
export INK_PLUGINS="$PWD"
ink silicon check bandgap.toml
ink silicon check comparator.toml
ink silicon check sar_adc.toml
ink silicon check ldo.toml
ink silicon check osc.toml
ink silicon check shuttle.toml
ink silicon precheck
ink silicon check opamp.toml
ink silicon check
ink silicon view osc.toml --out "$HOME/.cache/ink-silicon/osc"
ink silicon view ldo.toml --out "$HOME/.cache/ink-silicon/ldo"
ink silicon view sar_adc.toml --out "$HOME/.cache/ink-silicon/sar_adc"
ink silicon view shuttle.toml --out "$HOME/.cache/ink-silicon/shuttle"
python3 -B mcp_server.py
python3 -B test_silicon.py -v
```

The same commands work directly through `./ink-silicon` without the Ink
runtime. The integration tests use Ink to load the generated models.

| Action | Work |
| --- | --- |
| sim | Schematic DC/AC/transient corner matrix (mirror, opamp, bandgap, comparator, sar_adc, ldo, osc) |
| drc | Generate GDS and check it in Magic and KLayout |
| lvs | Generate GDS, extract it in Magic and compare with Netgen |
| check | Full verification (schematic, layout, DRC, LVS, extracted PEX; shuttle also runs 19-check precheck) |
| gds | Export the selected macro GDS |
| view | Run DRC and export stack.ink and overlay.json, even for the spacing failure |
| precheck | Run unmodified upstream Tiny Tapeout precheck on `shuttle.toml` (`tt_um_miracleworks_analog`) |
| view --input FILE.gds | Convert another SKY130 GDS without macro-specific verification |

Pass an optional TOML file after the action. The default is `shuttle.toml`
for `precheck` and `mirror.toml` for all other actions.
The independent reference fixes device dimensions and connectivity. Run
`check` before relying on exports. The action's scope is explicit in
the silicon.v1 JSON. Exit 0 means pass, 1 means a measured failure, 2
means an error. Unrequested or blocked stages say skipped. Each mirror sweep
reports the sample farthest from the target, the minimum and maximum,
and the remaining signed headroom in µA. A negative margin fails.
Every block judges its fixed limits on the raw simulated value and rounds
only the reported number, so a value just past a limit fails even when it
rounds onto it. A simulator trace with a NaN, a short row, time running
backwards, or a node more than 0.2 V outside its rails is an error, never
a measurement, and so is a non-finite number in any stage result.
Unknown net associations stay null. GDS uses integer 1 nm database units.

The evidence directory is the reported cache root joined with a stage's
evidence key. It contains the original reports and logs. The default root
is ~/.cache/ink-silicon/stages, overridable with SILICON_CACHE. The
Tiny Tapeout checkout defaults to ~/.cache/ink-silicon/tt, overridable
with SILICON_TT. Keys include
the immutable image, CPU architecture, PDK, tool versions, relevant sources, parameters
and stage inputs. Layout-only edits reuse the schematic. A missing or
changed file invalidates the answer with an error. Use `--fresh` to run
again in new directories and replace those entries. Independent PVT corner
and transient jobs execute concurrently via bounded `ThreadPoolExecutor`
workers in isolated per-job temp directories. The default is
`max(1, min(24, 3*cpus//4))`. Set `SILICON_WORKERS` to a positive integer
to override it. The pool never exceeds the job count.
Each job uses `OMP_NUM_THREADS=1` and the KLU
direct sparse solver, preserving deterministic ordered output and
bit-identical signoff metrics vs sequential (`SILICON_WORKERS=1`) runs.

## Bandgap-biased ping-pong RC relaxation oscillator

The 151.92 × 63.315 µm (`[1.0, 1.885]` to `[152.92, 65.2]` µm) SKY130A
bandgap-biased ping-pong RC relaxation oscillator (`osc.toml`, `osc.spice`,
`osc.tcl`, `osc.py`) generates a ~**7.1 MHz** rail-to-rail 50% duty-cycle
clock directly from a **1.218 V** bandgap reference (`VREF`, high-Z gate
input with 0 pA DC load) across `VDD = 1.62..1.98 V` and `-40..85 °C`:

* **Bandgap-referenced V-to-I core:** Common-centroid `A-B-A` triple
  `sky130_fd_pr__res_xhigh_po_1p41` (`l = 20 µm`) voltage-to-current
  divider (`VBUF = VREF`, `VMID = VREF/3 ≈ 0.406 V` for ample `1.62 V`
  `SS -40 °C` headroom), self-biased NMOS-input error OTA with `12 × 12 µm`
  SKY130 MIM Miller compensation (`VGP <-> VBUF`), EN-gated startup, and
  6:3 unit-matched `L = 1 µm, W = 8 µm` PMOS current mirrors (`I_chg = I_ref/2`).
* **Ping-pong MIM ramp caps & dual continuous-time comparators:** Twin
  matched `22 × 22 µm` `sky130_fd_pr__cap_mim_m3_1` ramp capacitors (`Xca`,
  `Xcb`) alternately charged by `I_chg` and discharged to `VGND`, sensed by
  two symmetric 4×-tail PMOS-input comparators against `VMID` so first-order
  `VREF` and `VDD` cancel (`f_osc ≈ 1 / (2·(2·R_u·C_mim + t_d))`).
* **Deadlock-free NAND SR latch & zero-stub routing:** EN-gated 2-NAND SR
  latch (`CMAB=CMBB=0 => Q=QB=1` self-recovers during startup; `EN=0` forces
  `OUT=0` with `< 0.25 µA` standby), 2-stage CMOS output buffer, and an
  exact-span trimmed 26-track M2 bus eliminating dead parasitic stubs.

Magic full DRC and KLayout FEOL, BEOL, and off-grid reported **0** errors.
Netgen matched all **30** nets and **60** merged devices (83 physical
devices) uniquely with zero property errors. Magic `extresist` extracted
**807** parasitic resistors and **573** parasitic capacitors in addition to
the three MIM capacitors. Across TT/FF/SS at 27 °C, extracted frequency
varies by only **±1.3%** (`7.071 / 7.162 / 6.975 MHz`).

Each pair below is **schematic / extracted RC** across TT/FF/SS and
`-40/27/85 °C`. Supply sensitivity sweeps `VDD = 1.62..1.98 V` (`±10%`).

| Process | °C | Freq (MHz) | Duty (%) | Spread (%) | Supply Sens (%/V) | Startup (ns) | Idd (µA) | Standby (nA) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| TT | -40 | 7.4293 / 6.4371 | 50.05 / 50.13 | 0.0287 / 0.1968 | 0.90 / 2.72 | 39.2 / 81.4 | 51.64 / 53.52 | 0.09 / 0.08 |
| TT | 27 | 8.1950 / 7.0712 | 50.06 / 50.15 | 0.0144 / 0.1454 | 2.19 / 0.46 | 43.4 / 87.0 | 57.30 / 59.29 | 1.18 / 1.18 |
| TT | 85 | 8.8397 / 7.6195 | 50.07 / 50.18 | 0.0132 / 0.1729 | 2.71 / 1.01 | 45.7 / 89.2 | 62.09 / 64.35 | 27.14 / 27.26 |
| FF | -40 | 7.4870 / 6.5287 | 50.03 / 50.03 | 0.0184 / 0.1923 | 1.63 / 0.93 | 34.2 / 68.1 | 52.00 / 53.92 | 0.32 / 0.31 |
| FF | 27 | 8.2565 / 7.1617 | 50.04 / 50.09 | 0.0227 / 0.2214 | 2.44 / 1.05 | 37.5 / 72.4 | 57.72 / 59.87 | 17.83 / 17.83 |
| FF | 85 | 8.9053 / 7.7159 | 50.05 / 50.15 | 0.0084 / 0.2864 | 2.85 / 1.79 | 39.3 / 74.1 | 62.82 / 65.30 | 208.18 / 208.25 |
| SS | -40 | 7.3658 / 6.3464 | 50.06 / 50.19 | 0.0085 / 0.1532 | 0.48 / 6.72 | 46.2 / 99.2 | 51.29 / 53.16 | 0.08 / 0.08 |
| SS | 27 | 8.1276 / 6.9753 | 50.08 / 50.21 | 0.0148 / 0.2050 | 1.98 / 0.41 | 52.0 / 107.6 | 57.00 / 59.05 | 0.09 / 0.09 |
| SS | 85 | 8.7670 / 7.5166 | 50.08 / 50.27 | 0.0148 / 0.1041 | 2.53 / 0.68 | 55.2 / 111.3 | 61.72 / 64.04 | 1.09 / 1.21 |

## Bandgap-referenced LDO voltage regulator

The 145.0 × 66.7 µm (`[1.0, 1.5]` to `[146.0, 68.2]` µm) SKY130A
bandgap-referenced cap-less folded-cascode LDO voltage regulator
(`ldo.toml`, `ldo.spice`, `ldo.tcl`, `ldo.py`) regulates a crisp
**1.200 V** output (`VOUT`) from a **1.8 V** nominal supply (`1.62..1.98 V`)
across **10 µA to 5 mA** load current (`500×` load range) with a 100 pF
on-chip capacitive load and a Kelvin remote sense pin (`VSENSE`):

* **Self-biased beta-multiplier + wide-swing cascode biases:** 1:4
  unit-matched NMOS (`L = 2 µm, W = 4 µm`, common-centroid `B-B-A-B-B`)
  with one `sky130_fd_pr__res_xhigh_po_1p41` (`l = 20 µm`) bias resistor
  generating `~2.5 µA`, plus a four-transistor startup circuit that turns
  off once `VNBIAS > Vth_n`.
* **NMOS-input folded-cascode error amplifier:** Common-centroid `A-B-B-A`
  NMOS differential pair (`VREF = 0.800 V` vs `VFB`) folded into PMOS
  current sources and wide-swing NMOS/PMOS cascodes, delivering 91–97 dB
  open-loop DC gain at light load and 69–74 dB at full load with full
  rail-to-rail `VGATE` swing.
* **40-finger interdigitated PMOS pass device:** Two stacked 20-finger
  shared-diffusion PMOS banks (`L = 0.4 µm, W = 10 µm`, total `W = 400 µm`)
  enclosed in a continuous N-well (`VDD`) guard ring with central well tap
  and an outer P-sub (`VGND`) isolation guard ring, fed by wide low-IR M3
  `VDD` and `VOUT` power trunks.
* **Matched 1:2 poly feedback divider & compensation:** Three matched
  `sky130_fd_pr__res_xhigh_po_1p41` (`l = 20 µm`) units in common-centroid
  `B-A-B` order (`VOUT = 1.5 × VREF = 1.200 V`), plus two parallel
  `l = 20 µm` poly nulling resistors (`Rz ≈ 14.3 kΩ`) in series with dual
  `32 × 32 µm` SKY130 MIM compensation capacitors (`Cm ≈ 4.1 pF`) placing an
  LHP zero for unconditional stability across light and full load.

Magic full DRC and KLayout FEOL, BEOL, and off-grid reported **0** errors.
Netgen matched all **21** nets and **29** merged devices (78 physical
devices including all 40 pass fingers) uniquely with zero property errors.
Magic `extresist` extracted **2,608** parasitic resistors and **892**
parasitic capacitors in addition to the dual MIM capacitors.

Each pair below is **schematic / extracted RC** across TT/FF/SS and
`-40/27/85 °C`. Line regulation sweeps `VDD = 1.65..1.95 V` at `1 mA`.
Load regulation sweeps `10 µA..5 mA` at `VDD = 1.8 V`. Dropout is
measured at `5 mA` (2% droop). Phase margin is measured via Kelvin
`VSENSE` loop break at both `10 µA` light load and `5 mA` full load.
Load-step transient switches `10 µA -> 5 mA -> 10 µA` (`1 µs` edges,
`100 pF` load) with `0.000 mV` settled tail ripple and `<= 0.008 mV`
power-up startup error across all 9 corners.

| Process | °C | Vout (mV) | Iq (µA) | Line Reg (mV/V) | Load Reg (mV) | Dropout (mV) | PM 10µA / 5mA (°) | Und / Ov (mV) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| TT | -40 | 1200.081 / 1200.360 | 23.49 / 23.39 | +0.829 / +0.838 | -0.333 / -0.380 | 330.7 / 365.8 | 67.3/96.8 · 66.7/96.1 | 216.2 / 295.6 |
| TT | 27 | 1200.155 / 1200.461 | 28.92 / 28.79 | +0.580 / +0.582 | -0.283 / -0.318 | 293.9 / 333.0 | 61.0/97.0 · 60.4/96.2 | 224.2 / 302.7 |
| TT | 85 | 1200.208 / 1200.529 | 34.28 / 34.12 | +0.478 / +0.479 | -0.271 / -0.303 | 272.4 / 314.3 | 57.8/97.0 · 57.3/96.1 | 228.5 / 303.2 |
| FF | -40 | 1200.140 / 1200.419 | 23.75 / 23.65 | +0.957 / +0.966 | -0.372 / -0.421 | 292.2 / 328.5 | 67.1/97.1 · 66.6/96.3 | 206.2 / 280.0 |
| FF | 27 | 1200.222 / 1200.528 | 29.14 / 29.01 | +0.670 / +0.669 | -0.319 / -0.355 | 258.8 / 299.2 | 60.5/97.2 · 59.8/96.4 | 218.6 / 289.7 |
| FF | 85 | 1200.285 / 1200.606 | 34.46 / 34.29 | +0.551 / +0.551 | -0.308 / -0.340 | 239.8 / 283.1 | 56.6/97.2 · 56.1/96.3 | 226.6 / 293.6 |
| SS | -40 | 1200.034 / 1200.313 | 23.29 / 23.19 | +0.725 / +0.735 | -0.304 / -0.352 | 376.3 / 411.0 | 68.1/96.6 · 67.6/95.8 | 225.4 / 311.4 |
| SS | 27 | 1200.103 / 1200.409 | 28.76 / 28.63 | +0.503 / +0.506 | -0.254 / -0.295 | 337.6 / 375.0 | 61.6/96.7 · 61.0/95.9 | 228.0 / 315.5 |
| SS | 85 | 1200.147 / 1200.467 | 34.16 / 34.00 | +0.419 / +0.418 | -0.245 / -0.280 | 313.1 / 353.5 | 58.2/96.6 · 57.6/95.8 | 232.2 / 314.6 |

## Bandgap voltage reference

The 101 x 50.335 um (`[1.0, 1.865]` to `[102.0, 52.2]` um) Kuijk CMOS-BJT
bandgap reference (`bandgap.toml`, `bandgap.spice`, `bandgap.tcl`) targets
~1.22 V across -40 C to +85 C and TT/FF/SS corners from a 1.8 V supply:

* **BJT core:** 3x3 common-centroid array of nine vertical substrate PNPs
  (`sky130_fd_pr__pnp_05v5_W3p40L3p40`), with the single unit Q1 centered
  and surrounded on all eight sides by Q2 (emitter area ratio N = 8).
* **Matched resistor bank:** Nine identical `sky130_fd_pr__res_xhigh_po_1p41`
  (`l = 20 um`) units with grounded guard rings: R1 uses 3 units in parallel,
  while R2a and R2b each use 3 units in serpentine series (exact ratio R2/R1 = 9).
* **Error amplifier, compensation, and startup:** Self-biased OTA with a
  low-threshold NMOS input pair (`sky130_fd_pr__nfet_01v8_lvt`, `L = 1 um,
  W = 6 um`) and a PMOS mirror load, six-finger output PMOS (`L = 1.5 um,
  W = 6 um`), a tail current mirrored from the output at 1:3, a 12 x 12 um
  SKY130 MIM Miller compensation capacitor (`sky130_fd_pr__cap_mim_m3_1`)
  between `VGP` and `VREF` for stability under capacitive load (2 pF), and a
  four-transistor startup circuit that turns off once `VREF` rises above `Vth_n`.
  The input sits at the PNP emitter voltage, 0.62..0.84 V. A standard PMOS pair
  would need that plus 1.2 V of gate drive at -40 C, more than the 1.8 V supply,
  and ran on nanoamps when cold; it then took up to 125 us to recover from the
  startup kick. The NMOS pair has headroom at every corner, and both
  first-stage drains sit one PMOS gate-source voltage below `VDD`, so the
  amplifier's offset does not move with supply.

Magic full DRC and KLayout FEOL, BEOL, and off-grid reported **0** errors.
Netgen matched all **12** merged nets (39 physical devices) uniquely with zero
property errors. Magic `extresist` extracted **6,702** parasitic resistors and
**159** parasitic capacitors in addition to the MIM device.

Each pair below is **schematic / extracted RC** at `VDD = 1.8 V`. Line
regulation sweeps `VDD` from 1.62 V to 1.98 V (+/-10%, 30 mV steps). Startup
ramps `VDD` from 0 V to 1.8 V in each of 5, 8, 10, 15, and 20 us (`uic`, 2 pF
load, 0.1 us step ceiling) and reports the worst ramp: error vs DC at 200 us,
ripple over 180..200 us, time after the ramp ends until `VREF` stays within
1 mV of DC, and peak. Fixed limits: `Vref` in 1.15..1.28 V, box-method TC < 50 ppm/C,
|line reg| < 25 mV/V, `Iq` in 5..50 uA, startup error < 1 mV, tail ripple < 0.2 mV,
settle < 10 us, peak < 1.40 V. The previous PMOS-input amplifier met the first
two startup limits but needed 25, 56, and 125 us to settle at FF, TT, and SS -40 C.

| Process | C | Vref (mV) | TC (ppm/C) | Line Reg (mV/V) | Iq (uA) | Startup Err (mV) | Settle (us) | Peak (V) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| TT | -40 | 1210.156 / 1210.775 | 21.90 / 22.81 | +3.953 / +4.068 | 14.13 / 14.15 | 0.0000 / 0.0000 | 0.25 / 0.25 | 1.243 / 1.268 |
| TT | 27 | 1213.477 / 1214.238 | 21.90 / 22.81 | +2.127 / +2.200 | 19.79 / 19.81 | 0.0000 / 0.0000 | 0.15 / 0.15 | 1.243 / 1.245 |
| TT | 85 | 1211.887 / 1212.787 | 21.90 / 22.81 | +2.525 / +2.597 | 24.72 / 24.74 | 0.0000 / 0.0000 | 0.25 / 0.15 | 1.243 / 1.246 |
| FF | -40 | 1207.173 / 1207.735 | 15.14 / 16.07 | +3.069 / +3.178 | 14.36 / 14.37 | 0.0000 / 0.0000 | 0.25 / 0.25 | 1.239 / 1.241 |
| FF | 27 | 1209.462 / 1210.167 | 15.14 / 16.07 | +1.818 / +1.896 | 20.05 / 20.06 | 0.0000 / 0.0000 | 0.15 / 0.15 | 1.238 / 1.240 |
| FF | 85 | 1207.335 / 1208.181 | 15.14 / 16.07 | +2.132 / +2.204 | 25.13 / 25.15 | 0.0000 / 0.0000 | 0.15 / 0.15 | 1.240 / 1.242 |
| SS | -40 | 1212.115 / 1212.929 | 31.51 / 32.45 | +5.402 / +5.539 | 13.92 / 13.94 | 0.0000 / 0.0000 | 0.25 / 0.34 | 1.246 / 1.247 |
| SS | 27 | 1216.908 / 1217.869 | 31.51 / 32.45 | +2.563 / +2.636 | 19.53 / 19.56 | 0.0000 / 0.0000 | 0.25 / 0.15 | 1.247 / 1.249 |
| SS | 85 | 1216.127 / 1217.229 | 31.51 / 32.45 | +3.026 / +3.096 | 24.28 / 24.30 | 0.0000 / 0.0000 | 0.25 / 0.25 | 1.248 / 1.250 |

## 6-bit charge-redistribution SAR ADC

The 147.95 × 83.86 µm (`[1.75, 0.0]` to `[149.70, 83.86]` µm) SKY130A
6-bit charge-redistribution SAR ADC (`sar_adc.toml`, `sar_adc.spice`,
`sar_adc.tcl`, `sar_adc.py`) digitizes rail-to-rail `VIN` in `[0, 1.8 V]`
(`1 LSB = 28.125 mV`) at **10 MHz (`1.25 MSPS`, 8 clock cycles/sample)**:

* **Matched binary-weighted MIM CDAC:** Symmetric 8×8 array of 64
  identical `2.4 × 2.4 µm` `sky130_fd_pr__cap_mim_m3_1` unit cells
  (`32C, 16C, 8C, 4C, 2C, 1C, 1C_dummy`), `C_tot ≈ 806 fF`, with a
  continuous `met4` top-plate grid (`VTOP`) and binary-sized CMOS
  transmission-gate / clocked tri-state bottom-plate switches.
* **Bottom-plate sampling & gated `VCM`:** `VTOP` samples an on-chip
  self-referenced `VCM ≈ VDD/2` (two `L = 3 µm`
  `sky130_fd_pr__res_xhigh_po_1p41` resistors + `20 × 20 µm` MIM
  decoupling cap `C_vcm`), gated off when `RST_N = 0` so standby current
  stays `< 60 nA` on the shared shuttle supply. Non-overlapping sample
  clocks open `VTOP` before switching bottom plates directly to midscale
  (`100000`), eliminating parasitic gain error and keeping `VTOP` strictly
  inside `[0, VDD]`.
* **StrongARM comparator & static CMOS SAR FSM:** Reuses the verified
  SKY130A StrongARM clocked comparator (`comparator.tcl`) followed by a
  2-NOR SR latch with deterministic `RST` pulldown (`Xsr_rst`) and a
  3-row Manhattan-routed 14-DFF static CMOS SAR controller (`S_SMP,
  S5..S0, S_DONE`, `B5..B0`, rail-to-rail output buffers `D0..D5, DONE`).

Magic full DRC and KLayout FEOL, BEOL, and off-grid reported **0**
errors. Netgen matched all **228** nets (**521** merged devices, 596
physical devices) uniquely with zero property errors. Magic `extresist`
(`simplify on`, `minresist 10000`) extracted **3,360** parasitic
resistors and **5,593** parasitic capacitors.

| Metric (10 MHz / 1.25 MSPS) | Schematic | Extracted RC (PEX) | Limit |
| --- | ---: | ---: | ---: |
| Missing codes (256-pt ramp) | 0 | 0 | 0 |
| DNL min / max (LSB) | -0.25 / 0.00 | -0.50 / +0.50 | ±0.75 |
| INL min / max / endpoint (LSB) | -0.25 / 0.00 / 0.21 | -0.50 / 0.00 / 0.40 | ±0.75 |
| 64-pt coherent sine SNDR (dB) | 37.27 | 35.03 | ≥ 33.0 |
| 64-pt coherent sine SFDR (dB) | 46.61 | 43.73 | — |
| 64-pt coherent sine ENOB (bits) | 5.898 | 5.526 | ≥ 5.2 |
| Conversion time TT / FF / SS (ns) | 700.6 / 700.5 / 700.8 | 702.5 / 702.0 / 703.4 | 500..850 |
| Standby `Idd` (`RST_N=0`, TT/FF/SS) | 9.8 / 59.8 / 6.6 nA | 9.8 / 59.8 / 6.9 nA | ≤ 1 µA |
| 16-code corner matches (TT / FF / SS) | 16/16, 16/16, 16/16 | 14/16, 16/16, 14/16 (max err 1) | max err ≤ 1 |

## Tiny Tapeout 6-block mixed-signal shuttle tile (19/19 PASS)

`ink silicon precheck` and `ink silicon check shuttle.toml` build the
**2×2** mixed-signal tile `tt_um_miracleworks_analog` from
the pinned official `tt_analog_2x2.def` template (`tt-support-tools`
commit `a329b99e`) and run the unmodified upstream precheck plus
full-tile extracted RC PEX verification offline. Expect exit **0**.

The `334.880 × 225.760 µm` die integrates all six active SKY130A macros
powered by dual full-height `met4` `VDPWR`/`VGND` stripes (`2 µm` left
pair at `x = 1/4 µm`, `3 µm` mid-die spine at `x = 164/169 µm` tied by
dual `1.6 µm` `met3` cross-ties). The simulation covers **8 analog signals**
and **29 digital signals** (39 pins including `VDPWR` and `VGND`).
Every Tiny Tapeout digital output is driven. A tie block in the free
top-left corridor holds `uio_oe[1:0] = 1`, so the comparator `OUTN` and
oscillator `OUT` leave the chip on `uio[1:0]`, and `uio_oe[7:2] = 0` and
`uio_out[7:2] = 0`, so the other six bidirectional pads stay inputs. A
cross-coupled pair (`LOB = 0`, `HIB = 1`) gates one driver per pin. No
gate touches a rail or a pin, and each pin stays a separate net for LVS.

* **Integrated Bandgap + LDO PMU (`ua[0]` = `LDO_VOUT`, `ua[1]` = `LDO_VSENSE`, `ua[2]` = `BG_VREF`):**
  The Kuijk CMOS-BJT bandgap reference (`bx = 10 µm, by = 14 µm`) feeds
  both the unity-gain cap-less folded-cascode LDO (`lx = 176 µm, ly = 14 µm`)
  and the relaxation oscillator (`oscx = 176 µm, oscy = 141 µm`) **directly
  on-chip** (`0 pA` DC gate load on `BG_VREF`, zero divider mismatch, with
  `ua[2]` brought out as an external test tap and `ua[1]` providing true
  Kelvin remote feedback sensing):
  - **Bandgap (`ua[2]`):** `1214.81 mV` (TT 27°C), TC `23.68 / 16.93 / 33.32 ppm/°C`
    (TT/FF/SS), `+1.98..+5.62 mV/V` line regulation. Cold start from supply
    ramps of 5, 8, 10, 15, and 20 µs at all 9 PVT corners (45 runs): `0.0000 mV`
    error at 200 µs, within 1 mV by `<= 0.30 µs` after the ramp ends, peak `<= 1.251 V`.
  - **Bandgap-fed LDO (`ua[0]`):** Regulates to **`1.000 × BG_VREF`**
    (`1214.88 mV` at TT 27°C, **`0.005..0.161 mV`** Bandgap-to-LDO tracking
    error, **`23.98 / 17.26 / 33.59 ppm/°C`** output tempco), **`-0.157..-0.232 mV`**
    load regulation across `10 µA..5 mA`, **`245.1..375.3 mV`** dropout at
    `5 mA`, **`59.6..71.3°`** (`10 µA`) / **`112.6..114.7°`** (`5 mA`)
    phase margin via Kelvin `ua[1]` loop break, `37.3..62.7 µA` combined
    Bandgap+LDO quiescent current, and `0.0000 mV` startup error on every
    ramp across all 9 PVT corners.
* **Bandgap-Biased Ping-Pong RC Relaxation Oscillator (`ui_in[2]` = `OSC_EN`, `uio_out[1]` = `OSC_OUT`):**
  Placed in the upper-right quadrant (`oscx = 176 µm, oscy = 141 µm`),
  biased live on-chip from `BG_VREF` (`ua[2]`) via an M4 riser at `x = 162 µm`
  with zero DC load; passes all 9 extracted corners (`7.041 MHz` TT 27°C,
  `6.316..7.678 MHz` across TT/FF/SS & `-40..85 °C`, `49.96..50.24%` duty,
  `0.34..6.67%/V` supply sensitivity, `0.52%/V` at TT 27°C, `53.0..64.6 µA`
  isolated active current, `0.000 V` standby output when `OSC_EN = 0`).
* **Two-Stage Miller Op-Amp (`ua[3]` = `VINP`, `ua[4]` = `VINN`, `ua[5]` = `OPAMP_OUT`, `ua[6]` = `OPAMP_BIAS`):**
  Placed at `ox = 38 µm, oy = 76 µm` (`22 × 22 µm` MIM cap); passes all 9
  extracted corners (`73.97..76.04 dB` gain, `7.26..9.53 MHz` UGB,
  `57.68..58.73°` phase margin, `58.80..59.79 µA` isolated op-amp draw).
* **Standalone StrongARM Clocked Comparator (`ua[3]` = `INP`, `ua[4]` = `INN`, `ui_in[1]` = `CMP_CLK`, `uo_out[7]` = `CMP_OUTP`, `uio_out[0]` = `CMP_OUTN`):**
  Placed at `cx = 176 µm, cy = 112 µm` with symmetric dual-ended `VDD`/`VGND`
  power taps, planar nested M3 digital jogs routing cleanly beneath `osc`
  into the vertical highway at `x = 158.2..160.6 µm`, and matched differential
  inputs sharing high-Z gate pins `ua[3..4]`; passes all 9 extracted corners
  (`394.8..923.6 ps` delay, `-0.39..-0.67 mV` systematic offset,
  `1.8000 V / 0.0000 V` rail-to-rail, `34.0..47.7 mV` CM kickback).
* **6-Bit 1.25 MSPS Charge-Redistribution SAR ADC (`ua[7]` = `SAR_VIN`, `clk`, `rst_n`, `ui_in[0]` = `START`, `uo_out[5:0]` = `D[5:0]`, `uo_out[6]` = `DONE`):**
  Placed at `sx = 7 µm, sy = 128 µm` with a `14.5 µm` 15-track top digital
  corridor; passes full-tile extracted PEX at `10 MHz / 1.25 MSPS` across
  `TT 27°C` (`16/16` exact, `702.57 ns`), `FF 0°C` (`16/16` exact, `701.98 ns`),
  and `SS 85°C` (`max err 1`, `703.40 ns`), rail-to-rail `1.798 V / 0.002 V`.
* **Bidirectional pads (`uio[7:0]`, tie-driven `uio_oe[7:0]`):** Each extracted
  corner drives the pads through a Tiny Tapeout pad model. The model is a
  10 mS tri-state buffer enabled above `VDD/2`. Every enable and data pin
  also has `1 GΩ` to mid-rail, so an undriven pin reads `0.9 V` rather than
  passing as tied. With the oscillator and a clocked ±10 mV comparator
  running, all 9 corners hold `uio_oe[1:0]` at `1.800 V` and the ties at
  `≤ 1.2 mV`. Pads `uio[1:0]` follow `OUTN`/`OUT` except for `≤ 0.14%` of
  the time. They swing rail to rail and give `7..9` clean oscillator edges.
  External `1 kΩ` drivers on `uio[7:2]` see `0.0 µA` of contention.

Magic full DRC and KLayout FEOL, BEOL, and off-grid report **0** errors.
Netgen LVS confirms unique match across the complete 6-block tile and its
output ties (**313** merged nets, **667** merged devices, all **39** active
pins, zero property errors), and Magic `extresist` (`minresist 4000`,
`prune 0.5`) extracts **7,337** parasitic resistors and **7,625** parasitic
capacitors across the integrated `2×2` die.

| Block (Full-Tile RC PEX) | Corners | Key Extracted Result | Status |
| --- | --- | --- | --- |
| Kuijk Bandgap (`ua[2]`) | 9 PVT (`-40..85°C`) x 5 ramps | `1214.81 mV` (TT 27°C), TC `23.68 / 16.93 / 33.32 ppm/°C`, `0.0000 mV` startup, `<= 0.30 µs` settle | PASS |
| Bandgap-Fed LDO (`ua[0..1]`) | 9 PVT (`-40..85°C`) x 5 ramps | `1214.88 mV` (`<= 0.161 mV` BG track), `-0.23 mV` load reg, `>= 59.6°` PM, `<= 375 mV` DO | PASS |
| Relaxation Oscillator (`ui_in[2]`, `uio_out[1]`) | 9 PVT (`-40..85°C`) | `7.041 MHz` (TT 27°C, on-chip BG), `50.11%` duty, `0.52%/V` sens, `59.2 µA` | PASS |
| Two-Stage Op-Amp (`ua[3..6]`) | 9 PVT (`0..85°C`) | `73.97..76.04 dB` gain, `7.26..9.53 MHz` UGB, `57.68..58.73°` PM | PASS |
| StrongARM Comparator (`ui_in[1]`, `uo_out[7]`, `uio_out[0]`) | 9 PVT (`-40..85°C`) | `394.8..923.6 ps` delay, `-0.39..-0.67 mV` Vos, `34.0..47.7 mV` KB | PASS |
| 6-Bit SAR ADC (`ua[7]`, `clk`, `rst_n`, `ui_in[0]`, `uo_out[6:0]`) | TT/FF/SS @ 10 MHz | `16/16` TT & FF exact, `max err <= 1`, `702.0..703.4 ns` conv time | PASS |
| Bidirectional Pads (`uio[7:0]`, `uio_oe[7:0]`) | 9 PVT (`-40..85°C`) | `uio_oe[1:0]` `1.800 V`, ties `<= 1.2 mV`, `<= 0.14%` pad mismatch, `0.0 µA` input contention | PASS |

The precheck failures of the first 1x2 attempt remain fixed at their root
cause on the `2×2` template (`ORIGIN 0.000 0.000`, `SIZE 334.880 BY 225.760`,
exact `prBoundary`, exact 51 DEF signal pins + dual `VDPWR`/`VGND`
`met4.pin` stripes, `tt_um_miracleworks_analog.v` matching LEF):

| Check | Result |
| --- | --- |
| Magic DRC | PASS |
| Magic LEF read | PASS |
| KLayout FEOL | PASS |
| KLayout BEOL | PASS |
| KLayout offgrid | PASS |
| KLayout pin label overlapping drawing | PASS |
| KLayout zero area | PASS |
| KLayout Checks | PASS |
| Pin check | PASS |
| Boundary check | PASS |
| Power pin check | PASS |
| Layer check | PASS |
| Cell name check | PASS |
| urpm/nwell check | PASS |
| hvtp/nwell check | PASS |
| lvtn/nwell check | PASS |
| Special CL check | PASS |
| Analog pin check (`ua[0..7]` all 8 connected) | PASS |
| Verilog syntax check | PASS |

## StrongARM clocked comparator

The `27.6 x 21.425 um` (`[6.2, 1.275]` to `[33.8, 22.7]` um) SKY130A
StrongARM dynamic clocked comparator (`comparator.toml`,
`comparator.spice`, `comparator.tcl`, `comparator.py`) is built around a
mirror-symmetric `L = 150 nm` center-latch floorplan:

* **2-finger folded LVT NMOS core (`sky130_fd_pr__nfet_01v8_lvt`):**
  Split symmetric tail clock switch (`4 x 2 um`), differential input pair
  (`2 x 2 um` each), and dead-center cross-coupled NMOS latch (`2 x 2.5 um`
  each) with LI-strapped double-contact poly gate heads and dense 380 nm
  source/drain contact arrays.
* **PMOS latch, precharge, and CMOS output buffers:** 2-finger PMOS
  regenerative latch (`2 x 1.2 um`), four compact `0.5 um` PMOS reset
  switches precharging `FN/FP/QN/QP` to `VDD` during `CLK = 0`, and
  symmetric `1 / 2 um` CMOS output inverters driving `OUTP`/`OUTN`.
* **Balanced differential crossover:** `QN` and `QP` use compact
  non-overlapping tracks with a central `met2`/`met3` crossover bridge,
  holding extracted systematic offset within `0.61 mV` across all corners.

Magic full DRC and KLayout FEOL, BEOL, and off-grid report **0** errors.
Netgen matches all **12** nets uniquely with zero property errors. Magic
`extresist` extracts **393** parasitic resistors and **148** parasitic
capacitors. Testbench: `VDD = 1.8 V`, `Vcm = 0.9 V`, `+/-5 mV`
differential input behind `1 kOhm` source resistors, `50 ps` clock edge,
and `20 fF` load per output. Each pair below is **schematic / extracted RC**.

| Process | C | Worst Delay (ps) | Extracted Voh / Vol (V) | Extracted Vos (mV) | CM Kickback (mV) | Diff Kickback (mV) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| TT | -40 | 203.50 / 456.08 | 1.8000 / 0.0000 | -0.3281 | 128.3 / 85.2 | 4.24 |
| TT | 27 | 192.76 / 431.07 | 1.8000 / 0.0000 | -0.3906 | 137.0 / 89.7 | 5.18 |
| TT | 85 | 190.35 / 423.74 | 1.8000 / 0.0000 | -0.4531 | 138.2 / 89.2 | 6.42 |
| FF | -40 | 133.91 / 311.67 | 1.8000 / 0.0000 | -0.4844 | 137.0 / 98.8 | 5.86 |
| FF | 27 | 135.92 / 313.41 | 1.8000 / 0.0000 | -0.5781 | 135.4 / 102.2 | 7.36 |
| FF | 85 | 141.70 / 322.70 | 1.8000 / 0.0001 | -0.6094 | 128.2 / 100.8 | 8.18 |
| SS | -40 | 347.51 / 737.86 | 1.8000 / 0.0000 | -0.2344 | 115.8 / 67.6 | 3.12 |
| SS | 27 | 295.58 / 643.43 | 1.8000 / 0.0000 | -0.2969 | 126.6 / 76.2 | 3.45 |
| SS | 85 | 274.31 / 600.84 | 1.8000 / 0.0000 | -0.3594 | 130.7 / 77.9 | 4.31 |

## Agent-native Silicon MCP server

`mcp_server.py` exposes a zero-dependency stdio JSON-RPC
2.0 MCP server wrapping `ink-silicon` with structured JSON diagnostics
(`silicon.mcp.v1`: violated rule, um coordinates, signed margin, headline
metrics, and repair hints). Each limit diagnostic names its block, so a
metric shared by several blocks gets that block's hint, and a failing
shuttle block gives one diagnostic per corner finding. A value that could
not be measured has no margin:

| MCP Tool | Scope |
| --- | --- |
| `silicon_list_blocks` | List all verified SKY130A analog, mixed-signal, power-management, and shuttle presets |
| `silicon_check` | Full verification loop (schematic, layout, DRC, LVS, PEX, plus TT precheck for shuttle) |
| `silicon_drc` | Magic full DRC + KLayout FEOL/BEOL/off-grid DRC |
| `silicon_lvs` | Magic extraction + Netgen LVS with floating-node coordinates |
| `silicon_corners` | 9-corner PVT verification (schematic or full schematic + PEX) |
| `silicon_precheck` | Unmodified 19-check upstream Tiny Tapeout precheck |
| `silicon_render_3d` | Export `stack.ink` + `overlay.json` and optionally render PNG via `ink render` |

## Two-stage op-amp

The 45 × 41.75 µm core has an NMOS differential pair and PMOS mirror
load. MID drives a four-finger PMOS common-source stage against a
four-finger NMOS current sink. A 22 × 22 µm SKY130 MIM capacitor connects
MID to OUT. The reference and layout each use 14 transistors, with the
same per-finger widths. The PDK models the capacitor from its dimensions.

Use 1.8 V, an external 10 µA bias drawn from the supply, a 0.9 V input and
a 2 pF output load. A 1 TH feedback inductor closes the follower at DC.
At AC it isolates the output while 1 F holds the negative input at AC
ground. Drive the positive input with a unit small signal. Gain is the
1 Hz magnitude. Interpolate continuous phase and log frequency at the
single falling 0 dB crossing of 901 samples from 1 Hz to 1 GHz. Phase
margin is 180° plus that phase. The fixed experiment limits are 0.89 to
0.91 V output, bias inside the rails, 10 to 100 µA total current, at
least 60 dB gain, 5 MHz unity bandwidth and 45° phase margin.

Magic full DRC and KLayout FEOL, BEOL and off-grid reported zero errors.
Netgen matched nine nets uniquely, merging the parallel fingers.
Magic extresist processed all nine nets, yielding 94 resistors and 88
parasitic capacitors in addition to the MIM device. The RC network is
fixed across the device and temperature sweeps. Each pair below is
**schematic / extracted**. DC is the follower operating point.

| Process | °C | OUT (mV) | Supply (µA) | Gain (dB) | UGB (MHz) | Margin (°) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| TT | 0 | 899.597 / 899.591 | 59.40 / 59.29 | 75.44 / 75.41 | 9.208 / 9.054 | 59.36 / 58.16 |
| TT | 27 | 899.593 / 899.586 | 59.46 / 59.36 | 75.19 / 75.16 | 8.727 / 8.583 | 59.38 / 58.19 |
| TT | 85 | 899.576 / 899.569 | 59.57 / 59.48 | 74.69 / 74.66 | 7.897 / 7.771 | 59.39 / 58.21 |
| FF | 0 | 899.618 / 899.613 | 59.73 / 59.62 | 76.08 / 76.05 | 9.703 / 9.541 | 59.12 / 57.93 |
| FF | 27 | 899.612 / 899.607 | 59.80 / 59.69 | 75.81 / 75.79 | 9.195 / 9.045 | 59.11 / 57.92 |
| FF | 85 | 899.595 / 899.590 | 59.91 / 59.81 | 75.26 / 75.24 | 8.325 / 8.193 | 58.99 / 57.82 |
| SS | 0 | 899.543 / 899.535 | 58.93 / 58.82 | 74.63 / 74.60 | 8.616 / 8.470 | 59.72 / 58.54 |
| SS | 27 | 899.539 / 899.531 | 59.00 / 58.90 | 74.42 / 74.39 | 8.168 / 8.032 | 59.81 / 58.63 |
| SS | 85 | 899.520 / 899.512 | 59.10 / 59.01 | 74.01 / 73.98 | 7.390 / 7.271 | 60.02 / 58.85 |

### Diagnostic repair trial

Run the trial with a new destination. Each iteration writes the input
TOML and the full silicon.v1 report. The solver only sees the current
parameters and diagnostics. It knows this layout family's geometry and
has no fault flag, clean reference layout or target capacitor size.

```sh
dir="$HOME/.cache/ink-silicon"
python3 -B repair.py candidate.toml "$dir/trial"
ink silicon view "$dir/trial/0.toml" --out "$dir/opamp-fault" || test $? -eq 1
ink silicon view "$dir/trial/2.toml" --out "$dir/opamp-clean"
```

* The 10 µm plate gave 24.46° to 25.86° margin. KLayout m2.2 measured
  80 nm between the M2 tab and the next track, 60 nm short. Magic
  reported four met2.2 rectangles. Netgen found ten nets against nine.
  Magic located the floating drain at (17.5, 11) µm. LVS blocked PEX.
* The solver deleted the tab at the failing edge, centered a via 350 nm
  inside the drain at x = 17.85 µm and grew the plate side by half.
  DRC and LVS passed. At 15 µm the worst extracted margin was still
  40.91°. Another growth step rounded down to 22 µm passed both matrices.
* A separate random draw after writing the solver used an 11 µm plate,
  a 65 nm gap and a different open at (20.5, 11) µm. At 16 µm the
  schematic passed with 45.50° minimum margin. Extraction caught eight
  failures, worst 43.96°. The solver reached 24 µm and 60.99° minimum
  extracted margin. The integration suite replays both draws.

The clean stack has 14 instances and 948 flattened drawing shapes. The
viewer places the MIM contact and plate downwards from M4 using their PDK
thicknesses because Magic lists those layers out of physical order.
For 1680 × 1024 snapshots use the viewer command below with FOV 32 and
eye 40,-44,54 targeting 23,18,1 for clean. For the fault use eye 9,-6,13
targeting 6.15,4.71,2.2. The witness uses the actual KLayout edge pair.

## Mirror break and repair

Each fault is opt-in. Remove the option and run again to verify the fix.

| Command suffix | Measured failure | Repair |
| --- | --- | --- |
| drc --fault spacing | One KLayout m2.2 edge pair at y = 3.75 and 3.83 µm. Gap 0.08 µm, minimum 0.14 µm, margin −0.06 µm. Magic reports four met2.2 rectangles. | Remove the extra M2 strip |
| lvs --fault open | Four layout nets vs three schematic nets. Floating drain a_29580_500# at (147.9, 2.5) µm, the extracted node's representative point. | Restore the right drain's M1 to M2 via |
| check --fault ratio | The output pair is 2 µm wide each in both sources. DRC and LVS pass. All nine sweeps fail. Worst extracted current 9.074555 µA at SS, 0 °C, 0.6 V. | Return both widths to 4 µm |

## Mirror measurements

The [official tt_analog_1x2 DEF](https://github.com/TinyTapeout/tt-support-tools/blob/a329b99ef7e38e8c7953c06e2a02fb94bf67dbdd/tech/sky130A/def/analog/tt_analog_1x2.def)
specifies a 161 × 225.76 µm die. The layout check verifies containment
and M4 coverage for ua[0] (REF) and ua[1] (OUT) at (152.26, 0.5) and
(132.94, 0.5) µm. Each landing is 0.9 × 1 µm. VGND is the local tapped
source strap. The macro occupies 20.22 × 7.775 µm. The centre unit is
diode connected, with equal output units one pitch to either side. Each
unit is a 4 µm wide, 2 µm long sky130_fd_pr__nfet_01v8.

These measurements used the amd64 build of hpretl/iic-osic-tools 2026.12
with SKY130A revision 18519922fbe66f4bb44388c662ab9bb1daa19f53. The image also ships
sak-drc.sh, sak-lvs.sh and sak-pex.sh. The loop runs the tools directly
to retain their native reports. Magic drc(full) found zero rectangles.
KLayout sky130A_mr.drc with FEOL, BEOL and off-grid enabled found zero
items. Netgen matched the three nets and three devices uniquely, with
the parallel outputs merged on both sides. Magic extracted 1.28059 fF
between REF and OUT, 2.50301 fF from OUT to ground and 5.09937 fF from
REF to ground. Capacitors have no steady-state effect in DC.

At 10 µA reference, sweep 0.6 through 1.5 V in 0.1 V steps at each
condition. The initial sweep informed a fixed ±5% window around 20 µA.
The smallest remaining margin was 0.147566 µA at FF, 0 °C, 1.5 V.
Pre-layout and extracted ranges agree to the precision shown.

| Corner | °C | Schematic µA | Extracted µA |
| --- | ---: | ---: | ---: |
| TT | 0 | 19.789834 to 20.796055 | 19.789834 to 20.796055 |
| TT | 27 | 19.809236 to 20.760631 | 19.809236 to 20.760631 |
| TT | 85 | 19.840514 to 20.703818 | 19.840514 to 20.703817 |
| FF | 0 | 19.819000 to 20.852434 | 19.819000 to 20.852434 |
| FF | 27 | 19.838476 to 20.814863 | 19.838476 to 20.814863 |
| FF | 85 | 19.870520 to 20.754758 | 19.870520 to 20.754758 |
| SS | 0 | 19.762266 to 20.739065 | 19.762266 to 20.739065 |
| SS | 27 | 19.781414 to 20.705743 | 19.781414 to 20.705743 |
| SS | 85 | 19.811610 to 20.652164 | 19.811610 to 20.652164 |

Original mirror prototype timings from single consecutive runs on a 32-thread desktop. Cold means an empty stage cache
after image pull and development runs. OS page caches were left intact.
Warm forces recomputation with --fresh. Hits verify all evidence hashes.
Stage times include the stage's own file I/O. Totals include Docker startup.
Three ngspice processes run concurrently, each covering three temperatures.

| Stage | Cold s | Warm s | Hit ms |
| --- | ---: | ---: | ---: |
| Schematic ngspice 47 | 5.778 | 5.878 | 0.229 |
| Magic 8.3.715 layout and footprint | 0.221 | 0.218 | 0.101 |
| Magic DRC | 0.465 | 0.416 | 0.072 |
| KLayout 0.30.14 DRC | 2.021 | 2.021 | 0.131 |
| Magic extraction and Netgen 1.5.336 LVS | 0.182 | 0.182 | 0.113 |
| Extracted ngspice | 5.781 | 5.828 | 0.167 |
| Entire check | 15.047 | 15.175 | 701 |

## Inspect at 1,000×

One physical µm is one viewer mm. The converter reads heights and
thicknesses from sky130A-extract.tech and fill colors from sky130A.lyp.
The dark base depicts the well thickness over the design bounds. The
viewer receives a SimOverlay JSON object with a closed box outline,
a witness segment and camera focus. To see the defect, expect exit 1
from view, then load the two files together in the native viewer.

```sh
dir="$HOME/.cache/ink-silicon/spacing"
ink silicon view --fault spacing --out "$dir" || test $? -eq 1
ink check "$dir/stack.ink"
ink-viewport "$dir/stack.ink" --overlay "$dir/overlay.json" \
  --snapshot "$dir/spacing.png" --size 1680x1024 \
  --eye 141,-4,10 --target 139.7,3.8,2.2 --fov 34
```

Omit the snapshot and camera arguments for interactive inspection.
For the clean snapshot use eye 151,-19,17, target 142.6,3.8,1.8 and
FOV 32. Both snapshots ran on an RTX 3080. `ink-viewport` is the native
viewer, built from `viewport/` in this repository.

```sh
# High-res 3D PNG renders in Ink (6-block shuttle tile and StrongARM comparator)
ink silicon view shuttle.toml --out "$HOME/.cache/ink-silicon/shuttle"
ink silicon view comparator.toml --out "$HOME/.cache/ink-silicon/comparator"
ink render "$HOME/.cache/ink-silicon/shuttle/stack.ink" \
  --out "$HOME/.cache/ink-silicon/tt-shuttle.png" \
  --view "[0.32,-0.85,0.85]" --size 2048 --res 0.14 --clean
ink render "$HOME/.cache/ink-silicon/comparator/stack.ink" \
  --out "$HOME/.cache/ink-silicon/comparator-3d.png" \
  --view "[0.35,-0.85,0.75]" --size 2048 --res 0.05 --clean
```

| GDS | Source cells | Stored shapes | Emitted shapes | Flattened shapes | View stage |
| --- | ---: | ---: | ---: | ---: | ---: |
| 6-block 2×2 shuttle tile (`tt_um_miracleworks_analog`) | 66 | 19,076 | 19,088 | 43,773 | 150.5 ms |
| Bandgap-biased relaxation oscillator (`osc`) | 20 | 2,831 | 2,831 | 6,279 | 18.4 ms |
| StrongARM comparator | 10 | 783 | 783 | 988 | 9.5 ms |
| Bandgap voltage reference | 10 | 1,807 | 1,819 | 7,769 | 24.0 ms |
| Mirror, three instances of one unit | 2 | 141 | 141 | 229 | 105.8 ms |
| Mirror with spacing fault | 2 | 142 | 142 | 230 | 5.1 ms |
| [TT10 level shifter](https://github.com/TinyTapeout/tinytapeout-10/blob/46f0a2f45c3b1fcc27aac7acb7faa054631d9955/projects/tt_um_mattvenn_level_shifter/tt_um_mattvenn_level_shifter.gds) | 13 | 1,317 | 1,805 | 1,947 | 15.1 ms |

Counts cover mapped drawing layers. Reflection creates reusable mirrored
cell variants because Ink assembly frames are right-handed. Independent
KLayout flattening confirmed the mirror and level shifter counts. All
three models passed Ink load with zero warnings.

## Limits

- **Signoff stops at the Tiny Tapeout precheck.** The shuttle tile passes all
  19 upstream prechecks, full-tile LVS and extracted-RC simulation. Metal
  fill (density), foundry antenna signoff and fabrication are not done.
- **Operating conditions are bounded.** Every block except the mirror runs full
  Magic RC extraction. The mirror uses capacitance-only extraction. Monte
  Carlo mismatch, separate interconnect RC corners and ageing are not
  modelled, and FF and SS move all devices together.
- **The 3D view is a depiction.** It shows selected SKY130 drawing layers on
  a thin substrate slab, and leaves out implants, dielectrics, fill, text and
  passivation. Witnesses cover top-level KLayout metal rules. Converting an
  outside GDS runs no DRC.

## Third-party tools

Nothing here is vendored. You fetch each tool yourself, and each runs as a
separate program:

- [SkyWater SKY130 PDK](https://github.com/google/skywater-pdk) (Apache-2.0):
  device models, rules and technology files, used inside the container.
- [IIC-OSIC-TOOLS](https://github.com/iic-jku/IIC-OSIC-TOOLS), the
  `hpretl/iic-osic-tools` Docker image (Apache-2.0), pinned by digest: Magic,
  KLayout, Netgen and ngspice, each under its own license.
- [Tiny Tapeout tt-support-tools](https://github.com/TinyTapeout/tt-support-tools)
  (Apache-2.0), pinned at a329b99e: the analog tile templates and the
  unmodified precheck.
