// The SIL step loop and its two firmware adapters.
//
// Each step: the limit switches the mechanism is pressing go into the board,
// the board is solved to find what the MCU's input pins read, the firmware
// answers with its outputs, the board is solved again with those outputs, and
// the motor voltages that come out move the mechanism for dt. Nothing in the
// loop reads a clock, so a run is the same every time.
//
// The firmware is any program that speaks the JSON-lines protocol of
// protocol.ts on stdin/stdout (HostProcessAdapter), or a TypeScript callback
// (InProcessAdapter). No CPU is emulated.

import type { CircuitJson } from "@electronics/bridge.ts";
import type { Load } from "@electronics/simulate.ts";
import type { HardwareContract, SignalBinding } from "../schema.ts";
import {
  ElectronicsBridge,
  isDrivenSignal,
  type ElectronicsStepResult,
  type PwmAlignment,
  type RailOverride,
  type SilFaultEvent,
} from "./bridge/index.ts";
import { Mechanics, type ActuatorDriveInput, type DcDriveInput, type ServoDriveInput, type StepperDriveInput } from "./mechanics/index.ts";
import type {
  SilAdapter,
  SilFault,
  SilFaultCode,
  SilInitMessage,
  SilLedTelemetry,
  SilReadyMessage,
  SilRunResult,
  SilStepRequest,
  SilStepResponse,
  SilStepTelemetry,
} from "./protocol.ts";

/** The firmware broke the protocol, crashed, or did not answer in time. The run records it as a fault and stops. */
export class SilAdapterError extends Error {
  constructor(readonly code: Extract<SilFaultCode, "firmware-protocol-error" | "firmware-timeout">, message: string) {
    super(message);
    this.name = "SilAdapterError";
  }
}

function checkedResponse(raw: unknown, who: string): SilStepResponse {
  const r = raw as Partial<SilStepResponse> | null;
  if (!r || typeof r !== "object" || r.type !== "outputs" || !r.outputs || typeof r.outputs !== "object" || Array.isArray(r.outputs)) {
    throw new SilAdapterError("firmware-protocol-error", `${who} must answer a step with {"type":"outputs","outputs":{...}}, got ${JSON.stringify(raw)?.slice(0, 200)}`);
  }
  const outputs: Record<string, number> = {};
  for (const [k, v] of Object.entries(r.outputs as Record<string, unknown>)) {
    const n = typeof v === "boolean" ? Number(v) : v;
    if (typeof n !== "number" || !Number.isFinite(n)) throw new SilAdapterError("firmware-protocol-error", `${who} gave output ${k} = ${JSON.stringify(v)}: expected a number`);
    outputs[k] = n;
  }
  return { type: "outputs", outputs, ...(typeof r.state === "string" ? { state: r.state } : {}) };
}

// ---------------------------------------------------------------------------
// Host process

export interface HostProcessOptions {
  /** The firmware's command line, e.g. ["python3", "controller.py"] or ["./controller"]. */
  command: string[];
  cwd?: string;
  env?: Record<string, string | undefined>;
  /** How long the firmware has to answer init and each step. */
  timeoutMs?: number;
  /** How long it has to exit after `shutdown` before it is killed. */
  shutdownGraceMs?: number;
  name?: string;
}

const STDERR_KEEP = 4000;
const MAX_STDOUT_LINE_CHARS = 1024 * 1024;

export class HostProcessAdapter implements SilAdapter {
  readonly name: string;
  private proc: ReturnType<typeof Bun.spawn> | null = null;
  private lines: string[] = [];
  private waiter: (() => void) | null = null;
  private ended = false;
  private lineTooLong = false;
  private errTail = "";
  private pumps: Promise<void>[] = [];
  private poisoned = false;
  private closing: Promise<void> | null = null;

  constructor(private readonly options: HostProcessOptions) {
    if (!options.command?.length || !options.command[0]) throw new Error("HostProcessAdapter: command is empty");
    if (options.timeoutMs !== undefined && (!Number.isFinite(options.timeoutMs) || !(options.timeoutMs > 0))) {
      throw new Error(`HostProcessAdapter: timeoutMs must be a positive number, got ${options.timeoutMs}`);
    }
    if (options.shutdownGraceMs !== undefined && (!Number.isFinite(options.shutdownGraceMs) || options.shutdownGraceMs < 0)) {
      throw new Error(`HostProcessAdapter: shutdownGraceMs must be >= 0, got ${options.shutdownGraceMs}`);
    }
    this.name = options.name ?? `host:${options.command.join(" ")}`;
  }

  /** The firmware's process id once it has been started. */
  get pid(): number | undefined { return this.proc?.pid; }
  /** Its exit code, or null while it runs or when a signal ended it. */
  get exitCode(): number | null { return this.proc?.exitCode ?? null; }
  /** Whether the firmware process is still running. */
  get running(): boolean { return !!this.proc && this.proc.exitCode === null && this.proc.signalCode === null; }
  /** The last of what the firmware wrote to stderr. */
  get stderr(): string { return this.errTail; }

  private start() {
    try {
      this.proc = Bun.spawn(this.options.command, { cwd: this.options.cwd, env: { ...process.env, ...this.options.env }, stdin: "pipe", stdout: "pipe", stderr: "pipe" });
    } catch (e) {
      throw new SilAdapterError("firmware-protocol-error", `could not start ${this.options.command.join(" ")}: ${(e as Error).message}`);
    }
    const wake = () => { const w = this.waiter; this.waiter = null; w?.(); };
    const pump = async (stream: ReadableStream<Uint8Array>, onText: (s: string) => void) => {
      const dec = new TextDecoder();
      try {
        for await (const chunk of stream) onText(dec.decode(chunk, { stream: true }));
        const tail = dec.decode();
        if (tail) onText(tail);
      } catch { /* the pipe closed under us: the process is gone */ }
    };
    let buf = "";
    this.pumps = [
      pump(this.proc.stdout as ReadableStream<Uint8Array>, (s) => {
        if (this.lineTooLong) return;
        buf += s;
        for (let i = buf.indexOf("\n"); i >= 0; i = buf.indexOf("\n")) {
          const line = buf.slice(0, i).trim();
          buf = buf.slice(i + 1);
          if (line) this.lines.push(line);
        }
        if (buf.length > MAX_STDOUT_LINE_CHARS) {
          this.lineTooLong = true;
          this.poisoned = true;
          buf = "";
        }
        wake();
      }).then(() => {
        if (!this.lineTooLong && buf.trim()) this.lines.push(buf.trim());
        this.ended = true;
        wake();
      }),
      pump(this.proc.stderr as ReadableStream<Uint8Array>, (s) => { this.errTail = (this.errTail + s).slice(-STDERR_KEEP); }),
    ];
  }

  private async exchange(msg: SilInitMessage | SilStepRequest, what: string): Promise<unknown> {
    const proc = this.proc!;
    const timeoutMs = this.options.timeoutMs ?? 5000;
    if (this.lineTooLong) {
      this.poisoned = true;
      throw new SilAdapterError("firmware-protocol-error", `${this.name} wrote a line exceeding ${MAX_STDOUT_LINE_CHARS} bytes without a newline before ${what}`);
    }
    if (this.lines.length) {
      // One line in, one line out: anything already waiting would be read as the answer to this request.
      this.poisoned = true;
      throw new SilAdapterError("firmware-protocol-error", `${this.name} wrote a line nobody asked for before ${what}: ${this.lines[0].slice(0, 200)}`);
    }
    try {
      (proc.stdin as import("bun").FileSink).write(JSON.stringify(msg) + "\n");
      await (proc.stdin as import("bun").FileSink).flush();
    } catch { /* a dead firmware is reported below, with its exit code and stderr */ }
    const deadline = performance.now() + timeoutMs;
    while (!this.lines.length) {
      if (this.lineTooLong) {
        this.poisoned = true;
        throw new SilAdapterError("firmware-protocol-error", `${this.name} wrote a line exceeding ${MAX_STDOUT_LINE_CHARS} bytes without a newline while answering ${what}`);
      }
      if (this.ended && !this.running) {
        const code = await proc.exited;
        await this.pumps[1];
        this.poisoned = true;
        const why = proc.signalCode ? `killed by ${proc.signalCode}` : `exited (code ${code})`;
        throw new SilAdapterError("firmware-protocol-error", `${this.name} ${why} without answering ${what}${this.errTail.trim() ? `; stderr: ${this.errTail.trim()}` : ""}`);
      }
      const left = deadline - performance.now();
      if (left <= 0) {
        this.poisoned = true;
        throw new SilAdapterError("firmware-timeout", `${this.name} did not answer ${what} within ${timeoutMs} ms`);
      }
      let timer: ReturnType<typeof setTimeout>;
      await new Promise<void>((resolve) => {
        // Closing stdout does not imply exit. Keep the original deadline while
        // waiting for the exit code of a controller that has stopped replying.
        if (this.ended) void proc.exited.then(() => resolve());
        else this.waiter = resolve;
        timer = setTimeout(resolve, left);
      });
      clearTimeout(timer!);
      this.waiter = null;
    }
    const line = this.lines.shift()!;
    try {
      return JSON.parse(line);
    } catch {
      this.poisoned = true;
      throw new SilAdapterError("firmware-protocol-error", `${this.name} answered ${what} with a line that is not JSON: ${line.slice(0, 200)}`);
    }
  }

  async init(msg: SilInitMessage): Promise<SilReadyMessage> {
    if (this.proc) throw new Error(`${this.name} is already started`);
    this.start();
    const r = (await this.exchange(msg, "init")) as Partial<SilReadyMessage> | null;
    if (!r || typeof r !== "object" || r.type !== "ready") {
      this.poisoned = true;
      throw new SilAdapterError("firmware-protocol-error", `${this.name} must answer init with {"type":"ready"}, got ${JSON.stringify(r)?.slice(0, 200)}`);
    }
    if (r.contract_hash !== undefined && typeof r.contract_hash !== "string") {
      this.poisoned = true;
      throw new SilAdapterError("firmware-protocol-error", `${this.name} returned non-string contract_hash in ready: ${JSON.stringify(r.contract_hash)}`);
    }
    return {
      type: "ready",
      ...(typeof r.firmware === "string" ? { firmware: r.firmware } : {}),
      ...(r.contract_hash !== undefined ? { contract_hash: r.contract_hash } : {}),
    };
  }

  async step(req: SilStepRequest): Promise<SilStepResponse> {
    if (!this.proc) throw new Error(`${this.name} is not started: call init first`);
    return checkedResponse(await this.exchange(req, `step ${req.step}`), this.name);
  }

  /** Ask the firmware to exit, kill it if it does not, and wait until it is gone. Safe to call more than once. */
  shutdown(): Promise<void> {
    return (this.closing ??= (async () => {
      const proc = this.proc;
      if (!proc) return;
      const sink = proc.stdin as import("bun").FileSink;
      if (this.running && !this.poisoned) {
        try { sink.write('{"type":"shutdown"}\n'); await sink.flush(); } catch { /* already gone */ }
      }
      try { await sink.end(); } catch { /* already closed */ }
      if (this.running) {
        const grace = this.poisoned ? 0 : this.options.shutdownGraceMs ?? 1000;
        let timer: ReturnType<typeof setTimeout>;
        const exited = await Promise.race([proc.exited.then(() => true), new Promise<boolean>((resolve) => { timer = setTimeout(() => resolve(false), grace); })]);
        clearTimeout(timer!);
        if (!exited) proc.kill("SIGKILL");
      }
      await proc.exited;
      await Promise.all(this.pumps);
    })());
  }
}

// ---------------------------------------------------------------------------
// In process

type ControllerOutput = SilStepResponse | Record<string, number>;
export type InProcessController =
  | ((req: SilStepRequest) => ControllerOutput | Promise<ControllerOutput>)
  | {
    init?(msg: SilInitMessage): void | string | Promise<void | string>;
    step(req: SilStepRequest): ControllerOutput | Promise<ControllerOutput>;
    shutdown?(): void | Promise<void>;
  };

/** A controller written in TypeScript, called directly: for fast tests of the loop itself. */
export class InProcessAdapter implements SilAdapter {
  private readonly controller: Exclude<InProcessController, Function>;

  constructor(controller: InProcessController, readonly name = "in-process") {
    this.controller = typeof controller === "function" ? { step: controller } : controller;
  }

  private async guarded<T>(what: string, fn: () => T | Promise<T>): Promise<T> {
    try {
      return await fn();
    } catch (e) {
      if (e instanceof SilAdapterError) throw e;
      throw new SilAdapterError("firmware-protocol-error", `${this.name} threw in ${what}: ${(e as Error)?.message ?? e}`);
    }
  }

  async init(msg: SilInitMessage): Promise<SilReadyMessage> {
    const firmware = await this.guarded("init", () => this.controller.init?.(msg));
    return { type: "ready", ...(typeof firmware === "string" ? { firmware } : {}) };
  }

  async step(req: SilStepRequest): Promise<SilStepResponse> {
    const out = await this.guarded(`step ${req.step}`, () => this.controller.step(req));
    const isResponse = out && (out as SilStepResponse).type === "outputs" && typeof (out as SilStepResponse).outputs === "object";
    return checkedResponse(isResponse ? out : { type: "outputs", outputs: out }, this.name);
  }

  async shutdown(): Promise<void> {
    await this.controller.shutdown?.();
  }
}

// ---------------------------------------------------------------------------
// The loop

export interface SilCommand { step: number; command: string; target_position?: number }

export interface SilRunOptions {
  contract: HardwareContract;
  circuitJson: CircuitJson;
  adapter: SilAdapter;
  /** Step length in seconds. */
  dtS?: number;
  maxSteps?: number;
  /** Starting position per actuator name (else its initialPosition, else travelMin). */
  initialPositions?: Record<string, number>;
  /** Commands delivered to the firmware on their step. One at step 0 is also announced in `init`. */
  commands?: SilCommand[];
  /** Board switches set by hand from a step on, by switch name. They override a limit switch of the same name (a stuck or broken switch). */
  manualSwitches?: { step: number; switches: Record<string, boolean> }[];
  stopWhen?: (telemetry: SilStepTelemetry) => boolean;
  stopOnFault?: boolean;
  /** How long a driven motor may stand still before it is a stall. */
  stallThresholdS?: number;
  /** Raise `wrong-direction` if the actuator moves more than minDelta (default 1 unit) the other way from where it started. */
  expectedDirection?: { actuator: string; sign: 1 | -1; minDelta?: number };
  /** Speed-up time constant of an unloaded motor. */
  mechanicalTimeConstantS?: number;
  /** Per-actuator signed external/gravity load torque overrides (N·m). */
  externalLoadTorqueNm?: Record<string, number>;
  /** Default passive mechanical viscous damping override (N·m·s/rad). */
  viscousDampingNmPerRadS?: number;
  /** PWM alignment mode ("edge" default, or "center"). */
  pwmAlignment?: PwmAlignment;
  /** The most an MCU pin may carry, in mA (default: the board catalog's figure for the contract's board). */
  pinMaxCurrentMa?: number;
  externalLoads?: Load[];
  railOverrides?: RailOverride[];
}

const DEFAULT_WRONG_DIRECTION_DELTA = 1;

/** Run firmware against the board and the mechanism, closed loop, and report what happened. */
export async function runSil(opts: SilRunOptions): Promise<SilRunResult> {
  const { contract, adapter } = opts;
  const dtS = opts.dtS ?? 0.02;
  const maxSteps = opts.maxSteps ?? 500;
  if (!(dtS > 0)) throw new Error("runSil: dtS must be positive");
  if (!Number.isInteger(maxSteps) || maxSteps < 0) throw new Error("runSil: maxSteps must be a whole number");
  const signals = new Map(contract.signals.map((s) => [s.name, s]));
  const actuatorsByName = new Map(contract.actuators.map((a) => [a.name, a]));
  const commandsByStep = new Map<number, SilCommand>();
  for (const c of opts.commands ?? []) {
    if (!Number.isInteger(c.step) || c.step < 0) throw new Error(`runSil: command "${c.command}" has invalid step ${c.step} (must be a non-negative integer)`);
    const prev = commandsByStep.get(c.step);
    if (prev) throw new Error(`runSil: multiple commands scheduled at step ${c.step} ("${prev.command}" and "${c.command}")`);
    commandsByStep.set(c.step, c);
  }
  const manualByStep = new Map<number, Record<string, boolean>[]>();
  for (const m of opts.manualSwitches ?? []) {
    if (!Number.isInteger(m.step) || m.step < 0) throw new Error(`runSil: manual switch event has invalid step ${m.step} (must be a non-negative integer)`);
    const list = manualByStep.get(m.step) ?? [];
    list.push(m.switches);
    manualByStep.set(m.step, list);
  }
  const want = opts.expectedDirection;
  if (want && !actuatorsByName.has(want.actuator)) throw new Error(`runSil: expectedDirection names no actuator ${want.actuator}`);

  const electronics = new ElectronicsBridge(contract, opts.circuitJson, {
    pinMaxCurrentMa: opts.pinMaxCurrentMa,
    pwmAlignment: opts.pwmAlignment,
  });
  // Of a motor the board says nothing of, nothing is made up: it is not moved, nor told as anywhere.
  const mechanics = new Mechanics({
    ...contract, actuators: contract.actuators.filter((a) => !electronics.unmodelled.has(a.name)),
    endstops: contract.endstops.filter((e) => !electronics.unmodelled.has(e.actuator)),
  }, {
    stallThresholdS: opts.stallThresholdS,
    mechanicalTimeConstantS: opts.mechanicalTimeConstantS,
    initialPositions: opts.initialPositions && Object.fromEntries(Object.entries(opts.initialPositions).filter(([name]) => !electronics.unmodelled.has(name))),
    externalLoadTorqueNm: opts.externalLoadTorqueNm,
    viscousDampingNmPerRadS: opts.viscousDampingNmPerRadS,
  });
  const start = mechanics.positions();

  const isSignalActive = (sigName: string | undefined, curOutputs: Record<string, number>, defaultVal: boolean): boolean => {
    if (!sigName) return defaultVal;
    const s: SignalBinding | undefined = signals.get(sigName);
    const v = curOutputs[sigName] ?? 0;
    if (!s) return v >= 0.5;
    return s.polarity === "active-low" ? v < 0.5 : v >= 0.5;
  };

  const faults: SilFault[] = [];
  const trace: SilStepTelemetry[] = [];
  let finalLeds: SilLedTelemetry[] = [];
  /** A condition that lasts is one fault when it begins, and another only if it clears and comes back. */
  let lasting = new Set<string>();
  const raise = (into: SilFault[], step: number, f: SilFaultEvent) => {
    const fault = { step, time_s: step * dtS, ...f };
    into.push(fault);
    faults.push(fault);
  };
  const raiseLasting = (into: SilFault[], step: number, now: Set<string>, f: SilFaultEvent) => {
    const key = `${f.code}\n${f.component}`;
    now.add(key);
    if (!lasting.has(key)) raise(into, step, f);
  };

  let outputs: Record<string, number> = Object.fromEntries(contract.signals.filter((s) => isDrivenSignal(s)).map((s) => [s.name, 0]));
  const manual: Record<string, boolean> = {};
  const unknownOutputs = new Set<string>();
  let stepsRun = 0;
  let started = true;

  try {
    const first = commandsByStep.get(0);
    try {
      const ready = await adapter.init({
        type: "init", dt_s: dtS, contract_hash: contract.contractHash,
        ...(first ? { command: first.command } : {}),
        ...(first?.target_position !== undefined ? { target_position: first.target_position } : {}),
      });
      if (ready.contract_hash !== undefined && ready.contract_hash !== contract.contractHash) {
        throw new SilAdapterError(
          "firmware-protocol-error",
          `${adapter.name} reports contract hash ${ready.contract_hash.slice(0, 12)}, expected ${contract.contractHash.slice(0, 12)} (regenerate bindings and rebuild firmware)`,
        );
      }
    } catch (e) {
      if (!(e instanceof SilAdapterError)) throw e;
      raise([], 0, { code: e.code, component: adapter.name, message: e.message });
      started = false;
    }

    if (started) for (const [name, why] of electronics.unmodelled) {
      raise([], 0, { code: "motor-unmodelled", component: name, message: `${why}, so what drives, brakes or holds it is not known, and it is left out of the run` });
    }

    for (let step = 0; step < maxSteps && started; step++) {
      const stepFaults: SilFault[] = [];
      const now = new Set<string>();
      const stepManual = manualByStep.get(step);
      if (stepManual) for (const sw of stepManual) Object.assign(manual, sw);
      const switches = { ...mechanics.endstops(), ...manual };
      const backEmfV = mechanics.backEmf();
      const solve = (): Promise<ElectronicsStepResult> => electronics.stepElectronics({ outputs, switches, backEmfV, externalLoads: opts.externalLoads, railOverrides: opts.railOverrides });

      // What the MCU's inputs read with the switches as they now are and the pins as the firmware left them.
      const before = await solve();
      const command = commandsByStep.get(step);
      const req: SilStepRequest = {
        type: "step", step, time_s: step * dtS, dt_s: dtS, inputs: before.inputs, voltages: before.voltages,
        ...(command ? { command: command.command } : {}),
        ...(command?.target_position !== undefined ? { target_position: command.target_position } : {}),
      };

      let res: SilStepResponse | null = null;
      let broken = before.faults.some((f) => f.code === "electrical-error");
      if (!broken) {
        try {
          res = await adapter.step(req);
        } catch (e) {
          if (!(e instanceof SilAdapterError)) throw e;
          raise(stepFaults, step, { code: e.code, component: adapter.name, message: e.message });
        }
      }

      let after = before;
      if (res) {
        let outputsChanged = false;
        for (const [name, val] of Object.entries(res.outputs)) {
          const s = signals.get(name);
          if (!s || s.direction === "input" || s.direction === "adc") {
            if (!unknownOutputs.has(name)) {
              unknownOutputs.add(name);
              raise(stepFaults, step, { code: "firmware-protocol-error", component: name, message: s ? `firmware drives ${name}, which the contract declares an ${s.direction}` : `firmware drives ${name}, which is not a signal in the contract` });
            }
            continue;
          }
          if (outputs[name] !== val) {
            if (!outputsChanged) outputs = { ...outputs };
            outputs[name] = val;
            outputsChanged = true;
          }
        }
        // Only re-solve when the firmware actually changed an output pin; otherwise `before` is exact.
        if (outputsChanged) after = await solve();
      }
      for (const f of after.faults) raiseLasting(stepFaults, step, now, f);
      broken ||= after.faults.some((f) => f.code === "electrical-error");

      // A board that cannot be solved drives nothing: the mechanism does not move on made-up voltages.
      const drives: Record<string, ActuatorDriveInput> = {};
      if (!broken) {
        for (const a of contract.actuators) {
          if (a.kind === "dc-motor") {
            const m = after.motors[a.name];
            if (m) {
              const dc: DcDriveInput = {
                kind: "dc-motor",
                // In shorted active-brake mode, Thévenin open-circuit voltage is 0 V and bridge R_ds drop is
                // captured by theveninResistanceOhms (avoids double-counting the MOSFET voltage drop).
                voltageV: m.bridgeMode === "brake" ? 0 : m.voltageV,
                bridgeMode: m.bridgeMode,
                theveninResistanceOhms: m.bridgeMode === "brake" ? m.theveninResistanceOhms : 0,
                clampVoltageV: m.clampVoltageV,
                busBlocked: m.busBlocked,
              };
              drives[a.name] = dc;
            }
          } else if (a.kind === "stepper") {
            const enabled = isSignalActive(a.driveSignals.enable, outputs, true);
            const dirHigh = isSignalActive(a.driveSignals.dir, outputs, true);
            const stepSig = a.driveSignals.step;
            const stp: StepperDriveInput = {
              kind: "stepper",
              enabled,
              dir: dirHigh ? 1 : -1,
              stepLevel: stepSig ? (outputs[stepSig] ?? 0) : 0,
            };
            drives[a.name] = stp;
          } else if (a.kind === "servo") {
            const enabled = isSignalActive(a.driveSignals.enable, outputs, true);
            const pwmSig = a.driveSignals.pwm;
            const srv: ServoDriveInput = {
              kind: "servo",
              enabled,
              ...(pwmSig && outputs[pwmSig] !== undefined ? { duty: outputs[pwmSig] } : {}),
            };
            drives[a.name] = srv;
          }
        }
      }
      const moved = mechanics.step(drives, dtS);
      for (const f of moved.faults) raise(stepFaults, step, f);
      for (const [name, a] of Object.entries(moved.actuators)) {
        const m = after.motors[name];
        const spec = actuatorsByName.get(name);
        if (spec?.kind !== "dc-motor") continue;
        if (m) a.polarity = broken ? 0 : m.polarity;
        if (broken) delete a.bridgeMode; // nothing was solved that says
      }
      if (want && mechanics.states[want.actuator]) {
        const delta = (mechanics.states[want.actuator].position - start[want.actuator]) * want.sign;
        if (delta < -(want.minDelta ?? DEFAULT_WRONG_DIRECTION_DELTA)) {
          const a = actuatorsByName.get(want.actuator)!;
          raiseLasting(stepFaults, step, now, { code: "wrong-direction", component: want.actuator, message: `${want.actuator} moved ${+(-delta).toPrecision(4)} ${a.units} in the ${want.sign > 0 ? "negative" : "positive"} direction; it was expected to move ${want.sign > 0 ? "positive" : "negative"}` });
        }
      }
      lasting = now;

      // time_s is when the step began (what the firmware was told); positions and endstops are where it ended.
      const telemetry: SilStepTelemetry = {
        step, time_s: step * dtS,
        ...(command ? { command: command.command } : {}),
        ...(res?.state !== undefined ? { firmwareState: res.state } : {}),
        inputs: before.inputs, voltages: before.voltages, outputs: { ...outputs }, leds: after.leds,
        actuators: moved.actuators, rails: after.rails, endstops: mechanics.endstops(), faults: stepFaults,
      };
      trace.push(telemetry);
      finalLeds = after.leds;
      stepsRun = step + 1;
      if (broken || !res) break;
      if (opts.stopWhen?.(telemetry) || (opts.stopOnFault && faults.length > 0)) break;
    }
  } finally {
    await adapter.shutdown();
  }

  return {
    ok: faults.length === 0, stepsRun, totalTimeS: stepsRun * dtS,
    finalPositions: mechanics.positions(), finalEndstops: mechanics.endstops(), finalLeds, faults, warnings: [...electronics.warnings], trace,
  };
}
