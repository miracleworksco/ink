// Flyback diode polarity from the board itself. A declared "positive" is a
// claim. Only a diode on the board, bound to its winding's nets, proves it.

import { flybackDiodeStamp, type BoardDiode, type PowerRail, type PowerRailLoad } from "../schema.ts";
import { ftype, isBjt, isMosfet, type El, type NPort, type Netlist, type RailKind } from "./netlist.ts";

const DIODE_FOOTPRINT = /(?:^|[^a-z])(?:sod|sma|smb|smc|do-?41|do-?214|melf|minimelf)/i;
const isDiodeLike = (c: El) => ftype(c) === "simple_diode"
  || (ftype(c) !== "simple_led" && /^D\d+$/i.test(String(c.name ?? "")) && DIODE_FOOTPRINT.test(String(c.footprint ?? "")));

/** The port that is unambiguously the anode or cathode, by name first and then by hint. */
function terminal(nl: Netlist, c: El, names: string[]): NPort | undefined {
  const ports = nl.ports(c);
  const named = ports.filter(p => names.includes(p.name.toLowerCase()));
  if (named.length) return named.length === 1 ? named[0] : undefined;
  const hinted = ports.filter(p => p.hints.some(h => names.includes(h.toLowerCase())));
  return hinted.length === 1 ? hinted[0] : undefined;
}

interface Candidate {
  diode: string;
  /** The switched node: the winding terminal the switch moves. */
  switched: number;
  /** Refdes of the transistors that switch it. */
  switches: string[];
  /** Undefined when the part's pins do not say which is the cathode. */
  evidence?: BoardDiode;
}

/** Diodes across a winding on this rail: one end on the rail (low-side) or
 * ground (high-side), the other on a node a transistor connects to the other
 * supply terminal. Energized, the switched node sits at the far terminal. */
function candidates(nl: Netlist, kind: Map<number, RailKind>, railNets: Set<number>, railV: number, topology?: "low-side" | "high-side"): Candidate[] {
  const grounds = new Set([...kind].filter(([, k]) => k === "ground").map(([n]) => n));
  const out: Candidate[] = [];
  for (const c of nl.comps) {
    if (!isDiodeLike(c)) continue;
    const ports = nl.ports(c);
    if (ports.length !== 2) continue;
    const nets = ports.map(p => nl.net(p));
    for (const [fixedEnd, side] of [[railNets, "low-side"], [grounds, "high-side"]] as const) {
      if (topology && topology !== side) continue;
      const i = nets.findIndex(n => fixedEnd.has(n));
      if (i < 0) continue;
      const fixed = nets[i], switched = nets[1 - i];
      if (switched < 0 || kind.has(switched)) continue;
      // The switch closes the circuit to the winding's other supply terminal.
      const back = side === "low-side" ? grounds : railNets;
      const switches = [...new Set(nl.netPorts[switched]
        .filter(p => (isMosfet(p.comp) || isBjt(p.comp)) && !isControl(p)
          && nl.ports(p.comp).some(q => q !== p && !isControl(q) && back.has(nl.net(q))))
        .map(p => p.compName))];
      if (!switches.length) continue;
      const anode = terminal(nl, c, ["anode", "a"]), cathode = terminal(nl, c, ["cathode", "k"]);
      const name = String(c.name ?? c.source_component_id);
      const cand: Candidate = { diode: name, switched, switches };
      if (anode && cathode && anode !== cathode) {
        // Energized: a low-side winding has the rail on its fixed end and ~0 V
        // on the switch; a high-side one the reverse. The band goes on the higher.
        const fixedV = side === "low-side" ? railV : 0, switchedV = side === "low-side" ? 0 : railV;
        const positive = fixedV > switchedV ? fixed : switched;
        cand.evidence = {
          ref: name, anodeNet: nl.label(nl.net(anode)), cathodeNet: nl.label(nl.net(cathode)),
          cathode: nl.net(cathode) === positive ? "positive" : "negative",
        };
      }
      out.push(cand);
    }
  }
  return out;
}

/** A gate or base only steers a switch. The switched node is on its drain, source, collector or emitter. */
const CONTROL = new Set(["gate", "g", "base", "b"]);
const isControl = (p: NPort) => [p.name, ...p.hints].some(h => CONTROL.has(h.toLowerCase()));

/** Every node a transistor switches on this rail, diode or not: the switch ties it to one
 * supply terminal and something else (a winding, a connector) to the other. */
function switchedNodes(nl: Netlist, kind: Map<number, RailKind>, railNets: Set<number>, topology?: "low-side" | "high-side") {
  const grounds = new Set([...kind].filter(([, k]) => k === "ground").map(([n]) => n));
  const out = new Set<number>();
  for (const [fixedEnd, side] of [[railNets, "low-side"], [grounds, "high-side"]] as const) {
    if (topology && topology !== side) continue;
    const back = side === "low-side" ? grounds : railNets;
    for (const c of nl.comps) {
      if (!isMosfet(c) && !isBjt(c)) continue;
      const pins = nl.ports(c).filter(p => !isControl(p));
      if (!pins.some(p => back.has(nl.net(p)))) continue;
      for (const p of pins) {
        const n = nl.net(p);
        if (n < 0 || kind.has(n)) continue;
        if (nl.netPorts[n].some(q => q.comp !== c && nl.ports(q.comp).some(r => r !== q && fixedEnd.has(nl.net(r))))) out.add(n);
      }
    }
  }
  return out;
}

const tokens = (name: string) => new Set(name.toUpperCase().split(/[^A-Z0-9_]+/).filter(Boolean));

/**
 * Bind each discrete flyback diode declared on a switched winding to the
 * board's diode across that winding, and record where its band really sits.
 * A load that names a diode or transistor on the board binds only to the
 * diodes across that part's winding. One that names none binds only when it
 * is its rail's only such load and the rail switches only one winding. A
 * load left unbound stays unverified: lint warns, and the sheet never shows
 * it green.
 */
export function bindFlybackDiodes(rails: PowerRail[], nl: Netlist, kind: Map<number, RailKind>, warnings: string[]) {
  const names = nl.allNetNames();
  const parts = new Set(nl.comps.filter(c => isDiodeLike(c) || isMosfet(c) || isBjt(c)).map(c => String(c.name ?? c.source_component_id).toUpperCase()));
  for (const rail of rails) {
    const loads = (rail.loads ?? []).filter((l): l is PowerRailLoad & { flyback: object } =>
      l.inductive === true && typeof l.flyback === "object");
    if (!loads.length || rail.voltageV === 0) continue;
    const want = rail.name.toUpperCase();
    const railNets = new Set([...kind].filter(([n, k]) => k === "power"
      && [nl.label(n), ...(names.get(n) ?? [])].some(s => s.toUpperCase() === want)).map(([n]) => n));
    for (const load of loads) {
      const all = candidates(nl, kind, railNets, rail.voltageV, load.switch?.topology);
      const words = tokens(load.name);
      const at = `rail ${rail.name} load ${load.name}`;
      // A named part is the winding's: no other diode on the rail stands in for its own.
      const naming = [...words].filter(w => parts.has(w));
      let mine: Candidate[];
      if (naming.length) {
        const named = new Set(all.filter(c => words.has(c.diode.toUpperCase()) || c.switches.some(s => words.has(s.toUpperCase())))
          .map(c => c.switched));
        // Every diode across a named winding counts, even one the name leaves out.
        mine = all.filter(c => named.has(c.switched));
        if (!mine.length) {
          warnings.push(`${at}: ${naming.join(", ")} ${naming.length > 1 ? "are" : "is"} named, but no diode across ${naming.length > 1 ? "their windings" : "its winding"} is recognised, so flyback polarity is unverified`);
          continue;
        }
      } else {
        // Unnamed, the load is the rail's one switched winding or nothing.
        const windings = switchedNodes(nl, kind, railNets, load.switch?.topology);
        if (loads.length > 1 || windings.size > 1) {
          warnings.push(`${at}: the rail switches ${loads.length > 1 ? `${loads.length} declared` : windings.size} windings and the load names none of their diodes or switches, so flyback polarity is unverified. Name the diode or switch in the load`);
          continue;
        }
        mine = all.filter(c => windings.has(c.switched));
      }
      const nodes = new Set(mine.map(c => c.switched));
      if (!mine.length) {
        warnings.push(`${at}: no board diode found across the winding, so flyback polarity is unverified`);
        continue;
      }
      if (nodes.size > 1) {
        warnings.push(`${at}: diodes ${mine.map(c => c.diode).join(", ")} span different windings, so flyback polarity is unverified. Name the diode or switch in the load`);
        continue;
      }
      const unlabeled = mine.find(c => !c.evidence);
      if (unlabeled) {
        warnings.push(`${at}: ${unlabeled.diode} spans the winding, but its pins do not say which is the cathode, so flyback polarity is unverified`);
        continue;
      }
      // Parallel diodes across one winding: any reversed one shorts the supply.
      const proof = mine.map(c => c.evidence!);
      const bound = proof.find(d => d.cathode === "negative") ?? proof[0];
      load.flyback.diode = { ...bound, stamp: flybackDiodeStamp(rail.name, load.name, bound) };
    }
  }
}
