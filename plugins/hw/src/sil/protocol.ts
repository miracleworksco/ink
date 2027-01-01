// Deterministic JSON-lines Software-in-the-Loop (SIL) protocol types and
// pluggable adapter interface (host-process now; Wokwi / Renode later).

export interface SilInitMessage {
  type: "init";
  dt_s: number;
  contract_hash: string;
  command?: string;
  target_position?: number;
}

export interface SilReadyMessage {
  type: "ready";
  firmware?: string;
  contract_hash?: string;
}

export interface SilStepRequest {
  type: "step";
  step: number;
  time_s: number;
  dt_s: number;
  /** Raw logic levels (0 or 1, or analog volts for ADC) measured at MCU pins. */
  inputs: Record<string, number>;
  /** Exact simulated voltages (V) at each MCU input pin from DC MNA solver. */
  voltages: Record<string, number>;
  /** Optional high-level command delivered on this step (e.g. "open", "close", "stop"). */
  command?: string;
  /** Optional target position for "goto" commands (in actuator units). */
  target_position?: number;
}

export interface SilStepResponse {
  type: "outputs";
  /** Output pin values keyed by signal name: 0/1 digital or 0..1 PWM duty. */
  outputs: Record<string, number>;
  /** Optional telemetry. For --settle, report "idle" (optionally followed by a space and details) only after completing all pending motion. */
  state?: string;
}

export interface SilShutdownMessage {
  type: "shutdown";
}

export type SilHostMessage = SilInitMessage | SilStepRequest | SilShutdownMessage;
export type SilFirmwareMessage = SilReadyMessage | SilStepResponse;

/**
 * Pluggable firmware execution adapter.
 * Implemented by `HostProcessAdapter` (stdin/stdout JSONL for C, Python, Rust, JS)
 * and `InProcessAdapter` (TS callback), and structured so Wokwi / Renode pin
 * adapters can plug into the same step loop without touching electrical or
 * mechanical models.
 */
export interface SilAdapter {
  readonly name: string;
  init(msg: SilInitMessage): Promise<SilReadyMessage>;
  step(req: SilStepRequest): Promise<SilStepResponse>;
  shutdown(): Promise<void>;
}

export type SilFaultCode =
  | "hard-stop-crash"
  | "wrong-direction"
  | "motor-stall"
  | "motor-unmodelled"
  | "motor-over-torque"
  | "motor-over-current"
  | "supply-over-current"
  | "supply-over-voltage"
  | "supply-mode-unknown"
  | "led-reverse-biased"
  | "led-over-current"
  | "led-open-circuit"
  | "resistor-over-power"
  | "electrical-error"
  | "firmware-protocol-error"
  | "firmware-timeout";

export interface SilFault {
  step: number;
  time_s: number;
  code: SilFaultCode;
  component: string;
  message: string;
}

export interface SilLedTelemetry {
  name: string;
  color: string;
  lit: boolean;
  status: string;
  currentMa: number;
  voltageV: number;
  brightness: number;
}

export type BridgeMode = "drive" | "brake" | "coast";

export interface SilRailTelemetry {
  name: string;
  nominalVoltageV: number;
  voltageV: number;
  /** Signed rail current in mA: positive = sourcing power to board, negative = regenerative current into rail. */
  currentMa: number;
  /** Signed rail power in W: positive = sourcing, negative = regenerating. */
  powerW: number;
  regenerating: boolean;
  /** "unspecified": the contract does not say, and the run let it take current back. */
  supplyMode: "regenerative" | "blocking" | "unspecified";
}

export interface SilActuatorTelemetry {
  name: string;
  position: number;
  velocity: number;
  voltageV: number;
  currentMa: number;
  torqueNm: number;
  polarity: 1 | -1 | 0;
  stalled: boolean;
  atMinHardStop: boolean;
  atMaxHardStop: boolean;
  /** Back-EMF at the motor terminals (V), signed like drive voltage. */
  backEmfV?: number;
  /** Electrical bridge state for DC motors: driven (at 0 V too, where drive one way and the other cancel), actively braked
   * (shorted), or open-bridge coasting (high-Z). Missing where nothing says: a board not solved, a motor not on it. */
  bridgeMode?: BridgeMode;
  /** True when the motor is returning electrical power to the supply rail (back-EMF opposing drive / body-diode regen). */
  regenerating?: boolean;
  /** Cumulative missed steps for stepper actuators. */
  missedSteps?: number;
  /** Current commanded target position for servo actuators (in actuator units). */
  targetPosition?: number;
}

export interface SilStepTelemetry {
  step: number;
  time_s: number;
  command?: string;
  firmwareState?: string;
  inputs: Record<string, number>;
  voltages: Record<string, number>;
  outputs: Record<string, number>;
  leds: SilLedTelemetry[];
  actuators: Record<string, SilActuatorTelemetry>;
  /** Signed bus voltage & current telemetry per non-ground power rail. */
  rails?: Record<string, SilRailTelemetry>;
  endstops: Record<string, boolean>;
  faults: SilFault[];
}

export interface SilRunResult {
  ok: boolean;
  stepsRun: number;
  totalTimeS: number;
  finalPositions: Record<string, number>;
  finalEndstops: Record<string, boolean>;
  finalLeds: SilLedTelemetry[];
  faults: SilFault[];
  /** What was left out of the run and could matter to it, once each: a rail the board has no net for, a limit nobody gives. */
  warnings: string[];
  trace: SilStepTelemetry[];
}
