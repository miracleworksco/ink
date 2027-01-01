// The pieces of each component's 3D model in tscircuit's GLB: every connected
// island of triangles, per material, as a box in the part's own frame.
//
// tscircuit's GLB holds one node per component, its mesh in
// board-mid-plane scene coordinates with x mirrored (scene x = -pcb x, scene
// y = up, scene z = pcb y) and the part's rotation baked into the vertices.
// Its primitives are grouped by material (a resistor's body, its two
// terminals), and inside a primitive each pin, lead or terminal is an island
// of triangles that shares no vertex with the rest. So an island's box is a
// true piece of the model: a pin, a lead, a cap, a shell. The boxes are
// taken in the part's own frame (origin at its footprint origin on the face
// it sits on, z out of the board, x along its footprint's +x), so a part
// turned 30 degrees keeps tight boxes.

import { glbScene, transform } from "./glb-scene.ts";

export interface Rgb { r: number; g: number; b: number }

export interface Island {
  /** Box in the part's own frame (mm): x0 x1 y0 y1 z0 z1. */
  lo: [number, number, number];
  hi: [number, number, number];
  /** How many vertices it has (a flat plate has few, a curved lens many). */
  verts: number;
  /** For a curved island: the fraction of its vertices on the side faces of its box (1 for a box). */
  onBox: number;
  /** Side faces ([axis 0=x|1=y, sign +1|-1]) open from the island's centre (e.g. a hollow connector mouth). */
  openFaces?: [0 | 1, 1 | -1][];
  /** With no side open: open upward from its centre, out of the board (a vertical receptacle's cavity). */
  openTop?: true;
  /** Mouth coordinate along each open axis (`"${axis}:${sign}"`), immune to off-axis welded tabs. */
  openCoord?: Record<string, number>;
  /** Exact mouth centre in the part's own frame (`"${axis}:${sign}"`) when an opening sits off-centre in its housing. */
  openCenter?: Record<string, [number, number, number]>;
  /**
   * Per axis (x, y, z), the fraction of its vertices within the stadium inscribed in its box's
   * section across that axis: 1 for a cylinder (or stadium) along that axis, well under 1 for a box.
   */
  round?: [number, number, number];
}

/** The fraction of points within the stadium inscribed in the box lo..hi, across axis k. */
function roundness(pts: number[][], lo: number[], hi: number[], k: number): number {
  const [i, j] = [0, 1, 2].filter((m) => m !== k);
  const ci = (lo[i] + hi[i]) / 2, cj = (lo[j] + hi[j]) / 2;
  let A = (hi[i] - lo[i]) / 2, B = (hi[j] - lo[j]) / 2;
  const swap = B > A;
  if (swap) [A, B] = [B, A];
  if (!(B > 1e-6)) return 0;
  const tol = 0.02 * B + 1e-4;
  let inside = 0;
  for (const p of pts) {
    let u = Math.abs(p[i] - ci), v = Math.abs(p[j] - cj);
    if (swap) [u, v] = [v, u];
    if (Math.hypot(Math.max(u - (A - B), 0), v) <= B + tol) inside++;
  }
  return inside / pts.length;
}

export interface MaterialGroup {
  color: Rgb;
  alpha: number;
  islands: Island[];
}

/** Placement of a part: footprint origin, rotation (deg), layer, and the board thickness. */
export interface Placement { x: number; y: number; rotation: number; layer: "top" | "bottom"; thickness: number }

/** The two axes across each axis. */
const ACROSS = [[1, 2], [0, 2], [0, 1]] as const;

function mouthCoord(
  a: 0 | 1 | 2, s: 1 | -1, tris: [number[], number[], number[]][], lo: number[], hi: number[],
  cb: number, ce: number,
): number {
  const [b, e] = ACROSS[a];
  // Find the furthest reach along (a, s) on each of the four rim bands crossing the mouth's
  // centrelines (b = cb or e = ce). Single or paired off-axis tabs do not cross the centrelines.
  let roof = -Infinity, floor = -Infinity, left = -Infinity, right = -Infinity;
  for (const [p0, p1, p2] of tris) {
    const v = Math.max(s * p0[a], s * p1[a], s * p2[a]);
    const bLo = Math.min(p0[b], p1[b], p2[b]), bHi = Math.max(p0[b], p1[b], p2[b]);
    const eLo = Math.min(p0[e], p1[e], p2[e]), eHi = Math.max(p0[e], p1[e], p2[e]);
    if (bLo <= cb + 1e-6 && bHi >= cb - 1e-6) {
      const avgE = (p0[e] + p1[e] + p2[e]) / 3;
      if (avgE >= ce && v > roof) roof = v;
      if (avgE <= ce && v > floor) floor = v;
    }
    if (eLo <= ce + 1e-6 && eHi >= ce - 1e-6) {
      const avgB = (p0[b] + p1[b] + p2[b]) / 3;
      if (avgB <= cb && v > left) left = v;
      if (avgB >= cb && v > right) right = v;
    }
  }
  const bands = [roof, floor, left, right].filter(Number.isFinite);
  return bands.length ? s * Math.min(...bands) : s > 0 ? hi[a] : lo[a];
}

/**
 * The faces of an island's box with an opening: first probed by a 3x3 centred grid (clears
 * interior tongues, pins, and centre ribs), then—for any face still closed at the centre—by a
 * full-bounds interior grid requiring 4-sided wall enclosure so off-centre connector mouths
 * (e.g. side-offset USB/JST cavities) are found without false-triggering on exterior L-steps.
 * Checking against all triangles of the component ensures a separate rear cap primitive closes
 * the back face.
 */
function detectOpenFaces(
  lo: number[], hi: number[], ownTris: [number[], number[], number[]][], allTris: [number[], number[], number[]][],
): { sides: [0 | 1, 1 | -1][]; top: boolean; openCoord?: Record<string, number>; openCenter?: Record<string, [number, number, number]> } {
  const c = [0, 1, 2].map((k) => (lo[k] + hi[k]) / 2);
  const d = [0, 1, 2].map((k) => hi[k] - lo[k]);
  const margin = d.map((v) => Math.max(0.15 * v, 0.25) + 1e-3);
  const tris = allTris.filter(([p0, p1, p2]) =>
    [0, 1, 2].every((k) => Math.max(p0[k], p1[k], p2[k]) >= lo[k] - margin[k] && Math.min(p0[k], p1[k], p2[k]) <= hi[k] + margin[k]));
  // A line's intersections depend only on its transverse coordinates. Both directions
  // and every starting depth on that line can use the same triangle projections.
  const intersections = (a: 0 | 1 | 2, q: number[], list = tris) => {
    const [b, e] = ACROSS[a];
    const hits: number[] = [];
    for (const [p0, p1, p2] of list) {
      const b0 = p0[b] - q[b], z0 = p0[e] - q[e];
      const b1 = p1[b] - q[b], z1 = p1[e] - q[e];
      const b2 = p2[b] - q[b], z2 = p2[e] - q[e];
      const c0 = b0 * z1 - z0 * b1;
      const c1 = b1 * z2 - z1 * b2;
      const c2 = b2 * z0 - z2 * b0;
      const area = c0 + c1 + c2;
      if (Math.abs(area) < 1e-12) continue;
      if (!((c0 >= -1e-9 && c1 >= -1e-9 && c2 >= -1e-9) || (c0 <= 1e-9 && c1 <= 1e-9 && c2 <= 1e-9))) continue;
      hits.push((c1 * p0[a] + c2 * p1[a] + c0 * p2[a]) / area);
    }
    return hits;
  };
  const nearest = (hits: number[], from: number, s: 1 | -1, minAlong: number, maxAlong: number) => {
    let best = Infinity;
    for (const hit of hits) {
      const dist = s * (hit - from);
      if (dist > minAlong && dist <= maxAlong && dist < best) best = dist;
    }
    return best;
  };
  const walls = (a: 0 | 1 | 2, q: number[]) => {
    const hits = intersections(a, q, ownTris);
    const neg = nearest(hits, q[a], -1, 1e-4, q[a] - lo[a] + 1e-3);
    const pos = nearest(hits, q[a], 1, 1e-4, hi[a] - q[a] + 1e-3);
    if (neg < Infinity && pos < Infinity) return [q[a] - neg, q[a] + pos];
  };
  const CENTER = [0, -0.15, 0.15];
  const OFF_GRID = [-0.42, -0.32, -0.22, -0.1, 0, 0.1, 0.22, 0.32, 0.42];
  const OFF_Z = [-0.36, -0.24, -0.12, 0, 0.12, 0.24, 0.36];
  const sides: [0 | 1, 1 | -1][] = [];
  let top = false;
  const openCoord: Record<string, number> = {};
  const openCenter: Record<string, [number, number, number]> = {};
  for (const a of [0, 1, 2] as const) {
    if (a === 2 && sides.length) break;
    const [b, e] = ACROSS[a];
    const grid = (fB: number[], fE: number[]) => fB.flatMap((fb) => fE.map((fe) => {
      const q = [...c];
      q[b] += fb * d[b]; q[e] += fe * d[e];
      return q;
    }));
    const signs: (1 | -1)[] = a === 2 ? [1] : [1, -1];
    const faces = signs.map((s) => ({ s, edge: s > 0 ? hi[a] : lo[a], centered: false, bMin: Infinity, bMax: -Infinity, eMin: Infinity, eMax: -Infinity }));
    const reach = Math.max(0.65 * d[a], 0.5 * d[a] + 0.25);
    for (const q of grid(CENTER, e === 2 ? [0, -0.2, 0.2] : CENTER)) {
      const hits = intersections(a, q);
      for (const face of faces) {
        if (nearest(hits, c[a], face.s, 0.05 * d[a], reach) === Infinity) face.centered = true;
      }
      if (faces.every((f) => f.centered)) break;
    }
    // An off-centre opening must be unobstructed by any part of the component
    // and enclosed on all four transverse sides by this island's own walls.
    const closed = faces.filter((f) => !f.centered);
    if (closed.length) for (const q of grid(OFF_GRID, e === 2 ? OFF_Z : OFF_GRID)) {
      const hits = intersections(a, q);
      for (const face of closed) for (const depth of [0, 0.25, 0.4]) {
        const { s } = face;
        q[a] = c[a] + s * depth * d[a];
        const maxOut = s * (face.edge - q[a]) + Math.max(0.15 * d[a], 0.25);
        if (nearest(hits, q[a], s, 0.02 * d[a], maxOut) < Infinity) continue;
        const spanB = walls(b, q);
        if (!spanB) continue;
        const spanE = walls(e, q);
        if (!spanE) continue;
        face.bMin = Math.min(face.bMin, spanB[0]); face.bMax = Math.max(face.bMax, spanB[1]);
        face.eMin = Math.min(face.eMin, spanE[0]); face.eMax = Math.max(face.eMax, spanE[1]);
      }
    }
    for (const { s, centered, bMin, bMax, eMin, eMax } of faces) {
      if (!centered && bMin === Infinity) continue;
      const cb = centered ? c[b] : (bMin + bMax) / 2, ce = centered ? c[e] : (eMin + eMax) / 2;
      const key = `${a}:${s}`;
      const coord = mouthCoord(a, s, ownTris, lo, hi, cb, ce);
      if (a === 2) top = true;
      else sides.push([a, s]);
      openCoord[key] = coord;
      if (!centered) {
        const ctr: [number, number, number] = [0, 0, 0];
        ctr[a] = coord; ctr[b] = cb; ctr[e] = ce;
        openCenter[key] = ctr;
      }
    }
  }
  return {
    sides, top,
    ...(Object.keys(openCoord).length ? { openCoord } : {}),
    ...(Object.keys(openCenter).length ? { openCenter } : {}),
  };
}

const COMPONENTS: Record<number, number> = { SCALAR: 1, VEC2: 2, VEC3: 3, VEC4: 4 } as any;

/** cos and sin of an angle in degrees, exact (0, 1, -1) at a multiple of 90. */
function cosSin(deg: number): [number, number] {
  const a = (deg * Math.PI) / 180;
  if (Math.abs(deg / 90 - Math.round(deg / 90)) < 1e-9) return [Math.round(Math.cos(a)) || 0, Math.round(Math.sin(a)) || 0];
  return [Math.cos(a), Math.sin(a)];
}

/** The part's own frame to board (ink) coordinates, toLocal's inverse; with translate false, a direction. */
export function toBoard(p: Placement, translate = true): (x: number, y: number, z: number) => [number, number, number] {
  const top = p.layer === "top";
  const [c, s] = cosSin(top ? p.rotation : p.rotation + 180);
  const [ox, oy, oz] = translate ? [p.x, p.y, top ? p.thickness : 0] : [0, 0, 0];
  return (x, y, z) => {
    const v = top ? y : -y; // redo rot-x 180
    return [ox + c * x - s * v, oy + s * x + c * v, oz + (top ? z : -z)];
  };
}

/** Board (ink) coordinates to the part's own frame: the inverse of its comp-<name> frame. */
export function toLocal(p: Placement): (x: number, y: number, z: number) => [number, number, number] {
  // top: local -> board is rot-z(rotation) then move (x, y, t).
  // bottom: rot-x 180, rot-z(rotation + 180), move (x, y, 0).
  const top = p.layer === "top";
  const [c, s] = cosSin(top ? p.rotation : p.rotation + 180);
  const z0 = top ? p.thickness : 0;
  return (x, y, z) => {
    const dx = x - p.x, dy = y - p.y, dz = z - z0;
    const u = c * dx + s * dy, v = -s * dx + c * dy; // undo rot-z
    return top ? [u, v, dz] : [u, -v, -dz]; // undo rot-x 180
  };
}

/**
 * Per pcb_component_id, its model's islands by material, in the part's own frame.
 * place: the placement of each component id (parts not listed are skipped). A part whose
 * model is not read whole (past maxVerts, or a primitive that is not triangles) is left
 * out, so it is drawn as its envelope rather than missing a piece.
 */
export function glbIslands(glb: Uint8Array, place: Map<string, Placement>, maxVerts = 400_000): Map<string, MaterialGroup[]> {
  const { g, bin, forEachComponentNode } = glbScene(glb);
  const bdv = new DataView(bin.buffer, bin.byteOffset, bin.byteLength);
  const read = (i: number): number[][] => {
    const a = g.accessors[i];
    if (a.bufferView === undefined || a.sparse) return [];
    const bv = g.bufferViews[a.bufferView];
    const n = COMPONENTS[a.type] ?? 1;
    const size = ({ 5126: 4, 5125: 4, 5123: 2, 5121: 1, 5122: 2, 5120: 1 } as Record<number, number>)[a.componentType];
    const stride = bv.byteStride || size * n;
    const start = (bv.byteOffset ?? 0) + (a.byteOffset ?? 0);
    const get = (o: number) => {
      switch (a.componentType) {
        case 5126: return bdv.getFloat32(o, true);
        case 5125: return bdv.getUint32(o, true);
        case 5123: return bdv.getUint16(o, true);
        case 5121: return bdv.getUint8(o);
        case 5122: return bdv.getInt16(o, true);
        default: return bdv.getInt8(o);
      }
    };
    const out: number[][] = [];
    for (let k = 0; k < a.count; k++) {
      const row: number[] = [];
      for (let j = 0; j < n; j++) row.push(get(start + k * stride + j * size));
      out.push(row);
    }
    return out;
  };
  type RawBox = { lo: number[]; hi: number[]; pts: number[][]; tris: [number[], number[], number[]][] };
  type RawGroup = { color: Rgb; alpha: number; boxes: RawBox[] };
  const raw = new Map<string, RawGroup[]>();
  const compTris = new Map<string, [number[], number[], number[]][]>();
  const partial = new Set<string>();
  let budget = maxVerts;
  forEachComponentNode((id, n, m) => {
    const pl = place.get(id);
    if (pl && n.mesh !== undefined) {
      const local = toLocal(pl);
      const t = pl.thickness;
      const groups = raw.get(id) ?? [];
      const allTris = compTris.get(id) ?? [];
      for (const prim of g.meshes[n.mesh].primitives) {
        if (prim.mode !== undefined && prim.mode !== 4) { partial.add(id); continue; } // triangles only
        const pos = read(prim.attributes.POSITION);
        if (!pos.length) continue;
        if (pos.length > budget) { partial.add(id); continue; }
        budget -= pos.length;
        const idx = prim.indices !== undefined ? read(prim.indices).map((r) => r[0]) : pos.map((_, k) => k);
        // World (scene) -> board -> part frame.
        const pts = pos.map(([px, py, pz]) => {
          const [wx, wy, wz] = transform(m, px, py, pz);
          return local(-wx, wz, wy + t / 2);
        });
        // Weld coincident vertices (a mesh repeats a corner per face), then join triangles.
        const key = new Map<string, number>();
        const weld = pts.map(([x, y, z]) => {
          const k = `${Math.round(x * 1e4)},${Math.round(y * 1e4)},${Math.round(z * 1e4)}`;
          let w = key.get(k);
          if (w === undefined) { w = key.size; key.set(k, w); }
          return w;
        });
        const parent = Array.from({ length: key.size }, (_, k) => k);
        const find = (x: number) => { while (parent[x] !== x) { parent[x] = parent[parent[x]]; x = parent[x]; } return x; };
        for (let k = 0; k + 2 < idx.length; k += 3) {
          const a = find(weld[idx[k]]), b = find(weld[idx[k + 1]]), c = find(weld[idx[k + 2]]);
          parent[b] = a; parent[find(c)] = a;
        }
        const boxes = new Map<number, RawBox>();
        const used = new Set<number>(idx);
        for (const v of used) {
          const r = find(weld[v]);
          const p = pts[v];
          const b = boxes.get(r) ?? { lo: [Infinity, Infinity, Infinity], hi: [-Infinity, -Infinity, -Infinity], pts: [], tris: [] };
          for (let k = 0; k < 3; k++) { b.lo[k] = Math.min(b.lo[k], p[k]); b.hi[k] = Math.max(b.hi[k], p[k]); }
          b.pts.push(p);
          boxes.set(r, b);
        }
        for (let k = 0; k + 2 < idx.length; k += 3) {
          const tri: [number[], number[], number[]] = [pts[idx[k]], pts[idx[k + 1]], pts[idx[k + 2]]];
          const b = boxes.get(find(weld[idx[k]]));
          if (b) b.tris.push(tri);
          allTris.push(tri);
        }
        const valid = [...boxes.values()].filter((b) => !b.hi.some((h, k) => h - b.lo[k] < 1e-6));
        const mat = prim.material !== undefined ? g.materials?.[prim.material] : undefined;
        const f = mat?.pbrMetallicRoughness?.baseColorFactor ?? [0.5, 0.5, 0.5, 1];
        if (valid.length) groups.push({ color: { r: f[0], g: f[1], b: f[2] }, alpha: f[3] ?? 1, boxes: valid });
      }
      raw.set(id, groups);
      compTris.set(id, allTris);
    }
  });
  const boxVol = (b: RawBox) => (b.hi[0] - b.lo[0]) * (b.hi[1] - b.lo[1]) * (b.hi[2] - b.lo[2]);
  const containsBox = (outer: RawBox, inner: RawBox) => [0, 1, 2].every((k) => inner.lo[k] >= outer.lo[k] - 1e-3 && inner.hi[k] <= outer.hi[k] + 1e-3);
  const out = new Map<string, MaterialGroup[]>();
  for (const [id, groups] of raw) {
    if (partial.has(id)) continue;
    const allTris = compTris.get(id) ?? [];
    const flatBoxes = groups.flatMap((gr) => gr.boxes);
    // Only the top-8 largest islands can be a hollow housing/shell, keeping detection O(N) even
    // when a connector has thousands of equal-volume disconnected contacts.
    const ranked = [...flatBoxes].sort((a, b) => boxVol(b) - boxVol(a));
    const largest = ranked[0];
    const maxVol = largest ? boxVol(largest) : 0;
    const isThinPlate = (b: RawBox) => {
      const d = [0, 1, 2].map((k) => b.hi[k] - b.lo[k]);
      return ([0, 1] as const).some((k) => d[k] < 0.3 * Math.min(d[1 - k], d[2]));
    };
    const candidates = new Set<RawBox>();
    for (const b of ranked.slice(0, 8)) {
      if (b.tris.length < 12) continue;
      const v = boxVol(b);
      // Include the largest housing, enclosing shells, and thin plates (e.g. a TO-220's drilled tab),
      // never small curved leads like SOIC gull-wings whose crook is empty at the box centre.
      if (b === largest || (v >= 0.05 * maxVol && (isThinPlate(b) || flatBoxes.some((u) => u !== b && boxVol(u) < 0.5 * v && containsBox(b, u))))) {
        candidates.add(b);
      }
    }
    out.set(id, groups.map((gr) => ({
      color: gr.color,
      alpha: gr.alpha,
      islands: gr.boxes.map((b) => {
        const tol = 0.02 * Math.min(...b.hi.map((h, k) => h - b.lo[k]));
        const onBox = b.pts.filter((p) => p.some((v, k) => Math.abs(v - b.lo[k]) <= tol || Math.abs(v - b.hi[k]) <= tol)).length / b.pts.length;
        const round = [0, 1, 2].map((k) => Math.round(roundness(b.pts, b.lo, b.hi, k) * 1000) / 1000) as Island["round"];
        const open = candidates.has(b) ? detectOpenFaces(b.lo, b.hi, b.tris, allTris) : { sides: [], top: false };
        return {
          lo: b.lo as Island["lo"], hi: b.hi as Island["hi"], verts: b.pts.length, onBox, round,
          ...(open.sides.length ? { openFaces: open.sides } : {}),
          ...(open.top ? { openTop: true as const } : {}),
          ...(open.openCoord ? { openCoord: open.openCoord } : {}),
          ...(open.openCenter ? { openCenter: open.openCenter } : {}),
        };
      }),
    })));
  }
  return out;
}
