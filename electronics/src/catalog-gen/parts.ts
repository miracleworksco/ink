// A part in its own frame: its kind's standard pads, its drawing from its package's dimensions and
// its pads alone (pieces of a field and a look, an LED's lens, a connector's mouth, its envelope), and
// the frame that places it on the board (its points, directions and fields; its pads as copper).

import { turnOf, warpFromPart, type El } from "../bridge.ts";
import { along, boxF, chamferRectG, circleG, gullWing, inter, moulded, mv, pin, roundedBox, rrectG, sectionG, sub, union, zBox, zPrism, zRound, type Piece, type Section } from "../part-sdf.ts";
import { clamp, LK, n, r6, vecs, type Box6, type Comp, type Pad, type V3 } from "./model.ts";

// ---------------------------------------------------------------- pads

const centred = (k: number, count: number, p: number) => (k - (count - 1) / 2) * p;
const tht = (x: number, y: number, d: number, hole: number, one = false): Pad => ({ x, y, w: d, h: d, round: !one, hole, one });
/** A shell's through-hole lugs: a pair at ±y at each x. */
const lugs = (xs: number[], y: number, d: number, hole: number) => xs.flatMap((x) => [tht(x, -y, d, hole), tht(x, y, d, hole)]);

/** Pins round four sides: pin 1 at the top of the -x side, counting counter-clockwise (JEDEC); off: pad centre past the body's edge. */
function quadPads(L: number, W: number, pins: number, p: number, len: number, wid: number, off: number): Pad[] {
  const m = pins / 4, out: Pad[] = [];
  for (let k = 0; k < m; k++) out.push({ x: -(L / 2 + off), y: -centred(k, m, p), w: len, h: wid, one: k === 0 });
  for (let k = 0; k < m; k++) out.push({ x: centred(k, m, p), y: -(W / 2 + off), w: wid, h: len });
  for (let k = 0; k < m; k++) out.push({ x: L / 2 + off, y: centred(k, m, p), w: len, h: wid });
  for (let k = 0; k < m; k++) out.push({ x: -centred(k, m, p), y: W / 2 + off, w: wid, h: len });
  return out;
}

/** Two rows on the part's -y and +y sides: pin 1 at -x on -y, counting counter-clockwise. */
function dualPads(pins: number, p: number, rowY: number, make: (x: number, y: number, one: boolean) => Pad): Pad[] {
  const m = pins / 2, out: Pad[] = [];
  for (let k = 0; k < m; k++) out.push(make(centred(k, m, p), -rowY, k === 0));
  for (let k = 0; k < m; k++) out.push(make(-centred(k, m, p), rowY, false));
  return out;
}

/** A connector's row of pads behind its body (its +x end). */
const rearRow = (count: number, p: number, x: number, w: number, h: number): Pad[] =>
  Array.from({ length: count }, (_, k) => ({ x, y: centred(k, count, p), w, h, one: k === 0 }));

/** A pad at each corner (±x, ±y), pin 1 at (-x, -y), counting counter-clockwise. */
const corners = (x: number, y: number, w: number, h: number): Pad[] =>
  [[-1, -1], [1, -1], [1, 1], [-1, 1]].map(([sx, sy], k) => ({ x: sx * x, y: sy * y, w, h, one: k === 0 }));

/** Each kind's standard footprint, in the part's own frame. */
export function standardPads(c: Omit<Comp, "pads">, pins: number, rows: number, p: number): Pad[] {
  const { L, W } = c;
  switch (c.kind) {
    case "usb-c": return [...rearRow(12, 0.5, L / 2 + 0.2, 1.1, 0.3), ...lugs([L / 2 - 1, L / 2 - 4.2], W / 2 - 0.1, 1.1, 0.65)];
    case "micro-usb": return [...rearRow(5, 0.65, L / 2 + 0.3, 1.35, 0.4), { x: -0.4, y: -(W / 2 + 0.35), w: 1.8, h: 1 }, { x: -0.4, y: W / 2 + 0.35, w: 1.8, h: 1 }];
    case "usb-a": return [...Array.from({ length: 4 }, (_, k) => tht(L / 2 - 3, centred(k, 4, 2.5), 1.5, 0.92, k === 0)), ...lugs([L / 2 - 7.7], W / 2 - 0.5, 3, 2.3)];
    case "usb-b": return [tht(L / 2 - 4.7, -1.25, 1.5, 0.92, true), tht(L / 2 - 4.7, 1.25, 1.5, 0.92), tht(L / 2 - 2.7, 1.25, 1.5, 0.92), tht(L / 2 - 2.7, -1.25, 1.5, 0.92), ...lugs([L / 2 - 11.8], W / 2, 3, 2.3)];
    case "hdmi": return [...rearRow(19, 0.5, L / 2 + 0.4, 1.3, 0.3), ...lugs([L / 2 - 2, L / 2 - 6.9], W / 2 - 0.25, 1.6, 1)];
    case "micro-hdmi": return [...rearRow(19, 0.4, L / 2 + 0.3, 1, 0.23), ...lugs([L / 2 - 1, -L / 2 + 2], W / 2 - 0.15, 1.2, 0.7)];
    case "rj45": return [...Array.from({ length: 8 }, (_, k) => tht(L / 2 - (k % 2 ? 5.78 : 4), -4.445 + k * 1.27, 1.5, 0.9, k === 0)), ...lugs([L / 2 - 10.5], W / 2 - 0.2, 2.4, 1.6)];
    case "barrel-jack": return [tht(L / 2 - 0.7, 0, 2.4, 1.2, true), tht(L / 2 - 6.7, 0, 2.4, 1.2), tht(L / 2 - 3.7, W / 2 - 0.3, 2.4, 1.2)];
    case "qfn": return [...quadPads(L, W, pins, p, 0.75, 0.55 * p, -0.175), { x: 0, y: 0, w: 0.6 * L, h: 0.6 * W }];
    case "qfp": return quadPads(L, W, pins, p, 1.5, 0.55 * p, 0.75);
    case "soic": return dualPads(pins, p, W / 2 + 0.8, (x, y, one) => ({ x, y, w: 0.6, h: 1.55, one }));
    case "dip": return dualPads(pins, p, 3.81, (x, y, one) => tht(x, y, 1.6, 0.8, one));
    case "sot23": {
      const pad = (x: number, y: number, one = false): Pad => ({ x, y, w: 0.6, h: 0.8, one });
      const lo = pins === 3 ? [pad(-0.95, -1.1, true), pad(0.95, -1.1)] : [pad(-0.95, -1.1, true), pad(0, -1.1), pad(0.95, -1.1)];
      const hi = pins === 3 ? [pad(0, 1.1)] : pins === 5 ? [pad(0.95, 1.1), pad(-0.95, 1.1)] : [pad(0.95, 1.1), pad(0, 1.1), pad(-0.95, 1.1)];
      return [...lo, ...hi];
    }
    case "rf-module": {
      // Castellations on both long sides and the -x end; the antenna end (+x) is clear.
      const ant = Math.min(6.3, 0.3 * L), side = Math.floor((L - ant - 2) / 1.27), end = Math.floor((W - 3) / 1.27);
      const xs = Array.from({ length: side }, (_, k) => -L / 2 + 1.5 + k * 1.27);
      return [...xs.map((x, k) => ({ x, y: -(W / 2 + 0.25), w: 0.9, h: 1.6, one: k === 0 })), ...Array.from({ length: end }, (_, k) => ({ x: -(L / 2 + 0.25), y: centred(k, end, 1.27), w: 1.6, h: 0.9 })),
        ...xs.map((x) => ({ x, y: W / 2 + 0.25, w: 0.9, h: 1.6 }))];
    }
    case "crystal": { const pw = 0.37 * L, ph = 0.4 * W; return corners(L / 2 - pw / 2 + 0.1, W / 2 - ph / 2 + 0.1, pw, ph); }
    case "button": return corners(L / 2 + 0.5, W / 2 - 1, 1.4, 1);
    case "side-button": return corners(L / 2 - 0.7, W / 2 + 0.4, 0.9, 0.9);
    case "header": {
      const out: Pad[] = [];
      for (let j = 0; j < rows; j++) for (let i = 0; i < pins; i++) out.push(tht(centred(i, pins, p), centred(j, rows, p), 1.7, 1, i === 0 && j === 0));
      return out;
    }
    case "passive": case "led": {
      if (c.passive === "electrolytic") return [{ x: -(0.32 * L + 0.4), y: 0, w: 0.36 * L, h: 0.25 * W, one: true }, { x: 0.32 * L + 0.4, y: 0, w: 0.36 * L, h: 0.25 * W, neg: true }];
      return [{ x: -(L / 2 + 0.025), y: 0, w: L / 2, h: 1.2 * W, one: true }, { x: L / 2 + 0.025, y: 0, w: L / 2, h: 1.2 * W, neg: c.passive === "diode" }];
    }
    case "bga": return [];
  }
}

// ---------------------------------------------------------------- drawing

/** How far a through-hole lead pokes out of the far face; a pin header's tail below the board. */
const TAIL = 1.2, HEADER_TAIL = 3;

/** Where a part mates, in its own frame: the mouth, which way out, a point of air inside it and one of its wall. */
interface Mouth { at: V3; out: V3; air?: V3; wall?: V3 }
interface Built { pieces: Piece[]; lens?: string; mouth?: Mouth; box: Box6 | null }

const pinsOf = (c: Comp) => c.pads.filter((p) => p.hole);
const plan = (c: Comp): [number, number, number, number] => [-c.L / 2, c.L / 2, -c.W / 2, c.W / 2];
/** Fields in tin, as one piece (none when there are none). */
const tin = (fs: string[]): Piece[] => (fs.length ? [{ field: union(...fs), look: LK.tin }] : []);

/** The part's envelope: its body's plan and its pads, from z0 to z1. */
function envelope(c: Comp, z0: number, z1: number, [x0, x1, y0, y1] = plan(c)): Box6 {
  for (const p of c.pads) {
    x0 = Math.min(x0, p.x - p.w / 2); x1 = Math.max(x1, p.x + p.w / 2);
    y0 = Math.min(y0, p.y - p.h / 2); y1 = Math.max(y1, p.y + p.h / 2);
  }
  return [x0, x1, y0, y1, z0, z1];
}
/** The envelope down to its leads' tails when it has any. */
const thtBox = (c: Comp, bt: number) => envelope(c, pinsOf(c).length ? -(bt + TAIL) : 0, c.H);

/** A gull-wing lead out of the body to each surface pad beyond it: shoulder at zTop, foot on the pad. */
function leads(c: Comp, zTop: number, th = 0.15, [x0, x1, y0, y1] = plan(c)): string[] {
  const out: string[] = [];
  for (const p of c.pads) {
    if (p.hole) continue;
    const ex = Math.max(x0 - p.x, p.x - x1), ey = Math.max(y0 - p.y, p.y - y1);
    if (Math.max(ex, ey) < 0.05) continue;
    const a: 0 | 1 = ex >= ey ? 0 : 1, b = 1 - a;
    const s: 1 | -1 = (a === 0 ? p.x : p.y) > 0 ? 1 : -1;
    const q = [p.x, p.y], len = a === 0 ? p.w : p.h, across = a === 0 ? p.h : p.w;
    const edge = a === 0 ? (s > 0 ? x1 : x0) : (s > 0 ? y1 : y0);
    const tip = q[a] + s * Math.min(0.3 * len, len / 2 - 0.05), inner = edge - s * 0.2;
    const lw = Math.min(0.75 * across, 0.6);
    const lo = [0, 0, 0], hi = [0, 0, zTop];
    lo[a] = Math.min(inner, tip); hi[a] = Math.max(inner, tip);
    lo[b] = q[b] - lw / 2; hi[b] = q[b] + lw / 2;
    out.push(gullWing(lo, hi, a, s, Math.min(th, zTop / 3)));
  }
  return out;
}

/** A through-hole lead in each plated pad, from below the far face up to top; one beyond the body is bridged to it at top. */
function legs(c: Comp, top: number, bt: number, [x0, x1, y0, y1] = plan(c)): string[] {
  return pinsOf(c).map((p) => {
    const s = Math.min(0.64, 0.6 * p.hole!);
    const post = pin([p.x - s / 2, p.y - s / 2, -(bt + TAIL)], [p.x + s / 2, p.y + s / 2, top]);
    const bx = clamp(p.x, x0, x1), by = clamp(p.y, y0, y1);
    if (bx === p.x && by === p.y) return post;
    return union(post, boxF([Math.min(p.x, bx) - s / 2, Math.min(p.y, by) - s / 2, top - 0.25], [Math.max(p.x, bx) + s / 2, Math.max(p.y, by) + s / 2, top]));
  });
}

/** A pin-1 dimple near pad 1 (or the -x, +y corner), cut into a top at z, and its darker floor. */
function dimple(c: Comp, top: number, inset: number): { cut: string; floor: Piece } {
  const one = c.pads.find((p) => p.one);
  const r = clamp(0.08 * Math.min(c.L, c.W), 0.12, 0.35), d = Math.min(0.05, 0.05 * c.H);
  const m = inset + r;
  const px = clamp(one ? one.x : -c.L, -c.L / 2 + m, c.L / 2 - m), py = clamp(one ? one.y : c.W, -c.W / 2 + m, c.W / 2 - m);
  return {
    cut: mv(`(cylinder-z ${n(r)} ${n(2 * d)})`, px, py, top),
    // Its top stands 2 microns proud of the dimple's floor, so the floor's paint is its.
    floor: { field: mv(`(cylinder-z ${n(0.98 * r)} ${n(d + 0.002)})`, px, py, top - 1.5 * d + 0.001), look: LK.dimple },
  };
}

/** Axis ax (less at) folded into one cell of a row p apart: its offset from the nearest line of the row. */
const cell = (ax: string, p: number, at: number) => {
  const u = at ? `(- ${ax} ${n(at)})` : ax;
  return `(- ${u} (* ${n(p)} (floor (+ (/ ${u} ${n(p)}) 0.5))))`;
};
/** count contacts p apart, w wide, across y, on a box: within w/2 of one of a row of lines, clipped by it. */
const contacts = (lo: number[], hi: number[], count: number, p: number, w: number) =>
  inter(boxF([lo[0], -(count * p) / 2, lo[2]], [hi[0], (count * p) / 2, hi[2]]), `(- (abs ${cell("y", p, count % 2 ? 0 : p / 2)}) ${n(w / 2)})`);

interface ShellOpts {
  section: Section; wall: number;
  tongue: { w: number; t: number; z: number };
  /** On the tongue's top (+1) or underside (-1): how many, how far apart, how wide. */
  rows: { face: 1 | -1; count: number; pitch: number; width: number }[];
  /** Where a point of air is inside the mouth. */
  airZ: number;
}

/**
 * A receptacle in a metal shell: a tube of its section, open at the mouth (-x) and closed behind
 * by its back wall, its tongue inside carrying the contacts.
 */
function shellConnector(c: Comp, bt: number, o: ShellOpts): Built {
  const { L, W, H } = c, t = o.wall, tg = o.tongue;
  const shell = sub(along(sectionG(o.section, W, H, 0), 0, 0, H / 2, -L / 2, L / 2), along(sectionG(o.section, W - 2 * t, H - 2 * t, t), 0, 0, H / 2, -L / 2 - 1, L / 2 - t));
  const x0 = -L / 2 + 0.6, x1 = L / 2 - t + 0.01;
  const tongue = boxF([x0, -tg.w / 2, tg.z - tg.t / 2], [x1, tg.w / 2, tg.z + tg.t / 2]);
  const golds = o.rows.map((r) => {
    const z = tg.z + (r.face * tg.t) / 2;
    return contacts([x0 + 0.3, 0, r.face > 0 ? z - 0.01 : z - 0.02], [x0 + 0.3 + Math.min(2.5, 0.4 * L), 0, r.face > 0 ? z + 0.02 : z + 0.01], r.count, r.pitch, r.width);
  });
  return {
    pieces: [{ field: union(shell, ...leads(c, Math.min(0.6, H / 3)), ...legs(c, 0.4, bt)), look: LK.tin }, { field: tongue, look: LK.epoxy }, { field: union(...golds), look: LK.gold }],
    mouth: { at: [-L / 2, 0, H / 2], out: [-1, 0, 0], air: [-L / 2 + 0.8, 0, o.airZ], wall: [-L / 2 + 0.8, 0, H - t / 2] },
    box: thtBox(c, bt),
  };
}

/** USB-B: a metal shell over its moulded insert, the square opening with its top corners cut, a tongue in it. */
function usbB(c: Comp, bt: number): Built {
  const { L, W, H } = c, t = 0.3, k = W / 12;
  const outer = along(chamferRectG(W, H, 1.6 * k, 0), 0, 0, H / 2, -L / 2, L / 2);
  const inside = (x0: number, x1: number) => along(chamferRectG(W - 2 * t, H - 2 * t, 1.4 * k, 0), 0, 0, H / 2, x0, x1);
  const ow = 8.45 * k, oh = 7.78 * k, depth = 0.75 * L;
  const opening = along(chamferRectG(ow, oh, 1.2 * k, 0), 0, 0, H / 2, -L / 2 - 1, -L / 2 + depth);
  const tw = 0.4 * W, tt = 0.3 * H;
  const tongue = boxF([-L / 2 + 2, -tw / 2, H / 2 - tt / 2], [-L / 2 + depth + 0.01, tw / 2, H / 2 + tt / 2]);
  const gold = [1, -1].map((f) => contacts([-L / 2 + 2.3, 0, H / 2 + (f * tt) / 2 - 0.01], [-L / 2 + 2.3 + 0.35 * depth, 0, H / 2 + (f * tt) / 2 + 0.01], 2, 2.5 * k, 1 * k));
  return {
    pieces: [{ field: union(sub(outer, inside(-L / 2 - 1, L / 2 - t)), ...legs(c, 0.4, bt)), look: LK.tin }, { field: sub(inside(-L / 2 + 0.4, L / 2 - t + 0.01), opening), look: LK.housing },
      { field: tongue, look: LK.housing }, { field: union(...gold), look: LK.gold }],
    mouth: { at: [-L / 2, 0, H / 2], out: [-1, 0, 0], air: [-L / 2 + 1, 0, (H / 2 + tt / 2 + H / 2 + oh / 2) / 2], wall: [-L / 2 + 1, 0, H - t / 2] },
    box: thtBox(c, bt),
  };
}

/** An RJ45: its shield over a dark insert, the modular opening and latch notch in its face, LED windows, contacts in the opening. */
function rj45(c: Comp, bt: number): Built {
  const { L, W, H } = c, skin = 0.25, face = -L / 2;
  const Wo = 0.73 * W, Ho = 0.52 * H, Wn = 0.36 * Wo, Hn = 0.12 * H, zc = 0.45 * H, depth = 0.62 * L;
  const opening = union(boxF([face - 1, -Wo / 2, zc - Ho / 2], [face + depth, Wo / 2, zc + Ho / 2]), boxF([face - 1, -Wn / 2, zc - Ho / 2 - Hn], [face + depth, Wn / 2, zc - Ho / 2 + 0.01]));
  const inner = boxF([face + skin, -W / 2 + skin, 0], [L / 2 - skin, W / 2 - skin, H - skin]);
  const win = [-1, 1].map((s) => boxF([face, s * (W / 2 - 0.15 * W) - 0.075 * W, H - 0.155 * H], [face + skin, s * (W / 2 - 0.15 * W) + 0.075 * W, H - 0.065 * H]));
  const wires = contacts([face + 0.25 * L, 0, zc + Ho / 2 - 0.7], [face + 0.55 * L, 0, zc + Ho / 2 + 0.01], 8, 1.02, 0.38);
  return {
    pieces: [{ field: union(sub(boxF([face, -W / 2, 0], [L / 2, W / 2, H]), inner, opening, ...win), ...legs(c, 0.4, bt)), look: LK.tin },
      { field: sub(inner, opening), look: LK.housing }, { field: win[0], look: LK.ledGreen }, { field: win[1], look: LK.ledAmber }, { field: wires, look: LK.gold }],
    mouth: { at: [face, 0, zc], out: [-1, 0, 0], air: [face + 2, 0, zc - 0.5], wall: [face + 2, 0, H - skin / 2] },
    box: thtBox(c, bt),
  };
}

/** A DC barrel jack: its housing bored from the mouth, the bore lined by its sleeve, the centre pin standing in it. */
function barrel(c: Comp, bt: number): Built {
  const { L, W, H } = c, face = -L / 2;
  const rb = Math.min(0.355 * W, 0.42 * H), zc = clamp(H - rb - 0.12 * H, rb + 0.1 * H, H - rb - 0.05), depth = 0.82 * L;
  const bore = along(circleG(rb), 0, 0, zc, face - 1, face + depth);
  const sleeve = sub(along(circleG(rb), 0, 0, zc, face + 0.32 * L, face + depth), along(circleG(0.84 * rb), 0, 0, zc, face, L));
  const rp = Math.min(1, 0.32 * rb), tip = face + 0.3 * L;
  const centre = union(along(circleG(rp), 0, 0, zc, tip + rp, face + depth + 0.01), mv(`(sphere ${n(rp)})`, tip + rp, 0, zc));
  return {
    pieces: [{ field: sub(roundedBox([face, -W / 2, 0], [L / 2, W / 2, H], Math.min(0.4, 0.05 * W)), bore), look: LK.housing },
      { field: union(sleeve, centre, ...legs(c, 0.4, bt)), look: LK.tin }],
    mouth: { at: [face, 0, zc], out: [-1, 0, 0], air: [face + 1, 0, zc], wall: [face + 1, 0, (zc + rb + H) / 2] },
    box: thtBox(c, bt),
  };
}

/** A leadless package (QFN, DFN, any chip over its pads): a crisp moulded block, its terminals bright at its foot. */
function qfn(c: Comp): Built {
  const { L, W, H } = c, dot = dimple(c, H, 0.1);
  const terms = c.pads.filter((p) => !p.hole).flatMap((p) => {
    const dx = c.L / 2 - Math.abs(p.x), dy = c.W / 2 - Math.abs(p.y);
    if (Math.min(dx, dy) < -0.05 || Math.min(dx, dy) > 0.6) return [];
    const a = dx <= dy ? 0 : 1, s = (a === 0 ? p.x : p.y) > 0 ? 1 : -1, e = a === 0 ? L / 2 : W / 2;
    const across = 0.85 * (a === 0 ? p.h : p.w), q = a === 0 ? p.y : p.x;
    const span = [s * (e - 0.3), s * (e + 0.004)].sort((u, v) => u - v);
    return [a === 0 ? boxF([span[0], q - across / 2, 0], [span[1], q + across / 2, Math.min(0.2, H / 3)]) : boxF([q - across / 2, span[0], 0], [q + across / 2, span[1], Math.min(0.2, H / 3)])];
  });
  return {
    pieces: [{ field: sub(roundedBox([-L / 2, -W / 2, 0], [L / 2, W / 2, H], Math.min(0.05, H / 4)), dot.cut), look: LK.epoxy }, dot.floor, ...tin(terms)],
    box: envelope(c, 0, H),
  };
}

/** A gull-wing package (QFP, SOIC, SOT-23): its moulded body on a standoff, a lead out to each pad. */
function gull(c: Comp): Built {
  const { L, W, H } = c, so = Math.min(0.1, 0.15 * H), dot = dimple(c, H, 0.15);
  const ls = leads(c, so + 0.45 * (H - so), Math.min(0.15, 0.12 * H));
  return {
    pieces: [{ field: sub(moulded([-L / 2, -W / 2, so], [L / 2, W / 2, H], Math.min(0.15, 0.12 * H)), dot.cut), look: LK.epoxy }, dot.floor, ...tin(ls)],
    box: envelope(c, 0, H),
  };
}

/** A DIP: its moulded body on its lead shoulders, the notch at its pin-1 end, a bent lead into each hole. */
function dip(c: Comp, bt: number): Built {
  const { L, W, H } = c, so = Math.min(0.5, 0.2 * H), dot = dimple(c, H, 0.4);
  const z = Math.min(so + 0.8, H), sh = Math.min(0.25, Math.max(0.05, z - so));
  const ls = pinsOf(c).map((p) => {
    const s = p.y > 0 ? 1 : -1, yb = s * (W / 2 - 0.2);
    return union(boxF([p.x - 0.38, Math.min(yb, p.y + s * 0.13), z - sh], [p.x + 0.38, Math.max(yb, p.y + s * 0.13), z]), boxF([p.x - 0.38, p.y - 0.13, so], [p.x + 0.38, p.y + 0.13, z]),
      boxF([p.x - 0.23, p.y - 0.13, -(bt + TAIL)], [p.x + 0.23, p.y + 0.13, so]));
  });
  return {
    pieces: [{ field: sub(moulded([-L / 2, -W / 2, so], [L / 2, W / 2, H], Math.min(0.15, 0.2 * (H - so))), mv("(cylinder-z 0.6 0.8)", -L / 2, 0, H), dot.cut), look: LK.epoxy }, dot.floor, ...tin(ls)],
    box: thtBox(c, bt),
  };
}

/** A BGA: its laminate on a grid of solder balls, its moulded cap. */
function bga(c: Comp): Built {
  const { L, W, H } = c, so = Math.min(0.3, 0.28 * H), st = Math.min(0.36, 0.32 * H), p = c.pitch ?? 0.8, dot = dimple(c, H, 0.4);
  const nx = Math.max(1, Math.floor((L - 1) / p) + 1), ny = Math.max(1, Math.floor((W - 1) / p) + 1);
  const br = Math.min(0.24, 0.8 * so), bz = Math.min(0.22, 0.72 * so);
  const balls = inter(`(warp (sphere ${n(br)}) ${cell("x", p, nx % 2 ? 0 : p / 2)} ${cell("y", p, ny % 2 ? 0 : p / 2)} (- z ${n(bz)}))`, boxF([-(nx * p) / 2, -(ny * p) / 2, 0], [(nx * p) / 2, (ny * p) / 2, so + 0.05]));
  const inset = Math.min(0.25, 0.1 * Math.min(L, W));
  return {
    pieces: [{ field: boxF([-L / 2, -W / 2, so], [L / 2, W / 2, so + st]), look: LK.laminate }, { field: balls, look: LK.tin },
      { field: sub(moulded([-L / 2 + inset, -W / 2 + inset, so + st - 0.01], [L / 2 - inset, W / 2 - inset, H], Math.min(0.1, 0.25 * (H - so - st))), dot.cut), look: LK.epoxy }, dot.floor],
    box: envelope(c, 0, H),
  };
}

/** A square meander across a zone, as a polyline. */
export function meander(x0: number, x1: number, y0: number, y1: number, turns: number): [number, number][] {
  const pts: [number, number][] = [], k = Math.max(1, Math.round(turns)), step = (x1 - x0) / (2 * k);
  for (let i = 0; i <= 2 * k; i++) {
    const x = x0 + i * step, up = i % 2 === 0;
    pts.push([x, up ? y0 : y1], [x, up ? y1 : y0]);
  }
  return pts;
}

/** An RF module: its substrate with gold castellations, the shield can, the PCB antenna at its +x end. */
function rfModule(c: Comp): Built {
  const { L, W, H } = c, st = 0.8, ant = Math.min(6.3, 0.3 * L);
  const edge = (p: Pad): [number, number] => (L / 2 - Math.abs(p.x) < W / 2 - Math.abs(p.y) ? [Math.sign(p.x) * L / 2, p.y] : [p.x, Math.sign(p.y) * W / 2]);
  const castles = c.pads.filter((p) => !p.hole).map(edge);
  const holes = castles.map(([x, y]) => zPrism(circleG(0.4), x, y, -1, st + 1));
  const lands = castles.map(([x, y]) => zBox(0.9, 0.9, x, y, 0, st + 0.015));
  const slab = boxF([-L / 2, -W / 2, 0], [L / 2, W / 2, st + 0.015]);
  const trace = meander(L / 2 - ant + 0.6, L / 2 - 0.6, -(W / 2 - 1.4), W / 2 - 1.4, 5);
  return {
    pieces: [{ field: sub(boxF([-L / 2, -W / 2, 0], [L / 2, W / 2, st]), ...holes, ...lands), look: LK.substrate },
      ...(castles.length ? [{ field: sub(inter(union(...lands), slab), ...holes), look: LK.gold }] : []),
      { field: roundedBox([-L / 2 + 0.6, -W / 2 + 0.6, st - 0.01], [L / 2 - ant - 0.3, W / 2 - 0.6, H], 0.25), look: LK.shield },
      { field: `(extrude-z (- (polyline-distance-2d ${vecs(trace)}) 0.25) ${n(st - 0.01)} ${n(st + 0.012)})`, look: LK.antenna }],
    box: envelope(c, 0, H),
  };
}

/** A crystal: its ceramic base, corners chamfered, under a silver lid. */
function crystal(c: Comp): Built {
  const { L, W, H } = c, hb = 0.35 * H, k = Math.min(0.3, 0.12 * Math.min(L, W));
  return {
    pieces: [{ field: zPrism(chamferRectG(L, W, k, k), 0, 0, 0, hb), look: LK.ceramic },
      { field: zRound(rrectG(L - 0.3, W - 0.3, 0.15), 0, 0, hb - 0.01, H, Math.min(0.12, 0.3 * (H - hb))), look: LK.tin }],
    box: envelope(c, 0, H),
  };
}

/** A tactile switch: its black body, the metal plate drilled round its round actuator. */
function button(c: Comp, bt: number): Built {
  const { L, W, H } = c, hb = 0.55 * H, ra = 0.29 * Math.min(L, W);
  const plate = sub(roundedBox([-L / 2 + 0.08, -W / 2 + 0.08, hb - 0.01], [L / 2 - 0.08, W / 2 - 0.08, hb + 0.25], 0.05), zPrism(circleG(ra + 0.25), 0, 0, hb - 1, hb + 1));
  return {
    pieces: [{ field: roundedBox([-L / 2, -W / 2, 0], [L / 2, W / 2, hb], 0.15), look: LK.housing },
      { field: union(plate, ...leads(c, 0.6), ...legs(c, 0.45, bt)), look: LK.tin },
      { field: zRound(circleG(ra), 0, 0, hb, H, Math.min(0.3, 0.25 * ra)), look: "(vec 0.1 0.1 0.11) 0 0.45" }],
    box: thtBox(c, bt),
  };
}

/** A side-actuated switch: its white housing, its black plunger out of its -x side. */
function sideButton(c: Comp): Built {
  const { L, W, H } = c;
  return {
    pieces: [{ field: roundedBox([-L / 2, -W / 2, 0], [L / 2, W / 2, H], 0.12), look: LK.white },
      { field: roundedBox([-L / 2 - 0.6, -0.2 * W, 0.25 * H], [-L / 2 + 0.3, 0.2 * W, 0.75 * H], 0.1), look: "(vec 0.04 0.04 0.045) 0 0.45" }, ...tin(leads(c, 0.35 * H))],
    box: envelope(c, 0, H, [-L / 2 - 0.6, L / 2, -W / 2, W / 2]),
  };
}

/** A pin header: male (its moulded strip, V-grooved between pins, square posts) or a female socket. */
function header(c: Comp, bt: number): Built {
  const ps = pinsOf(c);
  if (c.style === "holes" || !ps.length) return { pieces: [], box: null };
  const p = c.pitch ?? 2.54, H = c.H;
  const us = [...new Set(ps.map((q) => r6(q.x)))].sort((a, b) => a - b), vs = [...new Set(ps.map((q) => r6(q.y)))].sort((a, b) => a - b);
  const x0 = us[0] - p / 2, x1 = us[us.length - 1] + p / 2, y0 = vs[0] - p / 2, y1 = vs[vs.length - 1] + p / 2;
  const cx = (x0 + x1) / 2, cy = (y0 + y1) / 2, s = 0.64, box: Box6 = [x0, x1, y0, y1, -(bt + HEADER_TAIL), H];
  const posts = (top: number) => ps.map((q) => pin([q.x - s / 2, q.y - s / 2, -(bt + HEADER_TAIL)], [q.x + s / 2, q.y + s / 2, top]));
  if (c.style === "female") {
    const sw = Math.min(1, 0.65 * p);
    const sockets = ps.map((q) => zBox(sw, sw, q.x, q.y, 1.5, H + 1));
    const wallInset = (p - sw) / 4;
    return {
      pieces: [{ field: sub(moulded([x0, y0, 0], [x1, y1, H], Math.min(0.2, wallInset), Math.min(0.1, wallInset / 2)), ...sockets), look: LK.housing }, { field: union(...posts(1.6)), look: LK.gold }],
      mouth: { at: [cx, cy, H], out: [0, 0, 1], air: [ps[0].x, ps[0].y, H - 1], wall: [cx, y0 + wallInset, H - Math.min(0.5, H / 4)] }, box,
    };
  }
  const hz = 2.5, ct = 0.25, g = Math.SQRT2 * ct;
  const vee = (k: 0 | 1, at: number) => k === 0
    ? mv(`(rotate-y (box ${n(g)} ${n(y1 - y0 + 1)} ${n(g)}) 45)`, at, cy, hz)
    : mv(`(rotate-x (box ${n(x1 - x0 + 1)} ${n(g)} ${n(g)}) 45)`, cx, at, hz);
  const grooves = [...us.slice(1).map((u, i) => vee(0, (u + us[i]) / 2)), ...vs.slice(1).map((v, i) => vee(1, (v + vs[i]) / 2))];
  return {
    pieces: [{ field: sub(moulded([x0, y0, 0], [x1, y1, hz], ct, ct / 2), ...grooves), look: LK.housing }, { field: union(...posts(H)), look: LK.gold }],
    mouth: { at: [cx, cy, H], out: [0, 0, 1], air: [cx, cy, H + 0.3], wall: [ps[0].x, ps[0].y, H - Math.min(0.5, H / 4)] }, box,
  };
}

/** Tin end caps over both ends of a chip part, cl long, up to z. */
const caps = (L: number, W: number, cl: number, z: number) =>
  union(roundedBox([-L / 2, -W / 2, 0], [-L / 2 + cl, W / 2, z], 0.03), roundedBox([L / 2 - cl, -W / 2, 0], [L / 2, W / 2, z], 0.03));

/** A chip resistor (ceramic under its black coat), MLCC, chip inductor or diode between tin ends; an aluminium electrolytic. */
function passive(c: Comp): Built {
  const { L, W, H } = c, cl = Math.min(0.35, 0.2 * L);
  // The side of the negative (cathode) pad.
  const neg: 1 | -1 = (c.pads.find((p) => p.neg)?.x ?? 1) > 0 ? 1 : -1;
  const body = (look: string, top = H - 0.015) => ({ field: roundedBox([-L / 2 + cl - 0.02, -W / 2 + 0.015, 0], [L / 2 - cl + 0.02, W / 2 - 0.015, top], 0.04), look });
  switch (c.passive) {
    case "electrolytic": {
      // The negative side is printed dark on the can's top; the base plate's corners are cut on the positive side.
      const r = 0.48 * Math.min(L, W), hb = Math.min(0.6, 0.12 * H), k = 0.22 * Math.min(L, W);
      const can = zRound(circleG(r), 0, 0, hb - 0.01, H, Math.min(0.35, 0.08 * r));
      const vent = union(zBox(1.4 * r, Math.max(0.1, 0.035 * r), 0, 0, H - 0.12, H + 1), zBox(Math.max(0.1, 0.035 * r), 1.4 * r, 0, 0, H - 0.12, H + 1));
      const print = inter(can, `(slab-z ${n(H - 0.03)} ${n(H + 1)})`, neg > 0 ? `(- ${n(0.25 * r)} x)` : `(+ x ${n(0.25 * r)})`);
      const base = zPrism(polyBase(L, W, k, -neg as 1 | -1), 0, 0, 0, hb);
      return {
        pieces: [{ field: base, look: LK.housing }, { field: sub(can, vent, print), look: LK.alu }, { field: sub(print, vent), look: LK.coat },
          { field: union(...c.pads.map((p) => boxF([Math.min(p.x, Math.sign(p.x) * (L / 2 - 1)), -0.35, 0], [Math.max(p.x, Math.sign(p.x) * (L / 2 - 1)), 0.35, 0.15]))), look: LK.tin }],
        box: envelope(c, 0, H),
      };
    }
    case "diode": {
      const xs = neg > 0 ? [L / 2 - cl - 0.45 * (L - 2 * cl) * 0.35, L / 2 - cl * 0.8] : [-L / 2 + cl * 0.8, -L / 2 + cl + 0.45 * (L - 2 * cl) * 0.35];
      const lo = [-L / 2 + 0.6 * cl, -W / 2 + 0.05, 0], hi = [L / 2 - 0.6 * cl, W / 2 - 0.05, H];
      return {
        pieces: [{ field: caps(L, W - 0.2, cl, 0.3 * H), look: LK.tin }, { field: moulded(lo, hi, 0.1), look: LK.epoxy },
          { field: moulded([xs[0], lo[1] - 0.005, 0], [xs[1], hi[1] + 0.005, H + 0.005], 0.1), look: LK.band }],
        box: envelope(c, 0, H + 0.005),
      };
    }
    case "resistor": return {
      pieces: [{ field: caps(L, W, cl, H), look: LK.tin }, body(LK.ceramic, H - 0.03),
        { field: roundedBox([-L / 2 + cl + 0.02, -W / 2 + 0.05, H - 0.09], [L / 2 - cl - 0.02, W / 2 - 0.05, H], 0.02), look: LK.coat }],
      box: envelope(c, 0, H),
    };
    default: return { pieces: [{ field: caps(L, W, cl, H), look: LK.tin }, body(c.passive === "inductor" ? LK.ferrite : LK.mlcc)], box: envelope(c, 0, H) };
  }
}

/** A V-chip's base plate: its two corners on the positive side (s, along x) cut. */
function polyBase(L: number, W: number, k: number, s: 1 | -1): string {
  const x = L / 2, y = W / 2;
  return `(polygon ${vecs([[-x + k, -y], [x, -y], [x, y], [-x + k, y], [-x, y - k], [-x, -y + k]].map(([u, v]) => [-s * u, v]))})`;
}

/** A chip LED: its white ceramic base between silver ends, under a tinted epoxy lens (the lens returned on its own). */
function led(c: Comp): Built {
  const { L, W, H } = c, cl = Math.min(0.3, 0.18 * L), hb = 0.42 * H;
  const split = Boolean(c.glow);
  return {
    pieces: [{ field: roundedBox([-L / 2 + cl - 0.02, -W / 2, 0], [L / 2 - cl + 0.02, W / 2, hb], 0.02), look: LK.ledBase },
      { field: caps(L, W, cl, split ? hb : hb + 0.02), look: LK.tin }],
    lens: roundedBox([-L / 2 + 0.6 * cl, -W / 2 + 0.03, split ? hb : hb - 0.01], [L / 2 - 0.6 * cl, W / 2 - 0.03, H], Math.min(0.25 * W, 0.35 * (H - hb))),
    box: envelope(c, 0, H),
  };
}

/** A part drawn by its kind, in its own frame. */
export function draw(c: Comp, bt: number): Built {
  const { W, H } = c;
  switch (c.kind) {
    case "usb-c": { const t = Math.min(0.3, 0.08 * Math.min(W, H)), tt = 0.7;
      return shellConnector(c, bt, { section: "stadium", wall: t, tongue: { w: 0.75 * (W - 2 * t), t: tt, z: H / 2 }, rows: [1, -1].map((face) => ({ face: face as 1 | -1, count: 12, pitch: 0.5, width: 0.25 })), airZ: (H / 2 + tt / 2 + H - t) / 2 }); }
    case "micro-usb": { const t = Math.min(0.3, 0.08 * Math.min(W, H)), tt = 0.6, z = H - t - 0.35 - tt / 2;
      return shellConnector(c, bt, { section: "micro", wall: t, tongue: { w: 0.5 * W, t: tt, z }, rows: [{ face: -1, count: 5, pitch: 0.65, width: 0.3 }], airZ: (t + z - tt / 2) / 2 }); }
    case "usb-a": { const t = 0.3, tt = 1.85, z = H - t - 0.95 - tt / 2;
      return shellConnector(c, bt, { section: "rect", wall: t, tongue: { w: 0.85 * (W - 2 * t), t: tt, z }, rows: [{ face: -1, count: 4, pitch: 2, width: 1 }], airZ: (t + z - tt / 2) / 2 }); }
    case "hdmi": case "micro-hdmi": { const micro = c.kind === "micro-hdmi", t = Math.min(0.3, 0.08 * Math.min(W, H)), tt = micro ? 0.55 : 1, z = H / 2 + (micro ? 0 : 0.25), p = micro ? 0.45 : 1;
      return shellConnector(c, bt, { section: "hdmi", wall: t, tongue: { w: 0.75 * W, t: tt, z }, rows: [{ face: 1, count: 10, pitch: p, width: micro ? 0.2 : 0.35 }, { face: -1, count: 9, pitch: p, width: micro ? 0.2 : 0.35 }], airZ: (z + tt / 2 + H - t) / 2 }); }
    case "usb-b": return usbB(c, bt);
    case "rj45": return rj45(c, bt);
    case "barrel-jack": return barrel(c, bt);
    case "qfn": return qfn(c);
    case "qfp": case "soic": case "sot23": return gull(c);
    case "dip": return dip(c, bt);
    case "bga": return bga(c);
    case "rf-module": return rfModule(c);
    case "crystal": return crystal(c);
    case "button": return button(c, bt);
    case "side-button": return sideButton(c);
    case "header": return header(c, bt);
    case "passive": return passive(c);
    case "led": return led(c);
  }
}

// ---------------------------------------------------------------- placing

/** A part's frame on the board: points and directions out of its own frame, and its fields read from the board's. */
export function placement(c: Comp, bt: number) {
  const deg = ((c.rot % 360) + 360) % 360, [co, si] = turnOf(deg);
  const top = c.layer === "top";
  const dir = (u: number, v: number, w: number): V3 => (top ? [co * u - si * v, si * u + co * v, w] : [co * u + si * v, si * u - co * v, -w]).map((q) => r6(q) || 0) as V3;
  const point = (u: number, v: number, w: number): V3 => { const d = dir(u, v, w); return [r6(c.x + d[0]), r6(c.y + d[1]), r6((top ? bt : 0) + d[2])]; };
  const field = (f: string) => warpFromPart(f, c.x, c.y, co, si, top);
  /** A board point in the part's frame (the inverse of point, in plan). */
  const local = (x: number, y: number): [number, number] => {
    const ex = x - c.x, ey = y - c.y;
    return [r6(co * ex + si * ey), r6(top ? -si * ex + co * ey : si * ex - co * ey)];
  };
  return { point, dir, field, local, deg };
}

/** A board box round a box in the part's frame. */
export function boardBox(b: Box6, point: (u: number, v: number, w: number) => V3): Box6 {
  const cs = [0, 1].flatMap((i) => [2, 3].flatMap((j) => [4, 5].map((k) => point(b[i], b[j], b[k]))));
  return [0, 1, 2].flatMap((k) => [Math.min(...cs.map((q) => q[k])), Math.max(...cs.map((q) => q[k]))]) as Box6;
}

/** A pad's copper as a Circuit JSON element on the board (for pcb-sdf.ts). */
export function padElement(c: Comp, p: Pad, at: ReturnType<typeof placement>): El {
  const [x, y] = at.point(p.x, p.y, 0);
  if (p.hole) {
    return p.round
      ? { type: "pcb_plated_hole", shape: "circle", x, y, outer_diameter: p.w, hole_diameter: p.hole, layers: ["top", "bottom"] }
      : { type: "pcb_plated_hole", shape: "circular_hole_with_rect_pad", x, y, rect_pad_width: p.w, rect_pad_height: p.h, hole_diameter: p.hole, rect_ccw_rotation: at.deg, layers: ["top", "bottom"] };
  }
  return p.round ? { type: "pcb_smtpad", shape: "circle", x, y, radius: p.w / 2, layer: c.layer } : { type: "pcb_smtpad", shape: "rect", x, y, width: p.w, height: p.h, ccw_rotation: at.deg, layer: c.layer };
}
