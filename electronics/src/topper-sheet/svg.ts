// The wiring sheet's drawing, `<name>-assembly.svg`: the board, its parts, the jumpers in
// their kit colors and every label, in true millimetres (10 units per mm).

import { colToX, isValidRailColumn, railToY, rowToY } from "../topper/geometry.ts";
import { ALL_ROWS, type BreadboardSpec, type PathPiece, type RailId, type TopperCheckResult, type TopperSpec } from "../topper/types.ts";
import { box, grow, hits, PCB_DARK, PCB_DEFS, PCB_LIGHT, PCB_STYLE, rect, textWidth, type Shape } from "../topper-pcb.ts";
import { buildParts, distToBox, placeNames, placeSignals, wirePoints, type Label, type Scene } from "./layout.ts";
import { formatMm, holeName, humanNetNames, railPolarity, RAILS, resolvePower, sheetTitle } from "./names.ts";

/** Drawing units per millimetre. */
const U = 10;
export const n = (v: number) => (Math.round(v * 10) / 10).toString();

export function escXml(s: string): string {
  return s.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;").replaceAll('"', "&quot;");
}

/** Darken (k < 0) or lighten (k > 0) a #rrggbb color. */
export function shade(hex: string, k: number): string {
  const v = parseInt(hex.slice(1), 16);
  const ch = [(v >> 16) & 255, (v >> 8) & 255, v & 255].map((c) => Math.round(k < 0 ? c * (1 + k) : c + (255 - c) * k));
  return "#" + ch.map((c) => c.toString(16).padStart(2, "0")).join("");
}

/** Drawing palette, light then dark. Parts keep their own real colors (a board is dark, a can is metal) in both. */
export const TP_LIGHT: Record<string, string> = {
  ink: "#18181b", muted: "#71717b",
  body: "#fdfdfc", edge: "#d6d6db", seam: "#e7e7ea", trench: "#e6e6ea", "trench-shade": "#cfcfd6", "trench-light": "#ffffff",
  rim: "#e9e9ed", "rim-light": "#ffffff", pit: "#8f8f99", "pit-shade": "#666670",
  pos: "#e5484d", neg: "#2b7fff", key: "#fe9a00",
  pcb: "#272c33", "pcb-edge": "#15181c", "pcb-ink": "#eef0f3", "pcb-muted": "#a9b0ba",
  metal: "#d9dbdf", "metal-edge": "#8d929a", "metal-in": "#b4b8bf", pin: "#cdd0d5",
  ic: "#0e1013", "ic-edge": "#3d424a", glass: "#06080b", smd: "#c9b48a",
  housing: "#1c1d20", cavity: "#3a3d43", sleeve: "#1f2937", stripe: "#cdd3da", plunger: "#1c1e22", "plunger-ring": "#4a4e56",
  res: "#e6d3ac", "res-edge": "#b39a68",
  "wire-shadow": "rgb(0 0 0 / 18%)", "wire-end": "#18181b",
  ...PCB_LIGHT,
};
export const TP_DARK: Record<string, string> = {
  ink: "#f5f5f5", muted: "#a1a1a1",
  body: "#111112", edge: "rgb(255 255 255 / 14%)", seam: "rgb(255 255 255 / 7%)", trench: "#060607", "trench-shade": "#000000", "trench-light": "#232326",
  rim: "#1c1c1f", "rim-light": "#2b2b2f", pit: "#000000", "pit-shade": "#000000",
  pos: "#ff6467", neg: "#51a2ff",
  pcb: "#1d2228", "pcb-edge": "rgb(255 255 255 / 24%)",
  metal: "#bfc2c8", "metal-edge": "#6f747c", "metal-in": "#989ca4", pin: "#b3b7bd",
  ic: "#08090b", housing: "#232428", "res": "#d8c59e",
  "wire-shadow": "rgb(0 0 0 / 60%)", "wire-end": "#0a0a0a",
  ...PCB_DARK,
};
export const tpVars = (v: Record<string, string>) => Object.entries(v).map(([k, x]) => `--tp-${k}:${x};`).join("");

const SVG_FONT = `-apple-system, BlinkMacSystemFont, "Inter Variable", "Segoe UI", system-ui, sans-serif`;

const SVG_STYLE = [
  `.ink-topper{${tpVars(TP_LIGHT)}}`,
  `@media screen and (prefers-color-scheme: dark){.ink-topper{${tpVars(TP_DARK)}}}`,
  `.ink-topper text{font-variant-numeric:tabular-nums}`,
  `.tp-body{fill:var(--tp-body);stroke:var(--tp-edge);stroke-width:1.4}`,
  `.tp-seam{stroke:var(--tp-seam);stroke-width:1.2}`,
  `.tp-trench{fill:var(--tp-trench)}.tp-trench-shade{stroke:var(--tp-trench-shade);stroke-width:1.6}.tp-trench-light{stroke:var(--tp-trench-light);stroke-width:1.2}`,
  `.tp-rail{stroke-width:1.4;opacity:.6}.tp-rail.pos{stroke:var(--tp-pos)}.tp-rail.neg{stroke:var(--tp-neg)}`,
  `.tp-rim{fill:var(--tp-rim)}.tp-rim-light{fill:none;stroke:var(--tp-rim-light);stroke-width:1.2}`,
  `.tp-pit{fill:var(--tp-pit)}.tp-pit-shade{fill:none;stroke:var(--tp-pit-shade);stroke-width:2.2}`,
  `.tp-knock{fill:var(--tp-body)}`,
  `.tp-axis{fill:var(--tp-muted)}.tp-ink{fill:var(--tp-ink)}.tp-muted{fill:var(--tp-muted)}`,
  `.tp-pos{fill:var(--tp-pos)}.tp-neg{fill:var(--tp-neg)}`,
  `.tp-pcb{fill:var(--tp-pcb);stroke:var(--tp-pcb-edge);stroke-width:1.2}`,
  `.tp-metal,.tp-captop{fill:var(--tp-metal);stroke:var(--tp-metal-edge);stroke-width:1.1}`,
  `.tp-metal-in{fill:var(--tp-metal-in)}.tp-metal-line{fill:none;stroke:var(--tp-metal-edge);stroke-width:.9;opacity:.7}`,
  `.tp-leg{fill:var(--tp-metal);stroke:var(--tp-metal-edge);stroke-width:.8}`,
  `.tp-pin{fill:var(--tp-pin)}`,
  `.tp-ic{fill:var(--tp-ic);stroke:var(--tp-ic-edge);stroke-width:1}.tp-ic-dot{fill:var(--tp-ic-edge)}`,
  `.tp-glass{fill:var(--tp-glass);stroke:var(--tp-ic-edge);stroke-width:1}.tp-glare{fill:#fff;opacity:.07}`,
  `.tp-vent{fill:var(--tp-metal-edge)}.tp-smd{fill:var(--tp-smd)}`,
  `.tp-housing{fill:var(--tp-housing);stroke:var(--tp-pcb-edge);stroke-width:1}.tp-cavity{fill:var(--tp-cavity)}`,
  `.tp-sleeve{fill:var(--tp-sleeve);stroke:var(--tp-pcb-edge);stroke-width:1}.tp-stripe{fill:none;stroke:var(--tp-stripe)}`,
  `.tp-score{stroke:var(--tp-metal-edge);stroke-linecap:round}`,
  `.tp-stake{fill:var(--tp-plunger)}.tp-plunger{fill:var(--tp-plunger);stroke:var(--tp-metal-edge);stroke-width:1}.tp-plunger-ring{fill:none;stroke:var(--tp-plunger-ring);stroke-width:1}`,
  `.tp-res{fill:var(--tp-res);stroke:var(--tp-res-edge);stroke-width:1}.tp-res-hi{stroke:#fff;opacity:.5;stroke-linecap:round}`,
  `.tp-wires{fill:none;stroke-linecap:round;stroke-linejoin:round}`,
  `.tp-wire-shadow{stroke:var(--tp-wire-shadow)}.tp-wire-hi{opacity:.7}.tp-wire-end{fill:var(--tp-wire-end);stroke:none}`,
  `.tp-ghost{opacity:.22}`,
  `.tp-pass{fill:none;stroke:var(--tp-neg);stroke-width:1.6;stroke-dasharray:4 3}`,
  `.tp-key{fill:var(--tp-key)}`,
  `.tp-name{fill:var(--tp-ink);font-weight:600}.tp-name.on-pcb{fill:var(--tp-pcb-ink)}`,
  `.tp-signal{fill:var(--tp-muted);font-weight:500}.tp-signal.on-pcb{fill:var(--tp-pcb-muted)}`,
  PCB_STYLE,
  `.tp-crop{display:none;stroke:black;stroke-width:1.2;fill:none}`,
  `@media print{.tp-crop{display:inline}}`,
].join("\n");

/** One recessed tie point: chamfered rim catching light on its lower edge, the socket below in shade. */
const HOLE_SYMBOL =
  `<g id="tp-hole"><rect class="tp-rim" x="-7.5" y="-7.5" width="15" height="15" rx="1.8"/>` +
  `<path class="tp-rim-light" d="M-6.9 6.9H6.9V-6.9"/>` +
  `<rect class="tp-pit" x="-4.9" y="-4.9" width="9.8" height="9.8" rx="0.9"/>` +
  `<path class="tp-pit-shade" d="M-3.8 4.9V-3.8H4.9"/></g>`;

interface Frame { X: (x: number) => number; Y: (y: number) => number }

function drawShape(s: Shape, f: Frame): string {
  switch (s.t) {
    case "rect":
      return `<rect class="${s.cls}" x="${n(f.X(s.b.x0))}" y="${n(f.Y(s.b.y1))}" width="${n((s.b.x1 - s.b.x0) * U)}" height="${n((s.b.y1 - s.b.y0) * U)}"${s.rx ? ` rx="${n(s.rx * U)}"` : ""}${s.fill ? ` fill="${s.fill}"` : ""}${s.style ? ` style="${s.style}"` : ""}/>`;
    case "circle":
      return `<circle class="${s.cls}" cx="${n(f.X(s.x))}" cy="${n(f.Y(s.y))}" r="${n(s.r * U)}"/>`;
    case "line":
      return `<line class="${s.cls}" x1="${n(f.X(s.x0))}" y1="${n(f.Y(s.y0))}" x2="${n(f.X(s.x1))}" y2="${n(f.Y(s.y1))}" stroke-width="${n(s.w * U)}"/>`;
    case "arc": {
      const at = (a: number) => `${n(f.X(s.x + s.r * Math.cos(a)))} ${n(f.Y(s.y + s.r * Math.sin(a)))}`;
      return `<path class="${s.cls}" d="M${at(s.a0)} A${n(s.r * U)} ${n(s.r * U)} 0 0 0 ${at(s.a1)}" stroke-width="${n(s.w * U)}"/>`;
    }
    case "poly":
      return `<polygon class="${s.cls}" points="${s.pts.map(([x, y]) => `${n(f.X(x))},${n(f.Y(y))}`).join(" ")}"/>`;
    case "trace":
      return `<path class="${s.cls}" d="M${s.pts.map(([x, y]) => `${n(f.X(x))} ${n(f.Y(y))}`).join("L")}" stroke-width="${n(s.w * U)}"/>`;
    case "text": {
      // Set upright, or turned to read bottom to top about its anchor, centred on the line through it either way.
      const [x, y] = [n(f.X(s.x)), n(f.Y(s.y))];
      const at = s.up ? `x="0" y="${n(s.size * U * 0.36)}" transform="translate(${x} ${y}) rotate(-90)"` : `x="${x}" y="${n(f.Y(s.y) + s.size * U * 0.36)}"`;
      return `<text class="${s.cls}" ${at} font-size="${n(s.size * U)}" text-anchor="${s.anchor}" textLength="${n(textWidth(s.s, s.size, true) * U)}" lengthAdjust="spacingAndGlyphs">${escXml(s.s)}</text>`;
    }
  }
}

function wirePathD(pieces: PathPiece[], f: Frame): string {
  if (!pieces.length) return "";
  const first = pieces[0];
  const start = first.kind === "line" ? [first.ax, first.ay] : [first.cx + first.r * Math.cos(first.a0), first.cy + first.r * Math.sin(first.a0)];
  const segs = [`M${n(f.X(start[0]))} ${n(f.Y(start[1]))}`];
  for (const p of pieces) {
    if (p.kind === "line") segs.push(`L${n(f.X(p.bx))} ${n(f.Y(p.by))}`);
    else {
      const a1 = p.a0 + p.sweep;
      // SVG y runs down, so a counter-clockwise (+sweep) arc takes sweep-flag 0.
      segs.push(`A${n(p.r * U)} ${n(p.r * U)} 0 ${Math.abs(p.sweep) > Math.PI ? 1 : 0} ${p.sweep > 0 ? 0 : 1} ${n(f.X(p.cx + p.r * Math.cos(a1)))} ${n(f.Y(p.cy + p.r * Math.sin(a1)))}`);
    }
  }
  return segs.join(" ");
}

/** What the strip and the wires share: one kit jumper is a length in a color. */
export const jumperKey = (mm: number, color: string) => escXml(`${mm} ${color}`);

/** The labels a check's sheet placed, by layer, for the spec and board it was laid out with. */
const placedLabels = new WeakMap<TopperCheckResult, { spec: TopperSpec; board: BreadboardSpec; byLayer: Partial<Record<1 | 2, Label[]>> }>();

/** The drawing, its width and height in mm, and its left margin in mm (where the board's own edge starts). */
export function layoutSheet(spec: TopperSpec, check: TopperCheckResult, board: BreadboardSpec, inline: boolean): { width: number; height: number; marginX: number; svg: string } {
  const pl = check.plate;
  const twoLayer = check.layers === 2;
  const skirt = pl.fit_clearance_mm + pl.skirt_wall_mm;
  const outline = (layer: 1 | 2) => {
    const extra = layer === 2 && check.layer2_plate ? pl.fit_clearance_mm + check.layer2_plate.skirt_wall_mm : 0;
    return { l: board.length_mm + 2 * (skirt + extra), w: board.width_mm + 2 * (skirt + extra) };
  };
  const frame = outline(twoLayer ? 2 : 1);

  const power = resolvePower(spec, check);
  const netNames = humanNetNames([...new Set([...Object.keys(spec.nets ?? {}), ...check.wires.map((w) => w.net)])]);
  const parts = buildParts(spec, check, board, power);
  const hasRails = board.rail_groups > 0;
  const railLabel = (rail: RailId) => netNames.get(power.railNet.get(rail) ?? "") ?? (rail.endsWith("+") ? "+" : "−");

  // Margins hold the row letters and rail names (left, right) and the column numbers (top, bottom).
  const marginX = Math.max(5.2, ...(hasRails ? RAILS.map((r) => textWidth(railLabel(r), 1.4, true) + 2.2) : []));
  const marginY = 3.4;
  const bannerH = twoLayer ? 5 : 0;
  const titleH = inline ? 0 : 7;
  // Whole tenths of a millimetre, so the size declared in mm and the viewBox agree exactly.
  const tenth = (v: number) => Math.ceil(v * 10 - 1e-9) / 10;
  const width = tenth(frame.l + 2 * marginX);
  const panelH = tenth(frame.w + 2 * marginY + bannerH);
  const height = titleH + panelH * (twoLayer ? 2 : 1);

  const railCols = Array.from({ length: board.columns }, (_, i) => i + 1).filter((c) => isValidRailColumn(c, board));
  const holes: [number, number][] = [];
  for (let c = 1; c <= board.columns; c++) for (const r of ALL_ROWS) holes.push([colToX(c, board), rowToY(r, board)]);
  if (hasRails) for (const rail of RAILS) for (const c of railCols) holes.push([colToX(c, board) + board.rail_x_offset_mm, railToY(rail, board)]);
  const railX0 = hasRails ? colToX(railCols[0], board) + board.rail_x_offset_mm - 1.1 : 0;
  const railX1 = hasRails ? colToX(railCols.at(-1)!, board) + board.rail_x_offset_mm + 1.1 : 0;
  const stripeY = (rail: RailId) => {
    const y = railToY(rail, board);
    const outer = Math.abs(y) > Math.abs(railToY(`${rail.slice(0, 3)}${rail.endsWith("+") ? "-" : "+"}` as RailId, board));
    return y + Math.sign(y) * (outer ? 1.35 : -1.35);
  };
  // Where each layer-2 jumper drops through layer 1.
  const drops = check.wires.filter((w) => w.layer === 2).flatMap((w) => [w.from_xy, w.to_xy]);

  // A part's name already says what a net named after it is for.
  const partLabels = new Set(parts.map((p) => p.label.toUpperCase()));
  const skipNets = new Set([...netNames].filter(([net, name]) => power.polarity.has(net) || partLabels.has(name.toUpperCase())).map(([net]) => net));

  const title = sheetTitle(check);
  const o: string[] = [];
  o.push(`<svg xmlns="http://www.w3.org/2000/svg" class="ink-topper" viewBox="0 0 ${n(width * U)} ${n(height * U)}" width="${n(width)}mm" height="${n(height)}mm" font-family='${SVG_FONT}' role="img" aria-label="${escXml(title)} wiring diagram">`);
  o.push(`<style>\n${SVG_STYLE}\n</style>`);
  o.push(`<defs>${HOLE_SYMBOL}${PCB_DEFS}</defs>`);
  const text = (cls: string, x: number, y: number, size: number, s: string, semibold: boolean, extra = "") =>
    `<text class="${cls}" x="${n(x)}" y="${n(y + size * U * 0.36)}" font-size="${n(size * U)}" text-anchor="middle" textLength="${n(textWidth(s, size, semibold) * U)}" lengthAdjust="spacingAndGlyphs"${extra}>${escXml(s)}</text>`;
  // A heading line, set from its baseline at (x, y) mm.
  const heading = (cls: string, x: number, y: number, size: number, s: string, semibold: boolean) =>
    `<text class="${cls}" x="${n(x * U)}" y="${n(y * U)}" font-size="${n(size * U)}"${semibold ? ` font-weight="600"` : ""} textLength="${n(textWidth(s, size, semibold) * U)}" lengthAdjust="spacingAndGlyphs">${escXml(s)}</text>`;
  if (!inline) o.push(heading("tp-ink", marginX, 4.6, 2.6, title, true));

  const drawPanel = (layer: 1 | 2, top: number) => {
    const out = outline(layer);
    const f: Frame = { X: (x) => (x + width / 2) * U, Y: (y) => (top + bannerH + marginY + frame.w / 2 - y) * U };
    const active = check.wires.filter((w) => w.layer === layer);
    const wireR = check.kit.wire_diameter_mm / 2;
    const cut = check.kit.kind === "continuous";

    if (twoLayer) {
      const step = layer === 1 ? "Step 1 · Base plate" : "Step 2 · Upper plate";
      const detail = layer === 1 ? "Leave the dashed holes open for step 2." : "Line up the key, then press this plate on.";
      const tw = textWidth(step, 1.9, true), dw = textWidth(detail, 1.5, false);
      o.push(heading("tp-ink", marginX, top + 3.2, 1.9, step, true));
      if (marginX + tw + 2 + dw <= width - marginX) o.push(heading("tp-muted", marginX + tw + 2, top + 3.2, 1.5, detail, false));
    }

    // Labels first: where they land decides which holes are left out.
    const scene: Scene = {
      bounds: grow(box(0, 0, out.l, out.w), -0.7),
      trench: box(0, 0, board.length_mm, board.trench_width_mm),
      wires: active.map((w) => {
        const pts = wirePoints(w.pieces);
        const bb = pts.reduce((b, [x, y]) => ({ x0: Math.min(b.x0, x), y0: Math.min(b.y0, y), x1: Math.max(b.x1, x), y1: Math.max(b.y1, y) }), { x0: Infinity, y0: Infinity, x1: -Infinity, y1: -Infinity });
        return { net: w.net, pts, bb, len: w.pieces.reduce((a, p) => a + p.len, 0) || 1, pieces: w.pieces };
      }),
      wireR,
      pins: [
        ...parts.flatMap((p) => p.pins.map((pin) => box(pin.x, pin.y, pin.keep ?? 1.1, pin.keep ?? 1.1))),
        ...(layer === 1 ? drops.map(([x, y]) => box(x, y, 1.8, 1.8)) : []),
      ],
      solids: parts.flatMap((p) => p.solids),
      pcbs: parts.flatMap((p) => (p.pcb ? [{ b: p.pcb, roomy: (p.pcb.x1 - p.pcb.x0) * (p.pcb.y1 - p.pcb.y0) >= 250 }] : [])),
      holes,
      stripes: hasRails ? RAILS.map((r) => ({ x0: railX0, x1: railX1, y0: stripeY(r) - 0.1, y1: stripeY(r) + 0.1 })) : [],
      labels: [],
    };
    // Where labels go is the same with or without a title (the HTML sheet lays out the SVG's board again).
    const memo = placedLabels.get(check);
    const labels = memo?.spec === spec && memo.board === board && memo.byLayer[layer]
      ? memo.byLayer[layer]!
      : [...placeNames(scene, parts), ...placeSignals(scene, netNames, skipNets)];
    if (memo?.spec === spec && memo.board === board) memo.byLayer[layer] = labels;
    else placedLabels.set(check, { spec, board, byLayer: { [layer]: labels } });
    // A label over holes or a rail stripe gets a plate of bare board under it; one on clear board needs none.
    const knocks = labels
      .filter((l) => !l.onPcb)
      .map((l) => ({ x0: l.box.x0 - 0.45, x1: l.box.x1 + 0.45, y0: l.box.y0 - 0.2, y1: l.box.y1 + 0.2 }))
      .filter((k) => holes.some(([x, y]) => distToBox(x, y, k) < 0.85) || scene.stripes.some((st) => hits(k, st)));
    const covered = [...knocks.map((k) => grow(k, 0.85)), ...scene.pcbs.map((p) => p.b)];

    // The board: body, rail mouldings and stripes, the DIP trench, every tie point.
    o.push(`<rect class="tp-body" x="${n(f.X(-out.l / 2))}" y="${n(f.Y(out.w / 2))}" width="${n(out.l * U)}" height="${n(out.w * U)}" rx="${n(pl.corner_radius_mm * U)}"/>`);
    const hline = (cls: string, x0: number, x1: number, y: number) => `<line class="${cls}" x1="${n(x0)}" x2="${n(x1)}" y1="${n(y)}" y2="${n(y)}"/>`;
    if (hasRails) {
      for (const side of [1, -1]) o.push(hline("tp-seam", f.X(-out.l / 2 + 0.6), f.X(out.l / 2 - 0.6), f.Y(side * (5.5 * board.pitch_mm + board.rail_gap_mm / 2))));
      for (const rail of RAILS) o.push(hline(`tp-rail ${railPolarity(rail)}`, f.X(railX0), f.X(railX1), f.Y(stripeY(rail))));
    }
    const tr = scene.trench;
    o.push(drawShape(rect("tp-trench", tr), f));
    o.push(hline("tp-trench-shade", f.X(tr.x0), f.X(tr.x1), f.Y(tr.y1) + 0.8));
    o.push(hline("tp-trench-light", f.X(tr.x0), f.X(tr.x1), f.Y(tr.y0) + 0.6));
    const shown = holes.filter(([x, y]) => !covered.some((k) => x > k.x0 && x < k.x1 && y > k.y0 && y < k.y1));
    o.push(`<g class="tp-holes">${shown.map(([x, y]) => `<use href="#tp-hole" x="${n(f.X(x))}" y="${n(f.Y(y))}"/>`).join("")}</g>`);
    o.push(`<g>${knocks.map((k) => drawShape(rect("tp-knock", k, 0.5), f)).join("")}</g>`);

    // Around the board: column numbers, row letters, and each rail's name once at either end.
    const ax: string[] = [];
    for (let c = 1; c <= board.columns; c++) {
      if (c !== 1 && c % 5 !== 0) continue;
      for (const side of [1, -1]) ax.push(text("tp-axis", f.X(colToX(c, board)), f.Y(side * (out.w / 2 + 1.7)), 1.3, String(c), false));
    }
    const sideX = out.l / 2 + marginX / 2;
    for (const r of ALL_ROWS) for (const side of [1, -1]) ax.push(text("tp-axis", f.X(side * sideX), f.Y(rowToY(r, board)), 1.3, r, false));
    if (hasRails) {
      for (const rail of RAILS) {
        const y = railToY(rail, board);
        for (const side of [1, -1]) ax.push(text(`tp-${railPolarity(rail)}`, f.X(side * sideX), f.Y(y), 1.4, railLabel(rail), true, ` font-weight="600"`));
      }
    }
    o.push(`<g>${ax.join("")}</g>`);

    // Parts, then their pins: a pad per pin, a red or blue dot on the ones that carry power.
    const pg: string[] = [];
    for (const part of parts) {
      pg.push(...part.shapes.map((s) => drawShape(s, f)));
      for (const pin of part.pins) {
        if (pin.pad) pg.push(`<rect class="tp-pin" x="${n(f.X(pin.x - pin.pad / 2))}" y="${n(f.Y(pin.y + pin.pad / 2))}" width="${n(pin.pad * U)}" height="${n(pin.pad * U)}" rx="1.2"/>`);
        if (pin.polarity) pg.push(`<circle class="tp-${pin.polarity}" cx="${n(f.X(pin.x))}" cy="${n(f.Y(pin.y))}" r="${pin.pad ? 4.2 : 5}"/>`);
      }
    }
    o.push(`<g class="tp-parts">${pg.join("")}</g>`);

    // The other layer, so the stack reads: layer 1 ghosted under layer 2, layer 2's holes ringed on layer 1.
    if (layer === 2) {
      o.push(`<g class="tp-wires tp-ghost">${check.wires.filter((w) => w.layer === 1).map((w) => `<path d="${wirePathD(w.pieces, f)}" stroke="${escXml(w.color_hex)}" stroke-width="${n(wireR * 2 * U)}"/>`).join("")}</g>`);
    } else if (twoLayer) {
      o.push(`<g>${drops.map(([x, y]) => `<circle class="tp-pass" cx="${n(f.X(x))}" cy="${n(f.Y(y))}" r="8"/>`).join("")}</g>`);
    }

    // Jumpers in their kit colors: soft shadow, darker edge, body, gloss, and a dot where each end goes in.
    const d2 = wireR * 2 * U;
    const wg = active.map((w) => {
      const d = wirePathD(w.pieces, f);
      const tip = `${netNames.get(w.net) ?? w.net} · ${w.color_name} ${formatMm(w.kit_length_mm, cut)} · ${holeName(w.from)} → ${holeName(w.to)}`;
      return (
        `<g class="tp-wire" data-jumper="${jumperKey(w.kit_length_mm, w.color_name)}"><title>${escXml(tip)}</title>` +
        `<path class="tp-wire-shadow" d="${d}" stroke-width="${n(d2 + 2.6)}" transform="translate(0 2.6)"/>` +
        `<path d="${d}" stroke="${shade(w.color_hex, -0.34)}" stroke-width="${n(d2 + 2.4)}"/>` +
        `<path d="${d}" stroke="${escXml(w.color_hex)}" stroke-width="${n(d2)}"/>` +
        `<path class="tp-wire-hi" d="${d}" stroke="${shade(w.color_hex, 0.55)}" stroke-width="${n(d2 * 0.24)}" transform="translate(-0.9 -2.5)"/>` +
        [w.from_xy, w.to_xy].map(([x, y]) => `<circle class="tp-wire-end" cx="${n(f.X(x))}" cy="${n(f.Y(y))}" r="${n(d2 * 0.27)}"/>`).join("") +
        `</g>`
      );
    });
    o.push(`<g class="tp-wires">${wg.join("\n")}</g>`);

    o.push(`<g class="tp-labels">${labels.map((l) => text(`tp-${l.kind}${l.onPcb ? " on-pcb" : ""}`, f.X(l.x), f.Y(l.y), l.h, l.text, l.kind === "name")).join("")}</g>`);

    // Two-layer stack: the key rib and slot that line the plates up, on the +X edge.
    if (check.layer2_plate) {
      const ky = check.layer2_plate.key_y_mm;
      o.push(`<rect class="tp-key" x="${n(f.X(out.l / 2 - 1.3))}" y="${n(f.Y(ky + 1.6))}" width="13" height="32" rx="3"/>`);
      o.push(`<text class="tp-ink" x="${n(f.X(out.l / 2 - 2))}" y="${n(f.Y(ky) + 4.3)}" font-size="12" font-weight="600" text-anchor="end">KEY</text>`);
    }

    // Print only: corner marks on the plate's outline, to cut to or to line the sheet up on the printed topper.
    const cm: string[] = [];
    for (const sx of [-1, 1]) for (const sy of [-1, 1]) {
      const x = f.X((sx * out.l) / 2), y = f.Y((sy * out.w) / 2);
      cm.push(`M${n(x + sx * 8)} ${n(y)}h${sx * 22}M${n(x)} ${n(y - sy * 8)}v${-sy * 16}`);
    }
    o.push(`<path class="tp-crop" d="${cm.join("")}"/>`);
  };

  drawPanel(1, titleH);
  if (twoLayer) drawPanel(2, titleH + panelH);
  o.push(`</svg>`);
  return { width, height, marginX, svg: o.join("\n") + "\n" };
}

export interface AssemblySvgOptions {
  /** Drawn inside the HTML sheet: no title (the sheet's header carries it). */
  inline?: boolean;
}

export function generateAssemblySvg(spec: TopperSpec, check: TopperCheckResult, board: BreadboardSpec, opts: AssemblySvgOptions = {}): string {
  return layoutSheet(spec, check, board, opts.inline ?? false).svg;
}
