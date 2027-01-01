# hw-contract

One hardware-software contract (`hardware.json`) read from the design itself: the
electrical half from a tscircuit board (`.tsx` or `.circuit.json`), the mechanical
half from an Ink CAD file (`.ink`). Firmware bindings are generated from it, a
linter checks every pin against the board's real pin facts, a drift check
fails when the hardware changes under committed firmware, and the SIL bridge
(`src/sil/`) runs firmware against the same contract in a closed loop.

```sh
HW="plugins/hw/bin/hw-contract"
$HW extract  --cad shade.ink --pcb controller.tsx -o hardware.json
$HW generate --cad shade.ink --pcb controller.tsx --out firmware/ --json  # hardware.json + 4 bindings
$HW diagram  --contract firmware/hardware.json --format svg -o wiring.svg # shop-floor SVG/MD wiring sheet
$HW check    --cad shade.ink --pcb controller.tsx --dir firmware/ --json  # exit 1 on drift
$HW lint     --contract firmware/hardware.json --json                     # exit 1 on pin-safety errors
$HW sim      --contract firmware/hardware.json --pcb controller.tsx --command open --settle --json -- python3 fw.py
```

`--settle` requires firmware to report `idle` or `idle ...` while at rest.
Use `--target-tolerance` to check the final position on a single axis.

Exit codes: `0` ok, `1` drift / lint errors / SIL faults or unmet expectations, `2` usage or extraction error.
Pass `--json` to any action for machine-readable output with `passed` (and `files` where files are written); `extract` without `--out` prints the contract itself.
As an `ink` plugin it is `ink hw ACTION ...` (CLI and MCP, files given bare, `sim --firmware CMD` in place of `--`):
`./install.sh` installs it, and [GUIDE.md](GUIDE.md) is what `ink spec --section HW-Contract` shows. Extraction warnings go to stderr so stdout stays valid JSON.

## What is read from where

**Board inputs.** Extraction and simulation use the same [board selection](GUIDE.md#choosing-the-board).
A build summary records the hash of the board constraints. The firmware hash
covers the entire hardware contract. Rebuild the circuit after wiring edits.

**Board (graph analysis, `src/extract/`).** The extractor and simulator share
the netlist builder in `electronics/src/circuit.ts`. The MCU is `--mcu`, else the chip
or pin header with the most GPIO-like pins. Each MCU pin's net is walked directly
and through one series resistor:

| Topology on the pin | Direction | Polarity | `polaritySource` |
| --- | --- | --- | --- |
| switch to GND, pull-up to a rail | input | active-low | `inferred-pullup` |
| switch to a rail, pull-down to GND | input | active-high | `inferred-pulldown` |
| LED anode from the pin, cathode to GND | output | active-high | `inferred-led-source` |
| LED cathode into the pin, anode to a rail | output | active-low | `inferred-led-sink` |
| NMOS gate / NPN base | output | active-high | `inferred-transistor` |
| PMOS gate / PNP base | output | active-low | `inferred-transistor` |

Polarity is the pin level when the thing is *active*, so a normally-closed switch
flips its pull's polarity. A signal's `railVoltageV` is what the pin can see (a
pull-up to 5 V makes it 5). A driven pin's `maxCurrentMa` (what its load draws,
the linter's input) is measured, not estimated: the electronics plugin's DC solver (the
one the SIL bridge uses) runs with every rail on, the pin at its active level and
the other outputs at their inactive level. Net names add
only what topology cannot see: buses (I2C, SPI, UART, PWM, ADC, STEP/DIR) and
motor roles (FWD, REV, PWM, EN). tscircuit's own `is_power` flag is ignored: it
marks signals such as `SENSE_5V` as rails.

**CAD (`.ink`, `src/ink/`).** Model extraction runs `ink check --load --imports`
using `ink` on the executable path or `INK_BIN`. See [Resolving mechanics](GUIDE.md#resolving-mechanics)
for nested placements, repeated names and legacy sketches. A `(def hw-contract (data ...))` (or `(attr hw-contract (data ...))`)
holds what a board cannot say: `(board (board-id ..) (mcu-ref ..))`, `(rail NAME V)`,
`(actuator NAME ...)`, `(endstop NAME ...)`, `(indicator ...)`, and `(signal NAME ...)`
overrides. Joints come from the model itself: `(slide z travel) (limits -5 1205)`
gives an actuator its travel, a turn joint’s `(effort-limits ..)` its continuous torque, and
`(frame endstop-NAME (at (move X Y Z)))` an endstop's position along its slide
axis. Mechanical units are converted (mm, cm, in, deg, rad, rpm, N*m, N*mm);
write electrical values bare in their base units (V, mA, Ω, W, pF, Hz — Ink has no
electrical unit suffixes). A DC motor's stall current is V/R when only one is given. Missing required
numbers are an error naming each one, never a default.
See [GUIDE.md](GUIDE.md#minimal-example) for a self-contained runnable example.

## Bindings (`src/codegen.ts`)

| Target | File | Use |
| --- | --- | --- |
| C / C++ | `hardware_pins.h` | C99 `HW_PIN_<SIG>`, `HW_PIN_<SIG>_ACTIVE_LOW`, `HW_IS_ACTIVE_<SIG>(raw)`, actuator/endstop macros + `extern "C"` & C++17/20 `hw_contract::` `inline constexpr` namespace |
| ESPHome | `hardware_pins.yaml` | `substitutions:` package: `${pin_<sig>}`, `${pin_<sig>_inverted}` |
| Rust | `hardware_pins.rs` | `no_std`-safe consts and `is_active_<sig>(raw_high)` |
| Python | `hardware_pins.py` | MicroPython / CircuitPython / CPython: `PIN_*`, `SIGNALS`, `ACTUATORS`, `ENDSTOPS`, `is_active()` |

Every file carries `CONTRACT_HASH` and is byte-for-byte deterministic, which is
what `check` compares.

## Pin-safety & bus lint (`src/lint.ts`, `src/catalog.ts`, `src/boards/`)

Errors: flash- or PSRAM-wired pins, driving an input-only pin (including driven
SPI/UART/CAN TX and RS-485 TX/DE lines), motor drive / active-low input / output
on a boot-strapping pin, a signal or SPI MISO input above the logic voltage on a
non-5 V-tolerant pin (and any ADC input above its conversion range, even on
5 V-tolerant digital pads), PWM or ADC on a pin without one (including actuator
`driveSignals.pwm`), sourcing from sink-only backup-domain pins, per-pin
source/sink current over maximum (`over-current`), combined GPIO-bank or
package-total current over maximum (`gpio-bank-overcurrent`), power-rail or
onboard 3.3 V LDO current budget exceeded (`rail-overcurrent`), mismatched I2C
or CAN rail voltages across shared bus lines, pull-downs on open-drain I2C
lines, missing SPI clock (`SCK`/`SCLK`) when `MOSI`/`MISO` are declared,
shared/conflicting SPI chip-select (`CS`/`SS`) pins, unpaired CAN `TX`/`RX` or
`CANH`/`CANL` lines (`can-unpaired`), half-duplex RS-485 buses missing a driven
`DE`/`RE` direction-enable pin (`rs485-missing-de`), unpaired or inverted RS-485
differential `A`/`B` polarity (`rs485-polarity`), and an unknown board or pin
(nothing unchecked passes). Warnings: an input on a strapping pin, ADC2 with
Wi-Fi, boot glitches under a motor, floating inputs on pins without internal
pulls, RP2350-E9 weak/internal pull-down inputs, pins shared with the console,
native USB/SWD/JTAG or an on-board part, current over the recommended level,
actuator peak stall current over a rail limit when continuous load fits,
unpaired I2C SDA/SCL, missing pull-ups on open-drain I2C lines,
under-voltage SPI MISO inputs, UART TX-to-TX / RX-to-RX miswiring patterns,
mismatched UART/RS-485 baud rates or rail voltages, and I2C/SPI/UART/CAN/RS-485
signals placed on pins lacking hardware peripheral support.

- **I2C** checks each net for an external, fixed onboard or declared pull-up.
  For a software-driven line, declare `(signal I2C1_SDA (drive-mode open-drain) (pull up))`.
  Push-pull outputs on the same net fail with `i2c-drive`. The pull-up, MCU
  and known peripheral I/O rails must agree. Extraction reads VIO and VDDIO.
  JSON signals can also supply `i2cDevices` entries with `ref`, `voltageV` and
  `driveMode`. Unknown device drive modes remain unverified. Numeric
  [pull-ups](GUIDE.md#sizing-i²c-pull-ups) enable sink current and rise time checks.
- **CAN and RS-485** error when effective parallel termination is ≤ 45 Ω
  (such as three 120 Ω terminators in parallel = 40 Ω) and warn on missing
  termination, individual resistors outside ISO 11898-2's 100–130 Ω, or more
  than two terminators above 45 Ω (`can-termination`, `rs485-termination`). A bus index anywhere in the name
  (`RS485_A1`, `RS485_1_A`, `CAN_H1`) keeps buses apart. Exposed
  differential pairs use actual resistor bridges. Each `terminators` entry
  has a `ref` and `ohms`, counted once across both lines. For field wiring
  beyond a transceiver, declare a termination note such as `120 ohm termination`
  or `split 60 Ω + 60 Ω` (RKM codes such as `120R` and `4k7` are read). A part
  known only by a name such as `R_TERM1` or `R_SPLIT1` is no termination: lint warns
  that it has no value. A bare RS-485 A/B pin assignment without devices
  or field wiring leaves termination unknown.
- **Inductive outputs** connected to a winding (such as K1, RLY1, SOL1, M1,
  FAN1, PUMP1, VALVE1, a magnetic buzzer BZ1 or a speaker LS1) without a
  recognized drive stage fail with `inductive-load`. Use a rated
  driver with flyback protection. The linter recognizes relay modules such
  as RELAY_MODULE1, SSR_1 and OPTO_RELAY1. For a custom module, declare
  `(signal ENABLE (direction output) (component K1 (integrated-driver true)))`.
  A part is a winding or not whatever its reference says when declared:
  `(component BZ1 (inductive false))` for a piezo buzzer, `(inductive true)`
  for a coil under any name (a board part's `inductive` prop does the same).
  JSON signals use `componentFacts` entries with a connected `ref` and
  `integratedDriver`, `isolated` or `inductive`. These facts describe the logic input.
  Pin current limits and checks on other windings still apply.
  For a switched rail load, [declare the winding and flyback path](GUIDE.md#protecting-a-switched-winding)
  to check diode ratings, cathode orientation and MOSFET drain voltage.
- **ADC inputs** use the lowest known VREF, VDDA or catalog logic voltage.
  An MCU reference pin on a differently named net supplies `board.adcReferenceV`.
  Lint reports `voltage-mismatch` above full scale or below −0.3 V.
  Extraction assumes a sensor or potentiometer can swing to either
  supply rail and calculates both limits through the resistor network.
  A series resistor alone leaves the full swing at the input.
  If the sensor has a narrower output range, declare the guaranteed limits
  at the MCU pin with `(signal PRESSURE (direction adc) (min-voltage 0) (voltage 2.8))`
  or JSON `minVoltageV` and `railVoltageV`. Each declaration replaces only
  its own inferred limit. Neither can hide an unsafe wired rail or divider.
- **A load's wiring** is read from the Ink model it is wired in, by the load's pins:
  each wire's gauge, length and all it carries, and the fuses on the way.
  [Name a load's pins](GUIDE.md#checking-a-fuse-against-its-wire) and lint rates every
  wire against its load, the protection ahead of it and the voltage drop.
- **External power** needs a common return to the MCU. Declare
  `(rail VIN 12 (external true))` and a ground rail, or state the return
  explicitly with `(common-ground true)`. Names like EXT_5V imply external
  power. A disconnected supply negative, two-pin J_PWR return, divider
  return or powered peripheral ground triggers `missing-common-ground`
  even if another net is called GND. A 0 Ω link, ferrite bead or MCU
  VSSA pin joins a split ground. For deliberate galvanic isolation,
  declare `(isolated true)` on the rail or the relevant signal's component.
  Declare a [reverse-polarity blocker](GUIDE.md#checking-a-reverse-polarity-blocker)
  to check input voltage, continuous current, gate stress and heat.
  These checks cover static connectivity and declared voltages. They do
  not simulate power-up timing or transients.

Pin facts load live from `parts/{board,sbc}/mcu-metadata.json` on `INK_PATH` (or a sibling `catalog/` directory, covering 35+ vendor-sourced and built-in boards), non-destructively enriched with datasheet-verified limits, onboard 3.3 V regulator budgets, GPIO-bank ceilings, aliases, errata, and reserved silicon pins from `src/boards/` (15 built-in boards: ESP32-S3-DevKitC-1-N8R8, ESP32-DevKitC-V4-WROOM-32, Seeed-XIAO-ESP32-C3, ESP32-C6-DevKitC-1, Raspberry-Pi-Pico, Raspberry-Pi-Pico-2, Raspberry-Pi-Pico-2-W, RP2350B-QFN80, STM32H743-Nucleo, STM32F411-BlackPill, Teensy-4.0, Teensy-4.1, Arduino-Uno-R3, Raspberry-Pi-4B, Raspberry-Pi-5). Both `hw-contract lint` and the SIL electronics bridge use these per-pin limits.

See [supply and connector declarations](GUIDE.md#sizing-supplies-and-protecting-external-ports)
for cascaded regulators, signed motor and driver limits, rail headroom
and protection checks on DC inputs, fieldbus and sensor ports.

## Pinout & Harness Wiring Diagrams (`src/diagram.ts`)

`hw-contract diagram` generates deterministic, XSS-safe shop-floor wiring sheets
directly from a verified contract (`--format svg|md|both`): MCU pin, header
contact, signal name, bus/rail group, direction & polarity, voltage domain,
current draw, pull-up/down or CAN/RS-485 termination, inputs labelled
E-stop (not what they cut: a contract cannot show that), target connector/devices, and live power-rail/GPIO-bank budget utilization.

## Tests

`bun run typecheck` checks source in strict mode using the TypeScript and Bun
types installed by the sibling `electronics` plugin.

In a development checkout that includes `tests/`, `./test.sh` compiles boards
with the pinned tscircuit (routing and parts engine off, no network) and checks
the generated C header (`gcc`/`g++`), Rust module (`rustc`), Python module
(`python3`), and ESPHome YAML (`Bun.YAML.parse`) against the contract; compiler
checks skip only when the toolchain is not installed.
