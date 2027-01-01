// Datasheet-verified built-in MCU / dev-board pin-safety profiles.
//
// Every pin number, strapping rule, memory reservation, voltage tolerance, and
// current ceiling here is traced to the vendor's published silicon datasheet and
// dev-board schematic:
//
//   ESP32-S3-DevKitC-1-N8R8:
//     - ESP32-S3 Series Datasheet (DC Characteristics: I_OH max 40 mA, I_OL max 28 mA;
//       §2.4 Strapping Pins: GPIO0, GPIO3, GPIO45, GPIO46; SPI0/1 flash: GPIO26-32;
//       ADC1: GPIO1-10, ADC2/Wi-Fi conflict: GPIO11-20; USB-JTAG: GPIO19/20; UART0: GPIO43/44)
//     - ESP32-S3-WROOM-1 Datasheet v1.3 + ESP32-S3-DevKitC-1 v1.1 User Guide
//       (N8R8 octal PSRAM: GPIO33-37; onboard RGB LED: GPIO38 on v1.1, GPIO48 on v1.0)
//
//   ESP32-DevKitC-V4-WROOM-32:
//     - ESP32 Series Datasheet v4.x + ESP32-DevKitC V4 User Guide
//       (SPI flash: GPIO6-11; GPIO34-39 input-only, no internal pull; straps: GPIO0/2/5/12/15)
//
//   Seeed-XIAO-ESP32-C3:
//     - ESP32-C3 Datasheet v1.x + Seeed XIAO ESP32C3 Pinout
//       (D0-D10 -> GPIO2,3,4,5,6,7,21,20,8,9,10; straps: GPIO2/8/9; UART0: GPIO20/21)
//
//   Raspberry-Pi-Pico (RP2040):
//     - RP2040 Datasheet (§5.5.3.4: 3.3 V non-5V-tolerant, 12 mA max per pin, 4 mA default,
//       50 mA combined IOVDD max across all GPIOs) + Raspberry Pi Pico Datasheet
//       (GP23 SMPS PS, GP24 VBUS sense, GP25 LED, GP29 VSYS/3 ADC3; ADC0-2 on GP26-28)
//
//   Raspberry-Pi-Pico-2 (RP2350A) & Raspberry-Pi-Pico-2-W (RP2350A + CYW43439) & RP2350B-QFN80:
//     - RP2350 Datasheet (§1.4 Pinout, §14.9.3.1: 12 mA max per pin, 4 mA default, 50 mA combined
//       IOVDD max; FT pads GP0-25 on RP2350A / GP0-39 on RP2350B tolerate 5 V inputs ONLY while
//       IOVDD=3.3 V; STD ADC pads GP26-29 on RP2350A / GP40-47 on RP2350B are strictly NOT 5 V
//       tolerant; Erratum RP2350-E9 on A2 stepping: internal pull-down can latch near 2.1 V ->
//       require external <= 8.2 kOhm pull-down) + Pico 2 / Pico 2 W Datasheets
//       (Pico 2 W reserves GP23/24/25/29 for the Infineon CYW43439 Wi-Fi/BT SPI bus)
//
//   STM32H743-Nucleo (NUCLEO-H743ZI2 MB1364, STM32H743ZIT6 Cortex-M7 480 MHz):
//     - STMicroelectronics STM32H742xI/G STM32H743xI/G Datasheet DS12110 (Table 9 Pin Definitions:
//       TT_a non-5V-tolerant DAC pads PA4 & PA5; FT/FT_a 5V-tolerant digital pads when not in analog
//       mode; backup-domain PC13/14/15 max 3 mA sink & must NOT source current; Table 20 Current
//       Characteristics: I_IO max +/-20 mA, I_VDD/I_VSS 140 mA package total; FDCAN1/FDCAN2 on
//       PD0/PD1, PB8/PB9, PA11/PA12, PB5/PB6, PB12/PB13; Table 11 AF mapping for TIM/I2C/SPI/UART)
//     - ST UM2407 Nucleo-144 User Manual (LD1 green PB0, LD2 yellow PE1, LD3 red PB14, B1 user
//       button PC13, ST-LINK VCP USART3 on PD8/PD9, USB OTG FS on PA11/PA12, SWD on PA13/PA14,
//       32.768 kHz LSE crystal on PC14/PC15, 500 mA 3.3 V external rail budget)
//
//   STM32F411-BlackPill (WeAct Black Pill V3.0/V3.1, STM32F411CEU6 UFQFPN48):
//     - STMicroelectronics STM32F411xC/xE Datasheet DS10314 (Table 8 Pin Definitions: TC non-5V
//       pads PA0 & PB5, FT 5V-tolerant digital pads except analog/oscillator mode, backup-domain
//       PC13/14/15 max 3 mA sink & must NOT source current; Table 9 Alternate Function Mapping
//       for TIM1-5/9-11 PWM; Table 12/14 Current Characteristics: I_IO max +/-25 mA, I_VDD/I_VSS
//       100 mA max; Table 56 characterized +/-8 mA; UFQFPN48 has no PB11 — pin 22 is VCAP1)
//     - WeAct Studio MiniF4x1Cx V3.0/V3.1 Schematic (PC13 active-low blue LED, PC14/15 32.768 kHz
//       LSE crystal, PA0 active-low KEY button, PB2 BOOT1 10k pull-down, PA11/12 USB-C OTG FS,
//       PA13/14 4-pin SWD header, PA9/10 USART1 ROM bootloader)
//
//   Teensy-4.0 & Teensy-4.1 (NXP i.MX RT1062):
//     - PJRC Teensy 4.0 / 4.1 Specifications + teensy4 core pins_arduino.h / pwm.c
//       (strictly 3.3 V, NOT 5 V tolerant; 4 mA max output current; 100 mA I/O rail budget;
//       250 mA 3.3 V regulator budget; Pin 13 orange LED; Teensy 4.0: D0-D23 edge + D24-D33
//       bottom pads + D34-D39 underside SDIO; Teensy 4.1: D0-D41 edge + D42-D47 native SDIO
//       + D48-D54 QSPI memory)
//     - NXP IMXRT1060CEC Datasheet Table 22 (Single voltage GPIO DC parameters: I_OH/I_OL max +/-4 mA at DSE=111)
//
//   Arduino-Uno-R3 (ATmega328P):
//     - ATmega328P Datasheet (§29.1: 5 V logic, 40 mA abs-max/pin, 20 mA rec, 200 mA VCC/GND total,
//       100 mA per port bank: Port C + D0-D4, Port B + D5-D7; onboard LP2985 3.3 V LDO 50 mA)
//
//   Raspberry-Pi-4B (BCM2711):
//     - BCM2711 / Raspberry Pi GPIO docs (3.3 V non-5V-tolerant, 16 mA max/pin, 8 mA rec, 50 mA total)
//
//   Raspberry-Pi-5 (BCM2712 + RP1 I/O controller):
//     - Raspberry Pi 5 Documentation + RP1 Peripherals Datasheet (Table 4: PWM0_CHAN0-3 on
//       GPIO12/13/14/15/18/19; 40-pin J8 header; strictly 3.3 V non-5V-tolerant; 16 mA max/pin,
//       8 mA rec, 50 mA combined GPIO total; fixed 1.8 kOhm on-board I2C1 pull-ups on GPIO2/3;
//       HAT ID EEPROM ID_SD/ID_SC on GPIO0/1; SPI0 GPIO7-11, SPI1 GPIO16-21; UART0 GPIO14/15)
//
//   ESP32-C6-DevKitC-1 (ESP32-C6-WROOM-1, RISC-V Wi-Fi 6 / BLE 5.3 / Thread / 2x TWAI CAN):
//     - ESP32-C6 Series Datasheet (§2.3 Pin Layout, §2.6 Strapping Pins: GPIO4/5/8/9/15;
//       §4.4 DC Characteristics: I_OH max 40 mA, I_OL max 28 mA, 3.3 V non-5V-tolerant;
//       ADC1_CH0-6 on GPIO0-6; native USB Serial/JTAG on GPIO12/13; UART0 on GPIO16/17;
//       SPI0/1 module flash on GPIO24-30; GPIO matrix supports I2C/SPI/UART/PWM/TWAI CAN)
//     - ESP32-C6-DevKitC-1 v1.2 User Guide (RGB LED on GPIO8, BOOT button on GPIO9, 500 mA 3.3 V LDO)

import type { BoardMeta, PinMeta } from "./types.ts";

interface PinExtra {
  headerPin?: string;
  maxCurrentMa?: number;
  maxSinkCurrentMa?: number;
  maxSourceCurrentMa?: number;
  fiveVoltTolerant?: boolean;
}

type PinSpec = [
  name: string,
  gpio: number | undefined,
  caps: string,
  flags?: string,
  aliases?: string[],
  notes?: string,
  extra?: PinExtra,
];

const pin = ([name, gpio, caps, flags, aliases, notes, extra]: PinSpec): PinMeta => {
  const p: PinMeta = {
    name,
    capabilities: caps.split(" ").filter(Boolean),
    flags: (flags ?? "").split(" ").filter(Boolean),
  };
  if (gpio !== undefined) p.gpio = gpio;
  if (extra?.headerPin) p.headerPin = extra.headerPin;
  const allAliases = [...(aliases ?? []), ...(extra?.headerPin ? [extra.headerPin] : [])];
  const uniq = [...new Set(allAliases.filter((a) => a.toUpperCase() !== name.toUpperCase()))];
  if (uniq.length) p.aliases = uniq;
  if (extra?.maxCurrentMa !== undefined) p.maxCurrentMa = extra.maxCurrentMa;
  if (extra?.maxSinkCurrentMa !== undefined) p.maxSinkCurrentMa = extra.maxSinkCurrentMa;
  if (extra?.maxSourceCurrentMa !== undefined) p.maxSourceCurrentMa = extra.maxSourceCurrentMa;
  if (extra?.fiveVoltTolerant !== undefined) p.fiveVoltTolerant = extra.fiveVoltTolerant;
  if (notes) p.notes = notes;
  return p;
};

const IO = "input output pwm";

// Espressif ESP32-S3-DevKitC-1 J1 / J3 header pinout (v1.0/v1.1 User Guide).
const ESP32S3_HEADER_PINS: Record<number, string> = {
  0: "J3.14", 1: "J3.4", 2: "J3.5", 3: "J1.13", 4: "J1.4", 5: "J1.5", 6: "J1.6", 7: "J1.7",
  8: "J1.12", 9: "J1.15", 10: "J1.16", 11: "J1.17", 12: "J1.18", 13: "J1.19", 14: "J1.20",
  15: "J1.8", 16: "J1.9", 17: "J1.10", 18: "J1.11", 19: "J3.20", 20: "J3.19", 21: "J3.18",
  35: "J3.13", 36: "J3.12", 37: "J3.11", 38: "J3.10", 39: "J3.9", 40: "J3.8", 41: "J3.7",
  42: "J3.6", 43: "J3.2", 44: "J3.3", 45: "J3.15", 46: "J1.14", 47: "J3.17", 48: "J3.16",
};

function esp32s3(): PinMeta[] {
  const pins: PinMeta[] = [];
  for (let g = 0; g <= 48; g++) {
    if (g >= 22 && g <= 25) continue; // not bonded out on the ESP32-S3 package
    let caps = IO;
    if (!(g >= 26 && g <= 34)) caps += " i2c spi uart can";
    const flags: string[] = [];
    let notes: string | undefined;
    if (g >= 1 && g <= 10) caps += " adc";
    if (g >= 11 && g <= 20) { caps += " adc"; flags.push("adc2-wifi-conflict"); }
    if (g >= 1 && g <= 14) caps += " touch";
    if (g === 0 || g === 3 || g === 45 || g === 46) flags.push("boot-strapping");
    if (g >= 26 && g <= 32) { flags.push("flash-reserved"); notes = "SPI0/1 flash (in-package); not available for GPIO"; }
    if (g >= 33 && g <= 37) { flags.push("psram-reserved"); notes = "octal PSRAM on N8R8 / R8 modules"; }
    if (g === 19 || g === 20) { flags.push("usb-jtag-shared"); notes = g === 19 ? "USB D-" : "USB D+"; }
    if (g === 43 || g === 44) { flags.push("uart0-console"); notes = g === 43 ? "U0TXD" : "U0RXD"; }
    if (g === 48 || g === 38) { flags.push("onboard-shared"); notes = "on-board RGB LED (GPIO48 on DevKitC-1 v1.0, GPIO38 on v1.1)"; }
    const headerPin = ESP32S3_HEADER_PINS[g];
    pins.push(pin([`GPIO${g}`, g, caps, flags.join(" "), [`IO${g}`], notes, headerPin ? { headerPin } : undefined]));
  }
  return pins;
}

function esp32(): PinMeta[] {
  const header = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 21, 22, 23, 25, 26, 27, 32, 33, 34, 35, 36, 39];
  const adc1 = [32, 33, 34, 35, 36, 37, 38, 39];
  const adc2 = [0, 2, 4, 12, 13, 14, 15, 25, 26, 27];
  const touch = [0, 2, 4, 12, 13, 14, 15, 27, 32, 33];
  return header.map((g) => {
    const flags: string[] = [];
    let caps = g >= 34 ? "input" : IO;
    if (g < 34 && !(g >= 6 && g <= 11)) caps += " i2c spi uart can";
    let notes: string | undefined;
    if (adc1.includes(g)) caps += " adc";
    if (adc2.includes(g)) { caps += " adc"; flags.push("adc2-wifi-conflict"); }
    if (touch.includes(g)) caps += " touch";
    if (g === 25 || g === 26) caps += " dac";
    if (g >= 34) { flags.push("input-only", "no-internal-pull"); notes = "input-only, no internal pull-up/down"; }
    if (g >= 6 && g <= 11) { flags.push("flash-reserved"); notes = "connected to the module's SPI flash"; }
    if ([0, 2, 5, 12, 15].includes(g)) flags.push("boot-strapping");
    if ([1, 3, 5, 14, 15].includes(g)) flags.push("boot-glitch");
    if (g === 1 || g === 3) { flags.push("uart0-console"); notes = g === 1 ? "U0TXD (USB serial)" : "U0RXD (USB serial)"; }
    if (g === 12) notes = "MTDI strapping: high at boot selects 1.8 V flash";
    return pin([`GPIO${g}`, g, caps, flags.join(" "), [`IO${g}`, ...(g >= 6 && g <= 11 ? [["CLK", "SD0", "SD1", "SD2", "SD3", "CMD"][g - 6]] : [])], notes]);
  });
}

function xiaoEsp32c3(): PinMeta[] {
  const map: [number, number][] = [[0, 2], [1, 3], [2, 4], [3, 5], [4, 6], [5, 7], [6, 21], [7, 20], [8, 8], [9, 9], [10, 10]];
  return map.map(([d, g]) => {
    const flags: string[] = [];
    let caps = `${IO} i2c spi uart can`;
    let notes: string | undefined;
    if (g >= 2 && g <= 4) caps += " adc";
    if (g === 5) { caps += " adc"; flags.push("adc2-wifi-conflict"); notes = "ADC2: unusable with Wi-Fi on"; }
    if ([2, 8, 9].includes(g)) flags.push("boot-strapping");
    if (g === 9) { flags.push("onboard-shared"); notes = "BOOT button"; }
    if (g === 21 || g === 20) { flags.push("uart0-console"); notes = g === 21 ? "U0TXD" : "U0RXD"; }
    return pin([`GPIO${g}`, g, caps, flags.join(" "), [`D${d}`, `IO${g}`, ...(g >= 2 && g <= 5 ? [`A${g - 2}`] : [])], notes]);
  });
}

function esp32c6(): PinMeta[] {
  // ESP32-C6-WROOM-1 (QFN40) on ESP32-C6-DevKitC-1 v1.2:
  // GPIO0-6: LP GPIO + ADC1_CH0-6 (no ADC2); GPIO4/5/8/9/15: strapping;
  // GPIO8: onboard RGB LED; GPIO9: BOOT button; GPIO12/13: USB Serial/JTAG;
  // GPIO16/17: UART0 console; GPIO24-30: module SPI0/1 flash (reserved);
  // GPIO0-23 support GPIO-matrix PWM, I2C, SPI, UART, and 2x TWAI (CAN 2.0).
  const pins: PinMeta[] = [];
  for (let g = 0; g <= 30; g++) {
    const isFlash = g >= 24 && g <= 30;
    let caps = isFlash ? "input output" : `${IO} i2c spi uart can`;
    const flags: string[] = [];
    const aliases = [`IO${g}`];
    let notes: string | undefined;
    if (g <= 6) {
      caps += " adc";
      aliases.push(`A${g}`);
    }
    if (g === 4) { flags.push("boot-strapping"); notes = "MTMS strapping pin (JTAG source / SDIO timing)"; }
    if (g === 5) { flags.push("boot-strapping"); notes = "MTDI strapping pin (SDIO timing)"; }
    if (g === 8) { flags.push("boot-strapping", "onboard-shared"); notes = "boot-mode / ROM log strapping pin; onboard RGB LED on DevKitC-1"; }
    if (g === 9) { flags.push("boot-strapping", "onboard-shared"); notes = "boot-mode strapping pin; active-low BOOT button on DevKitC-1"; }
    if (g === 12) { caps += " usb"; flags.push("usb-jtag-shared"); notes = "USB Serial/JTAG D-"; }
    if (g === 13) { caps += " usb"; flags.push("usb-jtag-shared"); notes = "USB Serial/JTAG D+"; }
    if (g === 15) { flags.push("boot-strapping"); notes = "ROM message printing strapping pin"; }
    if (g === 16) { flags.push("uart0-console"); notes = "U0TXD"; }
    if (g === 17) { flags.push("uart0-console"); notes = "U0RXD"; }
    if (isFlash) { flags.push("flash-reserved"); notes = "SPI0/1 module flash; not available on DevKitC-1 header"; }
    pins.push(pin([`GPIO${g}`, g, caps, flags.join(" "), aliases, notes]));
  }
  return pins;
}

const PICO_HEADER_PINS: Record<number, string> = {
  0: "1", 1: "2", 2: "4", 3: "5", 4: "6", 5: "7", 6: "9", 7: "10",
  8: "11", 9: "12", 10: "14", 11: "15", 12: "16", 13: "17", 14: "19", 15: "20",
  16: "21", 17: "22", 18: "24", 19: "25", 20: "26", 21: "27", 22: "29",
  26: "31", 27: "32", 28: "34",
};

const PICO_INTERNAL_NOTES: Record<number, string> = {
  23: "SMPS power-save (PS) control, not on the header",
  24: "VBUS sense input, not on the header",
  25: "on-board LED (not on the header)",
  29: "VSYS/3 monitor (ADC3), not on the header",
};

const PICO_2W_INTERNAL_NOTES: Record<number, string> = {
  23: "CYW43439 Wi-Fi/BT WL_ON (power/enable), not on the header",
  24: "CYW43439 Wi-Fi/BT WL_D (SPI data / IRQ), not on the header",
  25: "CYW43439 Wi-Fi/BT WL_CS (SPI chip select), not on the header",
  29: "CYW43439 Wi-Fi/BT WL_CLK / VSYS/3 monitor (ADC3), not on the header",
};

function picoBase(rp2350: boolean, wireless = false): PinMeta[] {
  const pins: PinMeta[] = [];
  const internalNotes = wireless ? PICO_2W_INTERNAL_NOTES : PICO_INTERNAL_NOTES;
  for (let g = 0; g <= 29; g++) {
    const isAdc = g >= 26 && g <= 29;
    const isInternal = g === 23 || g === 24 || g === 25 || g === 29;
    const caps = `${IO} i2c spi uart pio${isAdc ? " adc" : ""}`;
    const flags: string[] = [];
    if (isInternal) flags.push("onboard-shared");
    if (rp2350) flags.push("pulldown-errata");
    const aliases = [`GPIO${g}`];
    if (g >= 26 && g <= 28) aliases.push(`ADC${g - 26}`, `A${g - 26}`);
    if (g === 29) aliases.push("ADC3");
    const extra: PinExtra = {};
    if (PICO_HEADER_PINS[g]) extra.headerPin = PICO_HEADER_PINS[g];
    if (rp2350) extra.fiveVoltTolerant = !isAdc; // RP2350 FT digital pads (GP0-25) vs non-5V STD ADC pads (GP26-29)
    pins.push(pin([`GP${g}`, g, caps, flags.join(" "), aliases, internalNotes[g], extra]));
  }
  return pins;
}

function rp2350b(): PinMeta[] {
  // RP2350B (QFN-80, 48 GPIOs GP0-GP47): GP0-GP39 are FT 5 V-tolerant digital pads
  // (while IOVDD=3.3 V), GP40-GP47 are 8x STD ADC0-ADC7 pads (strictly NOT 5 V tolerant).
  // All GPIOs carry RP2350-E9 pull-down errata on A2 silicon.
  const pins: PinMeta[] = [];
  for (let g = 0; g <= 47; g++) {
    const isAdc = g >= 40;
    const caps = `${IO} i2c spi uart pio${isAdc ? " adc" : ""}`;
    const aliases = [`GPIO${g}`];
    if (isAdc) aliases.push(`ADC${g - 40}`, `A${g - 40}`);
    pins.push(pin([
      `GP${g}`,
      g,
      caps,
      "pulldown-errata",
      aliases,
      isAdc ? `STD ADC${g - 40} pad (NOT 5 V tolerant)` : undefined,
      { fiveVoltTolerant: !isAdc },
    ]));
  }
  return pins;
}

function stm32h743Nucleo(): PinMeta[] {
  // ST DS12110 Table 9/11/20 (STM32H743ZIT6 LQFP144) + UM2407 (NUCLEO-H743ZI2 MB1364).
  // Ports PA..PE (80 core pins covering all Morpho/Arduino/FDCAN/I2C/SPI/UART/PWM/ADC/backup pins).
  // gpio = portIndex * 16 + pinIndex (PA0=0..PA15=15, PB0=16..31, PC0=32..47, PD0=48..63, PE0=64..79).
  const noPwm = new Set([
    "PA4", "PA12", "PA13", "PA14",
    "PB2", "PB12",
    "PC0", "PC1", "PC2", "PC3", "PC4", "PC5", "PC10", "PC11", "PC12", "PC13", "PC14", "PC15",
    "PD0", "PD1", "PD2", "PD3", "PD4", "PD5", "PD6", "PD7", "PD8", "PD9", "PD10", "PD11",
    "PE0", "PE1", "PE2", "PE3", "PE4", "PE7", "PE8", "PE10", "PE12", "PE15",
  ]);
  const adcPins = new Set([
    "PA0", "PA1", "PA2", "PA3", "PA4", "PA5", "PA6", "PA7",
    "PB0", "PB1",
    "PC0", "PC1", "PC2", "PC3", "PC4", "PC5",
  ]);
  const i2cPins = new Set(["PA8", "PB6", "PB7", "PB8", "PB9", "PB10", "PB11", "PC9", "PD12", "PD13"]);
  const spiPins = new Set([
    "PA4", "PA5", "PA6", "PA7", "PA15",
    "PB3", "PB4", "PB5", "PB10", "PB12", "PB13", "PB14", "PB15",
    "PC10", "PC11", "PC12",
    "PE2", "PE4", "PE5", "PE6",
  ]);
  const uartPins = new Set([
    "PA0", "PA1", "PA2", "PA3", "PA9", "PA10", "PA11", "PA12",
    "PB6", "PB7", "PB10", "PB11", "PB14", "PB15",
    "PC6", "PC7", "PC10", "PC11", "PC12",
    "PD2", "PD5", "PD6", "PD8", "PD9",
    "PE0", "PE1", "PE7", "PE8",
  ]);
  const canPins = new Set(["PA11", "PA12", "PB5", "PB6", "PB8", "PB9", "PB12", "PB13", "PD0", "PD1"]);
  const nonFiveVolt = new Set(["PA4", "PA5", "PC14", "PC15"]); // TT_a DAC pins + LSE crystal pins
  const backupDomain = new Set(["PC13", "PC14", "PC15"]);

  const ports: [prefix: string, portOffset: number][] = [
    ["PA", 0], ["PB", 16], ["PC", 32], ["PD", 48], ["PE", 64],
  ];

  const pins: PinMeta[] = [];
  for (const [prefix, offset] of ports) {
    for (let n = 0; n <= 15; n++) {
      const name = `${prefix}${n}`;
      const gpio = offset + n;
      const caps: string[] = ["input", "output"];
      if (!noPwm.has(name)) caps.push("pwm");
      if (adcPins.has(name)) caps.push("adc");
      if (name === "PA4" || name === "PA5") caps.push("dac");
      if (i2cPins.has(name)) caps.push("i2c");
      if (spiPins.has(name)) caps.push("spi");
      if (uartPins.has(name)) caps.push("uart");
      if (canPins.has(name)) caps.push("can");
      if (name === "PA11" || name === "PA12") caps.push("usb");

      const flags: string[] = [];
      let notes: string | undefined;
      const extra: PinExtra = {
        fiveVoltTolerant: !nonFiveVolt.has(name),
      };

      if (name === "PA4" || name === "PA5") {
        notes = `TT_a DAC output pad (${name === "PA4" ? "DAC1_OUT1" : "DAC1_OUT2"}); strictly NOT 5 V tolerant (DS12110 Table 9)`;
      } else if (name === "PA11" || name === "PA12") {
        flags.push("usb-jtag-shared");
        notes = name === "PA11" ? "USB OTG FS D- / FDCAN1_RX" : "USB OTG FS D+ / FDCAN1_TX";
      } else if (name === "PA13" || name === "PA14") {
        flags.push("usb-jtag-shared");
        notes = name === "PA13" ? "SWDIO (ST-LINK debugger); reusing locks out debug" : "SWCLK (ST-LINK debugger); reusing locks out debug";
      } else if (name === "PA15" || name === "PB3" || name === "PB4") {
        flags.push("usb-jtag-shared");
        notes = `JTAG pin after reset (${name === "PA15" ? "JTDI" : name === "PB3" ? "JTDO/SWO" : "NJTRST"})`;
      } else if (name === "PD8" || name === "PD9") {
        flags.push("uart0-console");
        notes = name === "PD8" ? "USART3_TX (ST-LINK VCP serial console)" : "USART3_RX (ST-LINK VCP serial console)";
      } else if (name === "PB0") {
        flags.push("onboard-shared");
        notes = "Nucleo-H743ZI2 onboard LD1 green LED";
      } else if (name === "PE1") {
        flags.push("onboard-shared");
        notes = "Nucleo-H743ZI2 onboard LD2 yellow LED";
      } else if (name === "PB14") {
        flags.push("onboard-shared");
        notes = "Nucleo-H743ZI2 onboard LD3 red LED";
      } else if (backupDomain.has(name)) {
        flags.push("onboard-shared", "no-current-source");
        extra.maxCurrentMa = 3;
        extra.maxSinkCurrentMa = 3;
        extra.maxSourceCurrentMa = 0;
        notes = name === "PC13"
          ? "Nucleo B1 user button; backup domain (DS12110: max 3 mA sink, must NOT source current)"
          : `32.768 kHz LSE crystal (${name === "PC14" ? "OSC32_IN" : "OSC32_OUT"}); backup domain (max 3 mA sink, must NOT source current, not 5 V tolerant)`;
      }

      pins.push(pin([name, gpio, caps.join(" "), flags.join(" "), [], notes, extra]));
    }
  }
  return pins;
}

function stm32f411BlackPill(): PinMeta[] {
  // ST DS10314 Table 8 & Table 9 for STM32F411CEU6 (UFQFPN48) + WeAct Black Pill V3.0/V3.1 schematic.
  // gpio = portIndex * 16 + pinIndex (PA0=0..PA15=15, PB0=16..PB15=31, PC13=45..PC15=47).
  // Note: PB11 is not bonded out on UFQFPN48 (pin 22 is VCAP1).
  const noPwm = new Set(["PA4", "PA12", "PA13", "PA14", "PB2", "PB12", "PC13", "PC14", "PC15"]);
  const adcPins = new Set(["PA0", "PA1", "PA2", "PA3", "PA4", "PA5", "PA6", "PA7", "PB0", "PB1"]);
  const i2cPins = new Set(["PA8", "PB3", "PB4", "PB6", "PB7", "PB8", "PB9", "PB10"]);
  const spiPins = new Set(["PA4", "PA5", "PA6", "PA7", "PA15", "PB3", "PB4", "PB5", "PB10", "PB12", "PB13", "PB14", "PB15"]);
  const uartPins = new Set(["PA2", "PA3", "PA9", "PA10", "PA11", "PA12", "PB6", "PB7"]);
  const nonFiveVolt = new Set(["PA0", "PB5", "PC14", "PC15"]); // PA0/PB5 are TC pads; PC14/15 are LSE oscillator pins
  const backupDomain = new Set(["PC13", "PC14", "PC15"]);

  const ports: [prefix: string, portOffset: number, nums: number[]][] = [
    ["PA", 0, [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]],
    ["PB", 16, [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 12, 13, 14, 15]],
    ["PC", 32, [13, 14, 15]],
  ];

  const pins: PinMeta[] = [];
  for (const [prefix, offset, nums] of ports) {
    for (const n of nums) {
      const name = `${prefix}${n}`;
      const gpio = offset + n;
      const caps: string[] = ["input", "output"];
      if (!noPwm.has(name)) caps.push("pwm");
      if (adcPins.has(name)) caps.push("adc");
      if (i2cPins.has(name)) caps.push("i2c");
      if (spiPins.has(name)) caps.push("spi");
      if (uartPins.has(name)) caps.push("uart");
      if (name === "PA11" || name === "PA12") caps.push("usb");

      const flags: string[] = [];
      let notes: string | undefined;
      let headerPin: string | undefined = `${prefix[1]}${n}`;
      const extra: PinExtra = {
        fiveVoltTolerant: !nonFiveVolt.has(name),
      };

      if (name === "PA0") {
        flags.push("onboard-shared");
        notes = "TC pad (NOT 5 V tolerant); wired to onboard active-low KEY user button (WKUP1, ADC1_IN0)";
      } else if (name === "PB5") {
        notes = "TC pad (NOT 5 V tolerant, DS10314 Table 8)";
      } else if (name === "PB2") {
        flags.push("boot-strapping");
        notes = "BOOT1 strapping pin (10 kOhm pull-down on WeAct Black Pill V3.0/V3.1)";
      } else if (name === "PA9" || name === "PA10") {
        flags.push("uart0-console");
        notes = name === "PA9" ? "USART1_TX (ST ROM serial bootloader)" : "USART1_RX (ST ROM serial bootloader)";
      } else if (name === "PA11" || name === "PA12") {
        flags.push("usb-jtag-shared");
        notes = name === "PA11" ? "USB-C OTG FS D- (DFU / CDC)" : "USB-C OTG FS D+ (DFU / CDC); no PWM (TIM1_ETR only)";
      } else if (name === "PA13" || name === "PA14") {
        flags.push("usb-jtag-shared");
        headerPin = name === "PA13" ? "SWD.IO" : "SWD.CLK";
        notes = name === "PA13" ? "SWDIO on 4-pin SWD header; reusing locks out debugger" : "SWCLK on 4-pin SWD header; reusing locks out debugger";
      } else if (name === "PA15" || name === "PB3" || name === "PB4") {
        flags.push("usb-jtag-shared");
        notes = `JTAG pin after reset (${name === "PA15" ? "JTDI" : name === "PB3" ? "JTDO/SWO" : "NJTRST"}); usable as GPIO after SWD-only remap`;
      } else if (backupDomain.has(name)) {
        flags.push("onboard-shared", "no-current-source");
        extra.maxCurrentMa = 3;
        extra.maxSinkCurrentMa = 3;
        extra.maxSourceCurrentMa = 0;
        notes = name === "PC13"
          ? "onboard active-low blue LED; backup domain (DS10314: max 3 mA sink, must NOT source current, <=2 MHz)"
          : `wired to 32.768 kHz LSE crystal (${name === "PC14" ? "OSC32_IN" : "OSC32_OUT"}); backup domain (max 3 mA sink, must NOT source current, not 5 V tolerant in oscillator mode)`;
      }

      if (headerPin) extra.headerPin = headerPin;
      pins.push(pin([name, gpio, caps.join(" "), flags.join(" "), [], notes, extra]));
    }
  }
  return pins;
}

function teensyPins(model: "4.0" | "4.1"): PinMeta[] {
  // D0-D33 have the same capabilities. Only 4.1 uses D34-D41 for the functions below.
  const sdStart = model === "4.0" ? 34 : 42;
  const pwmPins = new Set([0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 18, 19, 22, 23, 24, 25, 28, 29, 33, 36, 37]);
  const adcAlias = new Map<number, string>([
    [14, "A0"], [15, "A1"], [16, "A2"], [17, "A3"], [18, "A4"], [19, "A5"], [20, "A6"], [21, "A7"],
    [22, "A8"], [23, "A9"], [24, "A10"], [25, "A11"], [26, "A12"], [27, "A13"],
    [38, "A14"], [39, "A15"], [40, "A16"], [41, "A17"],
  ]);
  const uartPins = new Set([0, 1, 7, 8, 14, 15, 16, 17, 20, 21, 24, 25, 28, 29, 34, 35]);
  const i2cPins = new Set([16, 17, 18, 19, 24, 25]);
  const spiPins = new Set([0, 1, 10, 11, 12, 13, 26, 27, 38, 39]);
  const canPins = new Set([0, 1, 22, 23, 30, 31]);

  const pins: PinMeta[] = [];
  for (let d = 0; d < sdStart; d++) {
    let caps = "input output";
    const aliases = [`PIN${d}`];
    const adc = adcAlias.get(d);
    if (pwmPins.has(d)) caps += " pwm";
    if (adc) { caps += " adc"; aliases.push(adc); }
    if (uartPins.has(d)) caps += " uart";
    if (i2cPins.has(d)) caps += " i2c";
    if (spiPins.has(d)) caps += " spi";
    if (canPins.has(d)) caps += " can";

    const led = d === 13;
    const notes = led ? "orange LED on pin 13; PJRC: do not use INPUT_PULLUP on pin 13" : undefined;
    pins.push(pin([`D${d}`, d, caps, led ? "onboard-shared" : "", aliases, notes, { headerPin: String(d) }]));
  }

  const sdNames = ["DAT1", "DAT0", "CLK", "CMD", "DAT3", "DAT2"];
  for (const [offset, name] of sdNames.entries()) {
    const d = sdStart + offset;
    const notes = model === "4.0"
      ? `underside SDIO pad (${name}), not on edge header`
      : `native microSD card socket (SDIO ${name}), not on edge header`;
    pins.push(pin([`D${d}`, d, "input output", "onboard-shared", [`PIN${d}`], notes]));
  }
  if (model === "4.1") {
    for (let d = 48; d <= 54; d++) {
      pins.push(pin([`D${d}`, d, "input output", "psram-reserved", [`PIN${d}`], "underside QSPI flash / PSRAM expansion pad, not on edge header"]));
    }
  }
  return pins;
}

function arduinoUno(): PinMeta[] {
  const pins: PinMeta[] = [];
  const pwm = [3, 5, 6, 9, 10, 11];
  for (let d = 0; d <= 13; d++) {
    const flags: string[] = [];
    let notes: string | undefined;
    if (d <= 1) { flags.push("uart0-console"); notes = d === 0 ? "RX (USB serial)" : "TX (USB serial)"; }
    if (d === 13) { flags.push("onboard-shared"); notes = "on-board LED L"; }
    const caps = ["input", "output"];
    if (pwm.includes(d)) caps.push("pwm");
    if (d >= 10 && d <= 13) caps.push("spi");
    if (d <= 1) caps.push("uart");
    pins.push(pin([`D${d}`, d, caps.join(" "), flags.join(" "), [`GPIO${d}`], notes]));
  }
  for (let a = 0; a <= 5; a++) {
    const caps = a === 4 || a === 5 ? "input output adc i2c" : "input output adc";
    pins.push(pin([`A${a}`, 14 + a, caps, "", [`D${14 + a}`, `GPIO${14 + a}`]]));
  }
  return pins;
}

const RPI_J8_HEADER_PINS: Record<number, string> = {
  0: "J8.27", 1: "J8.28", 2: "J8.3", 3: "J8.5", 4: "J8.7", 5: "J8.29", 6: "J8.31",
  7: "J8.26", 8: "J8.24", 9: "J8.21", 10: "J8.19", 11: "J8.23", 12: "J8.32", 13: "J8.33",
  14: "J8.8", 15: "J8.10", 16: "J8.36", 17: "J8.11", 18: "J8.12", 19: "J8.35", 20: "J8.38",
  21: "J8.40", 22: "J8.15", 23: "J8.16", 24: "J8.18", 25: "J8.22", 26: "J8.37", 27: "J8.13",
};

function raspberryPi4b(): PinMeta[] {
  const pins: PinMeta[] = [];
  const pwm = [12, 13, 18, 19];
  for (let g = 0; g <= 27; g++) {
    const flags: string[] = [];
    let notes: string | undefined;
    if (g <= 1) { flags.push("onboard-shared"); notes = "HAT ID EEPROM (ID_SD / ID_SC)"; }
    if (g === 2 || g === 3) { flags.push("onboard-shared"); notes = "I2C1 with fixed 1.8 kΩ pull-ups to 3V3"; }
    if (g === 14 || g === 15) { flags.push("uart0-console"); notes = g === 14 ? "TXD0 (serial console)" : "RXD0 (serial console)"; }
    const caps = ["input", "output"];
    if (pwm.includes(g)) caps.push("pwm");
    if (g <= 3) caps.push("i2c");
    if ((g >= 7 && g <= 11) || (g >= 16 && g <= 21)) caps.push("spi");
    if (g === 14 || g === 15) caps.push("uart");
    pins.push(pin([`GPIO${g}`, g, caps.join(" "), flags.join(" "), [`BCM${g}`], notes, { headerPin: RPI_J8_HEADER_PINS[g] }]));
  }
  return pins;
}

function raspberryPi5(): PinMeta[] {
  // Raspberry Pi 5 (BCM2712 + RP1 I/O controller, 40-pin J8 header).
  // RP1 Table 4 hardware PWM channels: GPIO12=PWM0_CHAN0, GPIO13=PWM0_CHAN1,
  // GPIO14/18=PWM0_CHAN2, GPIO15/19=PWM0_CHAN3. Strictly 3.3 V (non-5V-tolerant).
  const pins: PinMeta[] = [];
  const pwm = new Set([12, 13, 14, 15, 18, 19]);
  for (let g = 0; g <= 27; g++) {
    const flags: string[] = [];
    const aliases = [`BCM${g}`];
    let notes: string | undefined;
    if (g === 0) { flags.push("onboard-shared"); aliases.push("ID_SD"); notes = "HAT ID EEPROM (ID_SD / I2C0); firmware probes it at boot"; }
    if (g === 1) { flags.push("onboard-shared"); aliases.push("ID_SC"); notes = "HAT ID EEPROM (ID_SC / I2C0); firmware probes it at boot"; }
    if (g === 2) { flags.push("onboard-shared"); aliases.push("SDA1"); notes = "I2C1 SDA with fixed 1.8 kΩ pull-up to 3V3 on board"; }
    if (g === 3) { flags.push("onboard-shared"); aliases.push("SCL1"); notes = "I2C1 SCL with fixed 1.8 kΩ pull-up to 3V3 on board"; }
    if (g === 14) { flags.push("uart0-console"); notes = "UART0 TXD (RP1); PWM0_CHAN2"; }
    if (g === 15) { flags.push("uart0-console"); notes = "UART0 RXD (RP1); PWM0_CHAN3"; }
    const caps = ["input", "output"];
    if (pwm.has(g)) caps.push("pwm");
    if (g <= 3) caps.push("i2c");
    if ((g >= 7 && g <= 11) || (g >= 16 && g <= 21)) caps.push("spi");
    if (g === 14 || g === 15) caps.push("uart");
    pins.push(pin([`GPIO${g}`, g, caps.join(" "), flags.join(" "), aliases, notes, { headerPin: RPI_J8_HEADER_PINS[g] }]));
  }
  return pins;
}

export const BUILTIN_BOARDS: BoardMeta[] = [
  {
    boardId: "ESP32-S3-DevKitC-1-N8R8",
    aliases: ["esp32-s3-devkitc-1", "esp32-s3-devkitc-1-n8r8", "esp32s3", "esp32-s3"],
    mcu: "ESP32-S3",
    logicVoltageV: 3.3,
    fiveVoltTolerant: false,
    maxPinCurrentMa: 40,
    maxSinkCurrentMa: 28,
    recommendedPinCurrentMa: 20,
    onboard3v3BudgetMa: 500,
    pins: esp32s3(),
    source: "builtin",
  },
  {
    boardId: "ESP32-DevKitC-V4-WROOM-32",
    aliases: ["esp32-devkitc", "esp32dev", "esp32", "esp32-wroom-32"],
    mcu: "ESP32",
    logicVoltageV: 3.3,
    fiveVoltTolerant: false,
    maxPinCurrentMa: 40,
    maxSinkCurrentMa: 28,
    recommendedPinCurrentMa: 20,
    onboard3v3BudgetMa: 500,
    pins: esp32(),
    source: "builtin",
  },
  {
    boardId: "Seeed-XIAO-ESP32-C3",
    aliases: ["seeed_xiao_esp32c3", "xiao-esp32c3", "esp32-c3"],
    mcu: "ESP32-C3",
    logicVoltageV: 3.3,
    fiveVoltTolerant: false,
    maxPinCurrentMa: 40,
    maxSinkCurrentMa: 28,
    recommendedPinCurrentMa: 20,
    onboard3v3BudgetMa: 300,
    pins: xiaoEsp32c3(),
    source: "builtin",
  },
  {
    boardId: "ESP32-C6-DevKitC-1",
    aliases: ["esp32-c6-devkitc-1", "esp32-c6-devkitc-1-n8", "esp32-c6-wroom-1", "esp32c6", "esp32-c6"],
    mcu: "ESP32-C6",
    logicVoltageV: 3.3,
    fiveVoltTolerant: false,
    maxPinCurrentMa: 40,
    maxSinkCurrentMa: 28,
    recommendedPinCurrentMa: 20,
    onboard3v3BudgetMa: 500,
    pins: esp32c6(),
    source: "builtin",
  },
  {
    boardId: "Raspberry-Pi-Pico",
    aliases: ["rpipico", "pico", "rp2040"],
    mcu: "RP2040",
    logicVoltageV: 3.3,
    fiveVoltTolerant: false,
    maxPinCurrentMa: 12,
    recommendedPinCurrentMa: 4,
    maxTotalCurrentMa: 50,
    onboard3v3BudgetMa: 300,
    pins: picoBase(false),
    source: "builtin",
  },
  {
    boardId: "Raspberry-Pi-Pico-2",
    aliases: ["rpipico2", "pico2", "rp2350", "rp2350a", "raspberry-pi-pico-2"],
    mcu: "RP2350A",
    logicVoltageV: 3.3,
    fiveVoltTolerant: false,
    maxPinCurrentMa: 12,
    recommendedPinCurrentMa: 4,
    maxTotalCurrentMa: 50,
    onboard3v3BudgetMa: 300,
    pins: picoBase(true),
    source: "builtin",
  },
  {
    boardId: "Raspberry-Pi-Pico-2-W",
    aliases: ["rpipico2w", "pico2w", "pico-2-w", "rp2350-w", "raspberry-pi-pico-2-w"],
    mcu: "RP2350A + CYW43439",
    logicVoltageV: 3.3,
    fiveVoltTolerant: false,
    maxPinCurrentMa: 12,
    recommendedPinCurrentMa: 4,
    maxTotalCurrentMa: 50,
    onboard3v3BudgetMa: 300,
    pins: picoBase(true, true),
    source: "builtin",
  },
  {
    boardId: "RP2350B-QFN80",
    aliases: ["rp2350b", "pga2350", "metro-rp2350", "pro-micro-rp2350", "feather-rp2350b"],
    mcu: "RP2350B (QFN-80, 48 GPIO)",
    logicVoltageV: 3.3,
    fiveVoltTolerant: false,
    maxPinCurrentMa: 12,
    recommendedPinCurrentMa: 4,
    maxTotalCurrentMa: 50,
    onboard3v3BudgetMa: 300,
    pins: rp2350b(),
    source: "builtin",
  },
  {
    boardId: "STM32H743-Nucleo",
    aliases: ["nucleo-h743zi2", "nucleo-h743zi", "stm32h743", "stm32h743zit6", "stm32h7", "stm32h743vit6"],
    mcu: "STM32H743ZIT6 (Cortex-M7, 480 MHz)",
    logicVoltageV: 3.3,
    fiveVoltTolerant: false,
    maxPinCurrentMa: 20,
    recommendedPinCurrentMa: 8,
    maxTotalCurrentMa: 140,
    onboard3v3BudgetMa: 500,
    pins: stm32h743Nucleo(),
    source: "builtin",
  },
  {
    boardId: "STM32F411-BlackPill",
    aliases: ["stm32f411-blackpill", "blackpill-f411", "blackpill_f411ce", "weact-blackpill-f411", "weact-blackpill-stm32f411", "stm32f411ceu6", "stm32f411", "blackpill"],
    mcu: "STM32F411CEU6",
    logicVoltageV: 3.3,
    fiveVoltTolerant: false,
    maxPinCurrentMa: 25,
    recommendedPinCurrentMa: 8,
    maxTotalCurrentMa: 100,
    onboard3v3BudgetMa: 300,
    pins: stm32f411BlackPill(),
    source: "builtin",
  },
  {
    boardId: "Teensy-4.0",
    aliases: ["teensy40", "teensy-4.0", "teensy4.0"],
    mcu: "NXP i.MX RT1062",
    logicVoltageV: 3.3,
    fiveVoltTolerant: false,
    maxPinCurrentMa: 4,
    recommendedPinCurrentMa: 4,
    maxTotalCurrentMa: 100,
    onboard3v3BudgetMa: 250,
    pins: teensyPins("4.0"),
    source: "builtin",
  },
  {
    boardId: "Teensy-4.1",
    aliases: ["teensy41", "teensy-4.1", "teensy4.1", "imxrt1062"],
    mcu: "NXP i.MX RT1062",
    logicVoltageV: 3.3,
    fiveVoltTolerant: false,
    maxPinCurrentMa: 4,
    recommendedPinCurrentMa: 4,
    maxTotalCurrentMa: 100,
    onboard3v3BudgetMa: 250,
    pins: teensyPins("4.1"),
    source: "builtin",
  },
  {
    boardId: "Arduino-Uno-R3",
    aliases: ["uno", "arduino-uno", "atmega328p"],
    mcu: "ATmega328P",
    logicVoltageV: 5,
    fiveVoltTolerant: true,
    maxPinCurrentMa: 40,
    recommendedPinCurrentMa: 20,
    maxTotalCurrentMa: 200,
    gpioBanks: [
      { name: "Port C + D0-D4", maxCurrentMa: 100, pins: ["A0", "A1", "A2", "A3", "A4", "A5", "D0", "D1", "D2", "D3", "D4"] },
      { name: "Port B + D5-D7", maxCurrentMa: 100, pins: ["D5", "D6", "D7", "D8", "D9", "D10", "D11", "D12", "D13"] },
    ],
    onboard3v3BudgetMa: 50,
    pins: arduinoUno(),
    source: "builtin",
  },
  {
    boardId: "Raspberry-Pi-4B",
    aliases: ["rpi4", "raspberry-pi-4", "pi4", "bcm2711"],
    mcu: "BCM2711",
    logicVoltageV: 3.3,
    fiveVoltTolerant: false,
    maxPinCurrentMa: 16,
    recommendedPinCurrentMa: 8,
    maxTotalCurrentMa: 50,
    onboard3v3BudgetMa: 500,
    pins: raspberryPi4b(),
    source: "builtin",
  },
  {
    boardId: "Raspberry-Pi-5",
    aliases: ["rpi5", "raspberry-pi-5", "pi5", "bcm2712", "rp1"],
    mcu: "Broadcom BCM2712 + RP1 I/O controller",
    logicVoltageV: 3.3,
    fiveVoltTolerant: false,
    maxPinCurrentMa: 16,
    recommendedPinCurrentMa: 8,
    maxTotalCurrentMa: 50,
    onboard3v3BudgetMa: 500,
    pins: raspberryPi5(),
    source: "builtin",
  },
];
