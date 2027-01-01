// Shared board & pin metadata types for the pin-safety linter and SIL bridge.

export type PinFlag =
  | "flash-reserved"
  | "psram-reserved"
  | "input-only"
  | "boot-strapping"
  | "adc2-wifi-conflict"
  | "boot-glitch"
  | "no-internal-pull"
  | "pulldown-errata"
  | "no-current-source"
  | "uart0-console"
  | "usb-jtag-shared"
  | "onboard-shared";

export type PinCapability = "input" | "output" | "pwm" | "adc" | "dac" | "touch" | "i2c" | "spi" | "uart" | "can" | "pio" | "rtc" | "usb";

export interface PinMeta {
  name: string;
  gpio?: number;
  headerPin?: string;
  aliases?: string[];
  capabilities: string[];
  flags: string[];
  /** Symmetric per-pin maximum DC current (mA) when source/sink share one limit. */
  maxCurrentMa?: number;
  /** Per-pin maximum DC sink current (mA), e.g., ESP32-S3 28 mA I_OL or STM32 PC13-15 3 mA sink. */
  maxSinkCurrentMa?: number;
  /** Per-pin maximum DC source current (mA), e.g., 0 mA for backup-domain sink-only pins. */
  maxSourceCurrentMa?: number;
  fiveVoltTolerant?: boolean;
  notes?: string;
}

export interface GpioBankLimit {
  name: string;
  /** Maximum combined DC current (mA) sourced/sunk across pins in this bank. */
  maxCurrentMa: number;
  /** Pin names belonging to this bank (matched case-insensitively against PinMeta.name). */
  pins?: string[];
  /** Inclusive GPIO number range [min, max] belonging to this bank. */
  gpioRange?: [number, number];
}

export interface BoardMeta {
  boardId: string;
  aliases: string[];
  mcu: string;
  logicVoltageV: number;
  fiveVoltTolerant: boolean;
  maxPinCurrentMa?: number;
  recommendedPinCurrentMa?: number;
  /** Board-level maximum DC sink current per pin (mA) when lower than source max (e.g. ESP32-S3 28 mA). */
  maxSinkCurrentMa?: number;
  /** Board-level maximum DC source current per pin (mA) when different from maxPinCurrentMa. */
  maxSourceCurrentMa?: number;
  /** Package-wide combined GPIO current ceiling (mA), e.g. RP2040/RP2350/RPi 50 mA, STM32F411 100 mA. */
  maxTotalCurrentMa?: number;
  /** Optional per-bank combined GPIO current ceilings (mA), e.g. ATmega328P port groups (100 mA). */
  gpioBanks?: GpioBankLimit[];
  /** Onboard 3.3 V LDO/regulator external load budget (mA) when no explicit external supply budget is declared. */
  onboard3v3BudgetMa?: number;
  pins: PinMeta[];
  source: string;
}

export interface BoardCatalog {
  boards: BoardMeta[];
  /** A board by exact id, else by case-insensitive id or alias. */
  resolve(idOrAlias: string): BoardMeta | undefined;
}
