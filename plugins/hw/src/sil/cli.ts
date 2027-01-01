// `hw-contract sim` CLI front-end for running closed-loop SIL simulations.

import { existsSync, readFileSync } from "node:fs";
import { parseArgs } from "node:util";
import { resolveRoot, scope, type Inside } from "@electronics/scope.ts";
import { loadBoard } from "../extract/board.ts";
import { readContractJson, parseHardwareContract } from "../schema.ts";
import type { SilStepTelemetry } from "./protocol.ts";
import { HostProcessAdapter, runSil, type SilCommand, type SilRunOptions } from "./runner.ts";

const CLI_USAGE = `hw-contract sim: run firmware against the board and the mechanism, closed loop

  hw-contract sim --contract hardware.json --pcb board.tsx|board.circuit.json [options] -- FIRMWARE [ARGS...]
  hw-contract sim hardware.json board.tsx --firmware python3 --firmware controller.py [options]

  --firmware CMD                   the firmware's command line instead of after --: repeat it for
                                   each word (--firmware=python3 --firmware=fw.py), or give it
                                   once to split on spaces (--firmware "python3 fw.py"); words
                                   after -- follow it

  --command [STEP:]NAME[=TARGET]   a command for the firmware, at STEP (default 0); repeatable
                                   (--command open, --command 100:close, --command goto=600)
  --init ACTUATOR=POSITION         where an actuator starts; repeatable
  --switch [STEP:]NAME=on|off      hold a board switch by hand from STEP on; repeatable
  --expect ACTUATOR=+|-            raise wrong-direction if the actuator moves the other way
  --dt SECONDS                     step length (default 0.02)
  --steps N                        most steps to run (default 500)
  --settle                         require 10 idle, undriven, stationary steps after the last event (state starts with idle)
  --target-tolerance UNITS         require the single actuator to finish within this distance of the last command target
  --stop-on-fault                  stop at the first fault
  --timeout-ms MS                  how long the firmware has to answer a step (default 5000)
  --pin-max-ma MA                  MCU pin current limit (default: the board catalog's)
  --root DIR                       project root boundary for compiling .tsx
  --json                           print the result as JSON (--trace adds every step)

A bare FILE.json is --contract, FILE.tsx or FILE.circuit.json --pcb; every valued option also
takes --flag=value.
Exit codes: 0 passed, 1 faults or unmet expectations, 2 usage error.`;

function readJsonFile(path: string, kind: string, inside: Inside): unknown {
  inside(path);
  if (!existsSync(path)) throw new Error(`no such ${kind}: ${path}`);
  try { return readContractJson(readFileSync(path, "utf8")); }
  catch (e) { throw new Error(`${path}: not valid JSON (${(e as Error).message})`); }
}

/**
 * Split a single `--firmware CMD` string into argv words without invoking a shell.
 * Supports single/double quotes and backslash escapes; if the whole trimmed string is an
 * existing path (e.g. a binary in a directory with spaces), keep it intact as one word.
 */
export function splitCommandWords(raw: string): string[] {
  const s = raw.trim();
  if (!s) throw new Error("--firmware: command is empty");
  if (existsSync(s)) return [s];
  const out: string[] = [];
  let cur = "";
  let inToken = false;
  let quote: "'" | '"' | null = null;
  for (let i = 0; i < s.length; i++) {
    const ch = s[i];
    if (quote === "'") {
      if (ch === "'") quote = null;
      else cur += ch;
    } else if (quote === '"') {
      if (ch === '"') quote = null;
      else if (ch === "\\" && i + 1 < s.length && (s[i + 1] === '"' || s[i + 1] === "\\" || s[i + 1] === "$" || s[i + 1] === "`")) {
        cur += s[++i];
      } else cur += ch;
    } else if (ch === "'" || ch === '"') {
      quote = ch;
      inToken = true;
    } else if (ch === "\\" && i + 1 < s.length) {
      cur += s[++i];
      inToken = true;
    } else if (/\s/.test(ch)) {
      if (inToken) { out.push(cur); cur = ""; inToken = false; }
    } else {
      cur += ch;
      inToken = true;
    }
  }
  if (quote) throw new Error(`--firmware: unterminated ${quote} quote in command`);
  if (inToken) out.push(cur);
  if (!out.length || !out[0]) throw new Error("--firmware: command is empty");
  return out;
}

/** `hw-contract sim ...`: returns the exit code. */
export async function cli(args: string[]): Promise<number> {
  let v: Record<string, any>, firmware: string[];
  const dash = args.indexOf("--");
  const json = (dash < 0 ? args : args.slice(0, dash)).includes("--json");
  const usage = (message: string) => {
    if (json) console.log(JSON.stringify({ command: "sim", passed: false, error: message }));
    console.error(`hw-contract sim: ${message}`);
    return 2;
  };
  try {
    const parsed = parseArgs({
      args: dash < 0 ? args : args.slice(0, dash), allowPositionals: true,
      options: {
        contract: { type: "string" }, pcb: { type: "string" }, root: { type: "string" }, firmware: { type: "string", multiple: true },
        command: { type: "string", multiple: true }, init: { type: "string", multiple: true }, switch: { type: "string", multiple: true },
        expect: { type: "string" }, dt: { type: "string" }, steps: { type: "string" }, "timeout-ms": { type: "string" }, "pin-max-ma": { type: "string" },
        settle: { type: "boolean" }, "target-tolerance": { type: "string" }, "stop-on-fault": { type: "boolean" }, json: { type: "boolean" }, trace: { type: "boolean" }, help: { type: "boolean", short: "h" },
      },
    });
    v = parsed.values;
    const { mapFiles } = await import("../cli.ts");
    const left = mapFiles(v, parsed.positionals);
    const after = dash < 0 ? [] : args.slice(dash + 1);
    const given: string[] = v.firmware ?? [];
    if (left.length) throw new Error(`unexpected argument "${left[0]}": pass the firmware's words in --firmware or after --`);
    let words: string[];
    if (given.length === 1) {
      words = splitCommandWords(given[0]);
    } else if (given.length > 1) {
      if (!given[0].trim()) throw new Error("--firmware: executable is empty");
      words = given;
    } else {
      words = [];
    }
    firmware = [...words, ...after];
  } catch (e) {
    if (json) return usage((e as Error).message);
    console.error(`hw-contract sim: ${(e as Error).message}\n\n${CLI_USAGE}`);
    return 2;
  }
  if (v.help) { console.log(CLI_USAGE); return 0; }
  const num = (flag: string, text: string) => {
    const n = Number(text);
    if (text.trim() === "" || !Number.isFinite(n)) throw new Error(`${flag}: "${text}" is not a number`);
    return n;
  };
  const posNum = (flag: string, text: string) => {
    const n = num(flag, text);
    if (!(n > 0)) throw new Error(`${flag}: "${text}" must be > 0`);
    return n;
  };
  const stepped = (flag: string, text: string): [number, string] => {
    const m = text.match(/^([^:=]+):(.*)$/s);
    if (m) {
      if (!/^\d+$/.test(m[1])) throw new Error(`${flag}: step "${m[1]}" must be a non-negative integer`);
      return [num(flag, m[1]), m[2]];
    }
    return [0, text];
  };
  const pair = (flag: string, text: string): [string, string] => {
    const i = text.indexOf("=");
    if (i <= 0) throw new Error(`${flag}: expected NAME=VALUE, got "${text}"`);
    return [text.slice(0, i), text.slice(i + 1)];
  };

  let opts: SilRunOptions;
  let lastCommandStep = 0;
  let lastEvent = 0;
  let settled = false;
  let target: number | undefined, tolerance: number | undefined;
  try {
    if (v.root !== undefined && !String(v.root).trim()) throw new Error("--root needs a non-empty path");
    if (v.contract !== undefined && !String(v.contract).trim()) throw new Error("--contract needs a non-empty path");
    if (v.pcb !== undefined && !String(v.pcb).trim()) throw new Error("--pcb needs a non-empty path");
    if (!v.contract || !v.pcb) throw new Error("needs --contract hardware.json and --pcb board.tsx (or .circuit.json)");
    if (!firmware.length) throw new Error("needs the firmware's command line after -- (or as --firmware CMD)");
    const root = resolveRoot(v.root);
    const inside = scope(root);
    const contract = parseHardwareContract(readJsonFile(v.contract, "contract", inside));
    const { circuitJson, boardContractHash } = await loadBoard(v.pcb, root);
    if (contract.sources?.boardContractHash && contract.sources.boardContractHash !== boardContractHash) {
      throw new Error("board contract hash differs from hardware.json, rebuild the board and regenerate firmware bindings");
    }
    const seenCmdSteps = new Map<number, string>();
    const commands: SilCommand[] = (v.command ?? []).map((text: string) => {
      const [step, rest] = stepped("--command", text);
      const i = rest.indexOf("=");
      const command = (i < 0 ? rest : rest.slice(0, i)).trim();
      if (!command) throw new Error(`--command: missing command name in "${text}"`);
      const prev = seenCmdSteps.get(step);
      if (prev !== undefined) throw new Error(`--command: multiple commands scheduled at step ${step} ("${prev}" and "${command}")`);
      seenCmdSteps.set(step, command);
      return i < 0 ? { step, command } : { step, command, target_position: num("--command", rest.slice(i + 1)) };
    });
    lastCommandStep = Math.max(0, ...commands.map((c) => c.step));
    lastEvent = Math.max(lastCommandStep, ...(v.switch ?? []).map((s: string) => stepped("--switch", s)[0]));
    target = commands.find(c => c.step === lastCommandStep)?.target_position;
    if (v["target-tolerance"] !== undefined) {
      if (commands.filter(c => c.step === lastCommandStep).length > 1) throw new Error("--target-tolerance needs a single final command");
      tolerance = num("--target-tolerance", v["target-tolerance"]);
      if (tolerance < 0 || target === undefined || contract.actuators.length !== 1) throw new Error("--target-tolerance needs a nonnegative distance, one actuator and a final command with a target");
    }
    const expect = v.expect ? pair("--expect", v.expect) : undefined;
    if (expect && expect[1] !== "+" && expect[1] !== "-") throw new Error(`--expect: expected ACTUATOR=+ or ACTUATOR=-, got "${v.expect}"`);
    let still = 0;
    opts = {
      contract,
      circuitJson,
      adapter: new HostProcessAdapter({ command: firmware, ...(v["timeout-ms"] !== undefined ? { timeoutMs: posNum("--timeout-ms", v["timeout-ms"]) } : {}) }),
      commands,
      initialPositions: Object.fromEntries((v.init ?? []).map((text: string) => { const [k, x] = pair("--init", text); return [k, num("--init", x)]; })),
      manualSwitches: (v.switch ?? []).map((text: string) => {
        const [step, rest] = stepped("--switch", text);
        const [name, state] = pair("--switch", rest);
        if (state !== "on" && state !== "off") throw new Error(`--switch: expected NAME=on or NAME=off, got "${text}"`);
        return { step, switches: { [name]: state === "on" } };
      }),
      ...(expect ? { expectedDirection: { actuator: expect[0], sign: expect[1] === "+" ? 1 as const : -1 as const } } : {}),
      ...(v.dt !== undefined ? { dtS: posNum("--dt", v.dt) } : {}),
      ...(v.steps !== undefined ? { maxSteps: num("--steps", v.steps) } : {}),
      ...(v["pin-max-ma"] !== undefined ? { pinMaxCurrentMa: posNum("--pin-max-ma", v["pin-max-ma"]) } : {}),
      stopOnFault: !!v["stop-on-fault"],
      ...(v.settle ? {
        stopWhen: (t: SilStepTelemetry) => {
          const quiet = Object.values(t.actuators).every((a) => a.polarity === 0 && a.velocity === 0);
          const idle = /^idle(?:\s|$)/i.test(t.firmwareState ?? "");
          still = quiet && idle && t.step > lastEvent ? still + 1 : 0;
          settled = still >= 10;
          return settled;
        },
      } : {}),
    };
  } catch (e) {
    return usage((e as Error).message);
  }

  let r;
  try { r = await runSil(opts); }
  catch (e) { return usage((e as Error).message); }
  const firmwareState = r.trace.at(-1)?.firmwareState;
  const [axis] = opts.contract.actuators;
  const at = axis && r.finalPositions[axis.name];
  const error = target !== undefined && at !== undefined && opts.contract.actuators.length === 1 ? at - target : undefined;
  const reached = tolerance !== undefined ? error !== undefined && r.stepsRun > lastCommandStep && Math.abs(error) <= tolerance : null;
  const passed = r.ok && (!v.settle || settled) && reached !== false;
  if (v.json) {
    const goal = target === undefined ? undefined : { target, error, tolerance, reached };
    console.log(JSON.stringify({ command: "sim", ...r, passed, firmwareState, settled: v.settle ? settled : undefined, goal, ...(v.trace ? {} : { trace: undefined }) }, null, 2));
  } else {
    const units = new Map(opts.contract.actuators.map((a) => [a.name, a.units]));
    console.log(`${opts.contract.name}: ${r.stepsRun} steps (${+r.totalTimeS.toFixed(3)} s), ${r.ok ? "no faults" : `${r.faults.length} fault${r.faults.length === 1 ? "" : "s"}`}`);
    for (const [name, p] of Object.entries(r.finalPositions)) console.log(`  ${name}: ${+p.toFixed(2)} ${units.get(name)}`);
    for (const [name, on] of Object.entries(r.finalEndstops)) console.log(`  ${name}: ${on ? "pressed" : "released"}`);
    for (const l of r.finalLeds) console.log(`  ${l.name}: ${l.status}${l.lit ? ` (${+l.currentMa.toFixed(2)} mA)` : ""}`);
    if (v.settle && !settled) {
      const note = r.stepsRun <= lastEvent ? ` (stopped at step ${r.stepsRun} before scheduled event at step ${lastEvent})` : "";
      console.log(`  not settled (firmware state: ${firmwareState ?? "unknown"})${note}`);
    }
    if (target !== undefined) console.log(`  target ${target}, error ${error ?? "unknown"}, reached: ${reached ?? "unchecked"}`);
    for (const w of r.warnings) console.log(`  warning: ${w}`);
    for (const f of r.faults) console.log(`  fault at step ${f.step} (${+f.time_s.toFixed(3)} s): ${f.code}: ${f.message}`);
  }
  return passed ? 0 : 1;
}
