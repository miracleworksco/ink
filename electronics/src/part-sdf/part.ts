// Component bodies as ink fields, drawn from the pieces of the part's own 3D
// model (glb-islands.ts): each island of the model becomes a shape that fills
// its box the way such a piece does, so a part is drawn as its model is
// built, never larger than the model.
//
// A part of a known family (from its footprint, part number or model name:
// a JST housing, an XT60, an RJ45, a barrel jack, an electrolytic can, a
// power inductor, a display, a heatsink, a switch, a buzzer, a crystal) is
// drawn as such parts are made, from its model's pieces: the housing hollow
// round its pins, the jack's opening cut into its shell, the can round with
// its vent scored in its top. Every such piece still lies inside the island it
// is drawn from, so the part is never larger than its model. Anything else:
//
//   - A gull-wing lead (a metal island standing on the face, running out of
//     the side of the body): the bent strip, shoulder, knee and foot, as a
//     line of the strip's thickness swept across its width.
//   - A moulded body (plastic, its model bevelled): its box with both edges
//     bevelled, and a pin-1 dimple over the corner nearest pad 1.
//   - A pin (an island much taller than it is wide, metal or grey): a square
//     post with chamfered tips, or a round wire where its model is round.
//   - A shell (a metal island holding other islands, on a part with a
//     cable insertion point): a tube, open toward the plug, with a back wall,
//     its section a USB-C's stadium, an HDMI's or micro-USB's trapezoid, or a
//     rectangle; what it holds (a tongue and contacts) shows inside.
//   - A plate with a hole through it (a TO-220's tab): the plate, drilled.
//   - A round island (its vertices on the circle or stadium inscribed in its
//     box): a cylinder or stadium, its top edge rounded.
//   - An LED's coloured body: a white base under a clear dome of its colour.
//   - A chip resistor's body: white ceramic under its black top coat.
//   - Anything else: its box, edges rounded by how curved its model is.
//
// Every island is its own shape, even in a row of like ones: std's
// repeat-linear would cost one shape for a row, but its warp (a floor and a
// clamp over all of space) stops the viewport proving any copy absent from
// a cell, so it marched 4x slower than the copies written out (measured on
// a 20-part board: 80 ms against 21 ms for 16 samples at 1600x1000).

import type { MaterialGroup } from "../glb-islands.ts";
import { drawBuzzer, drawCrystal, drawDip, drawDisplay, drawElectrolytic, drawHeatsink, drawInductor, drawTactile, drawTrimpot } from "./components.ts";
import { drawBarrel, drawHeader, drawRj45, drawShroud, drawXt } from "./connectors.ts";
import { boxF, gullWing, moulded, n, pin, roundedBox, rrectG, shell, shroud, sub, zRound, type Section } from "./fields.ts";
import { center, dims, facing, inside, isMetal, isRound, kindOf, largest, LOOK, lookOf, pinColored, pinLook, vol, type Axis, type Out, type PartContext, type Piece, type T } from "./model.ts";

export type Family = "shroud" | "xt" | "rj45" | "barrel" | "header" | "electrolytic" | "inductor" | "display" | "heatsink"
  | "tactile" | "dip" | "buzzer" | "crystal" | "trimpot";

const FAMILY_HINTS: [Family | Section, RegExp][] = [
  ["xt", /\bxt-?(30|60|90)|amass/i],
  ["rj45", /rj-?45|8p8c|hr91\d{4}|magjack|ethernet/i],
  ["barrel", /barrel|\bdc-?0\d\d|\bpj-?0\d\d|dc.?jack|jack.?dc|power.?jack/i],
  ["hdmi", /hdmi/i],
  ["micro", /micro.?usb|usb.?micro|micro.?b\b/i],
  ["rect", /usb.?a\b|usb_?a(f|m|_|\b)|usb2?\.0.?a|type.?a\b/i],
  ["stadium", /usb.?c|type.?c|usbc/i],
  ["shroud", /\bjst|molex|picoblade|\bkk.?254|\bidc|box.?header|\b(b|s|bm|sm)\d+b-(ph|xh|eh|zr|sr|gh)/i],
  ["header", /pin.?row|pin.?header|header.?module|\bheader|pinrow/i],
  ["electrolytic", /electrolytic|\bradial|cp_elec|v-?chip|\balum/i],
  ["inductor", /inductor|choke|cdrh|cd54|cd32|\bsdr\d|\bnr\d{4}|ihlp|ferrite|\bsrr\d/i],
  ["display", /oled|\blcd|display|ssd1306|sh1106|st7735|st7789|ili9341|\btft/i],
  ["heatsink", /heat.?sink|radiator/i],
  ["dip", /dip.?sw|sw.?dip|dip.?switch|switch.?dip/i],
  ["tactile", /push.?button|\btact|\bts-?\d|skqg|\bb3f|evqp|button/i],
  ["buzzer", /buzzer|piezo|beeper|\bhcm\d|\bcem-?\d|\btmb\d|sounder/i],
  ["crystal", /hc-?49|crystal|xtal|oscillator|resonator/i],
  ["trimpot", /potentiometer|trim.?pot|trimmer|\b3362|\brv09/i],
];
const FTYPE_FAMILY: Record<string, Family> = {
  simple_inductor: "inductor", simple_crystal: "crystal", simple_resonator: "crystal", simple_push_button: "tactile",
  simple_potentiometer: "trimpot", simple_pin_header: "header",
};

const STANDARD_IC_PKG = /\b(qfn|vqfn|wqfn|dfn|soic|sop|ssop|tssop|msop|vssop|lqfp|tqfp|qfp|bga|fbga|lga|sot-?\d+|sc-?70|dip)\d*/i;

/** A part's family and its shell's section (for a jack with a metal shell), from what it is called. */
export function familyOf(ctx: Pick<PartContext, "ftype" | "hints" | "footprint">): { family?: Family; section?: Section } {
  const out: { family?: Family; section?: Section } = {};
  if (!ctx.footprint || !STANDARD_IC_PKG.test(ctx.footprint)) {
    for (const [f, re] of FAMILY_HINTS) {
      if (!re.test(ctx.hints ?? "")) continue;
      if (f === "stadium" || f === "hdmi" || f === "micro" || f === "rect") out.section ??= f;
      else out.family ??= f;
    }
  }
  out.family ??= FTYPE_FAMILY[ctx.ftype];
  return out;
}

const DRAW: Record<Family, (all: T[], ctx: PartContext, out: Out) => boolean> = {
  shroud: drawShroud, xt: drawXt, rj45: drawRj45, barrel: drawBarrel, header: drawHeader, electrolytic: drawElectrolytic,
  inductor: drawInductor, display: drawDisplay, heatsink: drawHeatsink, tactile: drawTactile, dip: drawDip,
  buzzer: drawBuzzer, crystal: drawCrystal, trimpot: drawTrimpot,
};

/** The thin axis of a metal plate drilled through (open on both sides of it: a TO-220's tab), if it is one. */
function drilledAxis(t: T): 0 | 1 | undefined {
  const d = dims(t.i), open = t.i.openFaces ?? [];
  return isMetal(t.kind) ? ([0, 1] as const).find((k) => d[k] < 0.3 * Math.min(d[1 - k], d[2])
    && open.some(([a, s]) => a === k && s === 1) && open.some(([a, s]) => a === k && s === -1)) : undefined;
}

/**
 * A measured part's pieces, in its own frame, from its model's islands. Never larger
 * than the model: every field lies inside the island it is drawn from.
 */
export function partPieces(groups: MaterialGroup[], ctx: PartContext, maxPieces = 512): Piece[] {
  let all: T[] = [];
  for (const gr of groups) {
    if (!gr) continue;
    const kind = kindOf(gr.color);
    for (const i of gr.islands) {
      const d = dims(i);
      // A decal on the face (a pad's outline in the model): the board's paint already shows it.
      if (Math.max(...d) < 0.02 || (d[2] <= 0.015 && i.lo[2] >= -0.015 && i.hi[2] <= 0.015)) continue;
      all.push({ i, kind, color: gr.color, slender: d[2] > 3 * Math.max(d[0], d[1]) });
    }
  }
  let { family, section } = familyOf(ctx);
  // A capacitor whose model holds a round can 3 mm across or more is an electrolytic, whatever it is called.
  if (!family && ctx.ftype === "simple_capacitor"
    && all.some((t) => isRound(t.i, 2, 0.9) && Math.min(dims(t.i)[0], dims(t.i)[1]) >= 3 && dims(t.i)[2] >= 2.5)) family = "electrolytic";
  const drawn: Out = { pieces: [], claimed: new Set() };
  const ok = !!family && DRAW[family](all, ctx, drawn);
  const pieces = ok ? drawn.pieces : [], claimed = ok ? drawn.claimed : new Set<T>();
  // The body: the largest plastic island (for the leads round it).
  const body = largest(all.filter((t) => !isMetal(t.kind) && !t.slender));
  all = all.filter((t) => !claimed.has(t));
  const isIcPkg = !!ctx.footprint && STANDARD_IC_PKG.test(ctx.footprint);
  // QFN/DFN perimeter pads sit flush on the body's bottom edge; keep them visible rather than hiding them inside body.
  const isEdgePad = (t: T, b: T) => isMetal(t.kind) && !t.slender
    && t.i.lo[2] <= b.i.lo[2] + 0.02 && dims(t.i)[2] <= 0.35 * dims(b.i)[2]
    && ([0, 1] as const).some((a) => Math.abs(t.i.lo[a] - b.i.lo[a]) <= 0.03 || Math.abs(t.i.hi[a] - b.i.hi[a]) <= 0.03);
  // A shell or upright shroud: any island whose mesh has an open top or open mouth (even if its
  // contacts protrude out the back wall), or a metal housing enclosing a smaller piece with a cable
  // insertion point. A drilled plate is open on both sides of its thin axis: a plate, not a shell.
  const shells = new Set<T>();
  for (const t of all) {
    if (drilledAxis(t) !== undefined) continue;
    if (t.i.openTop || (t.i.openFaces && t.i.openFaces.length > 0)
      || (isMetal(t.kind) && ctx.insertion && t.i.onBox < 0.95 && all.some((u) => u !== t && inside(u.i, t.i) && vol(u.i) < 0.5 * vol(t.i)))) shells.add(t);
  }
  // Islands hidden inside a solid one are not drawn (except flush perimeter metal terminals on QFN/DFN ICs).
  all = all.filter((t) => !all.some((u) => u !== t && !shells.has(u) && vol(u.i) > vol(t.i) && inside(t.i, u.i) && !(u === body && isIcPkg && isEdgePad(t, u))));
  const edgePads = body && isIcPkg ? all.filter((t) => t !== body && isEdgePad(t, body)) : [];
  const diodeBands = body && ctx.ftype === "simple_diode"
    ? all.filter((t) => t !== body && !isMetal(t.kind) && dims(t.i)[2] <= 0.2 * dims(body.i)[2]
      && t.i.lo[2] >= body.i.hi[2] - 0.25 * dims(body.i)[2] && t.i.hi[2] >= body.i.hi[2] - 0.05)
    : [];
  const diodeBandSet = new Set(diodeBands);
  const kinds = new Map<T, string>(); // how each island is drawn
  const leadDir = new Map<T, [0 | 1, 1 | -1]>();
  for (const t of all) {
    const d = dims(t.i);
    if (shells.has(t)) { kinds.set(t, t.i.openTop && !(t.i.openFaces?.length) ? "shroud" : "shell"); continue; }
    if (diodeBandSet.has(t)) { kinds.set(t, "band"); continue; }
    if (t.slender && pinColored(t)) { kinds.set(t, "pin"); continue; }
    if (isMetal(t.kind)) {
      // A gull-wing: on the face, running out from under the side of the body.
      if (body && t.i.lo[2] <= 0.05 && d[2] >= 0.3) {
        const bl = body.i.lo, bh = body.i.hi;
        for (const a of [0, 1] as const) {
          const b = 1 - a;
          const within2 = t.i.lo[b] >= bl[b] - 0.05 && t.i.hi[b] <= bh[b] + 0.05;
          const out = t.i.hi[a] > bh[a] + 0.1 && t.i.lo[a] >= bl[a] - 0.01 && t.i.lo[a] <= bh[a] + 0.2 ? 1
            : t.i.lo[a] < bl[a] - 0.1 && t.i.hi[a] <= bh[a] + 0.01 && t.i.hi[a] >= bl[a] - 0.2 ? -1 : 0;
          if (within2 && out && d[a] >= 0.25) { kinds.set(t, "gull"); leadDir.set(t, [a, out as 1 | -1]); break; }
        }
        if (kinds.has(t)) continue;
      }
      const thin = drilledAxis(t);
      if (thin !== undefined) { kinds.set(t, `plate${thin}`); continue; }
    }
    if (t === body && ctx.ftype === "simple_led") { kinds.set(t, "led"); continue; }
    if (t === body && ctx.ftype === "simple_resistor" && ctx.padCount === 2) { kinds.set(t, "resistor"); continue; }
    if (t.i.onBox < 0.97 && isRound(t.i, 2)) { kinds.set(t, "can"); continue; }
    if (t === body && ((t.i.onBox < 0.9 && t.i.onBox > 0.5)
      || (isIcPkg && !isMetal(t.kind) && ctx.padCount >= 3 && d[2] >= 0.35)
      || (ctx.ftype === "simple_diode" && !isMetal(t.kind) && d[2] >= 0.4))) { kinds.set(t, "moulded"); continue; }
    kinds.set(t, "box");
  }
  const fieldOf = (t: T): Piece[] => {
    const k = kinds.get(t)!;
    const { lo, hi } = t.i, d = dims(t.i);
    const look = lookOf(t.color, t.kind, t.kind === "colored" ? 0.35 : 0.5);
    switch (k) {
      case "shell": {
        // The way it opens, as its port faces; a shell with no open face of its own opens toward the cable insertion point.
        const faces = t.i.openFaces ?? [];
        const candidates: Axis[] = faces.length ? faces : [[0, 1], [0, -1], [1, 1], [1, -1]];
        const [a, s] = (facing(candidates, center(t.i), { ...ctx, declared: ctx.declared?.filter(([ax]) => ax !== 2) })?.axis ?? candidates[0]) as [0 | 1, 1 | -1];
        return [{ field: shell(lo, hi, a, s, section ?? "rect"), look }];
      }
      case "shroud": return [{ field: shroud(lo, hi), look }];
      case "pin": return [{ field: pin(lo, hi, isRound(t.i, 2)), look: pinLook(t) }];
      case "gull": {
        // A lead's strip: about a seventh of its drop (0.15 mm for a SOIC's), never wider than it is broad.
        const [a, s] = leadDir.get(t)!;
        return [{ field: gullWing(lo, hi, a, s, Math.max(0.06, Math.min(0.2, 0.15 * d[2], 0.5 * Math.min(d[0], d[1])))), look }];
      }
      case "plate0": case "plate1": {
        const a = Number(k.slice(5)) as 0 | 1, b = 1 - a, c = center(t.i);
        const r = 0.27 * Math.min(d[b], d[2]);
        const hole = `(move (cylinder-${a === 0 ? "x" : "y"} ${n(r)} ${n(d[a] + 2)}) ${n(c[0])} ${n(c[1])} ${n(c[2])})`;
        return [{ field: sub(roundedBox(lo, hi, Math.min(0.05, 0.2 * d[a])), hole), look }];
      }
      case "can": {
        // Round in plan: a cylinder, or a stadium where it is longer one way; its top edge rounded.
        const m = Math.min(d[0], d[1]);
        return [{ field: zRound(rrectG(d[0], d[1], m / 2 - 1e-3), (lo[0] + hi[0]) / 2, (lo[1] + hi[1]) / 2, lo[2], hi[2], Math.min(0.15 * m, 0.3 * d[2])), look }];
      }
      case "band": return [{ field: boxF(lo, hi), look: LOOK.band }];
      case "moulded": {
        const c = Math.min(0.15, 0.15 * d[2], 0.1 * Math.min(d[0], d[1]));
        const c0 = edgePads.length ? Math.min(0.015, c) : c;
        const bodyCuts = [
          ...(t === body ? edgePads.map((p) => boxF(p.i.lo, p.i.hi)) : []),
          ...(t === body ? diodeBands.map((p) => boxF(p.i.lo, p.i.hi)) : []),
        ];
        const f = sub(moulded(lo, hi, c, c0), ...bodyCuts);
        if (!(ctx.pin1 && ctx.padCount >= 3)) return [{ field: f, look }];
        // A dimple over the corner nearest pad 1, inset from the bevel.
        const inset = Math.min(0.6, 0.22 * Math.min(d[0], d[1])) + c;
        const rr = Math.min(0.3, 0.1 * Math.min(d[0], d[1]));
        const px = Math.max(lo[0] + inset, Math.min(hi[0] - inset, ctx.pin1[0]));
        const py = Math.max(lo[1] + inset, Math.min(hi[1] - inset, ctx.pin1[1]));
        const depth = Math.min(0.05, 0.05 * d[2]);
        return [
          { field: `(subtract ${f} (move (cylinder-z ${n(rr)} ${n(2 * depth)}) ${n(px)} ${n(py)} ${n(hi[2])}))`, look },
          // The dimple's floor, a shade lighter (a disc inside the body's top, under the cut).
          // Its top stands 2 microns proud of the dimple's floor, so the floor's paint is its.
          { field: `(move (cylinder-z ${n(rr * 0.98)} ${n(depth + 0.002)}) ${n(px)} ${n(py)} ${n(hi[2] - 1.5 * depth + 0.001)})`, look: LOOK.dimple },
        ];
      }
      case "led": {
        const zb = lo[2] + 0.35 * d[2];
        const rr = Math.min(0.3 * (hi[2] - zb), 0.25 * Math.min(d[0], d[1]));
        return [
          { field: roundedBox(lo, [hi[0], hi[1], zb], 0.03), look: LOOK.ledBase },
          { field: roundedBox([lo[0], lo[1], zb], hi, rr), look: ctx.ledRgb ? `${ctx.ledRgb} 0 0.12` : lookOf(t.color, "colored", 0.12) },
        ];
      }
      case "resistor": {
        const zc = hi[2] - Math.min(0.06, 0.15 * d[2]);
        return [
          { field: roundedBox(lo, [hi[0], hi[1], zc], 0.02), look: LOOK.ceramic },
          { field: roundedBox([lo[0], lo[1], zc], hi, 0.02), look: LOOK.coat },
        ];
      }
      default: {
        // Rounded by how curved the model is: a crisp box, or a softened one.
        const r = t.i.onBox >= 0.95 ? Math.min(0.05, 0.1 * Math.min(...d)) : 0.3 * Math.min(...d);
        return [{ field: roundedBox(lo, hi, r), look }];
      }
    }
  };
  // Largest first, so a cap on pieces drops the smallest.
  for (const t of [...all].sort((p, q) => vol(q.i) - vol(p.i))) {
    if (pieces.length >= maxPieces) break;
    pieces.push(...fieldOf(t));
  }
  return pieces.slice(0, maxPieces);
}
