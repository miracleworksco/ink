// simulate(): build the circuit, solve it, and read every part's state back
// out, with a diagnosis (and a fix) for each LED that is not simply lit.

import type { CircuitJson } from "../bridge.ts";
import { notMade } from "../bridge/types.ts";
import { classifyNet, pinElectricalRole } from "../erc/nets.ts";
import { Board, buildCircuit, contactElems, contacts, resistorSize } from "./board.ts";
import {
  bjtN, diodeCurrent, edgesOf, isChangeover, LED_LIT_MA, LED_MAX_MA, LED_NOMINAL_A, LED_OFF_MA, LED_RS, ledModel, mosN, r3, RESISTOR_MW, VT,
  type DiodeResult, type Elem, type ElemOf, type LedResult, type LedStatus, type OutputResult, type ResistorResult,
  type SimulateOptions, type SimulateResult, type SupplyResult, type SwitchResult, type TransistorResult,
} from "./model.ts";
import { checkLimits, limitFor, refuseUnusedRatings, SUPPLY_FLOOR_MA } from "./limits.ts";
import { layout, reach, runNgspice, solveMna, spiceNetlist } from "./solve.ts";

const fmtOhms = (r: number) => (r >= 1e6 ? `${+(r / 1e6).toPrecision(3)} MΩ` : r >= 1e3 ? `${+(r / 1e3).toPrecision(3)} kΩ` : `${+r.toPrecision(3)} Ω`);
const mA = (a: number) => a * 1e3;

/** Run a functional DC check of a compiled board. Throws on options that name pins, nets or switches the board does not have. */
export async function simulate(cj: CircuitJson, o: SimulateOptions = {}): Promise<SimulateResult> {
  const missing = notMade(cj);
  // A pin, net or rating may be unknown only because its part is missing: that is what to say.
  return solveBoard(cj, o, missing).catch((e) => { throw missing.length ? new Error(missing.join("\n")) : e; });
}

async function solveBoard(cj: CircuitJson, o: SimulateOptions, missing: string[]): Promise<SimulateResult> {
  if (o.engine !== undefined && !["auto", "dc-mna", "ngspice"].includes(o.engine)) {
    throw new Error(`unknown engine "${o.engine}": expected auto, dc-mna, or ngspice`);
  }
  const t0 = performance.now();
  const b = new Board(cj);
  const warnings: string[] = [];
  const errors: string[] = [...missing];
  const failures: string[] = [];
  const notChecked: string[] = [];
  const { elems, sourceMeta, switchState, loads, ledVf, notSimulated } = buildCircuit(b, o, warnings);

  const L = layout(elems);
  const { supplies, terminals, powered, active, grounds, domainOf } = L;
  if (!supplies.length && !missing.length) errors.push("no power: give supplies (e.g. { positive: \"J1.pin1\", negative: \"J1.pin2\", voltage: 5 }) or put a <voltagesource> or <battery> on the board");
  for (const s of supplies) if (s.p === s.n) errors.push(`supply ${s.name}: both terminals are on the same net (${b.netNames[s.p]}), a dead short`);
  refuseUnusedRatings(b, supplies.map((s) => s.name), o.ratings);
  const title = String(cj.find((e) => e.type === "source_project_metadata")?.name ?? cj.find((e) => e.type === "source_board")?.title ?? "board");
  const { spice, nodeName, idOf } = spiceNetlist(L, b.netNames, title);

  // Solve.
  let volt: (net: number) => number = () => 0;
  let supplyCurrent: (s: Elem) => number = () => 0;
  let solver: SimulateResult["solver"] = "dc-operating-point";
  if (!errors.length) {
    if (o.engine === "ngspice") {
      const r = await runNgspice(spice);
      solver = "ngspice";
      volt = (net) => {
        if (grounds.has(net)) return 0;
        const v = r.v.get(nodeName(net));
        if (v === undefined) throw new Error(`ngspice gave no voltage for ${nodeName(net)}`);
        return v;
      };
      // SPICE's i(V) is the current into the + terminal: a source delivering power reads negative.
      supplyCurrent = (s) => -(r.i.get(`v_${(idOf.get(s) ?? s.name).toLowerCase()}`) ?? NaN);
    } else {
      const m = solveMna(L);
      if (m.method !== "newton") warnings.push(`the operating point needed ${m.method} to converge`);
      ({ volt, supplyCurrent } = m);
    }
  }
  for (const s of supplies) if (!errors.length && !Number.isFinite(supplyCurrent(s))) errors.push(`${solver} gave no current for supply ${s.name}`);
  const vAt = (net: number) => (powered.has(net) && !errors.length ? volt(net) : 0);

  // Read the results back out.
  const currentOf = (e: Elem): number => {
    if (!active.includes(e)) return 0;
    if (e.kind === "V") return errors.length ? 0 : supplyCurrent(e);
    if (e.kind === "R") return (vAt(e.a) - vAt(e.b)) / e.ohms;
    if (e.kind === "D") return diodeCurrent(vAt(e.a) - vAt(e.k), e.m);
    if (e.kind === "M") {
      const s = e.type === "n" ? 1 : -1;
      return s * mosN(s * (vAt(e.g) - vAt(e.s)), s * (vAt(e.d) - vAt(e.s)), s * e.vto, e.kp)[0];
    }
    if (e.kind === "Q") {
      const s = e.type === "npn" ? 1 : -1;
      return s * bjtN(s * (vAt(e.b) - vAt(e.e)), s * (vAt(e.b) - vAt(e.c)), e).ic;
    }
    return 0;
  };
  const baseOf = (e: ElemOf<"Q">): number => {
    const s = e.type === "npn" ? 1 : -1;
    return active.includes(e) ? s * bjtN(s * (vAt(e.b) - vAt(e.e)), s * (vAt(e.b) - vAt(e.c)), e).ib : 0;
  };
  // A part with no model is accounted for by a load on its own supply pins, that has volts across
  // it or a supply that says it has none; a source that is AC, by a supply across it.
  const unaccounted: { name: string; why: "unsaid" | "unpowered" | "source" }[] = [];
  for (const c of notSimulated) {
    const name = b.keyById.get(c.source_component_id)!, ports = b.portsOfComp(c), nets = ports.map((p) => b.net(p));
    if (!nets.some((n) => powered.has(n))) continue;
    const between = (l: { a: number; k: number }, x: (n: number) => boolean, y: (n: number) => boolean) => (x(l.a) && y(l.k)) || (x(l.k) && y(l.a));
    if (c.ftype === "simple_voltage_source" || c.ftype === "simple_power_source") {
      if (!supplies.some((s) => between({ a: s.p, k: s.n }, (n) => n === nets[0], (n) => n === nets[1]))) unaccounted.push({ name, why: "source" });
      continue;
    }
    const pins = (what: "power" | "ground") => new Set(ports.filter((p) => pinElectricalRole(p.name, p.hints) === what || classifyNet(b.netNames[b.net(p)])?.role === what).map((p) => b.net(p)));
    const power = pins("power"), ground = pins("ground"), own = (is: Set<number>) => (n: number) => (is.size ? is.has(n) : nets.includes(n));
    const given = loads.filter((l) => (l.name === name || l.across === c) && between(l, own(power), own(ground)));
    // One with no supply of its own (a ferrite, a crystal, a clamp) is whatever load is given for it.
    if (given.length && !(power.size && ground.size)) continue;
    if (given.some((l) => Math.abs(vAt(l.a) - vAt(l.k)) > 1e-3 || supplies.some((s) => between({ a: s.p, k: s.n }, (n) => n === l.a, (n) => n === l.k)))) continue;
    unaccounted.push({ name, why: given.length ? "unpowered" : "unsaid" });
  }
  for (const { name } of unaccounted) warnings.push(`${b.comps.get(name)!.name} (${String(b.comps.get(name)!.ftype).replace(/^simple_/, "")}) is not simulated: its pins draw no current`);
  const minSupplyV = Math.min(...supplies.map((s) => Math.abs(s.volts)).filter((x) => x > 0));
  const poweredThreshold = Number.isFinite(minSupplyV) ? Math.min(0.5, 0.1 * minSupplyV) : 0;

  const resistors: ResistorResult[] = elems.filter((e): e is ElemOf<"R"> => e.kind === "R" && e.role === "resistor").map((e) => {
    const i = currentOf(e), v = vAt(e.a) - vAt(e.b), p = Math.abs(v * i) * 1e3;
    const size = resistorSize(b, b.comps.get(e.name)!);
    // A 0 ohm jumper is rated by its current.
    const rating = limitFor(o.ratings, e.name)?.maxPowerMw ?? (size && e.nominalOhms !== 0 ? RESISTOR_MW[size] : null);
    const over = rating !== null && p > rating;
    const nom = e.nominalOhms ?? e.ohms;
    return { name: e.name, resistanceOhms: nom, voltageDropV: r3(v), currentMa: r3(mA(i)), powerMw: r3(p), ratingMw: rating, overPower: over };
  });

  const switches: SwitchResult[] = [...switchState].map(([name, s]) => {
    // Measure voltage drop across an active closed contact when closed (e.g. the selected throw of an SPDT),
    // falling back to the rest contact pair when open.
    const first = s.contacts[0] ?? s.all[0];
    return {
      name, kind: s.kind, actuated: s.state, closed: s.contacts.length > 0,
      currentMa: r3(mA(s.elems.reduce((t, e) => t + Math.abs(currentOf(e)), 0))),
      voltageDropV: first ? r3(Math.abs(vAt(b.net(first[0])) - vAt(b.net(first[1])))) : 0,
    };
  });

  // An LED's status, with what to do about it.
  const seriesResistor = (net: number, self: string) => {
    const [t, ...more] = elems.filter((e) => e.name !== self && edgesOf(e).includes(net));
    return !more.length && t?.kind === "R" && t.role === "resistor" ? t : undefined;
  };
  // What each single switch change would do (solved by the built-in solver), for an LED that is off.
  let changes: { label: string; ledMa(e: ElemOf<"D">): number }[] | null = null;
  const whatIf = () => (changes ??= [...switchState].flatMap(([name, s]) => {
    const curThrow = typeof s.state === "string" ? s.state : (isChangeover(s.kind) && s.kind.endsWith("-nc") ? (s.state ? "pin2" : "pin3") : null);
    const alts: (boolean | string)[] = isChangeover(s.kind) ? ["pin2", "pin3"].filter((t) => t !== curThrow) : [s.state !== true];
    return alts.flatMap((alt) => {
      const on = contacts(b, b.comps.get(name)!, s.kind, alt);
      const L2 = layout([...elems.filter((e) => !s.elems.includes(e)), ...contactElems(b, name, on)]);
      try {
        const m = solveMna(L2);
        const v = (net: number) => (L2.powered.has(net) ? m.volt(net) : 0);
        const label = typeof alt === "string" ? `throwing ${name} to ${alt}` : s.kind.startsWith("push") ? `${alt ? "pressing" : "releasing"} ${name}` : `${on.length ? "closing" : "opening"} ${name}`;
        return [{ label, ledMa: (e: ElemOf<"D">) => mA(diodeCurrent(v(e.a) - v(e.k), e.m)) }];
      } catch {
        return [];
      }
    });
  }));
  // Every switch contact closed, for telling an open-circuit LED from one that is merely switched off.
  const allClosed: Elem[] = [...switchState].flatMap(([name, s]) => s.all.map(([x, y]) => ({ kind: "R" as const, name, role: "switch" as const, a: b.net(x), b: b.net(y), ohms: 1 })));
  const limitOf = (name: string) => limitFor(o.ratings, name);
  const leds: LedResult[] = elems.filter((e): e is ElemOf<"D"> => e.kind === "D" && e.role === "led").map((e) => {
    const c = b.comps.get(e.name)!;
    const vf = ledVf.get(e.name)!;
    const given = limitOf(e.name)?.maxCurrentMa, most = given ?? LED_MAX_MA;
    const i = currentOf(e), v = vAt(e.a) - vAt(e.k), ma = mA(i);
    // Open: a terminal that reaches no supply even with every switch closed, not counting the LED itself.
    const reachable = reach([...elems.filter((x) => x !== e), ...allClosed], terminals);
    let status: LedStatus, diagnostic: string;
    const series = seriesResistor(e.a, e.name) ?? seriesResistor(e.k, e.name);
    const suggest = () => {
      if (!series) return "";
      const vString = Math.abs(vAt(series.a) - vAt(series.b)) + v;
      const m = ledModel(vf);
      const vf5 = m.n * VT * Math.log(0.005 / m.is) + 0.005 * LED_RS;
      const r = (vString - vf5) / 0.005;
      return r > 0 ? `; about ${fmtOhms(+r.toPrecision(2))} in place of ${series.name} (${fmtOhms(series.ohms)}) gives 5 mA` : "";
    };
    if (!reachable.has(e.a) || !reachable.has(e.k)) {
      const which = !reachable.has(e.a) ? "anode" : "cathode";
      status = "open-circuit";
      diagnostic = `open circuit: its ${which} (${b.netNames[which === "anode" ? e.a : e.k]}) connects to nothing that reaches a supply`;
    } else if (ma > most) {
      status = "over-current";
      diagnostic = `over-current: ${r3(ma)} mA, over the ${most} mA ${given === undefined ? "a small indicator LED takes" : "it is good for"}${series ? suggest() : ": it has no current-limiting resistor"}`;
    } else if (v < -0.1 && ma < LED_OFF_MA) {
      status = "reverse-biased";
      diagnostic = `reverse-biased: its cathode sits ${r3(-v)} V above its anode, so no current flows; is it wired backwards?${-v > 5 ? ` (${r3(-v)} V is over the usual 5 V reverse rating)` : ""}`;
    } else if (ma >= LED_LIT_MA) {
      status = "lit";
      diagnostic = `lit: ${r3(ma)} mA at ${r3(v)} V`;
    } else if (ma >= LED_OFF_MA) {
      status = "dim";
      diagnostic = `dim: only ${r3(ma)} mA${suggest()}`;
    } else {
      const fixes = errors.length ? [] : whatIf().filter((w) => w.ledMa(e) >= LED_LIT_MA).map((w) => w.label);
      status = "off";
      diagnostic = fixes.length ? `off: ${fixes.join(" or ")} lights it` : `off: no current flows (${r3(v)} V across it)${switchState.size ? " and no single switch change lights it" : ""}`;
    }
    const glowing = status === "lit" || status === "dim" || status === "over-current";
    if (status === "over-current" && !errors.length) failures.push(`${e.name}: ${diagnostic}${given === undefined ? `. If it is a bigger LED, give what it takes: --rating ${e.name}=MA` : ""}`);
    const bears = limitOf(e.name)?.maxVoltageV;
    if (!errors.length && -v > (bears ?? 5) * (1 + 1e-6)) failures.push(`${e.name}: ${r3(-v)} V backwards across it, over the ${bears ?? 5} V ${bears === undefined ? "an LED usually bears" : "it is good for"}`);
    if (status === "over-current" || status === "open-circuit" || status === "reverse-biased") warnings.push(`${e.name}: ${diagnostic}`);
    return {
      name: e.name, ...(c.source_component_id ? { sourceComponentId: c.source_component_id } : {}), color: String(c.color ?? "red"), forwardVoltageV: vf, voltageV: r3(v), currentMa: r3(ma),
      lit: glowing, brightness: glowing ? r3(Math.min(1, Math.cbrt(Math.max(0, i) / LED_NOMINAL_A))) : 0, status, diagnostic,
    };
  });

  const diodes: DiodeResult[] = elems.filter((e): e is ElemOf<"D"> => e.kind === "D" && e.role === "diode").map((e) => {
    const i = currentOf(e);
    return { name: e.name, voltageV: r3(vAt(e.a) - vAt(e.k)), currentMa: r3(mA(i)), conducting: mA(i) > LED_OFF_MA };
  });
  const transistors: TransistorResult[] = elems.flatMap((e): TransistorResult[] => {
    if (e.kind !== "M" && e.kind !== "Q") return [];
    const i = currentOf(e);
    const type = e.kind === "Q" ? e.type : e.type === "n" ? "nmos" : "pmos";
    const controlV = e.kind === "Q" ? vAt(e.b) - vAt(e.e) : vAt(e.g) - vAt(e.s);
    return [{ name: e.name, type, on: Math.abs(mA(i)) > LED_OFF_MA, currentMa: r3(mA(i)), controlV: r3(controlV) }];
  });

  // Outputs: every load, and every two-pin connector or header that carries no supply.
  const supplyNets = new Set(terminals);
  const output = (name: string, positive: string, negative: string, a: number, k: number, ohms: number | null): OutputResult => {
    // Both terminals must belong to the same powered supply domain (a floating pin or two pins from
    // independently grounded isolated domains have no defined voltage difference or return path).
    const sameDomain = domainOf.has(a) && domainOf.get(a) === domainOf.get(k);
    const v = sameDomain ? vAt(a) - vAt(k) : 0;
    const i = sameDomain && ohms ? v / ohms : 0;
    const on = sameDomain && poweredThreshold > 0 && (Math.abs(v) >= poweredThreshold || (ohms !== null && Math.abs(mA(i)) >= 1));
    return { name, positive, negative, loadOhms: ohms, voltageV: r3(v), currentMa: r3(mA(i)), powerMw: r3(Math.abs(v * i) * 1e3), powered: on, polarity: on ? (v > 0 ? 1 : -1) : 0 };
  };
  const outputs: OutputResult[] = loads.map((l) => output(l.name, l.positive, l.negative, l.a, l.k, l.resistanceOhms));
  for (const [key, c] of b.comps) {
    if (!["simple_pin_header", "simple_connector"].includes(c.ftype)) continue;
    const ps = b.portsOfComp(c);
    if (ps.length !== 2 || outputs.some((x) => x.name === key)) continue;
    const [x, y] = ps.map((p) => b.net(p));
    if (loads.some((l) => (l.a === x && l.k === y) || (l.a === y && l.k === x))) continue;
    if (supplyNets.has(x) && supplyNets.has(y)) continue;
    if (!powered.has(x) && !powered.has(y)) continue;
    outputs.push(output(key, ps[0].label, ps[1].label, x, y, null));
  }

  // A supply drawn past the limit it was given is a failed run, not a note: the operating point
  // it reports is one that supply cannot hold (a reversed flyback diode drew 25 A from a 2 A
  // supply and answered ok). The solve itself stands, so these are failures, not errors. One given
  // no limit is not checked, which is no ok either (a bridge with both sides on drew 50 A and was).
  const unlimited: { supply: string; message: string }[] = [];
  const supplyResults: SupplyResult[] = supplies.map((s, k) => {
    const solved = active.includes(s) && !errors.length;
    const i = solved ? supplyCurrent(s) : 0;
    const m = { ...sourceMeta[k], maxCurrentMa: limitOf(s.name)?.maxCurrentMa ?? sourceMeta[k].maxCurrentMa };
    const absMa = Math.abs(mA(i));
    const over = solved && Number.isFinite(absMa) && m.maxCurrentMa !== null ? absMa > m.maxCurrentMa : null;
    const back = s.volts * i < 0, taken = limitFor(o.ratings, `${s.name}.in`)?.maxCurrentMa;
    if (solved && back && absMa > SUPPLY_FLOOR_MA) {
      if (taken === undefined) unlimited.push({ supply: s.name, message: `supply ${s.name}: ${r3(absMa)} mA are pushed back into it, and nothing says it takes any. If it does (a battery being charged): --rating ${s.name}.in=MA` });
      else if (absMa > taken) failures.push(`supply ${s.name} is pushed ${r3(absMa)} mA back, over the ${taken} mA it takes`);
    } else if (over) failures.push(`supply ${s.name} delivers ${r3(absMa)} mA, over its ${m.maxCurrentMa} mA limit`);
    else if (solved && m.maxCurrentMa === null && absMa > SUPPLY_FLOOR_MA) {
      unlimited.push({ supply: s.name, message: `supply ${s.name}: nothing says what it gives; ${r3(absMa)} mA are taken. Give its limit: ${m.from === "board" ? `--rating ${s.name}=MA` : `--supply ${m.positive}:${m.negative}:${s.volts}:MAXMA`}` });
    }
    return { name: s.name, positive: m.positive, negative: m.negative, voltageV: s.volts, currentMa: r3(mA(i)), powerMw: r3(Math.abs(s.volts * i) * 1e3), maxCurrentMa: m.maxCurrentMa, overCurrent: over, from: m.from };
  });

  let copper: SimulateResult["copper"] = { checked: false, note: "not checked: nothing was solved" };
  if (o.solveOnly) {
    copper.note = "not checked: only the solve was asked for";
    notChecked.push("no limit was judged: only the solve was asked for");
  } else if (!errors.length) {
    const ends = (positive: string, negative: string, a: number, k: number) => ({ plus: b.pinNamed(positive) ?? a, minus: b.pinNamed(negative) ?? k });
    const found = checkLimits({
      cj, b, active, ratings: o.ratings ?? [], notSimulated: unaccounted, unmodelled: new Set(notSimulated.map((c) => b.keyById.get(c.source_component_id)!)), vAt, currentOf, baseOf, netNames: b.netNames,
      outside: [
        ...supplies.map((s, k) => ({ amps: currentOf(s), ...ends(sourceMeta[k].positive, sourceMeta[k].negative, s.p, s.n) })),
        ...loads.map((l) => ({ amps: -(vAt(l.a) - vAt(l.k)) / l.resistanceOhms, ...ends(l.positive, l.negative, l.a, l.k) })),
      ],
    });
    failures.unshift(...found.failures);
    notChecked.push(...unlimited.filter((u) => !found.shorted.includes(u.supply)).map((u) => u.message), ...found.notChecked);
    warnings.push(...found.warnings);
    copper = found.copper;
  }

  const nodes: Record<string, number> = {};
  const pins: Record<string, number> = {};
  if (!errors.length) {
    for (const net of [...powered].sort((x, y) => x - y)) {
      nodes[b.netNames[net]] = r3(vAt(net));
      for (const p of b.netPorts[net]) pins[p.label] = r3(vAt(net));
    }
  }

  return {
    ok: !errors.length && !failures.length && !notChecked.length, solver, leds, switches, resistors, outputs, supplies: supplyResults, transistors, diodes,
    nodes, pins, spice, warnings, errors, failures, notChecked, copper, ms: Math.round((performance.now() - t0) * 10) / 10,
  };
}

/** Compile a board (.tsx, routing off, no parts engine, no schematic) or read a .circuit.json, then simulate it. */
export async function simulateBoard(file: string, o: SimulateOptions & { root?: string | null } = {}): Promise<SimulateResult & { file: string }> {
  const [{ compileBoardJson }, { withoutSchematic }] = await Promise.all([import("../runner.ts"), import("../runner/tsci.ts")]);
  const cj = await withoutSchematic(() => compileBoardJson(file, o.root));
  return { file, ...(await simulate(cj, o)) };
}
