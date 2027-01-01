# HW-Contract

One hardware-software contract (`hardware.json`) read from the design itself: the electrical
half from a tscircuit board (`.tsx` or `.circuit.json`), the mechanical half from an Ink CAD
file (`.ink`, its `(def hw-contract (data ...))`, joints, limits and endstop frames). From it:
firmware pin bindings for C, ESPHome, Rust and Python; a drift check that fails when the
hardware changes under committed firmware; a pin-safety linter against the board's real pin
facts (straps, flash/PSRAM pins, input-only pins, 5 V tolerance, PWM/ADC, current); and a
software-in-the-loop run of real firmware against the solved board and the mechanism.

Run it as `ink hw ACTION ...`, or through the default MCP tools (`ink_run` for read-only
`hw.check`, `hw.lint`, `hw.sim`; `ink_write` for `hw.extract`, `hw.generate`, `hw.diagram`)
with `{"operation": "hw.<action>", "input": {...}}`. Under `--tools=full` or
`--tools=minimal`, the legacy `ink` / `ink_write` `{"command": "hw", "query": ..., "options": {...}}`
alias also works. On the CLI (or MCP's `file`), a file may be given bare: `FILE.json` is
`--contract`, `FILE.ink` is `--cad`, `FILE.tsx` / `FILE.circuit.json` is `--pcb`.

| Step | CLI (`ink hw ...`) | Default MCP |
|---|---|---|
| Extract the contract | `ink hw extract shade.ink controller.tsx --out hardware.json --json` | `ink_write`: `{"operation": "hw.extract", "input": {"cad": "shade.ink", "pcb": "controller.tsx", "out": "hardware.json", "json": true}}` |
| Generate bindings | `ink hw generate hardware.json --out generated --json` | `ink_write`: `{"operation": "hw.generate", "input": {"contract": "hardware.json", "out": "generated", "json": true}}` |
| Pinout & wiring sheet | `ink hw diagram hardware.json --format svg --out wiring.svg --json` | `ink_write`: `{"operation": "hw.diagram", "input": {"contract": "hardware.json", "format": "svg", "out": "wiring.svg", "json": true}}` |
| Drift check | `ink hw check shade.ink controller.tsx --dir generated --json` | `ink_run`: `{"operation": "hw.check", "input": {"cad": "shade.ink", "pcb": "controller.tsx", "dir": "generated", "json": true}}` |
| Pin-safety lint | `ink hw lint generated/hardware.json --json` | `ink_run`: `{"operation": "hw.lint", "input": {"contract": "generated/hardware.json", "json": true}}` |
| Firmware in the loop | `ink hw sim hardware.json controller.tsx --command open --settle --json -- python3 fw.py` | `ink_run`: `{"operation": "hw.sim", "input": {"contract": "hardware.json", "pcb": "controller.tsx", "firmware": ["python3", "fw.py"], "command": "open", "settle": true, "json": true}}` |

The contract records its sources relative to the folder it is written to (`generate --out`,
`check --dir`, `extract --out`), so `check` gives the same answer from any working directory.
A contract given as a file is re-based the same way, so `extract --out hardware.json`, then
`generate hardware.json --out generated`, then `check ... --dir generated` finds no drift.

### Choosing the board

Build with `ink pcb build controller.tsx` after editing the circuit or its imports.
For a TSX input, extraction and simulation compile the current board and its
imports. They use the saved circuit when its board contract is current and
its electrical data agrees with the fresh compile. A mismatch stops the
operation before firmware runs. Without a verified export they use the live
compile. Pass a circuit JSON directly to use that snapshot without reading TSX.
Supplier matches and their lookup hashes can change between builds without
changing the wiring. For a stale board, the error identifies the first
electrical difference. Check that part or connection before rebuilding.

`sources.boardContractHash` covers the board constraints, including the outline.
It cannot prove that the wiring still matches the TSX. `contractHash` covers
the firmware contract, including the selected sources, pins and mechanics.
BOM discovery prefers a built circuit. A BOM derived solely from literal JSX
marks the board and components provisional. An explicit BOM CSV supplies
the component list even when an older build exists alongside it.

### Resolving mechanics

The installed plugin uses its calling `ink`. For direct use, keep `ink` on
the executable path or set `INK_BIN`. Set `INK_PATH` to the directory holding
`parts/` when using a separate catalog. The plugin loads a temporary snapshot
beside the design so imports and `read-json` keep their relative paths. The
design directory must be writable. Joint limits and endstop
positions follow computed values and placed instances. Use paths such as
`(joint root/left/car)` or `(instance root/left/switch)` for repeated names.
A slide's effort is force. Specify torque units on local turns. Ink reports
imported dynamics clauses by name only, so declare continuous torque on the
actuator when the limit lives inside an imported part.
Legacy flat wiring sketches use empty child frames and fixed placements.
Use a complete model for placements that depend on a moving joint.

Keep commanded travel and endstop actuation positions inside the physical
limits given by `(hard-stops MIN MAX)` or the slide joint. The limits are
inclusive. A switch may sit outside commanded travel. For example, a slide
with stops at 0 and 100 mm can use 5–95 mm of travel and trip at 2 and 98 mm.
Frame and instance positions are measured along the slide from its origin.

For power budgeting you can omit the drive. When you declare
`(drive (step AXIS_STEP) (dir AXIS_DIR))`, use distinct output pins and nets.
Each endstop must name a declared actuator and use an input signal.
Lint and generation check these references before writing any bindings.

### Sizing supplies and protecting external ports

Put these declarations inside the design's `(def hw-contract (data ...))`.
Write bare electrical numbers in **volts (V)**, **milliamps (mA)**,
**ohms (Ω)**, **watts (W)**, **picofarads (pF)**, and **hertz (Hz)**, or use
Ink's unit suffixes (`V`, `mV`, `A`, `mA`, `uA`, `ohm`, `mohm`, `kohm`, `Mohm`,
`W`, `mW`, `pF`, `nF`, `Hz`, `kHz`, plus `mm`, `deg`, `N*m`, `rpm`; quote rail
or signal names that begin with a digit, such as `"3V3"`).
This example powers a 5 V converter and a motor driver from the same input.

```lisp
(rail VIN 24 (max-current 2000) (min-headroom-pct 20))
(rail AUX 5 (regulator buck VIN 0.9) (max-current 1000) (load panel 400))
(rail LOGIC 3.3 (regulator ldo AUX) (max-power-w 0.5) (load sensors 100))
(actuator lift (kind stepper) (units-per-rev 8mm) (travel 0mm 100mm)
  (rated-voltage 3) (continuous-current 1200)
  (supply-rail VIN) (supply-current 500)
  (driver-min-voltage 8) (driver-max-voltage 36)
  (driver-max-current 1500) (current-limit 1000))
(external-port J1 dc-input (overcurrent-protected true) (reverse-polarity-protected true))
(external-port J2 fieldbus (esd-protected true))
(external-port J3 sensor (esd-protected true))
```

- Declare each load once, on the rail that powers it. A buck or boost
  takes the output power divided by input voltage magnitude and declared
  efficiency (a fraction up to 1). An LDO passes the load current upstream.
  Include quiescent current separately when significant. Here AUX draws
  500 mA and VIN supplies about 616 mA including the driver.
- The LOGIC regulator dissipates (5 − 3.3) V × 0.1 A = 0.17 W. The
  diagram shows this heat separately from current headroom. Use
  `max-power-w` on the LDO output rail for the continuous dissipation
  allowed by the package, board and cooling at your ambient temperature.
  Exceeding it is an error. Without a rating, lint warns above 0.5 W (a
  45 °C rise in a SOT-223 at about 90 °C/W; an AMS1117 taking 5 V to
  3.3 V at 0.8 A is 1.36 W, past its junction limit) and errors above 3 W.
  These are screening thresholds. Check the actual
  thermal design even for smaller drops. The estimate uses declared
  sustained loads, including downstream regulators, and excludes stall peaks.
- Lint errors on sustained overload. It warns on stall overload or less
  than 15% spare capacity by default. Set `min-headroom-pct` per rail
  (0 disables the margin warning). The diagram's JSON `summary.railBudgets`
  gives continuous and stall current, rating, utilization and spare current.
- Use `supply-rail` for the driver's actual input. Limits are inclusive,
  signed and optional, and checked only against that rail: without it,
  lint warns instead. Add `motor-min-voltage` or `motor-max-voltage` only
  for limits that apply to that bus. The nominal winding voltage alone
  sets no bus limit. A stepper winding never identifies the logic rail as
  its supply. Only simple direct-drive steppers on a single identifiable
  motor rail can omit the rail name. For a current-controlled driver,
  specify both `supply-rail` and `supply-current` for the input budget.
  Use the same continuous or RMS basis for the
  configured output current limit and both current ratings.
- Where two rails have one voltage, such as a logic supply and an isolated
  one, nothing is charged to either by its name. Say which with
  `(supply-rail ISO_3V3)` in the signal or actuator.
- `(supply-mode regenerative)` says the supply takes current back from a
  braking motor, `(supply-mode blocking)` that it does not and the rail
  rises. A series diode in `reverse-polarity` blocks. Where neither is said
  the sheet reads "unspecified", and `ink hw sim` fails when current does
  flow back.
- Declare a port once per exposed interface. Lint warns about missing
  protection declarations, including a fuse or equivalent current limiter,
  reverse-polarity protection and ESD protection such as a TVS. Verify
  the actual parts and placement separately. A rail's `external` flag
  describes its ground relationship and does not identify a DC inlet.

### Checking a reverse-polarity blocker

For example, a 12 V sensor hub drawing 950 mA for a heater and 50 mA through
a buck puts 1 A through its input P-FET, dissipating 1² × 0.05 Ω = 0.05 W.
Declare one blocker on the rail. The separate DC port flag records whether the
connector is protected.

```lisp
(rail VIN 12 (reverse-polarity p-fet 30 3000 0.05 0.5 20))
```

In JSON, the rail's `reversePolarity` object needs `kind`, `reverseVoltageV`,
`maxCurrentMa` and `maxPowerW`. The reverse rating must cover the rail
magnitude. Use continuous current and thermal ratings for the actual board
and ambient temperature. Choose the remaining fields by device.

| Kind | Ink clause (V, mA, Ω, W) | Additional JSON fields | Conduction loss |
| --- | --- | --- | --- |
| Series Schottky | `(reverse-polarity schottky 30 3000 0.4 1)` | `forwardVoltageV` | Vf × I |
| P-channel MOSFET | `(reverse-polarity p-fet 30 3000 0.05 0.5 20)` | `rdsOnOhms`, `vgsMaxV` | I² × Rds(on) |
| Ideal diode | `(reverse-polarity ideal-diode 30 3000 0.025 0.5)` | `rdsOnOhms` | I² × Rds(on) |

Use hot on-resistance at the available drive. The P-FET check assumes the
full rail magnitude across the gate oxide. If a Zener clamps the gate, add
its voltage after Vgs max, e.g. `(reverse-polarity p-fet 60 3000 0.02 1 20 12)`
on a 48 V rail, or `gateClampV` in JSON. For an ideal-diode controller,
rate the whole path including its pass FET. Verify reverse blocking, startup
surges, stall pulses and the remaining voltage at the load separately.

### Checking logic levels and shared outputs

Give each pad's guaranteed limits at the expected load, temperature and
supply extremes. Put the MCU limits on the signal and each peer's limits in
its `componentFacts` entry. In Ink, name the connected part inside the signal.

```lisp
(signal UART2_TX (direction uart) (voh-min 2.9) (vol-max 0.4)
  (component U2_HCT (vih-min 2) (vil-max 0.8) (max-input 5.5)))
(signal FAULT_N (direction input) (polarity active-low) (pull up 4700)
  (vih-min 2.31) (vil-max 0.99)
  (component U4 (drive-mode open-drain) (vol-max 0.4) (max-input 3.6))
  (component U5 (drive-mode open-drain) (vol-max 0.4) (max-input 5.5)))
```

| Ink | JSON | Meaning in volts |
| --- | --- | --- |
| `vih-min`, `vil-max` | `vihMinV`, `vilMaxV` | Lowest recognized high and highest recognized low |
| `voh-min`, `vol-max` | `vohMinV`, `volMaxV` | Lowest guaranteed high and highest guaranteed low |
| `max-input` | `maxInputV` | Peer pad's absolute maximum, including when released |
| `output-max` | `outputMaxV` | Peak peer push-pull swing if different from the wire's `railVoltageV` |

- Lint compares VOH ≥ VIH and VOL ≤ VIL for every driver and receiver on
  the same net. Without VOH, it can still flag a supply or signal peak below
  VIH. Missing limits leave the corresponding margin unverified. A 5 V
  tolerant digital input can withstand 5 V but its output still runs from
  the MCU supply. ADC limits continue to use the analog reference.
- Declare a peer's `driveMode` as `push-pull` or `open-drain` when it drives.
  Two continuous push-pull outputs can short. A push-pull high can also
  fight any open-drain low. Active-low polarity alone says nothing about
  the output circuit. A bidirectional MCU pin without a declared mode is
  assumed to release during the peer's turn. Verify that timing separately.
  SPI devices sharing MISO take turns when each one is connected to its
  own chip-select signal. A device with a tied select drives continuously.
- For a shared open-drain line, the pull-up sets the high and each sink
  must meet every other pad's low threshold. Declare the pull-up once per
  wire and omit VOH. A 5 V I²C pull-up needs tolerant pads throughout.
  Keep each side of a level shifter on its own net and specify the limits
  of the pad facing the MCU. Declare each pad's drive mode only once.

For example, a 3.3 V MCU driving a 5 V HCT input with a translator on returning
1.8 V data, two open-drain fault outputs and a TVS at the encoder connector
passes lint. By contrast, a 5 V CMOS input needing 3.5 V (0.7 × 5 V), raw 1.8 V
return data, a push-pull output fighting an open-drain fault line into a 3.6 V
pad, a 5 V encoder on a non-tolerant pin, or a missing connector ESD declaration
each trigger diagnostics.

### Sizing I²C pull-ups

Give the effective pull-up resistance on each wire, including parallel
resistors. PCB extraction combines parallel I²C pull-ups. For a pull-up
outside the PCB, declare its value in Ink or use `pull: "up"` and `pullOhms`
in JSON. The fastest declared `i2cFrequencyHz` on either wire applies to
the bus, defaulting to 100 kHz. Give `i2cCapacitancePf` per wire.

```lisp
(signal I2C1_SDA (pull up 2200) (i2c-capacitance 100))
(signal I2C1_SCL (pull up 2200) (i2c-capacitance 100) (i2c-frequency 400kHz))
```

- The minimum resistance is (Vpull-up − VOL) / 3 mA. At 3.3 V, use at
  least 967 Ω to hold the line low at 0.4 V. At supplies up to 2 V,
  the check uses 20% of the supply for VOL.
- With capacitance declared, the 30–70% rise time is 0.8473 × R × C.
  Exceeding 1000 ns in Standard-mode (up to 100 kHz) or 300 ns in Fast-mode
  (up to 400 kHz) is an error. Without capacitance, lint only warns above
  10 kΩ or 4.7 kΩ respectively. Confirm rise time on the assembled bus.
- For example, a 100 Ω pull-up on a 3.3 V SDA line exceeds the 3 mA sink
  limit, while 100 kΩ on SCL exceeds the Fast-mode rise-time limit.

### Terminating CAN and RS-485 buses

Fit a 120 Ω resistor (100–130 Ω per ISO 11898-2 / TIA-485) across the
differential pair at each physical end only, giving 60 Ω parallel across a
two-ended segment. PCB extraction reads resistors bridging exposed CANH/CANL
or RS-485 A/B pairs automatically; declare off-board or transceiver-side
terminators in Ink with `(terminator REF OHMS)` (repeatable per distinct
reference) or `(termination none)`, or via `terminators: [{ ref, ohms }]`
in JSON. The same `ref` on both lines of a pair counts once and must agree.

```lisp
(signal FDCAN1_TX (direction can) (terminator R_CAN1 120) (terminator R_CAN2 120))
(signal RS485_TX (direction rs485) (terminator R_485_1 120))
```

- Effective parallel resistance at or below 45 Ω (for example three 120 Ω
  terminators in parallel = 40 Ω, or a single ≤ 45 Ω resistor) exceeds
  transceiver drive limits and is an error.
- Missing termination (0 terminators on a modeled bus) or effective
  resistance above 150 Ω warns as under-terminated; individual resistors
  outside 100–130 Ω also warn.
- A resistor that is only named (`R_TERM1` among a signal's components, with
  no `terminator` entry and no note of its value) warns, and the sheet reads
  "term value not given". Nothing says such a part is fitted, or what it is.
  So does a note that says "terminated" and no value, or notes on the two
  wires that disagree.
- One identified CAN termination gives an advisory. For local TX/RX, verify
  the far end. For a CANH/CANL segment, account for both physical ends.
  Only add a second reference when the second resistor actually exists.
- Duplicate references on one signal, conflicting resistances for the same
  reference across a bus, non-positive resistances, or Ink clauses that hide
  or contradict wired PCB resistors fail extraction and schema validation.
- For example, terminating CAN at both physical ends (2 × 120 Ω = 60 Ω)
  and RS-485 at 120 Ω passes; adding a third 120 Ω CAN terminator (40 Ω
  parallel) errors, and leaving RS-485 unterminated warns.

### Sizing a protected switching stage

For example, a 24 V heater driven by a low-side MOSFET behind an eFuse ahead of
both the heater and a buck converter is declared as:

```lisp
(rail VIN 24 (external true) (common-ground true) (max-current 8000)
  (protection efuse 5000 6000 36 7000)
  (load "Q1 heater" 4000 (switch mcu 2.5 0.025 0.8)))
```

- Put `(protection KIND HOLD TRIP DC_VOLTAGE [AMPACITY])` on the rail
  for a shared device, or inside a load for branch protection. Repeat
  the clause for devices in series, listed from the source toward the
  load (in JSON, an array of two or more). Every device is checked, and
  lint warns when an upstream device may open first. At a branch trip,
  the shared devices and source also carry the other loads' continuous
  current. Keep all loads and protection for a rail in one declaration.
  Choose `fuse`, `ptc`, `breaker` or `efuse`. Use the derated hold current and
  the guaranteed trip current for the allowed clearing time. The 5 A
  hold rating covers 4 A plus 50 mA drawn by the buck. Brief motor
  stall peaks stay separate. The device must withstand the magnitude
  of the rail voltage, including on a negative rail.
- Set ampacity to the lowest safe current of the protected wiring,
  traces and connectors. A higher trip current is an error. A trip
  above the source's continuous rating warrants a warning. Check the
  source's fault response and the device's time-current curve. Breaking
  capacity is a separate rating that must cover prospective fault current.
- For `(switch DRIVE VGS_ON RDS_ON MAX_POWER)`, use `mcu` for direct
  ground-referenced drive or give the actual on-state gate-to-source
  voltage magnitude after the driver, including for high-side switches.
  An isolated rail requires the driver's gate-source voltage.
  Use the drive required for the stated hot on-resistance. Threshold
  voltage only indicates the beginning of conduction. Here 3.3 V clears
  2.5 V and 4² × 0.025 Ω dissipates 0.4 W against 0.8 W of cooling.
  With insufficient drive the fully-on estimate can understate heat.
  Use sustained DC load current and check switching losses, startup
  and transient limits separately.
- Append `low-side` or `high-side` with `n-ch` or `p-ch`, and
  `(vgs-max 20)` for the absolute maximum gate-source rating. With
  `mcu` drive the gate swings between ground and logic while a
  conducting source sits at ground (low-side) or the rail (high-side).
  A high-side N-channel switch then cannot turn on above logic and
  needs a gate driver or bootstrap supply. If the source cannot reach
  the rail, the sheet shows the drive calculated at full output and
  marks peak Vgs unknown because the source voltage depends on the load.
  A high-side P-channel gate
  pulled to ground carries the full rail, an oxide error above
  `vgs-max`, and a logic-high gate below the rail leaves it on. A
  stated drive voltage must stay within `vgs-max` too. For example, a 24 V
  valve driver can clamp a high-side P-channel gate at 12 V behind a fuse and
  an eFuse in series.

### Checking a fuse against its wire

A fuse protects a wire only if it opens before the wire overheats. Wire the
load in the Ink model (`ink spec --section Wiring`) and name its pins:

```lisp
(rail V24 24 (protection fuse 5000 10000 32)
  (load "Pump" (pins root/pump/in/+ root/pump/in/-))
  (load "Lamp" (pins root/lamp/in/+ root/lamp/in/-) (state root/start pressed) (max-drop 5)))
```

- The load's current is what its part `(takes ...)` there, or what the wiring
  `(set ...)`s. Each wire's gauge, insulation, length and all the current through it,
  the fuses and breakers on the way, and what shares a hold with it come from the
  wiring as Ink solved it. None of it is typed here, so a thinner or longer wire in the
  model is seen at the next extraction. Give no current for such a load.
- `(state PATH STATE)` is what has to be switched for the load to run, where the machine
  as it is does not run it: a button pressed, a contactor in.
- A load on the board, which no wire goes to, keeps its typed current:
  `(load "U1 MCU" 120)`. Protection on the board stays typed too.
- AWG sizes take the board checker's chassis-wire ratings (UL1007 or
  UL1015 in free air at 30 °C). Metric sizes take IEC 60204-1 Table 6
  (PVC in conduit, method B1, at 40 °C), a size between two rows the lower one. The
  ambient is the wiring's `(ambient ...)`, else 40 °C, and derates by the square root of
  the remaining rise to the insulation rating. Better insulation never lifts a wire above
  its table.
- Conductors that carry current and share a hold or a cable are one bundle; a wire
  always counts its return. AWG wires derate by conductor (0.85 for two or three, down to
  0.5 from ten, as NEC 310.15(C)(1)); metric ones by circuit (IEC 60364-5-52 Table B.52.17).
- The lowest trip ahead of a wire must not exceed its rating, or a fault
  between the two heats the wire indefinitely (`protection-ampacity`). What opens the
  supply protects a return of its own. On a wire that loads share, as a common return,
  devices in a row count as the lowest, and those of different loads as their sum. One that is
  also on the way of a load the contract does not name, behind a switch or not, counts as
  unprotected unless a fuse on that load's way too bounds it. A continuous load over the rating is `wire-ampacity`. A
  wire with no device ahead of it warns `wire-unprotected`, as the one from a supply to
  its first fuse does.
- The drop counts every wire there and back, with the copper at
  its running temperature: ambient plus the rise to the insulation rating
  scaled by (current / rating)². Over `(max-drop 3)` percent of the rail is
  `wire-voltage-drop`.
- What nobody says is a warning, not a pass: `wire-size-unknown`, `wire-load-unknown`
  (a load on the same wire says no amps) and `protection-rating-unknown`.
- A contract with no model gives the wiring's `ampacity` as the last number of
  `(protection ...)`, or `ampacityMa` in JSON. Without it, `protection-ampacity-unknown`.

Lint looks for these faults. That it finds none does not say the wiring is safe, and
neither does `ink require`, which searches the same circuit for others: a live chassis, a
stop button that leaves a motor live, a bare pin.

### Protecting a switched winding

Mark a solenoid, relay coil or unidirectional brushed motor explicitly.
For example, a 24 V solenoid branch declares its inductive load, flyback
diode and switch together:

```lisp
(rail VIN 24
  (load "Q1 solenoid" 1000 (inductive true) (flyback 60 2000 positive)
    (switch mcu 2.5 0.05 0.5 low-side n-ch (vds-max 60))))
```

- With a switch and `inductive: true`, omitting flyback protection is an
  error. Load names alone never enable these checks. For a driver with
  a rated internal clamp use `(flyback integrated)` or `"flyback": "integrated"`.
  A lone MOSFET's body diode does not provide this path.
- For a discrete diode, give reverse voltage and forward current. Each
  must cover at least the rail magnitude and branch current respectively.
  The optional third argument locates the cathode band on the energized
  winding. Use `positive`. On a negative rail, the winding's positive
  terminal is the ground side. Connect the band there. A declared
  `negative` shorts the supply at turn-on.
  In JSON the load's `flyback` object has `reverseVoltageV`, `forwardCurrentMa`
  and optional `cathode`. DC inlet reverse-polarity protection is independent.
- The declaration is a claim. Extraction proves it from the board: a diode
  (with `anode` and `cathode` pins) from the rail, or for high-side from
  ground, to a node a transistor switches to the winding's other supply
  terminal. A load that names a diode or switch (`"Q3 brake"`) binds only
  to the diodes across that part's winding: with none recognised there, no
  other diode on the rail stands in. A load naming neither binds only when it
  is the rail's one declared winding and the board switches one winding from
  that rail. Extraction records it as `flyback.diode` (`ref`, `anodeNet`,
  `cathodeNet`, `cathode`, and `stamp`, a digest of those facts with the
  rail and load), and the board wins over the declaration: a band on the
  switched node of a low-side winding is a `flyback-polarity` error naming
  the diode and its nets. Without a bound diode (none on the board, several
  windings, unlabeled pins, or a hand-written contract) lint warns
  `flyback-unverified` and the wiring sheet shows `UNVERIFIED`, never green.
  A `flyback.diode` written by hand has no stamp, and one edited or copied to
  another load no longer matches its stamp: lint treats either as a claim
  (unverified; believed only when it says reversed). Never write a stamp:
  extract from the board. The stamp records where the facts came from; it is
  not a signature against deliberate forgery.
- The switch's optional `vdsMaxV` must cover the rail magnitude. Inductive
  loads warn below 125% of that voltage, even with an integrated clamp.
  Verify actual peak Vds, turn-off current, clamp energy and repetition rate
  separately. A reversing bridge needs a path for both current directions.

Omitting the diode, reversing or undersizing it, or leaving Vds below the rail
or the 125% headroom threshold all trigger diagnostics.

## Options

Every valued option is taken as `--flag value` or `--flag=value`. `-V`/`--version` prints
the version; `-h`/`--help` (or `ink hw help`, `ink hw sim --help`) the usage.

| Option | Actions | Meaning |
|---|---|---|
| `--contract FILE.json` | generate, diagram, check, lint, sim | a contract instead of extracting one |
| `--cad FILE.ink` | extract, generate, diagram, check, lint | Ink CAD source to extract from (not accepted by `sim`) |
| `--pcb FILE` | all | PCB source (`.tsx` or `.circuit.json`; required to extract or run `sim`) |
| `--mcu REF`, `--board ID`, `--name N`, `--ecosystem E`, `--logic-voltage V` | extract, generate, diagram, check, lint | extraction hints (`--board` also overrides the board on `diagram`/`lint`; not accepted by `sim`) |
| `--root DIR` | all | project root boundary; refuses paths outside `DIR` |
| `--out PATH` / `-o` | extract (file), generate (dir), diagram (file or dir) | where to write |
| `--format svg\|md\|both` / `-f` | diagram | wiring documentation format (default `svg`, or `md` when `--out` ends with `.md`) |
| `--title TEXT` | diagram | custom title for the wiring sheet |
| `--targets c,esphome,rust,python` | generate | bindings to write (default all) |
| `--allow-lint-errors` | generate | write bindings even though lint has errors |
| `--dir DIR` | check | the committed `hardware.json` and bindings |
| `--json` | all | one JSON document on stdout |
| `--firmware CMD` | sim | the firmware command line: repeat per word, or once to split on spaces; words after `--` follow it |
| `--command [STEP:]NAME[=TARGET]`, `--init ACT=POS`, `--switch [STEP:]NAME=on\|off` | sim | repeatable inputs |
| `--expect ACT=+\|-`, `--dt S`, `--steps N`, `--settle`, `--target-tolerance UNITS`, `--stop-on-fault`, `--timeout-ms MS`, `--pin-max-ma MA`, `--trace` | sim | run control (`--target-tolerance` checks final position on a single actuator; `--trace` keeps every step in the JSON) |

### Checking pins and motion

For a carrier wired contact for contact to a catalog header, declare
`(header J1)` beside `(mcu-ref U1)` in the board data. Lint compares each
signal's numbered contact with the catalog's J1 pinout. A complete single
row can also identify its header from the catalog. Without a header,
`physicalPin` still records the source port number for drift checks when
available. This does not verify the purchased part or exported copper.

`--settle` requires ten consecutive stationary, undriven steps after the
last command or switch event with firmware state `idle` or `idle ...`.
Missing state or an unfinished move cannot confirm settling. Use a fixed
step count alone for firmware without this signal. For one actuator,
`--command goto=700 --target-tolerance 5` also checks final position within
5 actuator units. JSON reports the signed error and `goal.reached` (null
without a tolerance). `ok` reports absence of faults. `passed` also requires
all requested checks to succeed.

## What gets written

Both wiring sheet formats list lint diagnostics and show the numbered
connector contacts found during extraction, such as `J4.1` and `J4.3`.
Re-extract older contracts to pick up contact numbers. A row ending at a
transceiver describes the MCU signal only. Check the field wiring separately.

`extract --out FILE`: the contract (without `--out` it is printed). `generate --out DIR`:
`hardware.json` and `hardware_pins.h`, `.yaml`, `.rs`, `.py` (per `--targets`), each
byte-for-byte deterministic and stamped with `CONTRACT_HASH`. `generate` lints first, prints
each diagnostic to stderr, and writes nothing (exit 1) while lint has errors unless
`--allow-lint-errors`. `check`, `lint`, `sim`: nothing.

Every contract form takes only the clauses it reads. A misspelled one fails every
command rather than switching its check off silently:
`rail BUS load solenoid: unknown clause 'inductve' (did you mean 'inductive'?)`.
JSON rails, loads, switches and flyback diodes reject unknown fields the same way.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | ok: no drift, lint clean, no SIL faults |
| 1 | drift, lint errors, SIL faults or unmet expectations (`passed: false`) |
| 2 | usage or extraction error |

## JSON answers (`--json`)

Every answer has `command` and `passed`, beside the result's own keys:

- `extract --out`: `{"command": "extract", "ok": true, "passed": true, "contractHash": "...", "files": {"contract": "hardware.json"}}`
- `generate`: `{"command": "generate", "passed": true, "ok": true, "contractHash": "...", "outDir": "generated", "files": {"hardware.json": "generated/hardware.json", "hardware_pins.h": "..."}, "written": ["generated/hardware.json", ...], "lint": {"ok": true, "errors": [], "warnings": []}}` (refused: `ok: false` with `error` and `lint`)
- `diagram`: `{"command": "diagram", "ok": true, "passed": true, "contractHash": "...", "format": "svg", "summary": {...}, "files": {"svg": "wiring.svg"}}` (for `--format both`, `files` has `svg` and `md`; without `--out`, `content` replaces `files`)
- `check`: `{"command": "check", "passed": false, "ok": false, "diffs": [...], "stale": [...], "fresh": [...]}`
- `lint`: `{"command": "lint", "passed": true, "ok": true, "boardId": "...", "errors": [], "warnings": [...]}`
- `sim`: `{"command": "sim", "passed": true, "ok": true, "stepsRun": 150, "totalTimeS": 1.5, "finalPositions": {...}, "finalEndstops": {...}, "finalLeds": [...], "faults": []}`

On a usage error, `{"command": "...", "passed": false, "error": "..."}`.

## Minimal example

Save `board.tsx` and `rig.ink` in an empty folder:

```tsx
// board.tsx
export default () => (
  <board width="40mm" height="30mm">
    <chip name="U1" footprint="pinrow4" pinLabels={{ pin1: "3V3", pin2: "GND", pin3: "GPIO4", pin4: "GPIO6" }} />
    <pushbutton name="SW_BTN" footprint="pushbutton" />
    <resistor name="R_PU" resistance="10k" footprint="0603" />
    <resistor name="R_LED" resistance="330" footprint="0603" />
    <led name="LED1" color="green" footprint="0603" />
    <trace from=".U1 > .3V3" to="net.V3V3" />
    <trace from=".U1 > .GND" to="net.GND" />
    <trace from=".U1 > .GPIO4" to="net.BTN" />
    <trace from=".SW_BTN > .pin1" to="net.BTN" />
    <trace from=".SW_BTN > .pin2" to="net.GND" />
    <trace from=".R_PU > .pin1" to="net.BTN" />
    <trace from=".R_PU > .pin2" to="net.V3V3" />
    <trace from=".U1 > .GPIO6" to=".R_LED > .pin1" />
    <trace from=".R_LED > .pin2" to=".LED1 > .anode" />
    <trace from=".LED1 > .cathode" to="net.GND" />
  </board>
)
```

```ink
; rig.ink
(import "std")
(body enclosure (shape (box 50 40 20)))
(assembly root (instance box enclosure))
(def hw-contract (data
  (board (board-id "ESP32-S3-DevKitC-1-N8R8") (mcu-ref U1) (logic-voltage 3.3))))
```

Then extract, lint, generate bindings, draw the wiring sheet, and verify zero drift:

```sh
ink hw extract rig.ink board.tsx --out hardware.json --json
ink hw lint hardware.json --json                                 # ESP32-S3 pins: clean
ink hw generate hardware.json --out generated --json             # hardware.json + C/ESPHome/Rust/Python bindings
ink hw diagram hardware.json --format svg --out wiring.svg --json
ink hw check rig.ink board.tsx --dir generated --json            # zero drift
```

## Install

To install independent copies, run these commands from the checkout with
Bun available. Keep the two plugins in the same plugin directory.

```sh
ink plugins install path/to/electronics
ink plugins install path/to/plugins/hw
export INK_PATH="/path/to/catalog"   # optional: built-in board profiles work without a catalog
ink hw --help
```

The installed plugin reads optional board pin data from the catalog on `INK_PATH`
(or a sibling `catalog/` directory). It also includes 15 built-in board profiles.

`plugins/hw/install.sh` installs this guide and a `bin/hw-contract` wrapper into
`${INK_PLUGINS_DIR:-~/.ink/plugins}` (`--dir DIR` for another; set `INK_PLUGINS=DIR` so
`ink` discovers plugins installed outside `~/.ink/plugins`). The wrapper runs this
checkout's source (compiling boards with the sibling `electronics` plugin's pinned
tscircuit when present, and reading optional catalog pin data from `INK_PATH`), so it
works from any directory; reinstall if the checkout moves. `--status` prints what is
installed as JSON (with its `source`), `--uninstall` removes it. Needs Bun (installed if
missing unless `--no-bun-install`).
