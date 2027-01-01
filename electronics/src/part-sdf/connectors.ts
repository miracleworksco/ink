// Connector families drawn as such parts are made: a wire-to-board housing, an XT, an RJ45, a
// barrel jack and a pin header, each hollow where a plug goes in.

import { clamp } from "../geom.ts";
import { along, aBox, boxF, chamferRectG, circleG, inter, moulded, mv, n, pinAlong, r4, roundedBox, rrectG, sub, union, zBox, zPrism, zRound } from "./fields.ts";
import { center, dims, drawPin, greyish, hsv, insidePlan, isMetal, isRound, largest, LOOK, lookOf, opening, pinColored, pinLook, rgbLook, sideOf, vol, within, yellowish, type Dir, type Out, type PartContext, type T } from "./model.ts";

/** The side an offset (dx, dy) leans toward most. */
function toward(dx: number, dy: number): Dir {
  const a = Math.abs(dx) >= Math.abs(dy) ? 0 : 1;
  return { a, s: (a === 0 ? dx : dy) >= 0 ? 1 : -1 };
}

/** Which way a connector's mouth faces: declared footprint or detected mesh opening first (via facing), else insert, cable hint, or away from pads. */
function mouthOf(body: T, all: T[], ctx: PartContext): Dir {
  const b = body.i, c = center(b), d = dims(b);
  const resolved = opening(b, ctx);
  if (resolved) return sideOf(resolved);
  // A shell's insert of another material reaching one of its side faces (an RJ45's, at its mouth).
  if (isMetal(body.kind)) {
    for (const t of all) {
      if (t === body || t.slender || isMetal(t.kind)) continue;
      for (const a of [0, 1] as const) {
        const k = 1 - a;
        const across = Math.min(t.i.hi[k], b.hi[k]) - Math.max(t.i.lo[k], b.lo[k]);
        const up = Math.min(t.i.hi[2], b.hi[2]) - Math.max(t.i.lo[2], b.lo[2]);
        if (across < 0.3 * d[k] || up < 0.3 * d[2]) continue;
        if (t.i.hi[a] >= b.hi[a] - 0.03 * d[a] && t.i.lo[a] > b.lo[a] + 0.1 * d[a]) return { a, s: 1 };
        if (t.i.lo[a] <= b.lo[a] + 0.03 * d[a] && t.i.hi[a] < b.hi[a] - 0.1 * d[a]) return { a, s: -1 };
      }
    }
  }
  if (ctx.insertion) {
    const dx = (ctx.insertion[0] - c[0]) / d[0], dy = (ctx.insertion[1] - c[1]) / d[1];
    return Math.max(Math.abs(dx), Math.abs(dy)) < 0.15 ? null : toward(dx, dy);
  }
  if (ctx.padCenter) {
    const ox = (c[0] - ctx.padCenter[0]) / d[0], oy = (c[1] - ctx.padCenter[1]) / d[1];
    if (Math.max(Math.abs(ox), Math.abs(oy)) > 0.08) return toward(ox, oy);
  }
  const f = b.openFaces ?? [];
  return f.length ? { a: f[0][0], s: f[0][1] } : null;
}

/**
 * A wire-to-board housing (JST PH/XH/SH, Molex, IDC): hollow, its walls round a cavity open to
 * the plug, a polarising slot in one wall, its pins standing in the cavity; a lead bent out under
 * a wall (an SMD housing's) is its foot on the pad and its blade standing inside.
 */
export function drawShroud(all: T[], ctx: PartContext, out: Out): boolean {
  const body = largest(all.filter((t) => !t.slender && !isMetal(t.kind) || (!t.slender && greyish(t.color) && hsv(t.color).v > 0.85)));
  if (!body) return false;
  const B = body.i, d = dims(B), c = center(B);
  if (d[2] < 1) return false;
  const lo = B.lo, hi = B.hi;
  const look = hsv(body.color).v >= 0.75 ? LOOK.nylon : lookOf(body.color, "plastic", 0.6);
  // Respect a side opening declared by the footprint or detected in the model (right-angle JST/Molex);
  // however, if multiple slender pins stand vertically inside the cavity (e.g. upright JST-XH whose
  // front polarizing notch admits a side ray probe) and the footprint did not declare a side entry,
  // the shroud opens upward (+z).
  const vertPins = all.filter((t) => t !== body && t.slender && insidePlan(t.i, B, 0.05) && t.i.hi[2] > lo[2] + 0.5 * d[2]);
  const sideDeclared = !!ctx.declared?.some(([ax]) => ax !== 2);
  const sideDir = vertPins.length >= 2 && !sideDeclared ? null : sideOf(opening(B, ctx));
  if (sideDir) {
    const { a, s } = sideDir, b = 1 - a;
    const W = d[b], H = d[2], L = d[a], face = s > 0 ? hi[a] : lo[a];
    const w = clamp(0.12 * Math.min(W, H), 0.3, 0.8);
    const depth = L - clamp(0.3 * L, 0.5, 2);
    const outer = along(rrectG(W, H, Math.min(0.2, w / 2)), a, c[b], c[2], lo[a], hi[a]);
    const cavity = aBox(a, c[b], c[2], W - 2 * w, H - 2 * w, face - s * depth, face + s);
    const slot = aBox(a, c[b], hi[2] - w / 2, clamp(0.28 * W, 0.6, 3), 2 * w + 0.02, face - s * 0.5 * depth, face + s);
    out.pieces.push({ field: sub(outer, cavity, slot), look });
  } else {
    const w = clamp(0.12 * Math.min(d[0], d[1]), 0.3, 0.8);
    const zf = lo[2] + clamp(0.3 * d[2], 0.5, 2);
    const ch = Math.min(0.25, 0.4 * w);
    const outer = mv(`(extrude-z-chamfer-ends ${rrectG(d[0], d[1], Math.min(0.2, w / 2))} ${n(lo[2])} ${n(hi[2])} 0 ${n(ch)})`, c[0], c[1], 0);
    const cavity = zBox(d[0] - 2 * w, d[1] - 2 * w, c[0], c[1], zf, hi[2] + 1);
    // The polarising slot: through the middle of the long side wall (default -y when wider along x,
    // or matching a single detected opening on that wall), down half the cavity's depth.
    const longA: 0 | 1 = d[0] >= d[1] ? 0 : 1, shortA = (1 - longA) as 0 | 1;
    const wallOpen = (B.openFaces ?? []).filter(([ax]) => ax === shortA);
    const slotSign: 1 | -1 = wallOpen.length === 1 ? wallOpen[0][1] : -1;
    const sw = clamp(0.28 * d[longA], 0.6, 3), sd = 2 * w + 0.02;
    const slotCenter = slotSign > 0 ? hi[shortA] - w / 2 : lo[shortA] + w / 2;
    const slot = longA === 0
      ? zBox(sw, sd, c[0], slotCenter, hi[2] - 0.5 * (hi[2] - zf), hi[2] + 1)
      : zBox(sd, sw, slotCenter, c[1], hi[2] - 0.5 * (hi[2] - zf), hi[2] + 1);
    out.pieces.push({ field: sub(outer, cavity, slot), look });
  }
  out.claimed.add(body);
  for (const t of all) {
    if (t === body) continue;
    if (t.slender) { drawPin(t, out); continue; }
    const td = dims(t.i);
    // Horizontal mating pins inside a right-angle shroud.
    if (sideDir && td[sideDir.a] > 2.5 * Math.max(td[1 - sideDir.a], td[2])
      && pinColored(t)) {
      out.pieces.push({ field: pinAlong(t.i.lo, t.i.hi, sideDir.a, isRound(t.i, sideDir.a)), look: pinLook(t) });
      out.claimed.add(t);
      continue;
    }
    // A lead bent out under a wall: a foot outside, a blade standing up inside.
    if (!(isMetal(t.kind) || greyish(t.color)) || t.i.lo[2] > lo[2] + 0.1 || t.i.hi[2] < lo[2] + 0.5 * d[2]) continue;
    for (const a of [0, 1] as const) {
      const sgn = t.i.hi[a] > hi[a] + 0.3 && t.i.lo[a] < hi[a] ? 1 : t.i.lo[a] < lo[a] - 0.3 && t.i.hi[a] > lo[a] ? -1 : 0;
      if (!sgn) continue;
      const th = clamp(0.6 * td[1 - a], 0.08, 0.2);
      const foot = boxF(t.i.lo, [t.i.hi[0], t.i.hi[1], t.i.lo[2] + th]);
      const end = sgn > 0 ? t.i.lo[a] : t.i.hi[a];
      const blo = [...t.i.lo], bhi = [...t.i.hi];
      blo[a] = sgn > 0 ? end : end - 2 * th; bhi[a] = sgn > 0 ? end + 2 * th : end;
      out.pieces.push({ field: union(foot, boxF(blo, bhi)), look: pinLook(t) });
      out.claimed.add(t);
      break;
    }
  }
  return true;
}

/**
 * An XT30/60/90: its nylon housing hollow behind a D-shaped mouth (two corners cut, so a plug
 * goes in one way), its bullet contacts standing in the cavity, short of the mouth, split at the tip.
 */
export function drawXt(all: T[], ctx: PartContext, out: Out): boolean {
  const body = largest(all.filter((t) => !t.slender && !isMetal(t.kind)));
  if (!body) return false;
  const B = body.i, d = dims(B), c = center(B);
  const dir = mouthOf(body, all, ctx);
  const contacts = within(all, B, new Set([body])).filter((t) => (isMetal(t.kind) || yellowish(t.color)));
  const look = rgbLook(body.color, 0, 0.42);
  if (!dir) {
    // Mouth up: the D in plan, its cut corners toward -y.
    const W = d[0], H = d[1], wall = clamp(0.09 * Math.min(W, H), 0.5, 1.3), depth = 0.62 * d[2], cc = 0.28 * Math.min(W, H);
    const outer = zPrism(chamferRectG(W, H, 0, cc), c[0], c[1], B.lo[2], B.hi[2]);
    const cav = zPrism(chamferRectG(W - 2 * wall, H - 2 * wall, 0, Math.max(0.05, cc - 0.41 * wall)), c[0], c[1], B.hi[2] - depth, B.hi[2] + 1);
    out.pieces.push({ field: sub(outer, cav), look });
    out.claimed.add(body);
    for (const t of contacts) {
      const td = dims(t.i), r = Math.min(td[0], td[1]) / 2, tc = center(t.i);
      const setback = Math.min(t.i.hi[2], B.hi[2] - 0.15 * depth);
      const top = setback - t.i.lo[2] > 0.05 ? setback : t.i.hi[2];
      const len = top - t.i.lo[2];
      const slit = zBox(2 * r + 0.1, 0.18 * r, tc[0], tc[1], top - 0.35 * depth, top + 1);
      const raw = zRound(circleG(r), tc[0], tc[1], t.i.lo[2], top, Math.min(0.3 * r, Math.max(0.01, len / 2 - 1e-4)));
      const bullet = len < 2 * r ? inter(raw, boxF(t.i.lo, t.i.hi)) : raw;
      out.pieces.push({ field: sub(bullet, slit), look: LOOK.gold });
      out.claimed.add(t);
    }
    return true;
  }
  const { a, s } = dir, b = 1 - a;
  const W = d[b], H = d[2], wall = clamp(0.09 * Math.min(W, H), 0.5, 1.3), cc = 0.28 * Math.min(W, H);
  const face = s > 0 ? B.hi[a] : B.lo[a], depth = 0.62 * d[a];
  const outer = along(chamferRectG(W, H, cc, 0), a, c[b], c[2], B.lo[a], B.hi[a]);
  const cav = along(chamferRectG(W - 2 * wall, H - 2 * wall, Math.max(0.05, cc - 0.41 * wall), 0), a, c[b], c[2], face - s * depth, face + s);
  out.pieces.push({ field: sub(outer, cav), look });
  out.claimed.add(body);
  for (const t of contacts) {
    const td = dims(t.i), r = Math.min(td[b], td[2]) / 2, tc = center(t.i);
    const back = s > 0 ? t.i.lo[a] : t.i.hi[a];
    const setback = s > 0 ? Math.min(t.i.hi[a], face - 0.15 * depth) : Math.max(t.i.lo[a], face + 0.15 * depth);
    const tip = s * (setback - back) > 0.05 ? setback : (s > 0 ? t.i.hi[a] : t.i.lo[a]);
    const len = Math.abs(tip - back);
    const slit = aBox(a, tc[b], tc[2], 2 * r + 0.1, 0.18 * r, tip - s * 0.35 * depth, tip + s);
    const tipCap = mv(`(sphere ${n(r)})`, a === 0 ? tip - s * r : tc[0], a === 1 ? tip - s * r : tc[1], tc[2]);
    const rawBullet = len > r + 1e-4 ? union(along(circleG(r), a, tc[b], tc[2], back, tip - s * r), tipCap) : tipCap;
    // Clip to the contact's own island box so short stubs near the mouth never escape their source island.
    const bullet = len < 2 * r ? inter(rawBullet, boxF(t.i.lo, t.i.hi)) : rawBullet;
    out.pieces.push({ field: sub(bullet, slit), look: LOOK.gold });
    out.claimed.add(t);
  }
  return true;
}

/**
 * An RJ45 jack: its shield over a dark insert, the modular opening cut into its face with the
 * latch's notch below, two LED windows at its upper corners, the contacts inside its opening.
 */
export function drawRj45(all: T[], ctx: PartContext, out: Out): boolean {
  const big = largest(all.filter((t) => !t.slender));
  if (!big) return false;
  const metal = largest(all.filter((t) => !t.slender && isMetal(t.kind)));
  const body = metal && vol(metal.i) >= 0.5 * vol(big.i) ? metal : big;
  const B = body.i, d = dims(B), c = center(B);
  const { a, s } = mouthOf(body, all, ctx) ?? { a: 1, s: -1 }, b = 1 - a;
  const W = d[b], H = d[2], L = d[a], face = s > 0 ? B.hi[a] : B.lo[a];
  const Wo = 0.72 * W, Ho = 0.58 * H, Wn = 0.42 * Wo, Hn = 0.14 * H;
  const zc = clamp(B.lo[2] + 0.47 * H, B.lo[2] + Ho / 2 + Hn + 0.05 * H, B.hi[2] - Ho / 2 - 0.12 * H);
  const depth = 0.62 * L;
  const cavity = union(aBox(a, c[b], zc, Wo, Ho, face - s * depth, face + s), aBox(a, c[b], zc - Ho / 2 - Hn / 2 + 0.01, Wn, Hn + 0.02, face - s * depth, face + s));
  const insert = largest(all.filter((t) => t !== body && !t.slender && !isMetal(t.kind)));
  const plasticLook = insert ? lookOf(insert.color, insert.kind, 0.55) : LOOK.housing;
  if (body === metal) {
    const skin = 0.22;
    const inner = boxF([B.lo[0] + skin, B.lo[1] + skin, B.lo[2]], [B.hi[0] - skin, B.hi[1] - skin, B.hi[2] - skin]);
    const leds: [number, string][] = W >= 10 ? [[-1, LOOK.ledGreen], [1, LOOK.ledAmber]] : [];
    const win = leds.map(([side]) => aBox(a, c[b] + side * (W / 2 - 0.15 * W), B.hi[2] - 0.11 * H, 0.15 * W, 0.09 * H, face - s * skin, face));
    out.pieces.push({ field: sub(boxF(B.lo, B.hi), inner, cavity, ...win), look: LOOK.tin });
    out.pieces.push({ field: sub(inner, cavity), look: plasticLook });
    leds.forEach(([, look], k) => out.pieces.push({ field: win[k], look }));
  } else {
    out.pieces.push({ field: sub(boxF(B.lo, B.hi), cavity), look: lookOf(body.color, body.kind, 0.55) });
  }
  out.claimed.add(body);
  // What the shell holds: the contacts in its opening drawn, the rest (the insert) is its inside.
  for (const t of within(all, B, out.claimed, 0.03 * Math.max(...d))) {
    if ((isMetal(t.kind) || yellowish(t.color)) && !t.slender) out.pieces.push({ field: boxF(t.i.lo, t.i.hi), look: pinLook(t) });
    else if (t.slender) { drawPin(t, out); continue; }
    out.claimed.add(t);
  }
  return true;
}

/**
 * A DC barrel jack: its housing bored from its mouth, the bore lined deep inside by its sleeve
 * contact, its centre pin standing in the bore, short of the mouth.
 */
export function drawBarrel(all: T[], ctx: PartContext, out: Out): boolean {
  const body = largest(all.filter((t) => !t.slender && !isMetal(t.kind))) ?? largest(all.filter((t) => !t.slender));
  if (!body) return false;
  const B = body.i, d = dims(B), c = center(B);
  const look = body.kind === "plastic" || body.kind === "colored" ? LOOK.housing : lookOf(body.color, body.kind);
  if (opening(B, ctx)?.axis[0] === 2) {
    // Top-entry barrel jack: bored downward from +z with sleeve and standing centre pin.
    const rb = 0.34 * Math.min(d[0], d[1]), depth = 0.82 * d[2];
    const bore = zPrism(circleG(rb), c[0], c[1], B.hi[2] - depth, B.hi[2] + 1);
    out.pieces.push({ field: sub(roundedBox(B.lo, B.hi, Math.min(0.4, 0.05 * Math.min(d[0], d[1]))), bore), look });
    out.claimed.add(body);
    out.pieces.push({ field: sub(zPrism(circleG(rb), c[0], c[1], B.hi[2] - depth, B.hi[2] - 0.32 * d[2]), zPrism(circleG(0.84 * rb), c[0], c[1], B.hi[2] - depth - 1, B.hi[2])), look: LOOK.tin });
    const inner = within(all, B, out.claimed);
    const pinT = inner.find((t) => isMetal(t.kind) && isRound(t.i, 2, 0.9));
    const pc = pinT ? center(pinT.i) : c;
    const pd = pinT ? dims(pinT.i) : null;
    const rp = pd ? Math.min(pd[0] / 2, pd[1] / 2, 0.5 * rb) : 0.3 * rb;
    const tip = B.hi[2] - 0.3 * d[2];
    out.pieces.push({ field: union(zPrism(circleG(rp), pc[0], pc[1], B.hi[2] - depth, tip - rp), mv(`(sphere ${n(rp)})`, pc[0], pc[1], tip - rp)), look: pinT ? pinLook(pinT) : LOOK.tin });
    for (const t of inner) out.claimed.add(t);
    return true;
  }
  const { a, s } = mouthOf(body, all, ctx) ?? { a: d[0] >= d[1] ? 0 : 1, s: -1 }, b = 1 - a;
  const W = d[b], H = d[2], L = d[a], face = s > 0 ? B.hi[a] : B.lo[a];
  const rb = 0.34 * Math.min(W, H);
  const zlo = B.lo[2] + rb + 0.1 * H, zhi = B.hi[2] - rb - 0.08 * H;
  const zc = zlo <= zhi ? clamp(B.lo[2] + 0.57 * H, zlo, zhi) : c[2];
  const depth = 0.82 * L;
  const bore = along(circleG(rb), a, c[b], zc, face - s * depth, face + s);
  out.pieces.push({ field: sub(roundedBox(B.lo, B.hi, Math.min(0.4, 0.05 * Math.min(W, H))), bore), look });
  out.claimed.add(body);
  // The sleeve: from a third of the way in to the bore's floor, flush with its wall.
  out.pieces.push({ field: sub(along(circleG(rb), a, c[b], zc, face - s * depth, face - s * 0.32 * L), along(circleG(0.84 * rb), a, c[b], zc, face - s * (depth + 1), face)), look: LOOK.tin });
  // The centre pin: the model's, if it has one along the bore, else on the bore's axis.
  const inner = within(all, B, out.claimed);
  const pinT = inner.find((t) => isMetal(t.kind) && isRound(t.i, a, 0.9));
  const pc = pinT ? center(pinT.i) : [c[0], c[1], zc];
  if (!pinT) pc[b] = c[b];
  const pd = pinT ? dims(pinT.i) : null;
  const rp = pd ? Math.min(pd[b] / 2, pd[2] / 2, 0.5 * rb) : 0.3 * rb;
  const tip = face - s * 0.3 * L;
  const pinF = union(along(circleG(rp), a, pc[b], pc[2], face - s * depth, tip - s * rp), mv(`(sphere ${n(rp)})`, a === 0 ? tip - s * rp : pc[0], a === 1 ? tip - s * rp : pc[1], pc[2]));
  out.pieces.push({ field: pinF, look: pinT ? pinLook(pinT) : LOOK.tin });
  for (const t of inner) out.claimed.add(t);
  return true;
}

/** A pin header: its insulator a block per pin, bevelled at its top and bottom edges; its pins posts (or sockets when female). */
export function drawHeader(all: T[], ctx: PartContext, out: Out): boolean {
  const pins = all.filter((t) => t.slender);
  const bodies = all.filter((t) => !t.slender && !isMetal(t.kind) && pins.some((p) => insidePlan(p.i, t.i, 0.05)));
  if (!bodies.length || !pins.length) return false;
  const pitchOf = (k: 0 | 1) => {
    const cs = [...new Set(pins.map((p) => r4(center(p.i)[k])))].sort((x, y) => x - y);
    let m = Infinity;
    for (let j = 1; j < cs.length; j++) if (cs[j] - cs[j - 1] > 0.3) m = Math.min(m, cs[j] - cs[j - 1]);
    return m;
  };
  const px = pitchOf(0), py = pitchOf(1);
  for (const body of bodies) {
    const B = body.i, d = dims(B);
    const nx = Number.isFinite(px) ? Math.max(1, Math.round(d[0] / px)) : 1, ny = Number.isFinite(py) ? Math.max(1, Math.round(d[1] / py)) : 1;
    const cw = d[0] / nx, chh = d[1] / ny;
    // Standard 2.54 mm breakaway headers have a ~0.10–0.15 mm molded break-edge relief,
    // strictly below moulded()'s 0.15 mm plan corner radius so the chamfer never outruns
    // the corner arc and analytic STEP export of V-grooved housings succeeds cleanly.
    const ct = Math.min(0.14, 0.12 * Math.min(cw, chh), 0.3 * d[2]);
    const female = (body.i.openTop || /\bfemale\b|socket/i.test(ctx.hints ?? "")) && !pins.some((p) => insidePlan(p.i, B, 0.05) && p.i.hi[2] > B.hi[2] + 0.1);
    // Between two pins' blocks, a V at the top edge: a square bar turned 45 degrees about the joint.
    const g = Math.SQRT2 * ct;
    const vee = (k: 0 | 1, at: number) => {
      const L = d[1 - k] + 1;
      const bar = k === 0 ? `(box ${n(g)} ${n(L)} ${n(g)})` : `(box ${n(L)} ${n(g)} ${n(g)})`;
      return mv(`(${k === 0 ? "rotate-y" : "rotate-x"} ${bar} 45)`, k === 0 ? at : (B.lo[0] + B.hi[0]) / 2, k === 1 ? at : (B.lo[1] + B.hi[1]) / 2, B.hi[2]);
    };
    const grooves = [...Array.from({ length: nx - 1 }, (_, i) => vee(0, B.lo[0] + (i + 1) * cw)), ...Array.from({ length: ny - 1 }, (_, j) => vee(1, B.lo[1] + (j + 1) * chh))];
    const cuts = grooves.length <= 80 ? [...grooves] : [];
    if (female && nx * ny <= 80) {
      // Recessed square pin sockets down through the female housing to expose internal spring contacts.
      const sw = clamp(0.38 * Math.min(cw, chh), 0.65, 1.15);
      const z0 = B.lo[2] + Math.min(0.5, 0.22 * d[2]);
      const pinPos = pins.filter((p) => insidePlan(p.i, B, 0.05));
      const seen = new Set<string>();
      for (const p of pinPos) {
        const pc = center(p.i);
        const key = `${r4(pc[0])},${r4(pc[1])}`;
        if (seen.has(key)) continue;
        seen.add(key);
        cuts.push(zBox(sw, sw, pc[0], pc[1], z0, B.hi[2] + 1));
      }
      // Draw the internal metal spring contacts sitting inside the socket floor.
      for (const t of within(all, B, out.claimed)) {
        if (t === body || t.slender || !isMetal(t.kind)) continue;
        out.pieces.push({ field: boxF(t.i.lo, t.i.hi), look: pinLook(t) });
        out.claimed.add(t);
      }
    }
    out.pieces.push({ field: sub(moulded(B.lo, B.hi, ct, ct / 2), ...cuts), look: lookOf(body.color, body.kind, 0.6) });
    out.claimed.add(body);
  }
  for (const p of pins) drawPin(p, out);
  return true;
}
