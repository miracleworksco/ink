import type { BoardMeta } from "./catalog.ts";
import { atVoltage, isFuse, protectionDevices, provenDiode, supplyOrder, type ActuatorSpec, type FeedFuse, type HardwareContract, type LoadSwitch, type OvercurrentProtection, type PowerRail, type PowerRailLoad, type SupplyMode } from "./schema.ts";
import { conductorTempC, DEFAULT_MAX_DROP_PCT, rateWire, wireOhms } from "./wire.ts";

const LOGIC_RAIL = /(?:^|_)(?:3V3|V3V3|V3_3|VCC|VDD|VIO|LOGIC)(?:_|$)/i;
const MOTOR_RAIL = /(?:^|_)(?:VMOT|V_MOTOR|VM|MOTOR|PWR|VIN|VBAT|VSYS)(?:_|$)/i;

/** The rails something could be on: the one it names, else every one of its voltage. A name like VCC says nothing. */
export function railsFor(rails: PowerRail[], volts: number, named?: string) {
  return rails.filter(r => named === undefined ? atVoltage(r, volts) : r.name === named);
}

/** Whether a rail's supply takes current back. A series diode passes none, and nothing else says so but the contract. */
export function supplyMode(r: PowerRail): SupplyMode | "unspecified" {
  const diode = r.reversePolarity?.kind;
  return diode === "schottky" || diode === "ideal-diode" ? "blocking" : r.supplyMode ?? "unspecified";
}

/** A winding rating cannot identify a driver bus. Keep legacy direct-drive
 * steppers on a single, independently identified motor supply only. */
export function needsSupplyRail(contract: HardwareContract, a: ActuatorSpec, board?: BoardMeta) {
  if (a.supplyRail) return false;
  if (a.supplyCurrentMa !== undefined) return true;
  // Voltage windows are checked against the named rail only, so a declared window needs one.
  if ([a.driverMinVoltageV, a.driverMaxVoltageV, a.motorMinVoltageV, a.motorMaxVoltageV].some(v => v !== undefined)) return true;
  if (a.kind !== "stepper") return false;
  if (a.driverMaxCurrentMa !== undefined || a.currentLimitMa !== undefined) return true;
  const rails = contract.rails.filter(r => r.voltageV !== 0);
  const rail = railsFor(rails, a.ratedVoltageV)[0];
  if (!rail || rails.length !== 1 || LOGIC_RAIL.test(rail.name)) return true;
  if (rail.voltageV <= (board?.logicVoltageV ?? contract.board.logicVoltageV) + 0.15) return true;
  if (contract.signals.some(s => Math.abs(s.railVoltageV - rail.voltageV) <= 0.15)) return true;
  return !MOTOR_RAIL.test(rail.name) && !contract.actuators.some(other =>
    other.kind === "dc-motor" && (other.supplyRail === rail.name || Math.abs(other.ratedVoltageV - rail.voltageV) <= 0.15));
}

/** `unknown`: the loads in it, or it itself, that nobody says the draw of, or the rail of, so `ma` is the least. `unknownPeak`: as of `peakMa`.
 * `unplacedMa`: what it draws from one of several rails. */
interface Load { name: string; ma: number; peakMa: number; unknown?: string[]; unknownPeak?: boolean; unplacedMa?: number }

// Discard binary arithmetic noise at rating boundaries, never round to display precision.
/** Without what adding decimals leaves over. */
export const total = (value: number) => Number(value.toPrecision(15));

/** An undeclared LDO's package: a SOT-223 on its own pad, about 90 °C/W junction to ambient. */
export const LDO_SOT223_C_PER_W = 90;
/** Without a rating, heat past this warns: 45 °C of rise in that package. An AMS1117 taking 5 V
 *  to 3.3 V at 0.8 A is 1.36 W, a 122 °C rise, past 125 °C at a 25 °C ambient; it passed silently
 *  under the 1.5 W this once was. */
export const LDO_UNDECLARED_WARN_W = 0.5;

/** Screening thresholds only. A board-specific thermal rating supersedes both. */
function ldoHeat(inputV: number, outputV: number, ma: number, maxPowerW?: number) {
  const watts = total(Math.abs(inputV - outputV) * ma / 1000);
  const limitW = maxPowerW ?? 3;
  const severity = watts > limitW ? "error" : maxPowerW === undefined && watts > LDO_UNDECLARED_WARN_W ? "warning" : undefined;
  return { inputV, watts, limitW, declared: maxPowerW !== undefined, severity } as const;
}

export type LdoHeat = ReturnType<typeof ldoHeat>;

/** Gate-to-source voltages of a switch, positive toward conduction, and the
 * largest magnitude across its gate oxide. A driver states its on-state drive.
 * Direct MCU drive swings the gate between ground and logic. Conducting, the
 * source sits at the supply terminal: ground for low-side, the rail for
 * high-side. Off, a source on the load side follows the load to its far end. */
function gateVoltages(sw: LoadSwitch, railV: number, logicV: number) {
  if (sw.gateDriveV !== "mcu") return { onV: sw.gateDriveV, peakV: sw.gateDriveV };
  if (!sw.topology) return { onV: logicV, peakV: logicV };
  const sign = sw.channel === "p-ch" ? -1 : 1;
  const [supply, far] = sw.topology === "high-side" ? [railV, 0] : [0, railV];
  // An N-channel source is the more negative terminal, a P-channel source the more positive.
  const pinned = sign * (supply - far) < 0;
  const [onGate, offGate] = sign > 0 ? [logicV, 0] : [0, logicV];
  const onV = total(sign * (onGate - supply)), offV = total(sign * (offGate - (pinned ? supply : far)));
  // A load-side source reaches either end only when the switch fully conducts or
  // blocks. Otherwise it follows the gate within a threshold, below vgsOnV <= vgsMaxV.
  const peakV = pinned ? Math.max(Math.abs(onV), Math.abs(offV)) : Math.max(onV, -offV, 0);
  // A forward-biased follower without enough drive may settle between the
  // endpoints. Its actual Vgs depends on the load and transfer curve.
  if (!pinned && sign * (onGate - far) > 0 && peakV < sw.vgsOnV) return { onV, offV, peakV: undefined };
  return { onV, offV, peakV };
}

// At turn-off the diode carries this winding's current, even on a shared supply.
function flybackRating(load: PowerRailLoad, railV: number, rail: string) {
  if (!load.inductive) return;
  const d = load.flyback;
  if (!d) return "missing";
  if (d === "integrated") return d;
  // The board decides, through the diode extraction bound and stamped. A declaration alone, or a
  // board diode typed or edited by hand, is a claim to verify; one saying reversed is still believed.
  const proven = provenDiode(rail, load);
  const board = proven?.cathode;
  const { diode: _claimed, ...declared } = d;
  const reversed = board === "negative" || (board === undefined && (d.cathode === "negative" || d.diode?.cathode === "negative"));
  return {
    ...declared, ...(proven ? { diode: proven } : {}),
    underVoltage: d.reverseVoltageV < railV, underCurrent: d.forwardCurrentMa < load.currentMa,
    reversed,
    /** The declaration contradicts a board diode that is correctly placed. */
    misdeclared: board === "positive" && d.cathode === "negative",
    unverified: board === undefined && !reversed,
    /** A board diode written into the contract that extraction did not bind (no stamp, or one its facts no longer match). */
    ...(d.diode && !proven ? { unbound: d.diode.ref } : {}),
  };
}

function inputBlocker(rail: PowerRail, ma: number) {
  const d = rail.reversePolarity;
  if (!d) return;
  const volts = Math.abs(rail.voltageV), amps = ma / 1000;
  const watts = total(d.kind === "schottky" ? d.forwardVoltageV * amps : amps ** 2 * d.rdsOnOhms);
  const gateV = d.kind === "p-fet" ? Math.min(volts, d.gateClampV ?? volts) : undefined;
  return {
    ...d, volts, watts, gateV, underVoltage: d.reverseVoltageV < volts, underCurrent: d.maxCurrentMa < ma,
    gateOverstress: gateV !== undefined && d.kind === "p-fet" && d.vgsMaxV < gateV, overheated: watts > d.maxPowerW,
  };
}

/** A device on the path, and where a fuse of the wiring: its pins, and all the current through it. */
type Device = OvercurrentProtection & { name?: string; ma?: number; unnamed?: string[] };

/** A fuse of the wiring as a device, where its maker's numbers are all known. */
function deviceOf(f: FeedFuse): Device | undefined {
  if (f.holdMa === undefined || f.tripMa === undefined || f.voltageRatingV === undefined) return undefined;
  return { kind: "fuse", holdMa: f.holdMa, tripMa: f.tripMa, voltageRatingV: f.voltageRatingV, name: f.fuse, ...(f.currentMa !== undefined && { ma: f.currentMa }), unnamed: f.unnamed };
}

/** A load's way through a wire, with the devices that open it: ahead of the wire, or of the supply where the wire is a return. */
interface Pass { rail: string; load: PowerRailLoad; ahead: Device[]; ma?: number; unnamed?: string[] }

/** What bounds the current in a wire for ever, as `ink check` has it: devices in a row let the least of their trips through,
 * and devices side by side the sum of theirs. Undefined where a load on the wire has none, or one nobody named may have none. */
function protectorOf(passes: Pass[]) {
  type On = PowerRailLoad | string;
  const devices = new Map<unknown, { device: Device; on: Set<On> }>();
  const unnamed = new Set(passes.flatMap(p => p.unnamed ?? []));
  for (const p of passes) for (const d of p.ahead) {
    const at = devices.get(d.name ?? d) ?? { device: d, on: new Set((d.unnamed ?? []).filter(u => unnamed.has(u))) };
    devices.set(d.name ?? d, { ...at, on: at.on.add(p.load) });
  }
  // From the branches to the mains: a device takes the place of those after it where it lets less through than they do together.
  let groups = [...passes.map(p => p.load), ...unnamed].map(l => ({ on: new Set<On>([l]), tripMa: Infinity, devices: [] as Device[] }));
  for (const { device, on } of [...devices.values()].sort((a, b) => a.on.size - b.on.size)) {
    const after = groups.filter(g => [...g.on].some(l => on.has(l)));
    if (!after.every(g => [...g.on].every(l => on.has(l))) || after.reduce((sum, g) => sum + g.tripMa, 0) <= device.tripMa) continue;
    groups = [...groups.filter(g => !after.includes(g)), { on, tripMa: device.tripMa, devices: [device] }];
  }
  const open = groups.filter(g => g.tripMa === Infinity).flatMap(g => [...g.on]);
  return {
    protector: open.length ? undefined : { tripMa: total(groups.reduce((sum, g) => sum + g.tripMa, 0)), devices: groups.flatMap(g => g.devices) },
    /** Where every load that is named has a device. */
    unknown: open.every(l => typeof l === "string") ? open as string[] : [],
  };
}

/** Every load's way through each wire of the wiring, over all rails: a return is often shared between them. And the most
 * each fuse carries: each load is solved with what has to be switched for it. */
function wirePasses(rails: PowerRail[]) {
  const wires = new Map<string, Pass[]>(), fuseMa = new Map<string, number>();
  for (const rail of rails) for (const load of rail.loads ?? []) {
    if (!load.feed) continue;
    const ahead: Device[] = [...protectionDevices(rail.protection), ...protectionDevices(load.protection)];
    const { supply, return: back } = load.feed;
    // All a load returns goes through every fuse of its return, whichever side of a wire that fuse is on.
    for (const step of [...supply, ...back.filter(isFuse), ...back.filter((s) => !isFuse(s))]) {
      if (isFuse(step)) {
        const d = deviceOf(step);
        if (d) ahead.push(d);
        if (step.currentMa !== undefined) fuseMa.set(step.fuse, Math.max(step.currentMa, fuseMa.get(step.fuse) ?? 0));
        continue;
      }
      const passes = wires.get(step.wire) ?? [];
      if (!passes.some(p => p.load === load)) passes.push({ rail: rail.name, load, ahead: [...ahead], ma: step.currentMa, unnamed: step.unnamed });
      wires.set(step.wire, passes);
    }
  }
  return { wires, fuseMa };
}

/** A load's wiring: each wire against all it carries and what bounds that, since any fault above it is
 * cleared, and the drop over all of them, there and back. What opens the supply opens its return too. */
function feedRating(load: PowerRailLoad, passes: Map<string, Pass[]>, railV: number) {
  const feed = load.feed!, wires = [];
  let dropV: number | undefined = 0;
  const unknownFuses: string[] = [];
  for (const step of [...feed.supply, ...feed.return]) {
    if (isFuse(step)) {
      if (!deviceOf(step)) unknownFuses.push(step.fuse);
      continue;
    }
    const rating = rateWire(step), on = passes.get(step.wire)!;
    // The state that loads it most, as for a fuse.
    const ma = on.some(p => p.ma === undefined) ? undefined : Math.max(...on.map(p => p.ma!));
    const { protector, unknown } = protectorOf(on);
    const tempC = rating && step.currentMa !== undefined ? conductorTempC(rating, step.currentMa) : undefined;
    const own = tempC === undefined ? undefined : step.currentMa! / 1000 * wireOhms(step, tempC);
    dropV = dropV === undefined || own === undefined ? undefined : dropV + own;
    wires.push({
      ...step, load: on.map(p => p.load.name).join(", "), firstOn: on[0].rail, rating, ma, protector, unknown,
      overloaded: rating !== undefined && ma !== undefined && ma > rating.ampacityMa,
      overTrip: rating !== undefined && protector !== undefined && protector.tripMa > rating.ampacityMa,
    });
  }
  const exactPct = dropV === undefined ? undefined : total(dropV / railV * 100);
  const maxDropPct = load.maxDropPct ?? DEFAULT_MAX_DROP_PCT;
  const drop = {
    load: load.name, ma: load.currentMa, dropV: dropV === undefined ? undefined : total(dropV), maxDropPct,
    // Compare exact values; the rounded one is for reading.
    dropPct: exactPct === undefined ? undefined : Number(exactPct.toPrecision(4)), overDrop: exactPct !== undefined && exactPct > maxDropPct,
    lengthMm: total(wires.reduce((sum, w) => sum + w.lengthMm, 0)),
  };
  return { wires, drop, unknownFuses };
}

export type WireCheck = ReturnType<typeof feedRating>["wires"][number];
export type DropCheck = ReturnType<typeof feedRating>["drop"];

/** A rail device sees the complete input budget. A branch device sees only its own load. */
function stageRatings(rail: PowerRail, continuousMa: number, sourceMa: number | undefined, logicV: number, { wires: passes, fuseMa }: ReturnType<typeof wirePasses>) {
  const shared = protectionDevices(rail.protection);
  function chain(devices: Device[], loadMa: number, load?: string) {
    return devices.map((p, i) => {
      const ma = p.ma ?? loadMa;
      // At branch trip, the branch current replaces its normal draw. Only
      // devices on the shared rail and the source also carry the other loads.
      const otherMa = Math.max(0, total(continuousMa - ma));
      const railTripMa = otherMa ? total(p.tripMa + otherMa) : p.tripMa;
      const local = devices.slice(0, i).find(u => u.holdMa < p.tripMa);
      const upstream = local ?? (load === undefined ? undefined : shared.find(u => u.holdMa < railTripMa));
      return {
        ...p, load, ma, upstream, upstreamOtherMa: local ? 0 : otherMa,
        sourceOtherMa: sourceMa !== undefined && p.tripMa <= sourceMa ? otherMa : 0,
        undersized: ma > p.holdMa,
        overAmpacity: p.ampacityMa !== undefined && p.tripMa > p.ampacityMa,
        /** Nothing states what the path it protects can carry. Set on a path's first device. */
        ampacityUnknown: false,
        overSource: sourceMa !== undefined && railTripMa > sourceMa,
        underVoltage: Math.abs(rail.voltageV) > p.voltageRatingV,
      };
    });
  }
  const railV = Math.abs(rail.voltageV);
  // A rail device's ampacity covers every branch after it. A run checks the devices ahead of it.
  const sharedRated = shared.some(p => p.ampacityMa !== undefined);
  const protections = chain(shared, continuousMa);
  if (protections.length && !sharedRated && !rail.loads?.some(l => l.feed)) protections[0].ampacityUnknown = true;
  // Loads share wires and fuses: each is judged once, on all it carries.
  const wires = new Map<string, WireCheck>(), fuses = new Set<string>();
  const drops: DropCheck[] = [], unknownFuses = new Set<string>();
  const switches = [];
  for (const load of rail.loads ?? []) {
    const own = protectionDevices(load.protection);
    const wired = [...load.feed?.supply ?? [], ...load.feed?.return ?? []].filter(isFuse).filter(f => !fuses.has(f.fuse));
    for (const f of wired) fuses.add(f.fuse);
    const branch: Device[] = [...own, ...wired.flatMap(f => deviceOf({ ...f, currentMa: fuseMa.get(f.fuse) }) ?? [])];
    const stages = chain(branch, load.currentMa, load.name);
    if (stages.length && !sharedRated && !branch.some(p => p.ampacityMa !== undefined) && !load.feed) stages[0].ampacityUnknown = true;
    protections.push(...stages);
    if (load.feed) {
      const rated = feedRating(load, passes, railV);
      for (const w of rated.wires) wires.set(w.wire, w);
      for (const f of rated.unknownFuses) unknownFuses.add(f);
      drops.push(rated.drop);
    }
    const sw = load.switch;
    if (!sw) continue;
    const { onV, offV, peakV } = gateVoltages(sw, rail.voltageV, logicV);
    // At insufficient drive this is only the loss at the specified full enhancement.
    const watts = total((load.currentMa / 1000) ** 2 * sw.rdsOnOhms);
    const targetV = load.inductive ? total(1.25 * railV) : railV;
    const vds = sw.vdsMaxV === undefined ? undefined : {
      maxV: sw.vdsMaxV, targetV, belowRail: sw.vdsMaxV < railV, lowMargin: sw.vdsMaxV >= railV && sw.vdsMaxV < targetV,
    };
    switches.push({ ...sw, load: load.name, ma: load.currentMa, driveV: onV, offV, peakV, watts,
      vds, flyback: flybackRating(load, railV, rail.name),
      underDriven: onV < sw.vgsOnV, overheated: watts > sw.maxPowerW,
      overStressed: sw.vgsMaxV !== undefined && peakV !== undefined && peakV > sw.vgsMaxV,
      // Full enhancement when off is certain conduction, any forward bias depends on the threshold.
      stuckOn: offV !== undefined && offV >= sw.vgsOnV, leaky: offV !== undefined && offV > 0 && offV < sw.vgsOnV });
  }
  return { protections, wires: [...wires.values()], drops, unknownFuses: [...unknownFuses], switches, blocker: inputBlocker(rail, continuousMa) };
}

/** The rails that carry power, and the board's own logic rail where only an isolated one has its voltage, or its 3.3 V
 * regulator's where none does: an isolated rail does not feed the board. */
export function suppliedRails(contract: HardwareContract, board?: BoardMeta): PowerRail[] {
  const rails = contract.rails.filter(r => r.voltageV !== 0);
  const own = (volts: number, always: boolean) => {
    const same = railsFor(rails, volts);
    if (same.length ? same.some(r => !r.isolated) : !always) return;
    // A declared rail may already have the name, at another voltage or isolated; never merge the two.
    const name = Number.isInteger(volts) ? `${volts}V` : String(volts).replace(".", "V");
    rails.push({ name: rails.some(r => r.name === name) ? `${name} (onboard)` : name, voltageV: volts });
  };
  if (board?.onboard3v3BudgetMa !== undefined) own(3.3, true);
  own(board?.logicVoltageV ?? contract.board.logicVoltageV, false);
  return rails;
}

/** Keep stall peaks separate from sustained demand at every conversion stage. */
export function railBudgets(contract: HardwareContract, board?: BoardMeta) {
  const onboard = board?.onboard3v3BudgetMa, rails = suppliedRails(contract, board);
  const loads = new Map(rails.map(r => [r.name, [] as Load[]]));
  function add(rail: string | undefined, name: string, ma: number, peakMa = ma, unknown: string[] = [], unknownPeak = false) {
    if (rail && (peakMa > 0 || unknown.length)) loads.get(rail)?.push({ name, ma, peakMa, ...(unknown.length && { unknown }), ...((unknown.length || unknownPeak) && { unknownPeak: true }) });
  }
  /** What could be on any of several rails, and which. */
  const unplaced = new Map<string, { name: string; rails: string[]; ma?: number }>();
  function place(on: PowerRail[], name: string, ma: number | undefined, peakMa?: number, unknownPeak?: boolean, rated = false) {
    // A signal and a motor may share a name.
    if (unplaced.has(name)) name = `${name} (${rated ? "motor" : "signal"})`;
    if (on.length < 2) return add(on[0]?.name, name, ma ?? 0, peakMa, ma === undefined ? [name] : [], unknownPeak);
    unplaced.set(name, { name, rails: on.map(r => r.name), ma });
    for (const r of on) loads.get(r.name)!.push({ name, ma: 0, peakMa: 0, unknown: [name], unknownPeak: true, unplacedMa: ma });
  }
  for (const r of rails) {
    for (const l of r.loads ?? []) add(r.name, l.name, l.currentMa);
  }
  for (const s of contract.signals) {
    if (s.maxCurrentMa) place(railsFor(rails, s.railVoltageV, s.supplyRail), s.name, s.maxCurrentMa);
  }
  for (const a of contract.actuators) {
    if (a.kind === "stepper" && needsSupplyRail(contract, a, board)) continue;
    const on = railsFor(rails, a.ratedVoltageV, a.supplyRail), rail = on[0];
    if (!rail) continue;
    // A chopper's phase current cannot be transferred to a different bus voltage.
    const direct = Math.abs(rail.voltageV - a.ratedVoltageV) <= 0.15;
    const ma = a.supplyCurrentMa ?? (direct ? a.continuousCurrentMa : undefined);
    const stall = direct ? a.stallCurrentMa : undefined;
    // A stepper's driver holds its current at a stall too.
    place(on, a.name, ma, Math.max(ma ?? 0, stall ?? 0), stall === undefined && a.kind !== "stepper", true);
  }

  const sums = new Map<string, { continuousMa: number; peakStallMa: number }>();
  const volts = new Map(rails.map(r => [r.name, r.voltageV]));
  for (const r of supplyOrder(rails)) {
    const entries = loads.get(r.name)!;
    const continuousMa = entries.reduce((sum, e) => sum + e.ma, 0);
    const peakStallMa = entries.reduce((sum, e) => sum + e.peakMa, 0);
    sums.set(r.name, { continuousMa: total(continuousMa), peakStallMa: total(peakStallMa) });
    const reg = r.regulator;
    if (!reg) continue;
    const factor = reg.kind === "ldo" ? 1 : Math.abs(r.voltageV / volts.get(reg.inputRail)!) / reg.efficiency;
    add(reg.inputRail, `${r.name} via ${reg.kind}`, continuousMa * factor, peakStallMa * factor, entries.flatMap(e => e.unknown ?? []), entries.some(e => e.unknownPeak));
  }

  const passes = wirePasses(rails);
  return rails.map(r => {
    const { continuousMa, peakStallMa } = sums.get(r.name)!;
    const heat = r.regulator?.kind === "ldo" && loads.get(r.name)!.length
      ? ldoHeat(volts.get(r.regulator.inputRail)!, r.voltageV, continuousMa, r.maxPowerW) : undefined;
    const isOnboard3v3 = onboard !== undefined && r.maxCurrentMa === undefined && !r.regulator && !r.external && !r.isolated && Math.abs(r.voltageV - 3.3) <= 0.15;
    const budgetMa = r.maxCurrentMa ?? (isOnboard3v3 ? onboard : undefined);
    const minHeadroomPct = r.minHeadroomPct ?? 15;
    const overloaded = budgetMa !== undefined && continuousMa > budgetMa;
    const lowHeadroom = budgetMa !== undefined && !overloaded && continuousMa > total(budgetMa * (100 - minHeadroomPct) / 100);
    const stallOver = budgetMa !== undefined && !overloaded && peakStallMa > budgetMa;
    const unknown = [...new Set(loads.get(r.name)!.flatMap(e => e.unknown ?? []))];
    const blocks = r.reversePolarity !== undefined, opens = protectionDevices(r.protection).length > 0;
    return {
      name: r.name, voltageV: r.voltageV, budgetMa, isOnboard3v3, continuousMa, peakStallMa, heat,
      ...stageRatings(r, continuousMa, budgetMa, board?.logicVoltageV ?? contract.board.logicVoltageV, passes),
      /** What is held only to the loads that say their draw, where one does not. */
      unchecked: !unknown.length ? [] : [...(budgetMa === undefined ? [] : [`${budgetMa} mA limit`]), ...(heat ? ["LDO heat"] : []), ...(blocks ? ["reverse-polarity part"] : []), ...(opens ? ["protection"] : [])],
      minHeadroomPct, overloaded, lowHeadroom, stallOver, entries: loads.get(r.name)!,
      unknown, unplaced: unknown.filter(n => unplaced.has(n)).map(n => unplaced.get(n)!), unknownPeak: loads.get(r.name)!.some(e => e.unknownPeak),
      utilizationPct: !loads.get(r.name)!.length || budgetMa === undefined ? undefined : Math.round(continuousMa / budgetMa * 1000) / 10,
      supplyMode: isOnboard3v3 && supplyMode(r) === "unspecified" ? "onboard-ldo" : supplyMode(r),
    };
  });
}
