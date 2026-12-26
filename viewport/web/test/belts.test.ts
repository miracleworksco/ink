// Belts and chains drawn as their pieces (bundle.rs `belts`): tests/ink/belts.ink as the app's engine tells it
// (belts.inkb), its pieces placed as the native viewer places them (belts.json), and every number of them checked
// (both written by bundle.rs's `a_belt_is_told_as_one_part_and_its_pieces_apart`, INK_WRITE_BELTS).
import { expect, test } from 'bun:test';
import { readFileSync } from 'node:fs';
import { parseBundle, parseBundleAsync, type SceneBundle, type SceneManifest } from '../src/bundle';
import { Strand } from '../src/nav/strands';
import { SceneState } from '../src/nav';
import { hasFormulasOf, passFlagsOf } from '../src/shader_plan';
import { clearFrame, paint, recordingPlayer, settle } from './recording_gpu';

const file = readFileSync(new URL('./belts.inkb', import.meta.url)).buffer as ArrayBuffer;
const moments: Array<{ t: number; members: number[][] }> = JSON.parse(readFileSync(new URL('./belts.json', import.meta.url), 'utf8'));
const belts = () => parseBundleAsync(file);

/** A plain bundle of `manifest` (its infinities as JSON can say them) and `bin`. */
function framed(manifest: SceneManifest, bin: Uint8Array): ArrayBuffer {
  const json = JSON.stringify(manifest, (_, v) => (v === Infinity ? '1e999' : v)).replaceAll('"1e999"', '1e999');
  const text = new TextEncoder().encode(json);
  const at = 16 + Math.ceil(text.length / 16) * 16;
  const out = new Uint8Array(at + bin.length);
  out.set(new TextEncoder().encode('INKB'));
  new Uint32Array(out.buffer, 4, 3).set([2, text.length, bin.length]);
  out.set(text, 16);
  out.set(bin, at);
  return out.buffer;
}

/** As a published page has it: the belt drawn whole by an older player, marched by its formula, beside its pieces. */
function published(b: SceneBundle): SceneBundle {
  const manifest = structuredClone(b.manifest);
  manifest.belts!.belts.forEach(({ stands_for }) => {
    manifest.bodies[manifest.shown[manifest.instances[stands_for].body]].empty = false;
  });
  Object.assign(manifest, { has_moving: true, marched: 100 });
  return { ...b, manifest };
}

test("each piece is where the native viewer has it", async () => {
  const state = new SceneState(await belts());
  const listed = state.bundle.manifest.instances.length;
  for (const { t, members } of moments) {
    state.setTime(t);
    expect(state.instances.length).toBe(listed + members.length);
    let off = 0;
    members.forEach((at, i) => at.forEach((v, k) => (off = Math.max(off, Math.abs(state.baseXf[(listed + i) * 12 + k] - v)))));
    expect(off).toBeLessThan(2e-3);
  }
});

test('a belt that is still for now has each piece where it is said to be', async () => {
  const b = await belts();
  const manifest = structuredClone(b.manifest);
  const at = [0, -1, 0, 5, 1, 0, 0, 6, 0, 0, 1, 7];
  manifest.belts = { ...manifest.belts!, frames: [], belts: manifest.belts!.belts.map((x) => ({ stands_for: x.stands_for, members: x.members.map(([slot]) => [slot, ...at]) })) };
  const state = new SceneState(parseBundle(framed(manifest, new Uint8Array(b.buffer, b.binOffset))));
  state.setTime(1);
  for (let i = manifest.instances.length; i < state.instances.length; i++) expect(Array.from(state.xf.subarray(i * 12, i * 12 + 12))).toEqual(at);
});

test('the passes walk trees as deep as the pieces make them', async () => {
  const { manifest } = await belts();
  const [, , , , , , lean, small, seed, leanGlass] = passFlagsOf(manifest, false, false).split(',');
  expect([lean, small, seed, leanGlass]).toEqual(['false', 'false', 'true', 'true']);
  const clear = structuredClone(manifest);
  clear.instances[clear.belts!.belts[0].stands_for].clear = true;
  expect(passFlagsOf(clear, true, false).split(',')[10]).toBe('false');
});

test('many pieces on a path of many parts are placed in no time', async () => {
  const b = await belts();
  const m = structuredClone(b.manifest);
  const n = 50_000;
  const belt = { stands_for: 0, path: { first: 0, segs: Array(n).fill([]), stretch: Array(n).fill(1), closed: true }, members: Array(n).fill([0, 1e9]) };
  m.belts = { formulas: false, frames: Array(n + 1).fill({ xf: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0] }), belts: [belt] };
  const state = new SceneState({ ...b, manifest: m });
  const t0 = performance.now();
  state.setTime(1);
  expect(performance.now() - t0).toBeLessThan(500);
});

test('a belt is drawn as its pieces alone, an older player told of the whole', async () => {
  const b = await belts();
  for (const bundle of [b, published(b)]) {
    const m = bundle.manifest;
    const state = new SceneState(bundle);
    const drawn = new Set(state.rebuildInstances().map((l) => l.inst));
    for (const { stands_for, members } of m.belts!.belts) {
      expect(drawn.has(stands_for)).toBe(false);
      expect(state.drawnAs(stands_for).length).toBe(members.length);
      for (const i of state.drawnAs(stands_for)) expect([drawn.has(i), state.partOf(i)]).toEqual([true, stands_for]);
    }
    expect(drawn.size).toBe(state.instances.length - m.belts!.belts.length);
    // Nothing marches: no formula's shader is made.
    expect(hasFormulasOf(m)).toBe(false);
  }
});

test('the parts list, a pick, a selection, an override and a focus are of the belt', async () => {
  const { p } = recordingPlayer({ width: 80, height: 60 }, { width: 160, height: 120 });
  await p.loadBundle(await belts());
  await p.compileReady;
  await settle(p);
  const paths = p.getInstancePaths();
  expect([paths.length, p.getInstanceCount(), paths.filter((q) => q.endsWith('/belt')).length]).toEqual([11, 11, 3]);
  const [loop] = p.matchParts('root/loop/belt');
  const pieces: readonly number[] = p.state.drawnAs(loop);
  clearFrame(p);
  const [jx, jy] = p.lastJitter;
  for (let x = 40; x < 50; x++) paint(p, x, 55, { inst: pieces[x - 40], t: 100 });
  const picked = await p.pick((44.5 + jx) / 2, (55.5 + jy) / 2);
  expect([picked?.instance, picked?.path]).toEqual([loop, 'root/loop/belt']);
  expect((await p.visibleRows(loop, [(55.5 + jy) / 2]))!.rows[0].runs).toEqual([[(40.5 + jx) / 2, (49.5 + jx) / 2]]);
  expect(p.getSelectedInstances()).toEqual([loop]);
  const selected = (i: number) => ((p.selectedWords[i >>> 5] >>> (i & 31)) & 1) === 1;
  expect(p.state.instances.flatMap((_: unknown, i: number) => (selected(i) ? [i] : []))).toEqual([...pieces]);
  expect(p.focusPart('root/loop/belt', false)).toBe(true);
  expect(p.radius).toBeLessThan(100);
  // Hidden, none of it is drawn; moved, all of it is.
  p.setPartOverrides({ 'root/loop/belt': { hidden: true } });
  const drawn = new Set(p.state.rebuildInstances().map((l: { inst: number }) => l.inst));
  expect(pieces.some((i) => drawn.has(i))).toBe(false);
  const before = pieces.map((i) => p.state.xf[i * 12 + 3]);
  p.setPartOverrides({ 'root/loop/belt': { offset: [7, 0, 0] } });
  pieces.forEach((i, k) => expect(p.state.xf[i * 12 + 3] - before[k]).toBeCloseTo(7, 4));
});

test('a file whose belts do not add up is refused', async () => {
  const { manifest, buffer, binOffset } = await belts();
  const refused = (change: (m: SceneManifest) => void) => {
    const m = structuredClone(manifest);
    change(m);
    expect(() => parseBundle(framed(m, new Uint8Array(buffer, binOffset)))).toThrow(/Invalid scene/);
  };
  const first = (m: SceneManifest) => m.belts!.belts[0];
  refused((m) => m.shown.push(-1));
  refused((m) => (first(m).members = Array(1 << 18).fill([0, 0])));
  refused((m) => (first(m).members = '' as never));
  refused((m) => (first(m).path!.segs = '' as never));
  for (const bad of [0, null, '', []]) refused((m) => (first(m).path = bad as never));
  refused((m) => (m.belts = { frames: '' as never, belts: [], formulas: true }));
  parseBundle(framed(manifest, new Uint8Array(buffer, binOffset)));
  const wrap = first(manifest).path!.segs.findIndex((s) => s.length > 0);
  const cover = first(manifest).members.findIndex((b) => b.length === 5);
  for (const bad of [-1, 0.5, 1e9, NaN, null as never]) {
    refused((m) => (first(m).stands_for = bad));
    refused((m) => (first(m).path!.first = bad));
    refused((m) => (first(m).members[3][0] = bad));
    refused((m) => (first(m).members[cover][1] = bad));
    refused((m) => (first(m).members[cover][2] = bad));
    refused((m) => (m.belts!.frames.find((f) => f.group != null)!.group = bad || 1e9));
  }
  // (JSON says no number is infinite, but 1e999 reads as one.)
  for (const bad of [Infinity, null as never]) {
    refused((m) => (first(m).members[0][1] = bad));
    refused((m) => (first(m).members[cover][4] = bad));
    refused((m) => (m.belts!.frames[0].xf[3] = bad));
    refused((m) => (first(m).path!.stretch[0] = bad));
    refused((m) => (first(m).path!.segs[wrap][0] = bad));
  }
  refused((m) => (m.belts!.belts[1].stands_for = first(m).stands_for));
  refused((m) => first(m).path!.stretch.pop());
  refused((m) => (first(m).path!.stretch[0] = 0));
  refused((m) => (first(m).path!.segs = []));
  refused((m) => (first(m).path!.segs[wrap][1] = 0));
  refused((m) => (first(m).path!.segs[wrap][2] = 2));
  refused((m) => m.belts!.frames.splice(3));
  refused((m) => m.belts!.frames[0].xf.pop());
  refused((m) => (m.motion = null));
  refused((m) => delete first(m).path);
});

test('a strand goes from end to end of its centre line, between the moments that is given at', () => {
  // Half a circle of 50 mm in xy, then the same 10 mm along z.
  const rods = 64;
  const line = (z: number) => Array.from({ length: rods + 1 }, (_, i) => [50 * Math.cos((Math.PI * i) / rods), 50 * Math.sin((Math.PI * i) / rods), z]).flat();
  const strand = new Strand(1, rods, { radius: 2, times: [0, 1], offset: 0 }, Float32Array.from([...line(0), ...line(10)]));
  const xf = new Float32Array((rods + 1) * 12);
  const turns = new Float32Array(rods + 1);
  strand.place(0.25, xf, turns);
  /** Where rod `i` has the point `x` mm along it. */
  const at = (i: number, x: number) => [3, 7, 11].map((c) => xf[(i + 1) * 12 + c] + (xf[(i + 1) * 12 + c - 3] * x));
  const ends = [at(0, -8), at(rods - 1, 8)];
  [[50, 0, 2.5], [-50, 0, 2.5]].forEach((want, k) => want.forEach((v, c) => expect(ends[k][c]).toBeCloseTo(v, 3)));
  for (let i = 0; i < rods; i++) {
    const m = xf.subarray((i + 1) * 12, (i + 2) * 12);
    // Its radius 2 of a body of 16, its -y out from the middle, and turned by its share of the half circle.
    expect(Math.hypot(m[1], m[5], m[9])).toBeCloseTo(2 / 16, 5);
    expect(m[1] * m[3] + m[5] * m[7]).toBeGreaterThan(0);
    // (Of all its length: it runs on at each end, for its outer side to meet the next's.)
    const step = Math.PI / rods, chord = 100 * Math.sin(step / 2);
    if (i > 0 && i < rods - 1) expect(turns[i + 1]).toBeCloseTo(step * (1 + (2 * 2 * Math.tan(step / 2)) / chord), 4);
  }
});

test('a strand is carried between the parts its ends are on where one is moved by hand, and is named', async () => {
  const b = await belts();
  const m = structuredClone(b.manifest);
  const rods = 8;
  const [from, to, wire] = m.instances.map((_, i) => i).filter((i) => !m.belts!.belts.some((s) => s.stands_for === i));
  // (As the kernel says it, by the port or hold that end is on.)
  const on: [string, string] = [`${m.instances[from].path}/out`, m.instances[to].path];
  // (To and fro, each rod as long.)
  const line = Float32Array.from({ length: (rods + 1) * 3 }, (_, i) => [(100 * Math.floor(i / 3)) / rods, 10 * (Math.floor(i / 3) % 2), 0][i % 3]);
  m.belts!.belts.push({ stands_for: wire, strand: { radius: 1, times: [], offset: 0, on }, members: Array.from({ length: rods }, () => [m.instances[wire].body]) });
  const state = new SceneState({ ...b, manifest: m, strands: [...m.belts!.belts.slice(0, -1).map(() => null), line] });
  const rod = state.drawnAs(wire);
  const at = (i: number) => [3, 7, 11].map((c) => state.xf[rod[i] * 12 + c]);
  const still = [at(0), at(rods - 1)];
  const up = (z: number) => [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, z];
  const diff = state.setOverrides([[to, { transform: up(40) }]]);
  state.updateDirtyInstances(diff.dirtyTransformInsts);
  // The middles of the first and the last of eight rods: a sixteenth of the way in from each end (a bent rod's is off its chord).
  expect(at(0)[2]).toBeCloseTo(still[0][2] + 40 / 16, 0);
  expect(at(rods - 1)[2]).toBeCloseTo(still[1][2] + (40 * 15) / 16, 0);
  expect(state.carriedWires()).toEqual([m.instances[wire].path]);
  // Both turned alike: it turns with them, and is as it was between them.
  const transform = [0, -1, 0, 0, 1, 0, 0, 0, 0, 0, 1, 40];
  state.updateDirtyInstances(state.setOverrides([[from, { transform }], [to, { transform }]]).dirtyTransformInsts);
  for (const [i, [x, y, z]] of [[0, still[0]], [rods - 1, still[1]]] as [number, number[]][]) {
    [-y, x, z + 40].forEach((v, k) => expect(at(i)[k]).toBeCloseTo(v, 3));
  }
  expect(state.carriedWires()).toEqual([]);
  state.updateDirtyInstances(state.clearOverrides().dirtyTransformInsts);
  expect(at(rods - 1)).toEqual(still[1]);
});
