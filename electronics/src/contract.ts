// Ink -> board: board-contract.json holds the mechanical constraints an
// enclosure puts on a PCB. contractToTsx turns it into a module the board's
// .tsx imports (so the PCB is built from it), and checkContract checks a
// compiled board against it, reporting each drift in mm.
//
// Match authored features by name. For unnamed or older Circuit JSON,
// match one to one by whole shape (position, size, outline, layers):
// as many pairs within tolerance as can be, then the least total drift.
// Each pair is then compared whole: a shape's every boundary point.

import type { CopperOptions, ElectricalOptions, ErcOptions } from "./erc/types.ts";
import { validateThermal } from "./erc/thermal.ts";
import { validateElectrical } from "./erc/voltage.ts";
import { createHash } from "node:crypto";
import { CONNECTOR_ROLES, PORT_DIRECTIONS, type Port, type PortDirection, boardOf, byType, mountingHoles, type CircuitJson, type Part } from "./bridge.ts";
import { dist2 as dist, pointInPoly, r6, signedPolyDist, uniqueName, type Pt2 as Pt } from "./geom.ts";

export interface Contract {
  /** Continuous rail loads and fabrication settings for routed board ERC. */
  thermal?: CopperOptions;
  /** Working voltages and insulation conditions for the routed board's high-voltage clearance and isolation checks. */
  electrical?: ElectricalOptions;
  width?: number;
  height?: number;
  borderRadius?: number;
  outline?: Pt[];
  thickness?: number;
  /** Copper layer count (e.g. 2 or 4); passed to <board layers={...}> and auto routing keepouts. */
  layers?: number;
  /** Set false to disable auto-generated routing keepouts for non-rectangular outline notches (default true). */
  autoNotchKeepouts?: boolean;
  /** Allowed drift in mm (default 0.01). */
  tolerance?: number;
  mountingHoles?: { name: string; x: number; y: number; diameter: number }[];
  cutouts?: { name: string; shape: "circle" | "rect" | "polygon"; x?: number; y?: number; width?: number; height?: number; radius?: number; rotation?: number; points?: Pt[]; routingKeepout?: boolean }[];
  keepouts?: { name: string; shape: "rect" | "circle"; x: number; y: number; width?: number; height?: number; radius?: number; layers?: ("top" | "bottom" | `inner${number}`)[]; excludeRefs?: string[] }[];
  pinnedComponents?: {
    name: string; x: number; y: number; rotation?: number; side?: "top" | "bottom"; role?: string;
    /** Outward axis in the unturned component frame. */
    portDirection?: PortDirection;
    maxHeight?: number; minHeight?: number;
    /** The footprinter string it must have (`usbcmidmount`; `pinrow3` matches `pinrow3_p2.54...`). */
    footprint?: string;
    /** A manufacturer or supplier part number it must carry (`TYPE-C-31-M-12`, `C165948`). */
    mpn?: string;
    /** Passed to the part as allowOffBoard: an edge-mounted connector whose body overhangs the board edge. */
    allowOffBoard?: boolean;
    /**
     * How far its through-hole leads and solder fillets stand past the far face (mm), from its
     * datasheet or the assembly (0: trimmed flush). The part's envelope reaches it, and far-side
     * height limits settle on it instead of staying unverified (leadsUnmodeled). Declared, not measured.
     */
    leadProtrusion?: number;
    /**
     * True when this component's real 3D model is placed separately in Ink CAD (e.g. a socketed or
     * soldered daughterboard module like XIAO/TMC2209): keeps pads, holes, and frames on the PCB, but
     * omits the 5 mm orange placeholder box from board-parts, component-keepout, and height estimates.
     */
    externalModel?: boolean;
  }[];
  maxComponentHeightTop?: number;
  maxComponentHeightBottom?: number;
}

const KEYS = new Set(["$schema", "thermal", "electrical", "width", "height", "borderRadius", "outline", "thickness", "layers", "autoNotchKeepouts", "tolerance", "mountingHoles", "cutouts", "keepouts", "pinnedComponents", "maxComponentHeightTop", "maxComponentHeightBottom"]);

/** What a contract gives board ERC: its thermal budget and its electrical declarations, as one set of options. */
export const contractErcOptions = (c: Contract | null | undefined): ErcOptions => ({ ...c?.thermal, ...c?.electrical, keepouts: c?.keepouts });

/** Parse and validate; throws one error listing every problem. */
export function parseContract(raw: unknown): Contract {
  const errs: string[] = [];
  const c = raw as Record<string, any>;
  if (!c || typeof c !== "object" || Array.isArray(c)) throw new Error("board-contract.json must be a JSON object");
  for (const k of Object.keys(c)) if (!KEYS.has(k)) errs.push(`unknown key "${k}"`);
  if (c.thermal !== undefined) {
    try { validateThermal(c.thermal); } catch (e) { errs.push((e as Error).message); }
  }
  if (c.electrical !== undefined) {
    try { validateElectrical(c.electrical); } catch (e) { errs.push((e as Error).message); }
  }
  const isNum = (v: unknown): v is number => typeof v === "number" && Number.isFinite(v);
  const need = (where: string, o: any, keys: string[]) => { for (const k of keys) if (!isNum(o?.[k])) errs.push(`${where}.${k} must be a number (mm)`); };
  const opt = (where: string, o: any, keys: string[]) => { for (const k of keys) if (o?.[k] !== undefined && !isNum(o[k])) errs.push(`${where}.${k} must be a number`); };
  const pos = (where: string, o: any, keys: string[]) => { for (const k of keys) if (isNum(o?.[k]) && o[k] <= 0) errs.push(`${where}.${k} must be > 0 (mm)`); };
  const nonNeg = (where: string, o: any, keys: string[]) => { for (const k of keys) if (isNum(o?.[k]) && o[k] < 0) errs.push(`${where}.${k} must be >= 0 (mm)`); };
  opt("contract", c, ["width", "height", "borderRadius", "thickness", "tolerance", "maxComponentHeightTop", "maxComponentHeightBottom"]);
  pos("contract", c, ["width", "height", "thickness"]);
  nonNeg("contract", c, ["borderRadius", "tolerance", "maxComponentHeightTop", "maxComponentHeightBottom"]);
  if (c.layers !== undefined && (!Number.isInteger(c.layers) || c.layers < 2)) errs.push("contract.layers must be an integer >= 2");
  if (c.autoNotchKeepouts !== undefined && typeof c.autoNotchKeepouts !== "boolean") errs.push("contract.autoNotchKeepouts must be true or false");
  const pts = (where: string, v: any) => {
    if (!Array.isArray(v) || v.length < 3) errs.push(`${where} must be at least 3 points [{x, y}, ...]`);
    else v.forEach((p, i) => {
      if (!p || typeof p !== "object" || Array.isArray(p)) errs.push(`${where}[${i}] must be an object {x, y}`);
      else need(`${where}[${i}]`, p, ["x", "y"]);
    });
  };
  if (c.outline !== undefined) pts("outline", c.outline);
  else if (c.width === undefined || c.height === undefined) errs.push("give width and height, or an outline");
  const list = (key: string, check: (o: any, where: string) => void) => {
    if (c[key] === undefined) return;
    if (!Array.isArray(c[key])) { errs.push(`${key} must be an array`); return; }
    const names = new Set<string>();
    c[key].forEach((o: any, i: number) => {
      const where = `${key}[${i}]`;
      if (!o || typeof o !== "object" || Array.isArray(o)) { errs.push(`${where} must be an object`); return; }
      if (typeof o.name !== "string" || !o.name) errs.push(`${where}.name must be a non-empty string`);
      else if (names.has(o.name)) errs.push(`${where}.name "${o.name}" is used twice`);
      else names.add(o.name);
      check(o, where);
    });
  };
  // A hole centred off the board is no hole: tscircuit drills it in the air, and the check would match it there.
  // On the edge or a corner (a half hole) it stands, to the contract's own tolerance, on either kind of board.
  const shaped = !errs.length;
  const edge = isNum(c.tolerance) ? c.tolerance : 0.01;
  const onBoard = (x: number, y: number) => (c.outline !== undefined
    ? signedPolyDist({ x, y }, c.outline) <= edge
    : Math.abs(x) <= c.width / 2 + edge && Math.abs(y) <= c.height / 2 + edge);
  list("mountingHoles", (o, w) => {
    need(w, o, ["x", "y", "diameter"]);
    pos(w, o, ["diameter"]);
    if (shaped && isNum(o.x) && isNum(o.y) && !onBoard(o.x, o.y)) {
      errs.push(`${w} "${o.name}" at (${o.x}, ${o.y}) is outside the board (${c.outline !== undefined ? "its outline" : `${c.width} x ${c.height} mm, centred on 0, 0`})`);
    }
  });
  list("cutouts", (o, w) => {
    if (o.shape === "circle") { need(w, o, ["x", "y", "radius"]); pos(w, o, ["radius"]); }
    else if (o.shape === "rect") { need(w, o, ["x", "y", "width", "height"]); pos(w, o, ["width", "height"]); opt(w, o, ["rotation"]); }
    else if (o.shape === "polygon") pts(`${w}.points`, o.points);
    else errs.push(`${w}.shape must be "circle", "rect" or "polygon"`);
    if (o.routingKeepout !== undefined && typeof o.routingKeepout !== "boolean") errs.push(`${w}.routingKeepout must be true or false`);
  });
  list("keepouts", (o, w) => {
    if (o.shape === "circle") { need(w, o, ["x", "y", "radius"]); pos(w, o, ["radius"]); }
    else if (o.shape === "rect") { need(w, o, ["x", "y", "width", "height"]); pos(w, o, ["width", "height"]); }
    else errs.push(`${w}.shape must be "rect" or "circle"`);
    const validLayer = (l: unknown) => l === "top" || l === "bottom" ||
      (typeof l === "string" && /^inner[1-9]\d*$/.test(l) && Number(l.slice(5)) <= (c.layers ?? 2) - 2);
    if (o.layers !== undefined && (!Array.isArray(o.layers) || !o.layers.length || !o.layers.every(validLayer)))
      errs.push(`${w}.layers must name copper layers on this ${c.layers ?? 2}-layer board (top, bottom or inner1 through innerN)`);
    if (o.excludeRefs !== undefined && (!Array.isArray(o.excludeRefs) || !o.excludeRefs.every((r: unknown) => typeof r === "string" && /^[a-zA-Z0-9_-]+$/.test(r))))
      errs.push(`${w}.excludeRefs must list component names such as "U1"`);
  });
  list("pinnedComponents", (o, w) => {
    need(w, o, ["x", "y"]);
    opt(w, o, ["rotation", "maxHeight", "minHeight"]);
    nonNeg(w, o, ["maxHeight", "minHeight"]);
    if (isNum(o.minHeight) && isNum(o.maxHeight) && o.minHeight > o.maxHeight) {
      errs.push(`${w}: minHeight (${o.minHeight}) cannot exceed maxHeight (${o.maxHeight})`);
    }
    if (o.portDirection !== undefined && (!CONNECTOR_ROLES.includes(o.role) || !PORT_DIRECTIONS.includes(o.portDirection))) {
      errs.push(`${w}.portDirection needs a connector role and one of ${PORT_DIRECTIONS.join(", ")}`);
    }
    if (o.leadProtrusion !== undefined && !(typeof o.leadProtrusion === "number" && Number.isFinite(o.leadProtrusion) && o.leadProtrusion >= 0)) errs.push(`${w}.leadProtrusion must be a number >= 0 (mm)`);
    for (const k of ["footprint", "mpn", "role"]) if (o[k] !== undefined && (typeof o[k] !== "string" || !o[k])) errs.push(`${w}.${k} must be a non-empty string`);
    if (o.side !== undefined && o.side !== "top" && o.side !== "bottom") errs.push(`${w}.side must be "top" or "bottom"`);
    if (o.allowOffBoard !== undefined && typeof o.allowOffBoard !== "boolean") errs.push(`${w}.allowOffBoard must be true or false`);
    if (o.externalModel !== undefined && typeof o.externalModel !== "boolean") errs.push(`${w}.externalModel must be true or false`);
    if (o.externalModel === true && (o.maxHeight !== undefined || o.minHeight !== undefined)) {
      errs.push(`${w}: cannot combine externalModel with maxHeight/minHeight (verify the external 3D model's height in Ink)`);
    }
  });
  if (errs.length) throw new Error(`board-contract.json: ${errs.join("; ")}`);
  return c as Contract;
}

/** parseContract of a contract file's text, its errors (a syntax error too) naming the file it was read from. */
export function parseContractText(text: string, file: string): Contract {
  let raw: unknown;
  try { raw = JSON.parse(text); } catch (e) { throw new Error(`${file} is not valid JSON: ${(e as Error).message}`); }
  try { return parseContract(raw); } catch (e) { throw new Error((e as Error).message.replace(/^board-contract\.json/, () => file)); }
}

/** Every key sorted, at every depth: the same contract always serializes the same way. */
function canonical(v: unknown): unknown {
  if (Array.isArray(v)) return v.map(canonical);
  if (v && typeof v === "object") return Object.fromEntries(Object.keys(v).sort().map((k) => [k, canonical((v as Record<string, unknown>)[k])]));
  return v;
}

/** sha256 (hex) of the contract as canonical JSON: key order and whitespace do not change it. */
export function contractHash(c: Contract | unknown): string {
  return createHash("sha256").update(JSON.stringify(canonical(c))).digest("hex");
}

// ---------------------------------------------------------------- contract -> tsx

const j = (v: unknown) => JSON.stringify(v);
const r4 = (v: number) => Math.round(v * 1e4) / 1e4;

/** True if segment (a, b) enters the open interior of axis-aligned box (x0, y0)..(x1, y1). */
function segEntersOpenBox(a: Pt, b: Pt, x0: number, y0: number, x1: number, y1: number): boolean {
  const eps = 1e-7;
  let t0 = 0, t1 = 1;
  const dx = b.x - a.x, dy = b.y - a.y;
  const clip = (p: number, q: number): boolean => {
    if (Math.abs(p) < 1e-12) return q > eps;
    const r = q / p;
    if (p < 0) { if (r > t1) return false; if (r > t0) t0 = r; }
    else { if (r < t0) return false; if (r < t1) t1 = r; }
    return true;
  };
  if (!clip(-dx, a.x - x0) || !clip(dx, x1 - a.x) || !clip(-dy, a.y - y0) || !clip(dy, y1 - a.y)) return false;
  return t1 - t0 > 1e-9;
}

interface KeepoutRect { x: number; y: number; width: number; height: number }

/**
 * Decompose a region (either the complement of a non-rectangular board outline inside its
 * bounding box, or the interior of a polygon cutout) into minimal axis-aligned rectangles
 * that never encroach into the opposite side.
 */
function decomposePolygonRects(polyRaw: Pt[], wantInside: boolean): KeepoutRect[] {
  const poly = ring(polyRaw);
  if (poly.length < 3) return [];
  const uniq = (vals: number[]) => {
    const s = [...vals].sort((a, b) => a - b);
    const out: number[] = [];
    for (const v of s) if (!out.length || v - out[out.length - 1] > 1e-6) out.push(v);
    return out;
  };
  const hasDiagonal = poly.some((a, i) => {
    const b = poly[(i + 1) % poly.length];
    return Math.abs(b.x - a.x) > 1e-6 && Math.abs(b.y - a.y) > 1e-6;
  });
  const capStops = (raw: number[], pinned: number[], limit: number): number[] => {
    const u = uniq(raw);
    if (u.length <= limit) return u;
    // Always preserve bounding endpoints and axis-aligned edge coordinates, then fill evenly.
    const keep = uniq([u[0], u[u.length - 1], ...pinned]);
    if (keep.length >= limit) {
      const step = (keep.length - 1) / (limit - 1);
      return uniq(Array.from({ length: limit }, (_, i) => keep[Math.round(i * step)]));
    }
    const rem = limit - keep.length;
    const min = u[0], max = u[u.length - 1];
    const extras = Array.from({ length: rem }, (_, i) => min + ((max - min) * (i + 1)) / (rem + 1));
    return uniq([...keep, ...extras]);
  };
  const orthoX: number[] = [];
  const orthoY: number[] = [];
  for (let i = 0; i < poly.length; i++) {
    const a = poly[i], b = poly[(i + 1) % poly.length];
    if (Math.abs(b.x - a.x) <= 1e-6) orthoX.push(a.x);
    if (Math.abs(b.y - a.y) <= 1e-6) orthoY.push(a.y);
  }
  const rawXs = uniq(poly.map((p) => p.x));
  const rawYs = uniq(poly.map((p) => p.y));
  if (rawXs.length < 2 || rawYs.length < 2) return [];
  if (!wantInside && rawXs.length === 2 && rawYs.length === 2 && !hasDiagonal) return [];
  const subdiv = (vals: number[], n: number) => {
    const lo = vals[0], hi = vals[vals.length - 1];
    return Array.from({ length: n + 1 }, (_, i) => lo + ((hi - lo) * i) / n);
  };
  const xs = capStops(hasDiagonal ? [...rawXs, ...subdiv(rawXs, 12)] : rawXs, orthoX, 40);
  const ys = capStops(hasDiagonal ? [...rawYs, ...subdiv(rawYs, 12)] : rawYs, orthoY, 40);
  if (xs.length < 2 || ys.length < 2) return [];
  const nx = xs.length - 1, ny = ys.length - 1;
  const cellSelected = (x0: number, y0: number, x1: number, y1: number): boolean => {
    if (pointInPoly({ x: (x0 + x1) / 2, y: (y0 + y1) / 2 }, poly) !== wantInside) return false;
    for (const v of poly) {
      if (v.x > x0 + 1e-6 && v.x < x1 - 1e-6 && v.y > y0 + 1e-6 && v.y < y1 - 1e-6) return false;
    }
    for (let i = 0; i < poly.length; i++) {
      if (segEntersOpenBox(poly[i], poly[(i + 1) % poly.length], x0, y0, x1, y1)) return false;
    }
    return true;
  };
  // Merge horizontally per row, then merge identical x-spans vertically.
  type Span = { x0: number; x1: number; y0: number; y1: number };
  let active: Span[] = [];
  const done: Span[] = [];
  for (let row = 0; row < ny; row++) {
    const y0 = ys[row], y1 = ys[row + 1];
    const rowSpans: [number, number][] = [];
    let runStart: number | null = null;
    for (let col = 0; col < nx; col++) {
      if (cellSelected(xs[col], y0, xs[col + 1], y1)) {
        if (runStart === null) runStart = xs[col];
      } else if (runStart !== null) {
        rowSpans.push([runStart, xs[col]]);
        runStart = null;
      }
    }
    if (runStart !== null) rowSpans.push([runStart, xs[nx]]);
    const nextActive: Span[] = [];
    for (const [rx0, rx1] of rowSpans) {
      const idx = active.findIndex((s) => Math.abs(s.x0 - rx0) < 1e-6 && Math.abs(s.x1 - rx1) < 1e-6);
      if (idx >= 0) {
        const s = active.splice(idx, 1)[0];
        s.y1 = y1;
        nextActive.push(s);
      } else {
        nextActive.push({ x0: rx0, x1: rx1, y0, y1 });
      }
    }
    done.push(...active);
    active = nextActive;
  }
  done.push(...active);
  return done.map((s) => ({
    x: r4((s.x0 + s.x1) / 2),
    y: r4((s.y0 + s.y1) / 2),
    width: r4(s.x1 - s.x0),
    height: r4(s.y1 - s.y0),
  })).filter((r) => r.width > 1e-4 && r.height > 1e-4);
}

/** Auto-generated copper routing keepouts for non-rectangular outline notches and cutouts. */
export function autoRoutingKeepouts(c: Contract): { name: string; shape: "rect" | "circle"; x: number; y: number; width?: number; height?: number; radius?: number }[] {
  const out: ReturnType<typeof autoRoutingKeepouts> = [];
  const explicit = c.keepouts ?? [];
  const usedNames = new Set<string>(explicit.map((k) => k.name));
  const uniqueKeepout = (base: string) => { const name = uniqueName(base, (s) => usedNames.has(s), "-"); usedNames.add(name); return name; };
  const alreadyCovered = (shape: "rect" | "circle", x: number, y: number, w?: number, h?: number, r?: number) =>
    explicit.some((k) => {
      if (k.shape !== shape) return false;
      const ls = k.layers ?? ["top"];
      if (!ls.includes("top") || !ls.includes("bottom")) return false;
      if (shape === "circle") return (k.radius ?? 0) >= r! + dist(k, { x, y }) - 0.05;
      return k.x - k.width! / 2 <= x - w! / 2 + 0.05 && k.x + k.width! / 2 >= x + w! / 2 - 0.05
        && k.y - k.height! / 2 <= y - h! / 2 + 0.05 && k.y + k.height! / 2 >= y + h! / 2 - 0.05;
    });
  const offBoardPins = (c.pinnedComponents ?? []).filter((p) => p.allowOffBoard);
  const overlapsOffBoardPin = (rc: KeepoutRect) => offBoardPins.some((p) =>
    p.x >= rc.x - rc.width / 2 - 0.5 && p.x <= rc.x + rc.width / 2 + 0.5
    && p.y >= rc.y - rc.height / 2 - 0.5 && p.y <= rc.y + rc.height / 2 + 0.5,
  );

  if (c.outline && c.autoNotchKeepouts !== false) {
    const notches = decomposePolygonRects(c.outline, false);
    notches.forEach((n, idx) => {
      if (!alreadyCovered("rect", n.x, n.y, n.width, n.height) && !overlapsOffBoardPin(n)) {
        out.push({ name: uniqueKeepout(`outline-notch-${idx + 1}`), shape: "rect", ...n });
      }
    });
  }
  for (const k of c.cutouts ?? []) {
    if (k.routingKeepout === false) continue;
    const rot = (((k.rotation ?? 0) % 180) + 180) % 180, turned = Math.abs(rot - 90) < 1e-6;
    if (k.shape === "circle") {
      if (!alreadyCovered("circle", k.x!, k.y!, undefined, undefined, k.radius!)) {
        out.push({ name: uniqueKeepout(`cutout-keepout-${k.name}`), shape: "circle", x: k.x!, y: k.y!, radius: k.radius! });
      }
    } else if (k.shape === "rect" && (Math.abs(rot) < 1e-6 || turned)) {
      const w = turned ? k.height! : k.width!, h = turned ? k.width! : k.height!;
      if (!alreadyCovered("rect", k.x!, k.y!, w, h)) {
        out.push({ name: uniqueKeepout(`cutout-keepout-${k.name}`), shape: "rect", x: k.x!, y: k.y!, width: w, height: h });
      }
    } else {
      // A turned rect or a polygon: covered by axis-aligned rects that stay inside it.
      const poly = k.shape === "rect" ? rectOutline(k.x!, k.y!, k.width!, k.height!, k.rotation ?? 0) : k.points;
      decomposePolygonRects(poly ?? [], true).forEach((rc, idx) => {
        if (!alreadyCovered("rect", rc.x, rc.y, rc.width, rc.height)) {
          out.push({ name: uniqueKeepout(`cutout-keepout-${k.name}-${idx + 1}`), shape: "rect", ...rc });
        }
      });
    }
  }
  return out;
}

/** The module a board .tsx imports: `import { board, pins, MechanicalFeatures } from "./board-contract.gen"`. */
export function contractToTsx(c: Contract, source = "board-contract.json"): string {
  const board: Record<string, unknown> = {};
  if (c.outline) board.outline = c.outline;
  else { board.width = c.width; board.height = c.height; if (c.borderRadius) board.borderRadius = c.borderRadius; }
  if (c.thickness !== undefined) board.thickness = c.thickness;
  if (c.layers !== undefined) board.layers = c.layers;
  const defaultKeepoutLayers = c.layers && c.layers > 2
    ? ["top", "bottom", ...Array.from({ length: c.layers - 2 }, (_, i) => `inner${i + 1}`)]
    : ["top", "bottom"];
  const pins: Record<string, unknown> = {};
  for (const p of c.pinnedComponents ?? []) pins[p.name] = { pcbX: p.x, pcbY: p.y, pcbRotation: p.rotation ?? 0, layer: p.side ?? "top", ...(p.allowOffBoard ? { allowOffBoard: true } : {}) };
  const els: string[] = [];
  for (const h of c.mountingHoles ?? []) els.push(`<hole name={${j(h.name)}} diameter={${h.diameter}} pcbX={${h.x}} pcbY={${h.y}} />`);
  for (const k of c.cutouts ?? []) {
    if (k.shape === "polygon") els.push(`<cutout name={${j(k.name)}} shape="polygon" points={${j(k.points)}} />`);
    else if (k.shape === "circle") els.push(`<cutout name={${j(k.name)}} shape="circle" radius={${k.radius}} pcbX={${k.x}} pcbY={${k.y}} />`);
    else els.push(`<cutout name={${j(k.name)}} shape="rect" width={${k.width}} height={${k.height}} pcbX={${k.x}} pcbY={${k.y}}${k.rotation ? ` pcbRotation={${k.rotation}}` : ""} />`);
  }
  for (const k of c.keepouts ?? []) {
    const layers = k.layers ? ` layers={${j(k.layers)}}` : "";
    const exclude = k.excludeRefs?.length ? ` excludeRefs={${j(k.excludeRefs.map(r => "." + r))}}` : "";
    els.push(k.shape === "circle"
      ? `<keepout name={${j(k.name)}} shape="circle" radius={${k.radius}} pcbX={${k.x}} pcbY={${k.y}}${layers}${exclude} />`
      : `<keepout name={${j(k.name)}} shape="rect" width={${k.width}} height={${k.height}} pcbX={${k.x}} pcbY={${k.y}}${layers}${exclude} />`);
  }
  const autos = autoRoutingKeepouts(c);
  for (const k of autos) {
    els.push(k.shape === "circle"
      ? `<keepout name={${j(k.name)}} shape="circle" radius={${k.radius}} pcbX={${k.x}} pcbY={${k.y}} layers={keepoutLayers as any} />`
      : `<keepout name={${j(k.name)}} shape="rect" width={${k.width}} height={${k.height}} pcbX={${k.x}} pcbY={${k.y}} layers={keepoutLayers as any} />`);
  }
  const sig = autos.length
    ? `({ keepoutLayers = ${j(defaultKeepoutLayers)} }: { keepoutLayers?: string[] } = {})`
    : `()`;
  return [
    `// Generated by ink-electronics from ${source.replace(/\r?\n+/g, " ")}. Do not edit: edit the contract.`,
    `// <board {...board}><MechanicalFeatures />...<part name="J1" {...pins.J1} /></board>`,
    `export const contractHash = ${j(contractHash(c))}`,
    `export const board = ${j(board)}`,
    `export const pins = ${j(pins)} as const`,
    `export const MechanicalFeatures = ${sig} => (`,
    `  <>`,
    ...els.map((e) => `    ${e}`),
    `  </>`,
    `)`,
    ``,
  ].join("\n");
}

// ---------------------------------------------------------------- check

export type Status = "pass" | "fail" | "unverified";
export interface Check { what: string; status: Status; message: string; delta?: number }
export interface ContractReport {
  verdict: "pass" | "fail" | "pass-with-estimates";
  failures: number;
  unverified: number;
  checks: Check[];
}

const fmt = (v: number) => String(r4(v));
const angleDelta = (a: number, b: number) => { const d = (((a - b) % 360) + 540) % 360 - 180; return Math.abs(d); };

/**
 * One-to-one pairs of wants and haves, no two wants sharing a have: as many pairs within tol as
 * can be, then the least total cost (an optimal assignment, not closest-first: two concentric
 * cutouts listed in either order still pair by size).
 */
function assign<W extends { name: string }, H extends Record<string, any>>(wants: W[], haves: H[], cost: (w: W, h: H) => number, tol: number, shape?: string): Map<W, H> {
  const out = new Map<W, H>();
  const named = new Map<string, H | null>();
  for (const h of haves) {
    const name = h.ink_feature_name;
    if (name) named.set(name, named.has(name) ? null : h);
  }
  // A duplicate name is ambiguous. Never substitute an anonymous lookalike.
  wants = wants.filter((w) => {
    const h = named.get(w.name);
    if (h && (!shape || h.shape === shape)) out.set(w, h);
    return h === undefined;
  });
  haves = haves.filter((h) => !h.ink_feature_name && (!shape || h.shape === shape));
  if (!wants.length || !haves.length) return out;
  // A pair past tol outweighs every passing pair and every spread among failing ones: CAP bounds a
  // failing pair's own cost, so one more failure always costs more than anything it could save.
  const CAP = 1e3, n = Math.min(wants.length, haves.length);
  const base = n * (CAP + tol) + 1;
  const weight = (v: number) => (Number.isFinite(v) && v <= tol ? v : base + (Number.isFinite(v) ? Math.min(v, CAP) : CAP));
  const flip = wants.length > haves.length;
  const rows = flip ? haves.map((h) => wants.map((w) => weight(cost(w, h)))) : wants.map((w) => haves.map((h) => weight(cost(w, h))));
  hungarian(rows).forEach((col, row) => {
    if (col < 0) return;
    const [i, j] = flip ? [col, row] : [row, col];
    out.set(wants[i], haves[j]);
  });
  return out;
}

/** Minimum-cost assignment of every row of a (rows <= columns) to its own column (Kuhn-Munkres). */
function hungarian(a: number[][]): number[] {
  const n = a.length, m = a[0].length;
  const u = new Array(n + 1).fill(0), v = new Array(m + 1).fill(0), p = new Array(m + 1).fill(0), way = new Array(m + 1).fill(0);
  for (let i = 1; i <= n; i++) {
    p[0] = i;
    let j0 = 0;
    const minv = new Array(m + 1).fill(Infinity), used = new Array(m + 1).fill(false);
    do {
      used[j0] = true;
      const i0 = p[j0];
      let delta = Infinity, j1 = 0;
      for (let j = 1; j <= m; j++) {
        if (used[j]) continue;
        const cur = a[i0 - 1][j - 1] - u[i0] - v[j];
        if (cur < minv[j]) { minv[j] = cur; way[j] = j0; }
        if (minv[j] < delta) { delta = minv[j]; j1 = j; }
      }
      for (let j = 0; j <= m; j++) if (used[j]) { u[p[j]] += delta; v[j] -= delta; } else minv[j] -= delta;
      j0 = j1;
    } while (p[j0] !== 0);
    do { const j1 = way[j0]; p[j0] = p[j1]; j0 = j1; } while (j0);
  }
  const col = new Array(n).fill(-1);
  for (let j = 1; j <= m; j++) if (p[j]) col[p[j] - 1] = j - 1;
  return col;
}

/** How far a board hole is from a contract hole as a shape: a circle's boundary moves by the centre's drift plus the radius's. */
const holeCost = (h: { x: number; y: number; diameter: number }, e: Record<string, any>) =>
  dist(h, { x: e.x, y: e.y }) + (typeof e.hole_diameter === "number" ? Math.abs(e.hole_diameter - h.diameter) / 2 : 1e3);

const pairHoles = (c: Contract, cj: CircuitJson) => assign(c.mountingHoles ?? [], mountingHoles(cj), holeCost, c.tolerance ?? 0.01);

/** Keep authored frame names even for holes outside the contract. */
export function matchHoles(c: Contract, cj: CircuitJson): Map<string, string> {
  const m = new Map<string, string>();
  for (const e of mountingHoles(cj)) if (e.ink_feature_name) m.set(e.pcb_hole_id, e.ink_feature_name);
  for (const [h, e] of pairHoles(c, cj)) m.set(e.pcb_hole_id, h.name);
  return m;
}

/** A closed polygon without the repeated closing point or repeated vertices. */
function ring(pts: Pt[]): Pt[] {
  const out: Pt[] = [];
  for (const p of pts) if (!out.length || dist(out[out.length - 1], p) > 1e-9) out.push(p);
  while (out.length > 1 && dist(out[0], out[out.length - 1]) <= 1e-9) out.pop();
  return out;
}

function segDist(p: Pt, a: Pt, b: Pt): number {
  const ex = b.x - a.x, ey = b.y - a.y;
  const l2 = ex * ex + ey * ey;
  const u = l2 ? Math.max(0, Math.min(1, ((p.x - a.x) * ex + (p.y - a.y) * ey) / l2)) : 0;
  return Math.hypot(p.x - a.x - u * ex, p.y - a.y - u * ey);
}

/**
 * The farthest any point of a's boundary lies from b's boundary, and where: exact (to 1e-9 mm),
 * not only at vertices or midpoints. Along an edge of a, the distance to each edge of b is convex,
 * so the farthest point of a stretch is at most the least over b's edges of the larger of its two
 * ends' distances; stretches that cannot beat the farthest found are dropped, the rest halved.
 * Only b's edges whose bounding box comes within that bound of a's edge can matter to it.
 */
function oneWay(a: Pt[], b: Pt[]): [number, Pt] {
  const segs = b.map((s, k) => { const e = b[(k + 1) % b.length]; return { s, e, x0: Math.min(s.x, e.x), x1: Math.max(s.x, e.x), y0: Math.min(s.y, e.y), y1: Math.max(s.y, e.y) }; });
  type Seg = (typeof segs)[number];
  const near = (p: Pt, ss: Seg[]) => { let d = Infinity; for (const g of ss) d = Math.min(d, segDist(p, g.s, g.e)); return d; };
  const bound = (p: Pt, q: Pt, ss: Seg[], stop: number) => {
    let u = Infinity;
    for (let k = 0; k < ss.length && u > stop; k++) u = Math.min(u, Math.max(segDist(p, ss[k].s, ss[k].e), segDist(q, ss[k].s, ss[k].e)));
    return u;
  };
  let worst = -1, at = a[0];
  for (const p of a) { const d = near(p, segs); if (d > worst) { worst = d; at = p; } }
  for (let i = 0; i < a.length; i++) {
    const p0 = a[i], q0 = a[(i + 1) % a.length];
    const u0 = bound(p0, q0, segs, -1);
    if (u0 <= worst + 1e-9) continue;
    const x0 = Math.min(p0.x, q0.x) - u0, x1 = Math.max(p0.x, q0.x) + u0, y0 = Math.min(p0.y, q0.y) - u0, y1 = Math.max(p0.y, q0.y) + u0;
    const ss = segs.filter((g) => g.x1 >= x0 && g.x0 <= x1 && g.y1 >= y0 && g.y0 <= y1);
    const stack: [Pt, Pt][] = [[p0, q0]];
    while (stack.length) {
      const [p, q] = stack.pop()!;
      if (bound(p, q, ss, worst + 1e-9) <= worst + 1e-9 || dist(p, q) < 1e-9) continue;
      const m = { x: (p.x + q.x) / 2, y: (p.y + q.y) / 2 };
      const d = near(m, ss);
      if (d > worst) { worst = d; at = m; }
      stack.push([p, m], [m, q]);
    }
  }
  return [worst, at];
}

/**
 * How far two closed outlines differ: the larger of each one's farthest boundary point from the
 * other's boundary (both ways, so an added notch and a missing corner both count). 0 when equal.
 */
export function outlineDeviation(want: Pt[], got: Pt[]): { delta: number; at: Pt } {
  const a = ring(want), b = ring(got);
  if (a.length < 2 || b.length < 2) return { delta: Infinity, at: a[0] ?? { x: 0, y: 0 } };
  const [d1, p1] = oneWay(a, b), [d2, p2] = oneWay(b, a);
  return d1 >= d2 ? { delta: d1, at: p1 } : { delta: d2, at: p2 };
}

/** A w x h rectangle centred at (cx, cy), turned rot degrees, its corners rounded by r (finely sampled). */
function rectOutline(cx: number, cy: number, w: number, h: number, rot = 0, r = 0): Pt[] {
  const pts: Pt[] = [];
  r = Math.max(0, Math.min(r, w / 2, h / 2));
  const corners: [number, number, number][] = [[w / 2 - r, h / 2 - r, 0], [-w / 2 + r, h / 2 - r, 90], [-w / 2 + r, -h / 2 + r, 180], [w / 2 - r, -h / 2 + r, 270]];
  const steps = r > 0 ? 128 : 0;
  for (const [x, y, a0] of corners) for (let i = 0; i <= steps; i++) {
    const a = ((a0 + (90 * i) / Math.max(steps, 1)) * Math.PI) / 180;
    pts.push({ x: x + r * Math.cos(a), y: y + r * Math.sin(a) });
  }
  const c = Math.cos((rot * Math.PI) / 180), s = Math.sin((rot * Math.PI) / 180);
  return pts.map((p) => ({ x: cx + p.x * c - p.y * s, y: cy + p.x * s + p.y * c }));
}

export function checkContract(c: Contract, cj: CircuitJson, parts: Part[], ports: Port[] = []): ContractReport {
  const tol = c.tolerance ?? 0.01;
  const checks: Check[] = [];
  const cmp = (what: string, want: number, got: number | undefined, t = tol) => {
    if (got === undefined || !Number.isFinite(got)) { checks.push({ what, status: "fail", message: `${what}: expected ${fmt(want)} mm, the board has none` }); return; }
    const d = got - want;
    checks.push({ what, status: Math.abs(d) <= t ? "pass" : "fail", delta: r6(d), message: `${what}: expected ${fmt(want)}, got ${fmt(got)} (${d >= 0 ? "+" : ""}${fmt(d)} mm)` });
  };
  const shape = (what: string, want: Pt[], got: Pt[], label: string) => {
    const { delta, at } = outlineDeviation(want, got);
    checks.push({ what, status: delta <= tol ? "pass" : "fail", delta: r6(delta),
      message: delta <= tol ? `${what}: every edge within ${fmt(delta)} mm of ${label}` : `${what}: differs from ${label} by up to ${fmt(delta)} mm, near (${fmt(at.x)}, ${fmt(at.y)})` });
  };
  const b = boardOf(cj);
  const got = b.outline ?? rectOutline(b.center.x, b.center.y, b.width, b.height);
  if (c.outline) {
    const xs = c.outline.map((p) => p.x), ys = c.outline.map((p) => p.y);
    cmp("board width", Math.max(...xs) - Math.min(...xs), b.width);
    cmp("board height", Math.max(...ys) - Math.min(...ys), b.height);
    shape("board outline", c.outline, got, "the contract's outline");
  } else {
    cmp("board width", c.width!, b.width);
    cmp("board height", c.height!, b.height);
    const r = c.borderRadius ?? 0;
    shape("board outline", rectOutline(0, 0, c.width!, c.height!, 0, r), got, `a ${fmt(c.width!)} x ${fmt(c.height!)} rectangle centred on the origin with ${fmt(r)} mm corner radius`);
  }
  cmp("board thickness", c.thickness ?? 1.6, b.thickness);
  if (c.layers !== undefined) {
    checks.push({
      what: "board layers",
      status: b.numLayers === c.layers ? "pass" : "fail",
      message: `board layers: expected ${c.layers}, got ${b.numLayers}`,
    });
  }

  const holes = pairHoles(c, cj);
  for (const h of c.mountingHoles ?? []) {
    const e = holes.get(h);
    if (!e) { checks.push({ what: `hole ${h.name}`, status: "fail", message: `hole ${h.name}: no board-level hole left on the board to match it` }); continue; }
    const d = dist(h, { x: e.x, y: e.y });
    checks.push({ what: `hole ${h.name} position`, status: d <= tol ? "pass" : "fail", delta: r6(d), message: `hole ${h.name}: expected (${fmt(h.x)}, ${fmt(h.y)}), matched hole at (${fmt(e.x)}, ${fmt(e.y)}), ${fmt(d)} mm off` });
    if (typeof e.hole_diameter === "number") cmp(`hole ${h.name} diameter`, h.diameter, e.hole_diameter);
    else checks.push({ what: `hole ${h.name} diameter`, status: "fail", message: `hole ${h.name}: expected a round ${fmt(h.diameter)} mm hole, the board's is ${e.hole_shape ?? "not round"}` });
  }

  const cutouts = byType(cj, "pcb_cutout");
  const cutoutShape = (e: Record<string, any>): Pt[] | null =>
    e.shape === "rect" ? rectOutline(e.center.x, e.center.y, e.width, e.height, e.rotation ?? 0, e.corner_radius ?? 0)
      : e.shape === "polygon" ? e.points : null;
  for (const kind of ["circle", "rect", "polygon"] as const) {
    const wants = (c.cutouts ?? []).filter((k) => k.shape === kind);
    const at = (k: (typeof wants)[number]) => (k.shape === "polygon" ? centroid(k.points!) : { x: k.x!, y: k.y! });
    const outline = (k: (typeof wants)[number]) => (kind === "rect" ? rectOutline(k.x!, k.y!, k.width!, k.height!, k.rotation ?? 0) : k.points!);
    const pairs = assign(wants, cutouts,
      (k, e) => (kind === "circle" ? dist(at(k), e.center) + Math.abs(e.radius - k.radius!) : outlineDeviation(outline(k), cutoutShape(e)!).delta), tol, kind);
    for (const k of wants) {
      const e = pairs.get(k);
      if (!e) { checks.push({ what: `cutout ${k.name}`, status: "fail", message: `cutout ${k.name}: no ${kind} cutout left on the board to match it` }); continue; }
      const d = dist(at(k), e.shape === "polygon" ? centroid(e.points) : e.center);
      checks.push({ what: `cutout ${k.name} position`, status: d <= tol ? "pass" : "fail", delta: r6(d), message: `cutout ${k.name}: matched ${kind} cutout is ${fmt(d)} mm from (${fmt(at(k).x)}, ${fmt(at(k).y)})` });
      if (kind === "circle") cmp(`cutout ${k.name} radius`, k.radius!, e.radius);
      else {
        const label = kind === "rect" ? `${fmt(k.width!)} x ${fmt(k.height!)} at ${fmt(k.rotation ?? 0)}° (the board's: ${fmt(e.width)} x ${fmt(e.height)} at ${fmt(e.rotation ?? 0)}°)` : "the contract's polygon";
        shape(`cutout ${k.name} shape`, outline(k), cutoutShape(e)!, label);
      }
    }
  }

  const keepouts = byType(cj, "pcb_keepout");
  const layersOf = (ls: string[] | undefined) => [...(ls ?? [])].sort().join(",");
  for (const kind of ["circle", "rect"] as const) {
    const wants = (c.keepouts ?? []).filter((k) => k.shape === kind);
    const pairs = assign(wants, keepouts, (k, e) =>
      (kind === "circle" ? dist(k, e.center) + Math.abs(e.radius - k.radius!)
        : outlineDeviation(rectOutline(k.x, k.y, k.width!, k.height!), rectOutline(e.center.x, e.center.y, e.width, e.height)).delta)
      + (layersOf(k.layers ?? ["top"]) === layersOf(e.layers) ? 0 : 100), tol, kind);
    for (const k of wants) {
      const e = pairs.get(k);
      if (!e) { checks.push({ what: `keepout ${k.name}`, status: "fail", message: `keepout ${k.name}: no ${kind} keepout left on the board to match it` }); continue; }
      const d = dist(k, e.center);
      checks.push({ what: `keepout ${k.name} position`, status: d <= tol ? "pass" : "fail", delta: r6(d), message: `keepout ${k.name}: matched ${kind} keepout is ${fmt(d)} mm from (${fmt(k.x)}, ${fmt(k.y)})` });
      if (kind === "circle") cmp(`keepout ${k.name} radius`, k.radius!, e.radius);
      else { cmp(`keepout ${k.name} width`, k.width!, e.width); cmp(`keepout ${k.name} height`, k.height!, e.height); }
      const want = layersOf(k.layers ?? ["top"]), gotL = layersOf(e.layers);
      checks.push({ what: `keepout ${k.name} layers`, status: want === gotL ? "pass" : "fail", message: `keepout ${k.name}: layers expected ${want}, got ${gotL || "none"}` });
    }
  }

  // A component that intrudes on a keepout fails it, whatever its height source. One whose 3D model could not be
  // read is known only by its footprint, so a keepout it seems to clear is not settled; nor is one within reach of
  // a part that has no model.
  for (const k of c.keepouts ?? []) {
    const before = checks.length, near = new Map<string, number>();
    for (const p of parts) {
      if (k.excludeRefs?.includes(p.name)) continue;
      for (const layer of k.layers ?? ["top"]) {
        if (layer !== "top" && layer !== "bottom") continue;
        const side = layer === "top" ? (p.layer === "top" ? p.height : p.protrusion) : (p.layer === "bottom" ? p.height : p.protrusion);
        const occupies = side > 0 || (p.heightSource === "external" && p.layer === layer);
        if (!occupies) continue;
        const [hx, hy] = k.shape === "rect" ? [k.width! / 2, k.height! / 2] : [0, 0];
        const dx = Math.max(p.box.x0 - k.x, k.x - p.box.x1) - hx, dy = Math.max(p.box.y0 - k.y, k.y - p.box.y1) - hy;
        const gap = Math.hypot(Math.max(dx, 0), Math.max(dy, 0)) - (k.shape === "rect" ? 0 : k.radius!);
        const hit = k.shape === "rect" ? dx < 0 && dy < 0 : gap < 0;
        if (!hit && p.layer === layer && p.mayOverhang !== undefined && gap < p.mayOverhang) near.set(p.name, gap);
        if (hit) checks.push({ what: `keepout ${k.name} clear`, status: "fail", message: `keepout ${k.name}: ${p.name} (${layer} side) sits inside it` });
      }
    }
    const unread = parts.filter((p) => p.modelUnread && !k.excludeRefs?.includes(p.name)).map((p) => p.name);
    if (unread.length && checks.length === before && (k.layers ?? ["top"]).some((l) => l === "top" || l === "bottom")) {
      checks.push({ what: `keepout ${k.name} clear`, status: "unverified", message: `keepout ${k.name}: the 3D models of ${unread.join(", ")} could not be read, so what reaches past their footprints was not checked against it` });
    } else if (near.size && checks.length === before) {
      checks.push({ what: `keepout ${k.name} clear`, status: "unverified", message: `keepout ${k.name}: ${[...near].map(([name, gap]) => `${name}'s footprint is ${fmt(gap)} mm away`).join(", ")}, and with no 3D model its body may reach past that. Give it a cadModel, or list it in the keepout's excludeRefs once its drawing shows it clear` });
    }
  }

  const byName = new Map<string, Part[]>();
  for (const p of parts) {
    const list = byName.get(p.name);
    if (list) list.push(p);
    else byName.set(p.name, [p]);
  }
  for (const pin of c.pinnedComponents ?? []) {
    const matches = byName.get(pin.name) ?? [];
    if (matches.length === 0) { checks.push({ what: `component ${pin.name}`, status: "fail", message: `component ${pin.name}: not on the board` }); continue; }
    if (matches.length > 1) {
      checks.push({ what: `component ${pin.name}`, status: "fail", message: `component ${pin.name}: ${matches.length} components share this name on the board; pinned component names must be unique` });
      continue;
    }
    const p = matches[0];
    const d = Math.hypot(p.x - pin.x, p.y - pin.y);
    checks.push({ what: `component ${pin.name} position`, status: d <= tol ? "pass" : "fail", delta: r6(d),
      message: `component ${pin.name}: expected (${fmt(pin.x)}, ${fmt(pin.y)}), at (${fmt(p.x)}, ${fmt(p.y)}): dx ${fmt(p.x - pin.x)}, dy ${fmt(p.y - pin.y)} (${fmt(d)} mm)` });
    const da = angleDelta(p.rotation, pin.rotation ?? 0);
    checks.push({ what: `component ${pin.name} rotation`, status: da <= 0.01 ? "pass" : "fail", delta: da, message: `component ${pin.name}: rotation expected ${fmt(pin.rotation ?? 0)}°, got ${fmt(p.rotation)}°` });
    const side = pin.side ?? "top";
    checks.push({ what: `component ${pin.name} side`, status: p.layer === side ? "pass" : "fail", message: `component ${pin.name}: side expected ${side}, got ${p.layer}` });
    if (pin.maxHeight !== undefined) {
      if (p.heightSource === "external") {
        checks.push({ what: `component ${pin.name} height`, status: "unverified", message: `component ${pin.name} height: limit ${fmt(pin.maxHeight)} mm cannot be verified on an externalModel part (${p.heightNote})` });
      } else heightCheck(checks, `component ${pin.name} height`, pin.maxHeight, [{ part: p, reach: p.height, source: sourceOf(p), label: p.name }]);
    }
    if (pin.minHeight !== undefined) {
      const what = `component ${pin.name} min height`;
      if (p.heightSource === "external") {
        checks.push({ what, status: "unverified", message: `${what}: at least ${fmt(pin.minHeight)} mm cannot be verified on an externalModel part (${p.heightNote})` });
      } else if (p.heightSource === "estimated") checks.push({ what, status: "unverified", message: `${what}: at least ${fmt(pin.minHeight)} mm wanted, but its height is an estimate (${p.heightNote})` });
      else checks.push({ what, status: p.height + 1e-9 >= pin.minHeight ? "pass" : "fail", delta: r6(p.height - pin.minHeight),
        message: `${what}: at least ${fmt(pin.minHeight)} mm, ${p.heightSource === "declared" ? "declared" : "measured"} ${fmt(p.height)} mm` });
    }
    if (pin.footprint !== undefined) {
      const want = pin.footprint.toLowerCase(), have = p.footprint?.toLowerCase();
      const ok = !!have && (have === want || have.startsWith(`${want}_`) || have.startsWith(`${want}(`));
      checks.push({ what: `component ${pin.name} footprint`, status: ok ? "pass" : "fail", message: `component ${pin.name}: footprint expected ${pin.footprint}, got ${p.footprint ?? "a custom <footprint>"}` });
    }
    if (pin.mpn !== undefined) {
      const norm = (v: string) => v.trim().toLowerCase();
      const have = [p.mpn, ...(p.supplierPartNumbers ?? [])].filter((v): v is string => !!v);
      const ok = have.some((v) => norm(v) === norm(pin.mpn!));
      checks.push({ what: `component ${pin.name} part number`, status: ok ? "pass" : "fail", message: `component ${pin.name}: part number expected ${pin.mpn}, it carries ${have.length ? have.join(", ") : "none"}` });
    }
  }
  const sideEntries = (side: "top" | "bottom"): DimEntry[] => parts.filter((p) => p.heightSource !== "external" || (p.layer !== side && p.leadsDeclared)).map((p) => {
    if (p.layer === side) return { part: p, reach: p.height, source: sourceOf(p), label: p.name };
    if (p.leadsDeclared) {
      // Far-side declared leadProtrusion is settled independently of whether the body on the other side has a model.
      const controls = p.leadsDeclared.addedBox !== undefined || p.heightSource === "estimated" || p.heightSource === "external" || p.protrusion <= p.leadsDeclared.protrusion + 1e-9;
      return { part: p, reach: p.protrusion, source: controls ? "declared" : "measured", label: controls ? `${p.name}'s leads` : p.name };
    }
    return { part: p, reach: p.protrusion, source: sourceOf(p), label: p.name };
  });
  // A part on the other face whose through-hole leads its model stops short of: how far they poke out here is not known.
  const leads = (side: "top" | "bottom") => parts.filter((p) => p.leadsUnmodeled && p.layer !== side);
  // A part on the other face whose leads the contract declares: settled, but on a declared number.
  const declaredLeads = (side: "top" | "bottom") => parts.filter((p) => p.leadsDeclared && p.layer !== side);
  if (c.maxComponentHeightTop !== undefined) heightCheck(checks, "height above top", c.maxComponentHeightTop, sideEntries("top"), leads("top"), declaredLeads("top"));
  if (c.maxComponentHeightBottom !== undefined) heightCheck(checks, "height below bottom", c.maxComponentHeightBottom, sideEntries("bottom"), leads("bottom"), declaredLeads("bottom"));

  for (const q of ports) {
    if (q.footprintConflict) {
      checks.push({ what: `${q.name} direction`, status: "fail", message: `${q.name}: portDirection disagrees with the footprint's insertion direction` });
    } else if (q.source === "board-edge" || q.source === "board-face") {
      checks.push({ what: `${q.name} direction`, status: "unverified",
        message: `${q.name}: mating direction is a guess. Set portDirection on ${q.part} in the contract (component axes ${PORT_DIRECTIONS.join(", ")}).` });
    }
  }
  const failures = checks.filter((x) => x.status === "fail").length;
  const unverified = checks.filter((x) => x.status === "unverified").length;
  return { verdict: failures ? "fail" : unverified ? "pass-with-estimates" : "pass", failures, unverified, checks };
}

type DimEntry = { part: Part; reach: number; source: "measured" | "declared" | "estimated"; label: string };
const sourceOf = (p: Part): DimEntry["source"] => (p.heightSource === "estimated" ? "estimated" : p.heightSource === "declared" ? "declared" : "measured");

/**
 * A height limit over parts' heights. Fails only on a measured (or declared) height over it;
 * a limit that rests on an estimate, or on leads no model reaches (leadsUnmodeled), either way,
 * is unverified rather than passed or failed. Declared heights and declared leads settle it, and
 * are named as declared.
 */
function heightCheck(checks: Check[], what: string, limit: number, hs: DimEntry[], unmodeled: Part[] = [], declaredLeads: Part[] = []) {
  const known = hs.filter((e) => e.source !== "estimated");
  const guessed = hs.filter((e) => e.source === "estimated");
  const tallest = <T extends { reach: number }>(xs: T[]) => xs.reduce<T | null>((a, x) => (!a || x.reach > a.reach ? x : a), null);
  const k = tallest(known), g = tallest(guessed);
  const kh = k ? k.reach : 0;
  const kKind = k?.source === "declared" ? "tallest declared" : "tallest measured";
  const msg = `${what}: limit ${fmt(limit)} mm, ${kKind} ${k ? `${fmt(kh)} mm (${k.label})` : "none"}`;
  const declared = [...new Set([
    ...known.filter((e) => e.source === "declared").map((e) => e.label),
    ...declaredLeads.map((p) => `${p.name}'s leads`),
  ])];
  const note = declared.length ? `; declared, not measured: ${declared.join(", ")}` : "";
  if (kh - limit > 1e-9) checks.push({ what, status: "fail", delta: r6(kh - limit), message: `${msg}, over by ${fmt(kh - limit)} mm${note}` });
  else if (g || unmodeled.length) {
    const why = [
      ...(g ? [`heights of ${guessed.map((e) => e.part.name).join(", ")} are estimates`] : []),
      ...(unmodeled.length ? [`through-hole leads of ${unmodeled.map((p) => p.name).join(", ")} are not modelled past the board (leadsUnmodeled)`] : []),
    ];
    checks.push({ what, status: "unverified", delta: r6(kh - limit), message: `${msg}; ${why.join("; ")}, so this is not settled${note}` });
  }
  else checks.push({ what, status: "pass", delta: r6(kh - limit), message: `${msg}, margin ${fmt(limit - kh)} mm${note}` });
}

function centroid(pts: Pt[]): Pt {
  return { x: pts.reduce((a, p) => a + p.x, 0) / pts.length, y: pts.reduce((a, p) => a + p.y, 0) / pts.length };
}

