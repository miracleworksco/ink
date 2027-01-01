// A Board written out: one pure-SDF .ink (the plate, its painted faces, each part placed, its
// frames, keepout and probes) and its catalog record, and both written to disk safely.

import { randomUUID } from "node:crypto";
import { closeSync, existsSync, mkdirSync, openSync, readFileSync, renameSync, unlinkSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { portFrame } from "../bridge.ts";
import { union } from "../part-sdf.ts";
import { boardSurface, v3 } from "../pcb-sdf.ts";
import { scope } from "../runner.ts";
import { GLOW_PEAK } from "../simulate.ts";
import { CATALOG_MARK, ledRgb, n, pick, r6, type Board, type Box6, type CatalogPort, type GeneratedCatalogBoard, type V3 } from "./model.ts";
import { boardBox, draw, placement } from "./parts.ts";

/** How far each face's mask wraps the board's edge: the FR4 core shows between. */
const EDGE_BAND = 0.08;

/** The board as a catalog .ink (pure SDF) and its record. */
export function emit(b: Board, o: { includeProbes?: boolean }): GeneratedCatalogBoard {
  const bt = b.bt, pieces: string[] = [], keepout: Box6[] = [], ports: CatalogPort[] = [], litBodies: string[] = [], lit: GeneratedCatalogBoard["lit"] = [];
  const probes: string[] = [], partsRec: Record<string, unknown>[] = [];
  let above = 0, below = 0;
  for (const c of b.comps) {
    const at = placement(c, bt), d = draw(c, bt);
    const groups = new Map<string, string[]>();
    for (const p of d.pieces) groups.set(p.look, [...(groups.get(p.look) ?? []), p.field]);
    if (d.lens) {
      const k = c.glow ? Math.min(1, c.glow / GLOW_PEAK) : 0, rgb = (c.rgb ?? ledRgb(undefined)).map((v) => v * (0.35 + 0.65 * k));
      if (c.glow) {
        litBodies.push(`(body led-${c.tag} (shape ${at.field(d.lens)})\n  (attr color ${v3(rgb)}) (attr roughness 0.12) (attr transmission 0.85) (attr glow ${n(c.glow)}))`);
        lit.push({ body: `led-${c.tag}`, glow: c.glow });
      } else groups.set(`${v3(rgb)} 0 0.12`, [d.lens]);
    }
    pieces.push(`  ; ${c.name.replace(/\r?\n/g, " ")}: ${c.kind}${c.passive ? ` ${c.passive}` : ""}, ${n(c.L)} x ${n(c.W)} x ${n(c.H)} mm, ${c.layer}`);
    for (const [look, fs] of groups) pieces.push(`  (component (tag ${c.tag} ${at.field(union(...fs))}) ${look})`);
    if (d.box) {
      const bb = boardBox(d.box, at.point).map(r6) as Box6;
      keepout.push(bb);
      above = Math.max(above, bb[5] - bt); below = Math.max(below, -bb[4]);
      partsRec.push({ tag: c.tag, kind: c.kind, ...(c.passive ? { type: c.passive } : {}), layer: c.layer, box: bb });
    }
    if (d.mouth) {
      const q = { name: `port-${c.tag}`, tag: c.tag, kind: c.kind, origin: at.point(...d.mouth.at), outward: at.dir(...d.mouth.out) };
      ports.push(q);
      if (o.includeProbes) {
        const [dx, dy, dz] = q.outward;
        const px: V3 = dz !== 0 ? [1, 0, 0] : [-dy, dx, 0];
        const py: V3 = dz > 0 ? [0, 1, 0] : dz < 0 ? [0, -1, 0] : [0, 0, 1];
        const pz: V3 = [dx, dy, dz];
        const inPort = (pt: V3) => {
          const dv: V3 = [pt[0] - q.origin[0], pt[1] - q.origin[1], pt[2] - q.origin[2]];
          const dot = (u: V3) => dv[0] * u[0] + dv[1] * u[1] + dv[2] * u[2];
          return `(place (probe ${n(dot(px))} ${n(dot(py))} ${n(dot(pz))}) (frame-of board ${q.name}))`;
        };
        probes.push(`(require ${q.name}-clear (disjoint (shape-of board) (place (probe 0 0 0.3) (frame-of board ${q.name}))))`);
        if (d.mouth.air) probes.push(`(require ${q.name}-hollow (disjoint (shape-of board ${c.tag}) ${inPort(at.point(...d.mouth.air))}))`);
        if (d.mouth.wall) probes.push(`(require ${q.name}-wall (subset ${inPort(at.point(...d.mouth.wall))} (shape-of board ${c.tag})))`);
      }
    }
  }
  const xs = b.outlinePts.map((p) => p[0]), ys = b.outlinePts.map((p) => p[1]);
  const [x0, x1, y0, y1] = [Math.min(...xs), Math.max(...xs), Math.min(...ys), Math.max(...ys)];
  const mounts = b.mounts.map((m, i) => ({ name: `mount-${i}`, x: m.x, y: m.y, diameter: m.d, ...(m.land ? { land: m.land } : {}) }));
  // Probes of the plate's extent, its faces and its holes, each pair one point of material and one of air, placed where the plate is known solid.
  const pair = (name: string, inner: V3, outer: V3) => probes.push(`(require ${name}-metal (subset (probe ${inner.map(n).join(" ")}) (shape-of board pcb)))`, `(require ${name}-clear (disjoint (shape-of board pcb) (probe ${outer.map(n).join(" ")})))`);
  const FRACTIONS = [0.5, 0.3, 0.7, 0.15, 0.85];
  /** A pair across the outline's extreme on axis (0: x, 1: y) at `at`, outward s, where the plate is solid inside it and air beyond. */
  const edge = (name: string, axis: 0 | 1, at: number, s: 1 | -1) => {
    for (const f of FRACTIONS) {
      const t = axis === 0 ? y0 + f * (y1 - y0) : x0 + f * (x1 - x0);
      const inner: [number, number] = axis === 0 ? [at - s * 0.05, t] : [t, at - s * 0.05], outer: [number, number] = axis === 0 ? [at + s * 0.05, t] : [t, at + s * 0.05];
      if (b.solid(...inner) && !b.solid(...outer)) return pair(name, [...inner, bt / 2], [...outer, bt / 2]);
    }
  };
  if (o.includeProbes) {
    edge("pcb-x0", 0, x0, -1); edge("pcb-x1", 0, x1, 1); edge("pcb-y0", 1, y0, -1); edge("pcb-y1", 1, y1, 1);
    const inner = FRACTIONS.flatMap((f) => FRACTIONS.map((g) => [x0 + f * (x1 - x0), y0 + g * (y1 - y0)] as [number, number])).find(([x, y]) => b.solid(x, y));
    if (inner) { pair("pcb-top", [inner[0], inner[1], bt - 0.02], [inner[0], inner[1], bt + 0.02]); pair("pcb-bottom", [inner[0], inner[1], 0.02], [inner[0], inner[1], -0.02]); }
    for (const m of mounts) {
      probes.push(`(require ${m.name}-clear (disjoint (shape-of board) (probe ${n(m.x)} ${n(m.y)} ${n(bt / 2)})))`);
      const rOut = m.diameter / 2 + 0.15;
      const dir = ([[1, 0], [-1, 0], [0, 1], [0, -1]] as const).find(([u, v]) => b.solid(m.x + u * rOut, m.y + v * rOut));
      if (dir) {
        const rIn = Math.max(m.diameter / 4, m.diameter / 2 - 0.15);
        probes.push(`(require ${m.name}-bore (disjoint (shape-of board) (probe ${n(m.x + dir[0] * rIn)} ${n(m.y + dir[1] * rIn)} ${n(bt / 2)})))`);
        probes.push(`(require ${m.name}-wall (subset (probe ${n(m.x + dir[0] * rOut)} ${n(m.y + dir[1] * rOut)} ${n(bt / 2)}) (shape-of board pcb)))`);
      }
    }
  }
  const surface = boardSurface(b.cj, EDGE_BAND);
  const L: string[] = [
    `; ${b.name}.ink: ${CATALOG_MARK} from ${b.source.replace(/\r?\n/g, " ")}.`,
    `; Do not edit: change the spec (or the board) and regenerate.`,
    `;`,
    `; Frame: PCB bottom z = 0, top z = ${n(bt)}; the USB end at x = 0, length along +x; width centred on y;`,
    `; components +z. Frames on board: base (the underside, z down), top (the top face, z up),`,
    `; mount-<i> (each mounting hole on the top face), port-<name> (each connector's mouth, z out of it).`,
    `; Pure SDF: the faces are paint on one plate (copper under a mask, gold pads, silkscreen, the`,
    `; FR4 core at its edge), and every part is drawn from its package's dimensions: no meshes.`,
    ...b.notes.map((note) => `; NOTE: ${note.replace(/\r?\n/g, " ")}`),
    `(import "std")`,
    ``,
    `(def thickness ${n(bt)})`,
    `(def outline ${b.outline})`,
    b.drills.length ? `(def drills (min\n${b.drills.map((g) => `  ${g}`).join("\n")}\n  1e6))` : `(def drills 1e6)`,
    `(def pcb (extrude-z (subtract outline drills) 0 thickness))`,
    ``,
    ...surface.defs,
    ``,
    `; Each part's pieces, built in its own frame (origin on the face it sits on, z out of the board)`,
    `; and read where it is on the board: one component per look.`,
    `(def board-parts (vec\n  (component (tag pcb pcb) ${surface.color} ${surface.metallic} ${surface.roughness})\n${pieces.join("\n")}${pieces.length ? "\n" : ""}  ))`,
    ``,
    `; Occupied component space grown by allowance (mm), in the board's frame: (component-keepout 0.5).`,
    keepout.length ? `(fn component-keepout (allowance) (- (min\n${keepout.map((k) => `  (emax (slab-x ${n(k[0])} ${n(k[1])}) (slab-y ${n(k[2])} ${n(k[3])}) (slab-z ${n(k[4])} ${n(k[5])}))`).join("\n")}\n  1e6) allowance))` : `(fn component-keepout (allowance) 1e6)`,
    ``,
    `(body board (shape (paint-shape board-parts))`,
    `  (attr color (paint board-parts 1))`,
    `  (attr metallic (paint board-parts 2))`,
    `  (attr roughness (paint board-parts 3))`,
    [
      `  (frame board-origin (at (move 0 0 0)))`,
      `  (frame board-top (at (move 0 0 thickness)))`,
      `  (frame base (at (rot-x 180)))`,
      `  (frame top (at (move 0 0 thickness)))`,
      ...mounts.map((m) => `  (frame ${m.name} (at (move ${n(m.x)} ${n(m.y)} thickness)))`),
      ...ports.map((q) => portFrame(q)),
    ].join("\n") + ")",
  ];
  if (litBodies.length) {
    const inst = [`  (instance board board)`, ...lit.map((l) => `  (instance ${l.body} ${l.body})`)].join("\n");
    L.push(`; Lit LEDs: each lens a clear body of its own, glowing (attr glow k) times its colour.`, ...litBodies, `(assembly board-lit\n${inst})`, `(assembly root\n${inst})`);
  } else L.push(`(assembly root (instance board board))`);
  if (probes.length) L.push(``, `; Probes: one point of material and one of air for each size, hole and port.`, ...probes);
  L.push(``);
  const record: Record<string, unknown> = {
    name: b.meta.title,
    ...pick(b.meta, ["manufacturer", "mpn"]),
    family: b.meta.family ?? "catalog-dev-board",
    "frame-of-reference": "PCB bottom z=0; USB edge x=0; length +x; width centered on y; components +z.",
    units: "mm",
    generator: CATALOG_MARK,
    source: b.source,
    mechanical: {
      length: r6(x1 - x0), width: r6(y1 - y0), thickness: bt,
      ...(b.cornerRadius ? { "corner-radius": b.cornerRadius } : {}),
      outline: b.outlinePts.map(([x, y]) => [r6(x), r6(y)]),
      "mounting-holes": mounts.map(({ name, ...m }) => ({ frame: name, ...m })),
      "height-above-pcb": r6(above), "height-below-pcb": r6(below),
      components: partsRec,
    },
    connectors: ports.map((q) => ({ tag: q.tag, kind: q.kind, frame: q.name, origin: q.origin, outward: q.outward })),
    ...pick(b.meta, ["firmware-profile", "hw-contract"]),
  };
  return { name: b.name, ink: L.join("\n"), record, ports, mounts: mounts.map(({ name, x, y, diameter }) => ({ name, x, y, diameter })), lit };
}

/**
 * Write NAME.ink and NAME.json into out, each whole or not at all, never outside root (symlinks
 * resolved), and never over a file this catalog-board generator did not write.
 */
export function writeCatalogBoard(gen: GeneratedCatalogBoard, o: { out: string; root?: string | null }): { ink: string; record: string } {
  const inside = scope(o.root), dir = resolve(o.out);
  inside(dir);
  mkdirSync(dir, { recursive: true });
  const ink = join(dir, `${gen.name}.ink`), record = join(dir, `${gen.name}.json`);
  inside(ink); inside(record);
  const lockPath = join(dir, `.${gen.name}.catalog-board.lock`);
  let lockFd: number | null = null;
  for (let attempt = 0; attempt < 50; attempt++) {
    try { lockFd = openSync(lockPath, "wx"); break; } catch (e: any) {
      if (e?.code !== "EEXIST") throw e;
      Bun.sleepSync(20);
    }
  }
  if (lockFd === null) throw new Error(`could not acquire write lock ${lockPath} (another catalog-board run is writing ${gen.name})`);
  const id = `${process.pid}-${randomUUID().slice(0, 8)}`;
  const [tmpRec, tmpInk, bakRec] = ["json.tmp", "ink.tmp", "json.bak"].map((ext) => join(dir, `.${gen.name}.${id}.${ext}`));
  let keepBak = false;
  try {
    if (existsSync(ink) && !readFileSync(ink, "utf8").slice(0, 400).split("\n")[0].includes(CATALOG_MARK)) {
      throw new Error(`refusing to overwrite ${ink}: it was not generated by ink-electronics catalog-board (its first line lacks "${CATALOG_MARK}"). Move it, rename the board, or write with --out DIR`);
    }
    const hadRec = existsSync(record);
    if (hadRec) {
      let ours = false;
      try { ours = String(JSON.parse(readFileSync(record, "utf8")).generator ?? "").includes(CATALOG_MARK); } catch { /* not JSON: not ours */ }
      if (!ours) throw new Error(`refusing to overwrite ${record}: it was not generated by ink-electronics catalog-board (no "generator" naming it). Move it, rename the board, or write with --out DIR`);
    }
    if (hadRec) writeFileSync(bakRec, readFileSync(record));
    writeFileSync(tmpRec, JSON.stringify(gen.record, null, 2) + "\n", "utf8");
    writeFileSync(tmpInk, gen.ink, "utf8");
    renameSync(tmpRec, record);
    try {
      renameSync(tmpInk, ink);
    } catch (e) {
      // Atomic rename rollback from pre-written backup never truncates the previous record;
      // if restoration itself fails, keep the backup on disk for recovery.
      try { if (hadRec) renameSync(bakRec, record); else unlinkSync(record); } catch { if (hadRec) keepBak = true; }
      throw e;
    }
    return { ink, record };
  } finally {
    for (const p of keepBak ? [tmpRec, tmpInk] : [tmpRec, tmpInk, bakRec]) { try { if (existsSync(p)) unlinkSync(p); } catch { /* cleaned */ } }
    try { closeSync(lockFd); } catch { /* closed */ }
    try { unlinkSync(lockPath); } catch { /* unlocked */ }
  }
}
