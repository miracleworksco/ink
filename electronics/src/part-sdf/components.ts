// Component families drawn as such parts are made: an electrolytic can, a power inductor, a
// display, a heatsink, a tactile or DIP switch, a buzzer, a crystal and a trimmer.

import { clamp } from "../geom.ts";
import { boxF, chamferRectG, circleG, inter, moulded, mv, n, polyG, roundedBox, rrectG, sub, union, wedgeG, zBox, zPrism, zRound } from "./fields.ts";
import { area, center, coppery, dims, drawPin, hsv, insidePlan, isMetal, isRound, largest, LOOK, lookOf, mix, rgbLook, within, type Out, type PartContext, type T } from "./model.ts";

/**
 * An aluminium electrolytic: its can round, its sleeve rolled into a bead near the seal and over
 * the rim of its bare aluminium top, the vent scored in that top, the stripe down the side over
 * its negative lead marked with minus signs; on its rubber seal (radial) or its moulded base
 * plate, corners cut on the positive side (an SMD V-chip).
 */
export function drawElectrolytic(all: T[], ctx: PartContext, out: Out): boolean {
  const can = largest(all.filter((t) => !t.slender && isRound(t.i, 2, 0.9) && Math.abs(dims(t.i)[0] - dims(t.i)[1]) < 0.1 * Math.max(dims(t.i)[0], dims(t.i)[1])));
  if (!can) return false;
  const C = can.i, d = dims(C), cc = center(C), r = Math.min(d[0], d[1]) / 2, z0 = C.lo[2], z1 = C.hi[2], h = d[2];
  if (r < 0.8 || h < 0.8) return false;
  const negDeg = ctx.neg ? (Math.atan2(ctx.neg[1] - cc[1], ctx.neg[0] - cc[0]) * 180) / Math.PI : 180;
  const smd = !all.some((t) => t.i.lo[2] < -0.05);
  const rr = Math.min(0.35, 0.08 * r);
  const bodyF = mv(`(extrude-z-round ${circleG(r)} ${n(z0)} ${n(z1)} ${n(rr)})`, cc[0], cc[1], 0);
  const bead = mv(`(torus-z ${n(r)} ${n(Math.min(0.22, 0.05 * r, 0.06 * h))})`, cc[0], cc[1], z0 + Math.min(1.1, 0.12 * h));
  // The top: bare aluminium inside the sleeve's rolled rim, its vent scored.
  const lip = Math.max(0.3, 0.12 * r), ra = r - lip, top = z1 - Math.min(0.12, 0.03 * h);
  const vents: number[] = r < 2 ? [] : r < 3.4 ? [0, 90] : r < 5.5 ? [45, 135] : [90, 30, 150];
  const gw = Math.max(0.1, 0.035 * r);
  const cut = (deg: number, full: boolean) => mv(`(rotate-z ${mv(`(box ${n(full ? 2 * ra * 0.9 : ra * 0.9)} ${n(gw)} 0.3)`, full ? 0 : ra * 0.45, 0, 0)} ${n(deg)})`, cc[0], cc[1], top);
  const ventF = vents.map((deg, k) => cut(deg, vents.length < 3 || k === 0));
  const alu = sub(zPrism(circleG(ra), cc[0], cc[1], top - Math.min(0.3, 0.05 * h), top), ...ventF);
  const recess = zPrism(circleG(ra), cc[0], cc[1], top - Math.min(0.3, 0.05 * h), z1 + 1);
  const wedge = mv(wedgeG(negDeg, 28), cc[0], cc[1], 0);
  const dash = mv(wedgeG(negDeg, 10), cc[0], cc[1], 0);
  const bands = [0.3, 0.5, 0.7].map((f) => `(slab-z ${n(z0 + f * h - 0.035 * r)} ${n(z0 + f * h + 0.035 * r)})`);
  if (isMetal(can.kind)) {
    // A bare aluminium can (an SMD V-chip's): its negative half of the top printed dark.
    const print = inter(bodyF, `(slab-z ${n(z1 - 0.03)} ${n(z1 + 1)})`, mv(wedgeG(negDeg, 60), cc[0], cc[1], 0));
    out.pieces.push({ field: sub(bodyF, bead, print, ...ventF), look: LOOK.alu });
    out.pieces.push({ field: sub(print, ...ventF), look: LOOK.coat });
  } else {
    const sleeve = sub(bodyF, bead, recess);
    out.pieces.push({ field: sub(sleeve, wedge), look: rgbLook(can.color, 0, 0.32) });
    const marks = inter(sleeve, dash, union(...bands));
    out.pieces.push({ field: sub(inter(sleeve, wedge), marks), look: rgbLook(mix(can.color, { r: 0.9, g: 0.92, b: 0.95 }, 0.72), 0, 0.32) });
    out.pieces.push({ field: marks, look: rgbLook(can.color, 0, 0.32) });
    out.pieces.push({ field: alu, look: LOOK.alu });
  }
  out.claimed.add(can);
  for (const t of all) {
    if (t === can) continue;
    if (t.slender) { drawPin(t, out); continue; }
    const td = dims(t.i);
    // The base under the can: a rubber seal (round), or an SMD's plate, its positive corners cut.
    if (!isMetal(t.kind) && t.i.hi[2] <= z0 + 0.1 && td[0] >= r && td[1] >= r) {
      const tc = center(t.i);
      if (smd) {
        const cut2 = 0.22 * Math.min(td[0], td[1]);
        const rad = (negDeg * Math.PI) / 180, cx = Math.cos(rad), sy = Math.sin(rad);
        const x = td[0] / 2, y = td[1] / 2;
        // Cut the two corners on the positive side (opposite the negative pad, along whichever axis neg lies on).
        const pts = Math.abs(cx) >= Math.abs(sy)
          ? (cx < 0 ? [[-x, -y], [x - cut2, -y], [x, -y + cut2], [x, y - cut2], [x - cut2, y], [-x, y]] : [[-x + cut2, -y], [x, -y], [x, y], [-x + cut2, y], [-x, y - cut2], [-x, -y + cut2]])
          : (sy < 0 ? [[-x, -y], [x, -y], [x, y - cut2], [x - cut2, y], [-x + cut2, y], [-x, y - cut2]] : [[-x + cut2, -y], [x - cut2, -y], [x, -y + cut2], [x, y], [-x, y], [-x, -y + cut2]]);
        out.pieces.push({ field: zPrism(polyG(pts), tc[0], tc[1], t.i.lo[2], t.i.hi[2]), look: LOOK.housing });
      } else {
        out.pieces.push({ field: zPrism(circleG(Math.min(td[0], td[1]) / 2), tc[0], tc[1], t.i.lo[2], t.i.hi[2]), look: LOOK.rubber });
      }
      out.claimed.add(t);
    }
  }
  return true;
}

/**
 * A power inductor: a drum (its winding coppery in the model) its ferrite flanges and post with
 * the enamelled winding between them; else shielded, its ferrite block octagonal, the round top of
 * its core showing.
 */
export function drawInductor(all: T[], _ctx: PartContext, out: Out): boolean {
  const coil = largest(all.filter((t) => !t.slender && coppery(t.color)));
  const rest = all.filter((t) => !t.slender && t !== coil);
  const core = largest(rest.filter((t) => !isMetal(t.kind))) ?? largest(rest);
  if (!core) return false;
  const K = core.i, d = dims(K), c = center(K), m = Math.min(d[0], d[1]);
  if (coil) {
    const W = coil.i, wd = dims(W), wc = center(W);
    const fl = clamp((W.lo[2] - K.lo[2]) || 0.22 * d[2], Math.min(0.2, 0.22 * d[2]), 0.22 * d[2]);
    const ft = clamp((K.hi[2] - W.hi[2]) || 0.2 * d[2], Math.min(0.2, 0.2 * d[2]), 0.2 * d[2]);
    const bottom = zPrism(chamferRectG(d[0], d[1], 0.2 * m, 0.2 * m), c[0], c[1], K.lo[2], K.lo[2] + fl);
    const topF = zRound(circleG(m / 2), c[0], c[1], K.hi[2] - ft, K.hi[2], Math.min(0.2, ft / 2));
    const post = zPrism(circleG(0.32 * m), c[0], c[1], K.lo[2], K.hi[2]);
    out.pieces.push({ field: union(bottom, topF, post), look: LOOK.ferrite });
    out.pieces.push({ field: zPrism(circleG(Math.min(wd[0], wd[1]) / 2), wc[0], wc[1], W.lo[2], W.hi[2]), look: LOOK.winding });
    out.claimed.add(core); out.claimed.add(coil);
  } else {
    const cut = 0.18 * m;
    const block = mv(`(extrude-z-chamfer-ends ${chamferRectG(d[0], d[1], cut, cut)} ${n(K.lo[2])} ${n(K.hi[2])} 0 ${n(Math.min(0.15, 0.08 * d[2]))})`, c[0], c[1], 0);
    const disc = zPrism(`(ring-2d ${n(0.36 * m)} ${n(0.36 * m + Math.max(0.08, 0.02 * m))})`, c[0], c[1], K.hi[2] - 0.05, K.hi[2] + 1);
    out.pieces.push({ field: sub(block, disc), look: LOOK.ferrite });
    out.claimed.add(core);
  }
  for (const t of within(all, K, out.claimed)) out.claimed.add(t); // inside the core: not seen
  return true;
}

/**
 * A display module: its carrier board drilled at its corners, the panel on it a black bezel
 * round a glass window, the active area inside that a shade deeper.
 */
export function drawDisplay(all: T[], _ctx: PartContext, out: Out): boolean {
  const flat = all.filter((t) => !t.slender).sort((p, q) => area(q.i) - area(p.i));
  const carrier = flat.find((t) => dims(t.i)[2] <= 2.2 && dims(t.i)[2] < 0.25 * Math.min(dims(t.i)[0], dims(t.i)[1]));
  const panel = flat.find((t) => t !== carrier && (!carrier || (t.i.lo[2] >= carrier.i.hi[2] - 0.05 && dims(t.i)[0] * dims(t.i)[1] >= 0.3 * dims(carrier.i)[0] * dims(carrier.i)[1])));
  if (!panel) return false;
  if (carrier) {
    const Cr = carrier.i, d = dims(Cr), c = center(Cr), m = Math.min(d[0], d[1]);
    const holes: string[] = [];
    if (m >= 15) {
      const hr = clamp(0.04 * m, 0.6, 1.3), inset = hr + 0.8;
      for (const sx of [-1, 1]) for (const sy of [-1, 1]) {
        const hx = c[0] + sx * (d[0] / 2 - inset), hy = c[1] + sy * (d[1] / 2 - inset);
        // Not under the panel.
        if (hx > panel.i.lo[0] - hr && hx < panel.i.hi[0] + hr && hy > panel.i.lo[1] - hr && hy < panel.i.hi[1] + hr) continue;
        holes.push(zPrism(circleG(hr), hx, hy, Cr.lo[2] - 1, Cr.hi[2] + 1));
      }
    }
    out.pieces.push({ field: sub(zPrism(rrectG(d[0], d[1], Math.min(0.8, 0.04 * m)), c[0], c[1], Cr.lo[2], Cr.hi[2]), ...holes), look: rgbLook(carrier.color, 0, 0.42) });
    out.claimed.add(carrier);
  }
  const P = panel.i, d = dims(P), c = center(P), m = Math.min(d[0], d[1]);
  const rim = Math.max(0.4, 0.05 * m), rec = Math.min(0.12, 0.25 * d[2]);
  const win = [d[0] - 2 * rim, d[1] - 2 * rim];
  const windowCut = zBox(win[0], win[1], c[0], c[1], P.hi[2] - rec, P.hi[2] + 1);
  out.pieces.push({ field: sub(boxF(P.lo, P.hi), windowCut), look: LOOK.bezel });
  const act = Math.max(0.3, 0.06 * m);
  const glassZ = [P.hi[2] - rec, P.hi[2] - rec + Math.min(0.06, rec / 2)];
  const glass = zBox(win[0], win[1], c[0], c[1], glassZ[0], glassZ[1]);
  const active = zBox(win[0] - 2 * act, win[1] - 2 * act, c[0], c[1], glassZ[0], glassZ[1]);
  out.pieces.push({ field: sub(glass, active), look: LOOK.glass });
  out.pieces.push({ field: active, look: LOOK.pixels });
  out.claimed.add(panel);
  return true;
}

/** A heatsink: its base, and its fins standing along its longer side, air between them. */
export function drawHeatsink(all: T[], _ctx: PartContext, out: Out): boolean {
  const solids = all.filter((t) => !t.slender);
  const body = largest(solids);
  if (!body) return false;
  // If the model already provides a wide base plate plus separate standing fins (even when each
  // fin's volume exceeds the thin base's), let each island draw verbatim.
  const base = solids.reduce((a, b) => (area(b.i) > area(a.i) ? b : a));
  if (solids.filter((t) => t !== base && t.i.lo[2] >= base.i.hi[2] - 0.1).length >= 3) return false;
  const B = body.i, d = dims(B);
  const a: 0 | 1 = d[0] >= d[1] ? 0 : 1, b = 1 - a;
  const across = d[b], tb = Math.min(0.5 * d[2], clamp(0.2 * d[2], 0.8, 3));
  const pitch = clamp(0.14 * across, 1.4, 4);
  const nf = clamp(Math.round(across / pitch) + 1, 3, 16);
  const tf = Math.min(0.4 * across / (nf - 1), 1.6);
  const fins: string[] = [];
  for (let k = 0; k < nf; k++) {
    const u = B.lo[b] + tf / 2 + (k * (across - tf)) / (nf - 1);
    const lo = [...B.lo], hi = [...B.hi];
    lo[b] = u - tf / 2; hi[b] = u + tf / 2; lo[2] = B.lo[2] + tb - Math.min(0.01, tb / 2);
    fins.push(boxF(lo, hi));
  }
  out.pieces.push({ field: union(boxF(B.lo, [B.hi[0], B.hi[1], B.lo[2] + tb]), ...fins), look: hsv(body.color).v < 0.4 ? LOOK.anodized : LOOK.aluminium });
  out.claimed.add(body);
  for (const t of within(all, B, out.claimed)) out.claimed.add(t);
  return true;
}

/** A tactile switch: its actuator a round stem, the metal frame over its body drilled round it. */
export function drawTactile(all: T[], _ctx: PartContext, out: Out): boolean {
  const body = largest(all.filter((t) => !t.slender && !isMetal(t.kind))) ?? largest(all.filter((t) => !t.slender));
  if (!body) return false;
  const B = body.i, bd = dims(B), bc = center(B);
  const act = largest(all.filter((t) => t !== body && !t.slender && t.i.lo[2] >= B.hi[2] - 0.3 * bd[2]
    && Math.abs(center(t.i)[0] - bc[0]) < 0.15 * bd[0] && Math.abs(center(t.i)[1] - bc[1]) < 0.15 * bd[1]
    && area(t.i) < 0.5 * bd[0] * bd[1] && dims(t.i)[2] > 0.15));
  if (!act) return false;
  const A = act.i, ad = dims(A), ac = center(A), ra = Math.min(ad[0], ad[1]) / 2;
  out.pieces.push({ field: zRound(circleG(ra), ac[0], ac[1], A.lo[2], A.hi[2], Math.min(0.25 * ra, 0.3, 0.4 * ad[2])), look: lookOf(act.color, act.kind, 0.45) });
  out.claimed.add(act);
  const plate = all.find((t) => t !== body && t !== act && isMetal(t.kind) && dims(t.i)[2] < 0.25 * bd[2]
    && dims(t.i)[0] >= 0.6 * bd[0] && dims(t.i)[1] >= 0.6 * bd[1] && t.i.lo[2] >= B.lo[2] + 0.5 * bd[2]);
  if (plate) {
    out.pieces.push({ field: sub(roundedBox(plate.i.lo, plate.i.hi, 0.05), zPrism(circleG(ra + 0.25), ac[0], ac[1], plate.i.lo[2] - 1, plate.i.hi[2] + 1)), look: LOOK.tin });
    out.claimed.add(plate);
  }
  // Draw the switch body as a clean bevelled housing (no IC pin-1 dimple).
  const bodyLook = hsv(body.color).v < 0.25 ? LOOK.housing : lookOf(body.color, body.kind, 0.55);
  out.pieces.push({ field: moulded(B.lo, B.hi, Math.min(0.12, 0.08 * bd[2])), look: bodyLook });
  out.claimed.add(body);
  return true;
}

/** A DIP switch: a recessed slot per position across its body, a white toggle in each. */
export function drawDip(all: T[], ctx: PartContext, out: Out): boolean {
  const body = largest(all.filter((t) => !t.slender && !isMetal(t.kind)));
  if (!body) return false;
  const B = body.i, d = dims(B), c = center(B);
  const row: 0 | 1 = d[0] >= d[1] ? 0 : 1, sl = 1 - row;
  const toggles = all.filter((t) => t !== body && !t.slender && hsv(t.color).v >= 0.75 && hsv(t.color).s < 0.2
    && insidePlan(t.i, B, 0.05) && t.i.hi[2] >= B.hi[2] - 0.6).sort((p, q) => center(p.i)[row] - center(q.i)[row]);
  const count = toggles.length || Math.max(1, Math.floor(ctx.padCount / 2));
  const pitch = d[row] / count;
  const depth = Math.min(0.45, 0.3 * d[2]), slotW = Math.min(0.6 * pitch, pitch - 0.3), slotL = 0.55 * d[sl];
  const slots: string[] = [], nubs: string[] = [];
  for (let k = 0; k < count; k++) {
    const t = toggles[k];
    const u = t ? center(t.i)[row] : B.lo[row] + (k + 0.5) * pitch;
    const sc = [0, 0];
    sc[row] = u; sc[sl] = c[sl];
    const sw = row === 0 ? [slotW, slotL] : [slotL, slotW];
    slots.push(zBox(sw[0], sw[1], sc[0], sc[1], B.hi[2] - depth, B.hi[2] + 1));
    if (t) {
      const lo = [...t.i.lo], hi = [...t.i.hi];
      // Only extend downward into the body slot when the toggle already touches/enters the body.
      if (lo[2] <= B.hi[2] + 1e-4) lo[2] = Math.min(lo[2], B.hi[2] - depth);
      nubs.push(roundedBox(lo, hi, 0.06));
      out.claimed.add(t);
    } else {
      // No toggles in the model: each at its OFF end, flush with the top.
      const nl = 0.4 * slotL, nw = slotW - 0.15;
      const nc = [...sc];
      nc[sl] = c[sl] - slotL / 2 + nl / 2 + 0.05;
      const nwh = row === 0 ? [nw, nl] : [nl, nw];
      nubs.push(roundedBox([nc[0] - nwh[0] / 2, nc[1] - nwh[1] / 2, B.hi[2] - depth], [nc[0] + nwh[0] / 2, nc[1] + nwh[1] / 2, B.hi[2] - 0.05], 0.06));
    }
  }
  out.pieces.push({ field: sub(moulded(B.lo, B.hi, Math.min(0.12, 0.08 * d[2])), ...slots), look: lookOf(body.color, body.kind, 0.45) });
  out.pieces.push({ field: union(...nubs), look: LOOK.nub });
  out.claimed.add(body);
  return true;
}

/** A buzzer: its round can, the sound port in the middle of its top, a moulded ring round it. */
export function drawBuzzer(all: T[], _ctx: PartContext, out: Out): boolean {
  const body = largest(all.filter((t) => !t.slender));
  if (!body) return false;
  const B = body.i, d = dims(B), c = center(B), r = Math.min(d[0], d[1]) / 2;
  const rp = clamp(0.1 * r, 0.4, 1.2);
  const port = zPrism(circleG(rp), c[0], c[1], B.hi[2] - Math.min(1.5, 0.3 * d[2]), B.hi[2] + 1);
  const ring = mv(`(torus-z ${n(0.62 * r)} ${n(Math.min(0.12, 0.03 * r))})`, c[0], c[1], B.hi[2]);
  out.pieces.push({ field: sub(zRound(circleG(r), c[0], c[1], B.lo[2], B.hi[2], Math.min(0.5, 0.08 * r)), port, ring), look: lookOf(body.color, body.kind, 0.7) });
  out.claimed.add(body);
  for (const t of within(all, B, out.claimed)) out.claimed.add(t);
  return true;
}

/** A crystal's can: a stadium (HC-49) or rounded lid, standing on its welded seam flange. */
export function drawCrystal(all: T[], _ctx: PartContext, out: Out): boolean {
  const can = largest(all.filter((t) => !t.slender && isMetal(t.kind)));
  if (!can) return false;
  const K = can.i, d = dims(K), c = center(K), m = Math.min(d[0], d[1]);
  const fh = Math.min(0.6, 0.08 * d[2]), inset = Math.min(0.25, 0.04 * m);
  const roundCan = isRound(K, 2, 0.9);
  const plan = (w: number, h: number) => (roundCan ? rrectG(w, h, Math.min(w, h) / 2 - 1e-3) : rrectG(w, h, Math.min(0.3, 0.1 * Math.min(w, h))));
  const flange = zPrism(plan(d[0], d[1]), c[0], c[1], K.lo[2], K.lo[2] + fh);
  const lid = zRound(plan(d[0] - 2 * inset, d[1] - 2 * inset), c[0], c[1], K.lo[2], K.hi[2], Math.min(roundCan ? 0.6 : 0.12, 0.15 * m, 0.3 * d[2]));
  out.pieces.push({ field: union(flange, lid), look: LOOK.tin });
  out.claimed.add(can);
  return true;
}

/** A trimmer potentiometer: its rotor round, a screwdriver's cross in its top. */
export function drawTrimpot(all: T[], _ctx: PartContext, out: Out): boolean {
  const ts = all.filter((t) => !t.slender);
  const body = largest(ts);
  const knob = largest(ts.filter((t) => t !== body && body && t.i.lo[2] >= body.i.hi[2] - 0.5 && isRound(t.i, 2, 0.9)));
  if (!knob) return false;
  const K = knob.i, d = dims(K), c = center(K), r = Math.min(d[0], d[1]) / 2;
  const sw = Math.max(0.15, 0.12 * r), sd = Math.min(0.5 * d[2], 0.6);
  const cross = union(zBox(1.5 * r, sw, c[0], c[1], K.hi[2] - sd, K.hi[2] + 1), zBox(sw, 1.5 * r, c[0], c[1], K.hi[2] - sd, K.hi[2] + 1));
  out.pieces.push({ field: sub(zRound(circleG(r), c[0], c[1], K.lo[2], K.hi[2], Math.min(0.15, 0.2 * d[2])), cross), look: lookOf(knob.color, knob.kind, 0.4) });
  out.claimed.add(knob);
  return true;
}
