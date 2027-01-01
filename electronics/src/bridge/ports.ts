// Connector port-direction probing (portOf / portFrame) and per-part 3D model island drawing.

import { pointInPoly, r6 } from "../geom.ts";
import { glbIslands, toBoard, toLocal, type Island, type MaterialGroup, type Placement } from "../glb-islands.ts";
import { center, facing, partPieces, vol, type Axis, type PartContext, type Piece } from "../part-sdf.ts";
import { boardOf, boardRect, isMeasured, ledColor, num, type BoardInfo, type CircuitJson, type Part, type Port, type PortDirection } from "./types.ts";

/** Distance from (cx, cy) along (dx, dy) to the closed polygon pts, or Infinity when the ray misses it. */
export function rayToOutline(pts: { x: number; y: number }[], cx: number, cy: number, dx: number, dy: number): number {
  let best = Infinity;
  for (let i = 0; i < pts.length; i++) {
    const a = pts[i], b = pts[(i + 1) % pts.length];
    const ex = b.x - a.x, ey = b.y - a.y;
    const den = dx * ey - dy * ex;
    if (Math.abs(den) < 1e-12) continue;
    const t = ((a.x - cx) * ey - (a.y - cy) * ex) / den;
    const u = ((a.x - cx) * dy - (a.y - cy) * dx) / den;
    if (t >= 0 && u >= 0 && u <= 1) best = Math.min(best, t);
  }
  return best;
}

function placementOf(p: Part, t: number): Placement {
  return { x: p.x, y: p.y, rotation: p.rotation, layer: p.layer, thickness: t };
}

/** Each measured part's model, island by island, in its own frame. */
export function modelsOf(parts: Part[], glb: Uint8Array | null, t: number): Map<string, MaterialGroup[]> {
  if (!glb) return new Map();
  const place = new Map(parts.filter(isMeasured).map((p) => [p.id, placementOf(p, t)]));
  try { return glbIslands(glb, place); } catch { return new Map(); }
}

export const INSERTION: Record<string, [number, number, number]> = {
  from_left: [-1, 0, 0], from_x_neg: [-1, 0, 0],
  from_right: [1, 0, 0], from_x_pos: [1, 0, 0],
  from_top: [0, 1, 0], from_front: [0, 1, 0], from_y_pos: [0, 1, 0],
  from_bottom: [0, -1, 0], from_back: [0, -1, 0], from_y_neg: [0, -1, 0],
  from_above: [0, 0, 1], from_z_pos: [0, 0, 1],
  from_below: [0, 0, -1], from_z_neg: [0, 0, -1],
};
const AXES: Axis[] = [[0, 1], [0, -1], [1, 1], [1, -1], [2, 1], [2, -1]];

export function contextOf(cj: CircuitJson, p: Part, t: number): PartContext {
  const pl = placementOf(p, t);
  const local = toLocal(pl);
  const pads = cj.filter((e) => (e.type === "pcb_smtpad" || e.type === "pcb_plated_hole") && e.pcb_component_id === p.id);
  const pcbPorts = new Map(cj.filter((e) => e.type === "pcb_port" && e.pcb_component_id === p.id).map((e) => [e.pcb_port_id, e]));
  const srcPorts = new Map(cj.filter((e) => e.type === "source_port" && e.source_component_id === p.sourceId).map((e) => [e.source_port_id, e]));
  const padHints = (e: any): string[] => {
    const out: string[] = [];
    for (const h of e.port_hints ?? []) if (typeof h === "string") out.push(h.toLowerCase());
    const pp = e.pcb_port_id ? pcbPorts.get(e.pcb_port_id) : undefined;
    const sp = pp?.source_port_id ? srcPorts.get(pp.source_port_id) : undefined;
    if (typeof sp?.name === "string") out.push(sp.name.toLowerCase());
    for (const h of sp?.port_hints ?? []) if (typeof h === "string") out.push(h.toLowerCase());
    return out;
  };
  const hinted = (...hs: string[]) => pads.find((e) => padHints(e).some((h) => hs.includes(h)));
  const one = hinted("1", "pin1");
  const neg = hinted("neg", "negative", "cathode", "minus", "-") ?? hinted("2", "pin2");
  const pc = cj.find((e) => e.type === "pcb_component" && e.pcb_component_id === p.id);
  const ins = pc?.cable_insertion_center;
  const named = INSERTION[pc?.insertion_direction];
  const turn = toBoard(pl, false);
  const declared = named && AXES.filter(([a, s]) => {
    const u = [0, 0, 0];
    u[a] = s;
    const d = turn(u[0], u[1], u[2]);
    return d[0] * named[0] + d[1] * named[1] + d[2] * named[2] >= Math.SQRT1_2 - 1e-9;
  });
  const xy = (x: number, y: number): [number, number] => { const q = local(x, y, p.layer === "top" ? t : 0); return [q[0], q[1]]; };
  const padPts = pads.filter((e) => typeof e.x === "number" && typeof e.y === "number").map((e) => xy(e.x, e.y));
  const padCenter: [number, number] | undefined = padPts.length
    ? [padPts.reduce((a, q) => a + q[0], 0) / padPts.length, padPts.reduce((a, q) => a + q[1], 0) / padPts.length]
    : undefined;
  return {
    ftype: p.ftype,
    padCount: pads.length,
    ...(p.ftype === "simple_led" ? { ledRgb: ledColor(p.color).replace(/ 0 0\.3$/, "") } : {}),
    ...(one && typeof one.x === "number" ? { pin1: xy(one.x, one.y) } : {}),
    ...(neg && typeof neg.x === "number" ? { neg: xy(neg.x, neg.y) } : {}),
    ...(p.footprint ? { footprint: p.footprint } : {}),
    hints: [p.footprint, p.mpn, p.model?.replace(/^.*[\\/]/, "")].filter(Boolean).join(" "),
    ...(padCenter ? { padCenter } : {}),
    ...(ins && typeof ins.x === "number" ? { insertion: xy(ins.x, ins.y) } : {}),
    ...(declared?.length ? { declared } : {}),
  };
}

/** Each measured part's model island by island, what else is known of it, and the pieces drawn from them, in its own frame. */
export function drawParts(cj: CircuitJson, parts: Part[], glb: Uint8Array | null, preModels?: Map<string, MaterialGroup[]>): Map<string, { groups: MaterialGroup[]; ctx: PartContext; pieces: Piece[] }> {
  const t = boardOf(cj).thickness;
  const models = preModels ?? modelsOf(parts, glb, t);
  const out = new Map<string, { groups: MaterialGroup[]; ctx: PartContext; pieces: Piece[] }>();
  for (const p of parts.filter(isMeasured)) {
    const groups = models.get(p.id) ?? [], ctx = contextOf(cj, p, t);
    out.set(p.id, { groups, ctx, pieces: partPieces(groups, ctx) });
  }
  return out;
}

/** The tops of a part's pins that stand up from the board, in the board's coordinates: on a wire's way into its mouth. */
export function pinTips(p: Part, model: MaterialGroup[] = [], thickness: number): [number, number, number][] {
  const at = toBoard(placementOf(p, thickness));
  return model.flatMap((g) => g.islands)
    .filter((i) => i.hi[2] - i.lo[2] > 3 * Math.max(i.hi[0] - i.lo[0], i.hi[1] - i.lo[1]))
    .map((i) => at((i.lo[0] + i.hi[0]) / 2, (i.lo[1] + i.hi[1]) / 2, i.hi[2]));
}

/** Where a connector mates, and which way. */
export function portOf(p: Part, b: BoardInfo, model: MaterialGroup[] = [], ctx?: PartContext, direction?: PortDirection): Port {
  const t = b.thickness;
  const bx = p.box;
  const name = `port-${p.ident}`;
  const outline = b.outline ?? boardRect(b);
  const cx = (bx.x0 + bx.x1) / 2, cy = (bx.y0 + bx.y1) / 2;
  const dirs: [number, number, number][] = [[1, 0, (bx.x1 - bx.x0) / 2], [-1, 0, (bx.x1 - bx.x0) / 2], [0, 1, (bx.y1 - bx.y0) / 2], [0, -1, (bx.y1 - bx.y0) / 2]];
  let best: { d: [number, number]; gap: number } | null = null;
  for (const [dx, dy, half] of dirs) {
    const gap = rayToOutline(outline, cx, cy, dx, dy) - half;
    if (Number.isFinite(gap) && (!best || gap < best.gap)) best = { d: [dx, dy], gap };
  }
  const zLo = p.layer === "top" ? Math.max(bx.z0, t) : bx.z0;
  const zHi = p.layer === "top" ? bx.z1 : Math.min(bx.z1, 0);
  const zMid = (zLo + zHi) / 2;
  const nearest = best ? r6(best.gap) : null;
  const pl = placementOf(p, t);
  const islands = model.flatMap((g) => g.islands);
  const housing = islands.length ? islands.reduce((a, i) => (vol(i) > vol(a) ? i : a)) : undefined;
  const upright = (i: Island) => i.hi[2] > housing!.hi[2] + 0.5 && i.hi[2] - i.lo[2] > 3 * Math.max(i.hi[0] - i.lo[0], i.hi[1] - i.lo[1]);
  // Vertical mating pins standing inside a shrouded upright header (e.g. JST-XH whose front
  // polarizing slot opens a side ray probe even though its pins stand vertically toward +z).
  const inHousingPlan = (i: Island) => i.lo[0] >= housing!.lo[0] - 0.05 && i.hi[0] <= housing!.hi[0] + 0.05
    && i.lo[1] >= housing!.lo[1] - 0.05 && i.hi[1] <= housing!.hi[1] + 0.05;
  const shroudedPins = housing
    ? islands.filter((i) => i !== housing && inHousingPlan(i)
      && i.hi[2] > housing.lo[2] + 0.55 * (housing.hi[2] - housing.lo[2])
      && i.hi[2] - i.lo[2] > 3 * Math.max(i.hi[0] - i.lo[0], i.hi[1] - i.lo[1]))
    : [];
  const hasHorizContact = housing
    ? islands.some((i) => i !== housing && Math.max(i.hi[0] - i.lo[0], i.hi[1] - i.lo[1]) > 2.5 * (i.hi[2] - i.lo[2])
      && i.hi[2] > housing.lo[2] + 0.2 * (housing.hi[2] - housing.lo[2]))
    : false;
  const uprightShroud = shroudedPins.length >= 2 && !hasHorizContact;
  const openings: Axis[] = uprightShroud
    ? [[2, 1]]
    : housing?.openFaces ?? (housing && (housing.openTop || islands.some(upright)) ? [[2, 1]] : []);
  const centre = housing ? center(housing) : toLocal(pl)(cx, cy, zMid);
  const f = direction
    ? { axis: ["xyz".indexOf(direction[1]), direction[0] === "+" ? 1 : -1] as Axis, source: "contract" as const }
    : ctx ? facing(openings, centre, ctx) : null;
  if (f) {
    const [a, s] = f.axis;
    const u: [number, number, number] = [0, 0, 0];
    u[a] = s;
    const out = toBoard(pl, false)(...u).map((v) => (Math.abs(v) < 1e-12 ? 0 : v)) as [number, number, number];
    let o: number[], m: number[];
    if (housing) {
      const oc = housing.openCenter?.[`${a}:${s}`];
      const q = oc ? [...oc] : [...centre];
      if (!oc) {
        if (a === 2 && s > 0 && !housing.openTop) {
          const pins = islands.filter(upright);
          q[2] = pins.length ? Math.max(housing.hi[2], ...pins.map((i) => i.hi[2])) : housing.hi[2];
        } else {
          // When no recessed opening coordinate was detected (e.g. solid multi-island FPC housings
          // whose base flange extends past the main body), flush the port origin to the outermost
          // model face in direction (a, s) so routed cables do not start inside the connector's box.
          q[a] = housing.openCoord?.[`${a}:${s}`]
            ?? (s > 0 ? Math.max(...islands.map((i) => i.hi[a])) : Math.min(...islands.map((i) => i.lo[a])));
        }
      }
      const mLocal = oc ? [a === 0 ? centre[0] : oc[0], a === 1 ? centre[1] : oc[1], a === 2 ? centre[2] : oc[2]] : centre;
      o = toBoard(pl)(q[0], q[1], q[2]);
      m = toBoard(pl)(mLocal[0], mLocal[1], mLocal[2]);
    } else {
      const hx = (bx.x1 - bx.x0) / 2, hy = (bx.y1 - bx.y0) / 2;
      const tx = Math.abs(out[0]) > 1e-12 ? hx / Math.abs(out[0]) : Infinity;
      const ty = Math.abs(out[1]) > 1e-12 ? hy / Math.abs(out[1]) : Infinity;
      const reach = Math.min(tx, ty);
      o = out[2] ? [cx, cy, out[2] > 0 ? bx.z1 : bx.z0] : [cx + reach * out[0], cy + reach * out[1], zMid];
      m = [cx, cy];
    }
    let edgeGap: number | null = nearest;
    if (!out[2]) {
      const insideBoard = pointInPoly({ x: m[0], y: m[1] }, outline);
      const edgeAlong = insideBoard
        ? rayToOutline(outline, m[0], m[1], out[0], out[1])
        : -rayToOutline(outline, m[0], m[1], -out[0], -out[1]);
      edgeGap = Number.isFinite(edgeAlong) ? r6(edgeAlong - ((o[0] - m[0]) * out[0] + (o[1] - m[1]) * out[1])) : null;
    }
    const conflict = direction && ctx?.declared?.length && !ctx.declared.some(([axis, sign]) => axis === a && sign === s);
    return { name, part: p.name, origin: [r6(o[0]), r6(o[1]), r6(o[2])], outward: out, edgeGap, source: f.source,
      ...(conflict ? { footprintConflict: true } : {}) };
  }
  if (best && best.gap <= 2) {
    const [dx, dy] = best.d;
    const ox = dx > 0 ? bx.x1 : dx < 0 ? bx.x0 : cx, oy = dy > 0 ? bx.y1 : dy < 0 ? bx.y0 : cy;
    return { name, part: p.name, origin: [r6(ox), r6(oy), r6(zMid)], outward: [dx, dy, 0], edgeGap: nearest, source: "board-edge" };
  }
  return p.layer === "top"
    ? { name, part: p.name, origin: [r6(cx), r6(cy), r6(bx.z1)], outward: [0, 0, 1], edgeGap: nearest, source: "board-face" }
    : { name, part: p.name, origin: [r6(cx), r6(cy), r6(bx.z0)], outward: [0, 0, -1], edgeGap: nearest, source: "board-face" };
}

export function portFrame(q: Pick<Port, "name" | "origin" | "outward">): string {
  const [x, y, z] = q.origin.map(num);
  const [dx, dy, dz] = q.outward;
  if (dz > 0) return `  (frame ${q.name} (at (move ${x} ${y} ${z})))`;
  if (dz < 0) return `  (frame ${q.name} (at (rot-x 180) (move ${x} ${y} ${z})))`;
  const turn = ((r6((Math.atan2(dy, dx) * 180) / Math.PI + 90) % 360) + 360) % 360;
  return `  (frame ${q.name} (at (rot-x 90)${turn ? ` (rot-z ${num(turn)})` : ""} (move ${x} ${y} ${z})))`;
}
