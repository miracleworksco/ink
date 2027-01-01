// The ink field text a part is drawn in: 2D sections, boxes, prisms and booleans, and the
// standard shapes of a part's pieces (a moulded body, a gull-wing lead, a pin, a shell, a shroud).

export const r4 = (v: number) => Math.round(v * 1e4) / 1e4;
export const n = (v: number) => { const s = String(r4(v)); return s === "-0" ? "0" : s; };
/** A box's size and centre, by its corners. */
export const span = (lo: number[], hi: number[]) => [0, 1, 2].map((k) => hi[k] - lo[k]);
export const mid = (lo: number[], hi: number[]) => [0, 1, 2].map((k) => (lo[k] + hi[k]) / 2);

export const mv = (f: string, x: number, y: number, z: number) => (Math.abs(x) + Math.abs(y) + Math.abs(z) > 1e-9 ? `(move ${f} ${n(x)} ${n(y)} ${n(z)})` : f);
const rectG = (w: number, h: number) => `(rect-2d ${n(w)} ${n(h)})`;
export const rrectG = (w: number, h: number, r: number) => (r > 1e-3 ? `(rounded-rect-2d ${n(w)} ${n(h)} ${n(Math.min(r, w / 2 - 1e-4, h / 2 - 1e-4))})` : rectG(w, h));
export const circleG = (r: number) => `(circle-2d ${n(r)})`;
/** A closed polygon (counter-clockwise), repeated points dropped. */
export function polyG(pts: number[][]): string {
  const p = pts.filter((q, i) => { const r = pts[(i + pts.length - 1) % pts.length]; return Math.hypot(q[0] - r[0], q[1] - r[1]) > 1e-6; });
  return `(polygon (vec ${p.map((q) => `(vec ${n(q[0])} ${n(q[1])})`).join(" ")}))`;
}
/** A w x h rectangle, centred, its two bottom corners cut by cb and its two top corners by ct (v up). */
export function chamferRectG(w: number, h: number, ct: number, cb: number): string {
  const x = w / 2, y = h / 2;
  return polyG([[-x + cb, -y], [x - cb, -y], [x, -y + cb], [x, y - ct], [x - ct, y], [-x + ct, y], [-x, y - ct], [-x, -y + cb]]);
}
/** The wedge of directions within half-angle `half` (degrees, under 90) of the angle `deg`, from the origin. */
export function wedgeG(deg: number, half: number): string {
  const s = Math.sin((half * Math.PI) / 180), c = Math.cos((half * Math.PI) / 180);
  return `(rotate-z (max (+ (* ${n(-s)} x) (* ${n(c)} y)) (- (* ${n(-s)} x) (* ${n(c)} y))) ${n(deg)})`;
}

/** A box by its corners. */
export const boxF = (lo: number[], hi: number[]) => mv(`(box ${n(hi[0] - lo[0])} ${n(hi[1] - lo[1])} ${n(hi[2] - lo[2])})`, (lo[0] + hi[0]) / 2, (lo[1] + hi[1]) / 2, (lo[2] + hi[2]) / 2);
/** A w x h rectangle centred at (cx, cy), from z0 to z1, as a box (fewer operations than a prism). */
export const zBox = (w: number, h: number, cx: number, cy: number, z0: number, z1: number) => boxF([cx - w / 2, cy - h / 2, z0], [cx + w / 2, cy + h / 2, z1]);
/** A w (across) x h (up) rectangle centred at (cu, cv) across horizontal axis a, from p to q along it, as a box. */
export function aBox(a: 0 | 1, cu: number, cv: number, w: number, h: number, p: number, q: number): string {
  const lo = [0, 0, cv - h / 2], hi = [0, 0, cv + h / 2];
  lo[a] = Math.min(p, q); hi[a] = Math.max(p, q);
  lo[1 - a] = cu - w / 2; hi[1 - a] = cu + w / 2;
  return boxF(lo, hi);
}
/** A 2D field centred at (cx, cy) extruded from z0 to z1. */
export const zPrism = (g: string, cx: number, cy: number, z0: number, z1: number) => mv(`(extrude-z ${g} ${n(z0)} ${n(z1)})`, cx, cy, 0);
/** The same, its top edge rounded to r. */
export const zRound = (g: string, cx: number, cy: number, z0: number, z1: number, r: number) =>
  r > 1e-3 ? mv(`(extrude-z-round ${g} ${n(z0)} ${n(z1)} ${n(Math.min(r, z1 - z0 - 1e-4))})`, cx, cy, 0) : zPrism(g, cx, cy, z0, z1);
/**
 * A 2D profile across horizontal axis a (its x along the other plan axis, its y up), centred at
 * (cu, cv), extruded along a from p to q.
 */
export function along(g: string, a: 0 | 1, cu: number, cv: number, p: number, q: number): string {
  const u = a === 0 ? "y" : "x", ax = a === 0 ? "x" : "y";
  return `(max (warp ${g} (- ${u} ${n(cu)}) (- z ${n(cv)}) 0) (slab-${ax} ${n(Math.min(p, q))} ${n(Math.max(p, q))}))`;
}
export const sub = (f: string, ...cuts: string[]) => (cuts.length ? `(subtract ${f} ${cuts.join(" ")})` : f);
export const inter = (...fs: string[]) => (fs.length === 1 ? fs[0] : `(max ${fs.join(" ")})`);
export const union = (...fs: string[]) => (fs.length === 1 ? fs[0] : `(min ${fs.join(" ")})`);

/** A box by its corners, its edges rounded to r (std's rounded-box, moved). */
export function roundedBox(lo: number[], hi: number[], r: number): string {
  const d = span(lo, hi), c = mid(lo, hi);
  const rr = Math.min(r, ...d.map((v) => v / 2 - 1e-4));
  const inner = rr > 1e-3 ? `(rounded-box ${d.map(n).join(" ")} ${n(rr)})` : `(box ${d.map(n).join(" ")})`;
  return `(move ${inner} ${c.map(n).join(" ")})`;
}

/** A moulded body: its plan rounded at the corners, both edges bevelled. */
export function moulded(lo: number[], hi: number[], c: number, c0 = c): string {
  const d = span(lo, hi);
  const r = Math.min(0.15, d[0] / 4, d[1] / 4);
  return mv(`(extrude-z-chamfer-ends (rounded-rect-2d ${n(d[0])} ${n(d[1])} ${n(r)}) ${n(lo[2])} ${n(hi[2])} ${n(c0)} ${n(c)})`, (hi[0] + lo[0]) / 2, (hi[1] + lo[1]) / 2, 0);
}

/** A gull-wing lead filling its box: out along axis a (0 x, 1 y) toward sign s. */
export function gullWing(lo: number[], hi: number[], a: 0 | 1, s: 1 | -1, th: number): string {
  const inner = s > 0 ? lo[a] : hi[a], outer = s > 0 ? hi[a] : lo[a];
  const L = Math.abs(outer - inner);
  const h = th / 2;
  const zs = hi[2] - h, zf = lo[2] + h;
  const u = (f: number) => inner + s * (h + f * (L - 2 * h));
  // Shoulder out of the body, the bend down, the foot on the pad.
  const pts = [[u(0), zs], [u(0.32), zs], [u(0.62), zf], [u(1), zf]];
  const p = a === 0 ? "(vec x z)" : "(vec y z)";
  const slab = (k: number) => (k === 0 ? `(slab-x ${n(lo[0])} ${n(hi[0])})` : `(slab-y ${n(lo[1])} ${n(hi[1])})`);
  // Across the lead, then along it.
  return `(max (- (polyline-distance-at ${p} (vec ${pts.map((q) => `(vec ${n(q[0])} ${n(q[1])})`).join(" ")})) ${n(h)}) ${slab(1 - a)} ${slab(a)})`;
}

/** A pin with chamfered tips: a square post, or a round wire where its model is round. */
export function pin(lo: number[], hi: number[], round = false): string {
  const d = span(lo, hi);
  const c = Math.min(d[0], d[1]) * 0.3;
  const g = round ? circleG(Math.min(d[0], d[1]) / 2) : rectG(d[0], d[1]);
  return mv(`(extrude-z-chamfer-ends ${g} ${n(lo[2])} ${n(hi[2])} ${n(c)} ${n(c)})`, (lo[0] + hi[0]) / 2, (lo[1] + hi[1]) / 2, 0);
}

/** A horizontal pin along axis a (0 x or 1 y) with chamfered tips, square or round in section. */
export function pinAlong(lo: number[], hi: number[], a: 0 | 1, round = false): string {
  const b = 1 - a, d = span(lo, hi), cm = mid(lo, hi);
  const w = d[b], h = d[2], L = d[a];
  const c = Math.min(w, h) * 0.3;
  const g = round ? circleG(Math.min(w, h) / 2) : rectG(w, h);
  const base = `(extrude-z-chamfer-ends ${g} ${n(-L / 2)} ${n(L / 2)} ${n(c)} ${n(c)})`;
  // extrude-z puts length along z; rotate so z maps to axis a (x: rot-y 90, y: rot-x -90).
  const rot = a === 0 ? `(rotate-y ${base} 90)` : `(rotate-x ${base} -90)`;
  return mv(rot, cm[0], cm[1], cm[2]);
}

/** A shell's section: a USB-C's stadium, an HDMI's or micro-USB's trapezoid, or a rectangle. */
export type Section = "stadium" | "hdmi" | "micro" | "rect";
export function sectionG(kind: Section, w: number, h: number, wall = 0): string {
  switch (kind) {
    case "stadium": return rrectG(w, h, Math.max(0.01, Math.min(w, h) * 0.45 - wall));
    // HDMI type A: its lower corners cut at 45 degrees; micro-USB B: deeper, a trapezoid.
    case "hdmi": return chamferRectG(w, h, Math.max(0, 0.06 * h - wall * 0.4), Math.max(0.01, 0.27 * h - wall * 0.41));
    case "micro": return chamferRectG(w, h, Math.max(0, 0.05 * h - wall * 0.4), Math.max(0.01, 0.36 * h - wall * 0.41));
    default: return rrectG(w, h, Math.max(0, Math.min(0.25, 0.12 * Math.min(w, h)) - wall));
  }
}

/** A shell: a tube of its section along axis a, open toward sign s, closed behind by a wall. */
export function shell(lo: number[], hi: number[], a: 0 | 1, s: 1 | -1, kind: Section): string {
  const b = 1 - a;
  const w = hi[b] - lo[b], h = hi[2] - lo[2];
  const cb = (hi[b] + lo[b]) / 2, cz = (hi[2] + lo[2]) / 2;
  const wall = Math.min(0.3, 0.08 * Math.min(w, h));
  const open = s > 0 ? hi[a] : lo[a], back = s > 0 ? lo[a] : hi[a];
  return sub(along(sectionG(kind, w, h), a, cb, cz, lo[a], hi[a]), along(sectionG(kind, w - 2 * wall, h - 2 * wall, wall), a, cb, cz, back + s * wall, open + s));
}

/** An upright shroud: rectangular walls open at the top (+z), with a floor at the bottom. */
export function shroud(lo: number[], hi: number[]): string {
  const [dx, dy, dz] = span(lo, hi);
  const cx = (lo[0] + hi[0]) / 2, cy = (lo[1] + hi[1]) / 2;
  const wall = Math.min(0.45, 0.14 * Math.min(dx, dy), 0.18 * dz);
  const r = Math.min(0.08, 0.1 * Math.min(dx, dy));
  const inner = `(move (extrude-z (rect-2d ${n(dx - 2 * wall)} ${n(dy - 2 * wall)}) ${n(lo[2] + wall)} ${n(hi[2] + 1)}) ${n(cx)} ${n(cy)} 0)`;
  return `(subtract ${roundedBox(lo, hi, r)} ${inner})`;
}
