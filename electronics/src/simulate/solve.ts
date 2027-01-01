// The DC operating point: modified nodal analysis with Newton iteration, and
// the same circuit as an ngspice netlist (solved in ngspice on request).

import type { El } from "../bridge.ts";
import { uniqueName } from "../geom.ts";
import { bjtN, edgesOf, expc, GMIN, listOf, mosN, pnjlim, SUPPLY_OHMS, vcrit, VT, type DiodeModel, type Elem, type ElemOf } from "./model.ts";
import { refuseOffline } from "../supplier-cloud.ts";

interface Device {
  ctrls: { p: number; n: number }[];
  terms: number[];
  /** Currents leaving each terminal into the device, and their partials by each control voltage. */
  eval(u: number[]): { i: number[]; g: number[][] };
  limit(u: number[], prev: number[]): number[];
}

/** Lay the circuit out as MNA unknowns: nets, then diode internal nodes, then supply currents. */
function devicesOf(elems: Elem[], nodeOf: (net: number) => number, nNodes: number) {
  let n = nNodes;
  const devices: Device[] = [];
  const junction = (m: DiodeModel, p: number, k: number): Device => {
    const nvt = m.n * VT, vc = vcrit(m.is, nvt);
    return {
      ctrls: [{ p, n: k }], terms: [p, k],
      eval: ([v]) => {
        const e = expc(v / nvt);
        const i = m.is * (e - 1) + GMIN * v, g = (m.is / nvt) * e + GMIN;
        return { i: [i, -i], g: [[g], [-g]] };
      },
      limit: ([v], [old]) => [pnjlim(v, old, nvt, vc)],
    };
  };
  const rs: Elem[] = [];
  for (const e of elems) {
    if (e.kind === "D") {
      const a = nodeOf(e.a), k = nodeOf(e.k);
      if (e.m.rs > 0) {
        const mid = n++;
        rs.push({ kind: "R", name: `${e.name}#rs`, role: "short", a: e.a, b: -1 - mid, ohms: e.m.rs });
        devices.push(junction(e.m, mid, k));
      } else devices.push(junction(e.m, a, k));
    } else if (e.kind === "M") {
      const s = e.type === "n" ? 1 : -1;
      const d = nodeOf(e.d), g = nodeOf(e.g), src = nodeOf(e.s);
      const vto = s * e.vto;
      devices.push({
        // n: vgs, vds; p: vsg, vsd (the n-channel equations on negated voltages, current negated).
        ctrls: s > 0 ? [{ p: g, n: src }, { p: d, n: src }] : [{ p: src, n: g }, { p: src, n: d }],
        terms: [d, src],
        eval: ([u1, u2]) => {
          const [i, g1, g2] = mosN(u1, u2, vto, e.kp);
          return { i: [s * i, -s * i], g: [[s * g1, s * g2], [-s * g1, -s * g2]] };
        },
        limit: (u, prev) => u.map((v, j) => prev[j] + Math.max(-1, Math.min(1, v - prev[j]))),
      });
    } else if (e.kind === "Q") {
      const s = e.type === "npn" ? 1 : -1;
      const c = nodeOf(e.c), b = nodeOf(e.b), em = nodeOf(e.e);
      const vc = vcrit(e.is, VT);
      devices.push({
        ctrls: s > 0 ? [{ p: b, n: em }, { p: b, n: c }] : [{ p: em, n: b }, { p: c, n: b }],
        terms: [c, b, em],
        eval: ([vbe, vbc]) => {
          const r = bjtN(vbe, vbc, e);
          const ic = r.ic - GMIN * vbc, ib = r.ib + GMIN * (vbe + vbc);
          const dic = [r.dic[0], r.dic[1] - GMIN], dib = [r.dib[0] + GMIN, r.dib[1] + GMIN];
          return { i: [s * ic, s * ib, -s * (ic + ib)], g: [dic.map((x) => s * x), dib.map((x) => s * x), dic.map((x, j) => -s * (x + dib[j]))] };
        },
        limit: ([vbe, vbc], [obe, obc]) => [pnjlim(vbe, obe, VT, vc), pnjlim(vbc, obc, VT, vc)],
      });
    }
  }
  return { n, elems: [...elems, ...rs], devices };
}

/** Solve A x = b in place by Gaussian elimination with partial pivoting. */
function solveLinear(A: Float64Array, b: Float64Array, N: number): Float64Array {
  for (let c = 0; c < N; c++) {
    let piv = c, best = Math.abs(A[c * N + c]);
    for (let r = c + 1; r < N; r++) { const v = Math.abs(A[r * N + c]); if (v > best) { best = v; piv = r; } }
    if (best < 1e-300) throw new Error("singular circuit matrix");
    if (piv !== c) {
      for (let k = 0; k < N; k++) { const t = A[c * N + k]; A[c * N + k] = A[piv * N + k]; A[piv * N + k] = t; }
      const t = b[c]; b[c] = b[piv]; b[piv] = t;
    }
    const d = A[c * N + c];
    for (let r = c + 1; r < N; r++) {
      const f = A[r * N + c] / d;
      if (f === 0) continue;
      for (let k = c; k < N; k++) A[r * N + k] -= f * A[c * N + k];
      b[r] -= f * b[c];
    }
  }
  const x = new Float64Array(N);
  for (let r = N - 1; r >= 0; r--) {
    let s = b[r];
    for (let k = r + 1; k < N; k++) s -= A[r * N + k] * x[k];
    x[r] = s / A[r * N + r];
  }
  return x;
}

/** Node voltages (and supply currents after them) of the DC operating point. */
function operatingPoint(lin: ReturnType<typeof devicesOf>, nodeOf: (net: number) => number): { x: Float64Array; method: string } {
  const sources = lin.elems.filter((e): e is ElemOf<"V"> => e.kind === "V");
  const N = lin.n + sources.length;
  const node = (net: number) => (net < 0 ? -1 - net : nodeOf(net)); // negative: an internal node already numbered
  const ctrlV = (d: Device, x: Float64Array) => d.ctrls.map((c) => (c.p >= 0 ? x[c.p] : 0) - (c.n >= 0 ? x[c.n] : 0));
  const newton = (scale: number, gshunt: number, x0: Float64Array) => {
    let x = x0;
    const prev = lin.devices.map((d) => ctrlV(d, x));
    for (let iter = 0; iter < 300; iter++) {
      const A = new Float64Array(N * N), b = new Float64Array(N);
      const add = (r: number, c: number, v: number) => { if (r >= 0 && c >= 0) A[r * N + c] += v; };
      for (let i = 0; i < lin.n; i++) A[i * N + i] += GMIN + gshunt;
      for (const e of lin.elems) {
        if (e.kind !== "R") continue;
        const a = node(e.a), bb = node(e.b), g = 1 / e.ohms;
        add(a, a, g); add(bb, bb, g); add(a, bb, -g); add(bb, a, -g);
      }
      sources.forEach((s, k) => {
        const p = node(s.p), n = node(s.n), r = lin.n + k;
        add(p, r, -1); add(n, r, 1); add(r, p, 1); add(r, n, -1); add(r, r, SUPPLY_OHMS);
        b[r] = s.volts * scale;
      });
      let limited = false;
      lin.devices.forEach((d, j) => {
        const u = ctrlV(d, x);
        const ul = d.limit(u, prev[j]);
        if (ul.some((v, k) => Math.abs(v - u[k]) > 1e-12)) limited = true;
        prev[j] = ul;
        const { i, g } = d.eval(ul);
        d.terms.forEach((t, ti) => {
          if (t < 0) return;
          let rhs = i[ti];
          d.ctrls.forEach((c, k) => { add(t, c.p, g[ti][k]); add(t, c.n, -g[ti][k]); rhs -= g[ti][k] * ul[k]; });
          b[t] -= rhs;
        });
      });
      const xn = solveLinear(A, b, N);
      let done = !limited;
      for (let i = 0; i < lin.n && done; i++) if (Math.abs(xn[i] - x[i]) > 1e-12 + 1e-9 * Math.abs(xn[i])) done = false;
      x = xn;
      if (done && iter > 0) return { x, ok: true };
    }
    return { x, ok: false };
  };
  const zero: Float64Array = new Float64Array(N);
  let r = newton(1, 0, zero);
  if (r.ok) return { x: r.x, method: "newton" };
  let x: Float64Array = zero, ok = true;
  for (let g = 1e-2; g >= 1e-10 && ok; g /= 10) { r = newton(1, g, x); ok = r.ok; x = r.x; }
  if (ok) { r = newton(1, 0, x); if (r.ok) return { x: r.x, method: "gmin-stepping" }; }
  x = zero;
  for (let s = 0.1; s <= 1.0001; s += 0.1) {
    r = newton(Math.min(s, 1), 0, x);
    if (!r.ok) throw new Error("the DC operating point did not converge (Newton, gmin stepping and source stepping all failed)");
    x = r.x;
  }
  return { x, method: "source-stepping" };
}

/** The nets reachable from `from` through the elements. */
export function reach(list: Elem[], from: number[]): Set<number> {
  const adj = new Map<number, number[]>();
  for (const e of list) {
    const ns = edgesOf(e);
    for (const x of ns) listOf(adj, x).push(...ns);
  }
  const seen = new Set<number>(from);
  const stack = [...from];
  while (stack.length) for (const y of adj.get(stack.pop()!) ?? []) if (!seen.has(y)) { seen.add(y); stack.push(y); }
  return seen;
}

interface Layout { supplies: ElemOf<"V">[]; terminals: number[]; powered: Set<number>; active: Elem[]; grounds: Set<number>; domainOf: Map<number, number>; order: number[]; nodeOf(net: number): number }

/** The powered part of a circuit (what the supplies reach; the rest is left out) and its node numbering,
 * grounding the first supply's negative net in each electrically isolated supply domain. */
export function layout(elems: Elem[]): Layout {
  const supplies = elems.filter((e): e is ElemOf<"V"> => e.kind === "V");
  const terminals = supplies.flatMap((s) => [s.p, s.n]);
  const powered = reach(elems, terminals);
  const active = elems.filter((e) => edgesOf(e).every((x) => powered.has(x)));
  const grounds = new Set<number>();
  const domainOf = new Map<number, number>();
  let dom = 0;
  for (const s of supplies) {
    if (domainOf.has(s.n)) continue;
    grounds.add(s.n);
    const id = dom++;
    for (const net of reach(active, [s.n])) domainOf.set(net, id);
  }
  const order = [...powered].filter((x) => !grounds.has(x)).sort((x, y) => x - y);
  const index = new Map(order.map((x, i) => [x, i]));
  return { supplies, terminals, powered, active, grounds, domainOf, order, nodeOf: (net) => (grounds.has(net) ? -1 : index.get(net) ?? -1) };
}

export function solveMna(L: Layout): { volt(net: number): number; supplyCurrent(s: Elem): number; method: string } {
  const lin = devicesOf(L.active, L.nodeOf, L.order.length);
  const { x, method } = operatingPoint(lin, L.nodeOf);
  const vs: Elem[] = lin.elems.filter((e) => e.kind === "V");
  return { method, volt: (net) => { const i = L.nodeOf(net); return i < 0 ? 0 : x[i]; }, supplyCurrent: (s) => x[lin.n + vs.indexOf(s)] };
}

// ---------------------------------------------------------------------------
// SPICE netlist (the same circuit), and ngspice

/** The powered circuit as an ngspice netlist, with the node name of each net and the device ID of each element. */
export function spiceNetlist(L: Layout, netNames: string[], title: string) {
  const used = new Set<string>();
  const spiceNames = new Map<number, string>();
  const nodeName = (net: number) => {
    if (L.grounds.has(net)) return "0";
    let s = spiceNames.get(net);
    if (!s) {
      s = uniqueName(`n_${netNames[net].replace(/[^A-Za-z0-9]+/g, "_").toLowerCase()}`, (x) => used.has(x), "_");
      used.add(s);
      spiceNames.set(net, s);
    }
    return s;
  };
  // Unique case-insensitive SPICE device IDs so names like "Rail-A" and "Rail_A" never collide in ngspice.
  const usedElemIds = new Set<string>();
  const idOf = new Map<Elem, string>();
  for (const e of L.active) {
    const id = uniqueName(e.name.replace(/[^A-Za-z0-9_]/g, "_") || "el", (x) => usedElemIds.has(`${e.kind}_${x}`.toLowerCase()), "_");
    usedElemIds.add(`${e.kind}_${id}`.toLowerCase());
    idOf.set(e, id);
  }
  const fmt = (v: number) => Number(v.toPrecision(10)).toString();
  const lines = [`* ${title.replace(/[\r\n]+/g, " ")}: DC operating point (ink-electronics simulate)`];
  const models: string[] = [];
  for (const e of L.active) {
    const id = idOf.get(e)!;
    if (e.kind === "R") lines.push(`R_${id} ${nodeName(e.a)} ${nodeName(e.b)} ${fmt(e.ohms)}`);
    else if (e.kind === "V") {
      // Unique internal source node per source so two sources sharing a positive net keep independent series resistors.
      lines.push(`V_${id} vsrc_${id} ${nodeName(e.n)} DC ${fmt(e.volts)}`, `R_${id}_int vsrc_${id} ${nodeName(e.p)} ${fmt(SUPPLY_OHMS)}`);
    } else if (e.kind === "D") {
      lines.push(`D_${id} ${nodeName(e.a)} ${nodeName(e.k)} DM_${id}`);
      models.push(`.MODEL DM_${id} D(IS=${fmt(e.m.is)} N=${fmt(e.m.n)} RS=${fmt(e.m.rs)})`);
    } else if (e.kind === "M") {
      lines.push(`M_${id} ${nodeName(e.d)} ${nodeName(e.g)} ${nodeName(e.s)} ${nodeName(e.s)} MM_${id}`);
      // IS=0 disables ngspice's implicit bulk-drain diode so it does not double-count the explicit body diode D_<id>_body.
      models.push(`.MODEL MM_${id} ${e.type === "n" ? "NMOS" : "PMOS"}(LEVEL=1 VTO=${fmt(e.vto)} KP=${fmt(e.kp)} IS=0)`);
    } else {
      lines.push(`Q_${id} ${nodeName(e.c)} ${nodeName(e.b)} ${nodeName(e.e)} QM_${id}`);
      models.push(`.MODEL QM_${id} ${e.type.toUpperCase()}(IS=${fmt(e.is)} BF=${fmt(e.bf)} BR=${fmt(e.br)})`);
    }
  }
  const spice = [...lines, ...models, `.OPTIONS GMIN=${GMIN}`, ".OP", ".END", ""].join("\n");
  return { spice, nodeName, idOf };
}

/** Solve a netlist in ngspice: node voltages by lowercased node name, and each V source's current. */
export async function runNgspice(spice: string): Promise<{ v: Map<string, number>; i: Map<string, number> }> {
  let engine: { simulate(s: string): Promise<{ simulationResultCircuitJson: El[] }> };
  try {
    refuseOffline("ngspice, which is downloaded (--engine dc-mna needs no network),");
    const mod: any = await import("@tscircuit/ngspice-spice-engine");
    engine = await mod.default();
  } catch (e) {
    throw new Error(`ngspice is not available: ${(e as Error).message}`);
  }
  let out: El[];
  try {
    out = (await engine.simulate(spice)).simulationResultCircuitJson;
  } catch (e) {
    throw new Error(`ngspice could not be loaded or run (it is downloaded from a CDN at first use): ${(e as Error).message}`);
  }
  const v = new Map<string, number>(), i = new Map<string, number>();
  for (const r of out) {
    const name = String(r.name ?? "").toLowerCase();
    if (r.type === "simulation_dc_operating_point_voltage") v.set(name, r.voltage);
    if (r.type === "simulation_dc_operating_point_current") i.set(name, r.current);
  }
  if (!v.size) throw new Error("ngspice returned no operating point");
  return { v, i };
}
