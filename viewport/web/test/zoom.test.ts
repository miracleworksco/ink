// Zooming at the pointer: what is under it stays there to 1e-4 of a pixel, whatever it is.
import { expect, test } from 'bun:test';
import { readFileSync } from 'fs';
import { parseBundleAsync } from '../src/bundle';
import { NEAR, getLensScale, pointAtDepth, poseAxes, type V3 } from '../src/nav';
import { clearFrame, paint, recordingPlayer, settle } from './recording_gpu';

type Player = ReturnType<typeof recordingPlayer>['p'];

const LEFT = 13;
const TOP = 7;
const W = 80;
const H = 60;
const CORNERS = [[4, 3], [77, 56], [70, 5], [40, 30]] as const;

/** A player showing moving.inkb at rest, its canvas 80 x 60 CSS pixels at (13, 7) of the page, drawn at 2x. */
async function shown() {
  const r = recordingPlayer({ width: W, height: H }, { width: 2 * W, height: 2 * H });
  (r.p.canvas as any).getBoundingClientRect = () => ({ left: LEFT, top: TOP, width: W, height: H });
  await r.p.loadBundle(await parseBundleAsync(readFileSync(new URL('./moving.inkb', import.meta.url)).buffer as ArrayBuffer));
  await r.p.compileReady;
  await settle(r.p);
  clearFrame(r.p);
  return r;
}

/** Where the picture shows `q`, in CSS pixels of the canvas. */
function project(p: Player, q: V3): [number, number] {
  const [r, u, f] = poseAxes(p.pose);
  const v = q.map((x, i) => x - p.pose.eye[i]);
  const dot = (a: readonly number[], b: readonly number[]) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
  const across = p.orthographic ? Math.hypot(...p.pose.eye.map((e: number, i: number) => e - p.center[i])) : dot(v, f);
  return [(dot(v, r) / (across * getLensScale() * p.aspect()) + 1) * 0.5 * W, (1 - dot(v, u) / (across * getLensScale())) * 0.5 * H];
}

const distance = (a: V3, b: V3) => Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]);
const at = (p: Player, x: number, y: number, notches: number) => p.zoom(notches, LEFT + x, TOP + y);
/** The surface read back, and nothing drawn. */
const read = () => new Promise((r) => setTimeout(r, 0));

/** Glides to the end, `q` seen at (`x`, `y`) in every frame of it. */
function glideHolding(p: Player, q: V3, x: number, y: number) {
  for (let i = 0; i < 100 && p.zoomLeft !== 0; i++) {
    p.glide(1 / 60);
    const [px, py] = project(p, q);
    expect(Math.hypot(px - x, py - y)).toBeLessThan(1e-4);
  }
  expect(p.zoomLeft).toBe(0);
}

test('the surface under the pointer stays under it, in and out, anywhere in the picture', async () => {
  for (const [x, y] of CORNERS) {
    const { p } = await shown();
    const eye = [...p.pose.eye] as V3;
    // (A surface well before the target.)
    const depth = 0.7 * distance(eye, p.center);
    for (let i = 0; i < 2 * W * 2 * H; i++) paint(p, i % (2 * W), Math.floor(i / (2 * W)), { inst: 0, t: depth });
    at(p, x, y, 3);
    await read();
    const surface = p.zoomAt.point as V3;
    const range = distance(eye, surface);
    expect(Math.abs(range / depth - 1)).toBeLessThan(0.01);
    glideHolding(p, surface, x, y);
    // (Three notches of the way to the surface itself, not to the target's depth behind it.)
    expect(distance(p.pose.eye, surface) / range).toBeCloseTo(0.8 ** 3, 9);
    // (One gesture, however long a busy machine took over the glide: `ZOOM_GESTURE_MS`.)
    p.zoomAt.lastAt = performance.now();
    at(p, x, y, -3);
    glideHolding(p, surface, x, y);
    expect(distance(p.pose.eye, eye)).toBeLessThan(1e-6);
  }
});

test('over nothing it holds the point at the target\'s depth, in perspective and in parallel', async () => {
  for (const parallel of [false, true]) {
    for (const [x, y] of CORNERS) {
      const { p } = await shown();
      p.setOrthographic(parallel);
      const far = distance(p.pose.eye, p.center);
      const q = pointAtDepth(p.pose, x / W, y / H, p.aspect(), far, parallel ? far : 0);
      at(p, x, y, 4);
      await read();
      expect(distance(p.zoomAt.point, q)).toBeLessThan(1e-9);
      glideHolding(p, q, x, y);
      expect(distance(p.pose.eye, p.center) / far).toBeCloseTo(0.8 ** 4, 9);
      // (The target keeps its own place in the picture: turning stays about what is looked at.)
      const [cx, cy] = project(p, p.center);
      expect(Math.hypot(cx - W / 2, cy - H / 2)).toBeLessThan(1e-4);
      at(p, x, y, -6);
      glideHolding(p, q, x, y);
    }
  }
});

test('one gesture keeps its point across a part\'s edge; the pointer moved on takes another', async () => {
  const { p, log } = await shown();
  for (let i = 0; i < 2 * W * 2 * H; i++) paint(p, i % (2 * W), Math.floor(i / (2 * W)), { inst: 0, t: 300 });
  at(p, 20, 20, 1);
  await read();
  const held = p.zoomAt;
  const { point } = held;
  p.glide(1 / 60);
  clearFrame(p);
  const reads = () => log.filter((l) => l.startsWith('copy gbuf')).length;
  const before = reads();
  for (const dx of [1, -1, 2]) at(p, 20 + dx, 20, 0.2);
  p.zoomLeft = 0; // (Glided out, but within the gesture's time.)
  at(p, 20, 21, -0.2);
  await read();
  expect(p.zoomAt).toBe(held);
  expect(p.zoomAt.point).toBe(point);
  expect(reads()).toBe(before);
  at(p, 30, 20, 1);
  expect(p.zoomAt).not.toBe(held);
  // (Nor does it outlast the camera being turned, or its time.)
  p.orbit(1, 0);
  expect(p.zoomAt).toBeNull();
  at(p, 30, 20, 1);
  const last = p.zoomAt;
  p.zoomLeft = 0;
  last.lastAt -= 1000;
  at(p, 30, 20, 1);
  expect(p.zoomAt).not.toBe(last);
});

test('the next orbit is about the surface zoomed into, only while it is still there', async () => {
  const path = new URL('./moving.inkb', import.meta.url);
  const load = async () => parseBundleAsync(readFileSync(path).buffer as ArrayBuffer);
  const place = (i: number) => (p: Player) => p.setPartOverrides(new Map([[i, { offset: [0, 0, 5] }]]));
  const cases: [string, boolean, (p: Player) => unknown, number?][] = [
    ['nothing changed', true, () => {}],
    ['a highlight', true, (p) => p.setPartOverrides(new Map([[0, { highlight: [1, 0, 0, 1] }]]))],
    ['another part moved', true, place(1)],
    ['moved and put back', true, (p) => (place(0)(p), p.clearPartOverrides())],
    ['the part moved', false, place(0)],
    ['the part slid by its motion', false, (p) => p.setTime(0.5)],
    ['the part grown in place by its motion', false, (p) => p.setTime(0.5), 1],
    ['the part hidden', false, (p) => p.setPartOverrides(new Map([[0, { hidden: true }]]))],
    ['a section cut', false, (p) => p.setSlicePlane({ origin: [0, 0, 0], normal: [0, 0, 1] })],
    ['the same file reloaded', false, async (p) => p.loadBundle(await load(), { preserveCamera: true })],
  ];
  const got: [string, boolean][] = [];
  for (const [name, stays, change, inst = 0] of cases) {
    const { p } = await shown();
    p.orbitZoomSurface = true;
    for (let i = 0; i < 2 * W * 2 * H; i++) paint(p, i % (2 * W), Math.floor(i / (2 * W)), { inst, t: 0.7 * distance(p.pose.eye, p.center) });
    at(p, 70, 10, 3);
    await read();
    const surface = [...p.zoomAt.point] as V3;
    glideHolding(p, surface, 70, 10);
    const target = [...p.center] as V3;
    await change(p);
    p.orbit(20, 5);
    expect(surface).not.toEqual(target);
    got.push([name, distance(p.center, stays ? surface : target) === 0]);
  }
  expect(got.filter(([, right]) => !right)).toEqual([]);
});

test.each([
  ['moved', (p: Player) => p.setPartOverrides(new Map([[0, { offset: [0, 0, 5] }]]))],
  ['cut', (p: Player) => p.setSlicePlane({ origin: [0, 0, 0], normal: [0, 0, 1] })],
] as const)('a surface %s after the picture was drawn, before it was read, is no pivot', async (_, change) => {
  const { p } = await shown();
  p.orbitZoomSurface = true;
  for (let i = 0; i < 2 * W * 2 * H; i++) paint(p, i % (2 * W), Math.floor(i / (2 * W)), { inst: 0, t: 0.7 * distance(p.pose.eye, p.center) });
  change(p);
  at(p, 70, 10, 3);
  await read();
  glideHolding(p, p.zoomAt.point, 70, 10);
  const target = [...p.center];
  p.orbit(20, 5);
  expect(p.center).toEqual(target);
});

test('a zoom that carries the eye past the surface before readback keeps the orbit center', async () => {
  const { p } = await shown();
  p.orbitZoomSurface = true;
  for (let i = 0; i < 2 * W * 2 * H; i++) paint(p, i % (2 * W), Math.floor(i / (2 * W)), { inst: 0, t: 0.03 * distance(p.pose.eye, p.center) });
  at(p, 70, 10, 8);
  p.glide(1 / 60);
  await read();
  glideHolding(p, p.zoomAt.point, 70, 10);
  const target = [...p.center];
  p.orbit(20, 5);
  expect(p.center).toEqual(target);
});

test('a surface read late moves nothing on screen, and a stale one is dropped', async () => {
  const { p } = await shown();
  for (let i = 0; i < 2 * W * 2 * H; i++) paint(p, i % (2 * W), Math.floor(i / (2 * W)), { inst: 0, t: 200 });
  const q = pointAtDepth(p.pose, 60 / W, 10 / H, p.aspect(), 500);
  at(p, 60, 10, 1);
  p.glide(1 / 60);
  await read();
  glideHolding(p, q, 60, 10);
  at(p, 10, 50, 1);
  p.orbit(5, 5);
  const taken = p.getCameraState();
  await read();
  expect(p.getCameraState()).toEqual(taken);
});

test('a native tile drawn over the picture is traced again for the surface, and put back', async () => {
  const { p, hooks, log } = await shown();
  p.hiResGbufDirty = true;
  p.lastRenderPose = p.pose;
  hooks.trace = (row) => {
    for (let x = 0; x < p.renderW; x++) paint(p, x, row, { inst: 0, t: 321 });
  };
  const from = log.length;
  at(p, 40, 30, 1);
  await read();
  expect(distance(p.pose.eye, p.zoomAt.point)).toBeCloseTo(321, 0);
  expect(log.slice(from).filter((l) => l.includes('pick-row-backup@0 -> gbuf')).length).toBe(1);
});

test('a frame being drawn is not read: the next one looks the surface up as it begins', async () => {
  const { p } = await shown();
  for (let i = 0; i < 2 * W * 2 * H; i++) paint(p, i % (2 * W), Math.floor(i / (2 * W)), { inst: 0, t: 250 });
  p.inFlight = true;
  at(p, 40, 30, 1);
  expect(p.zoomAt.unread).toBe(true);
  p.glide(0.001);
  expect(p.zoomAt.unread).toBe(false);
  await read();
  expect(distance(p.pose.eye, p.zoomAt.point)).toBeGreaterThan(240);
  expect(distance(p.pose.eye, p.zoomAt.point)).toBeLessThan(260);
});

test('a target far short of, or far past, the surface zoomed on goes to its depth, unseen', async () => {
  const { p } = await shown();
  for (const depth of [400, 9]) {
    p.setCameraPose([0, -100, 0], [0, -60, 0], false);
    const seen = project(p, p.center);
    p.zoomAt = null;
    p.zoom(0.1, LEFT + 50, TOP + 20);
    p.zoomOnto(p.zoomAt, depth);
    expect(project(p, p.center)[0]).toBeCloseTo(seen[0], 6);
    expect(project(p, p.center)[1]).toBeCloseTo(seen[1], 6);
    expect(distance(p.pose.eye, p.center)).toBeCloseTo(depth, 6);
  }
});

test('zoomed in or out without end it stops, right way round, and comes straight back', async () => {
  for (const parallel of [false, true]) {
    const { p } = await shown();
    p.setOrthographic(parallel);
    const home = p.getCameraState();
    // (As far out as shows the whole scene, though a small part was focused last.)
    p.radius = 1;
    const far = distance(home.eye, home.center);
    const run = (notches: number) => {
      for (let i = 0; i < 60; i++) {
        at(p, 8, 50, notches);
        const q = p.zoomAt.point as V3;
        glideHolding(p, q, 8, 50);
        expect([...p.pose.eye, ...p.center].every(Number.isFinite)).toBe(true);
        expect(distance(p.pose.eye, q)).toBeGreaterThan(NEAR - 1e-6);
        const f = poseAxes(p.pose)[2];
        expect(p.center.reduce((s: number, c: number, i: number) => s + (c - p.pose.eye[i]) * f[i], 0)).toBeGreaterThan(0);
      }
      const still = p.getCameraState();
      at(p, 8, 50, notches);
      glideHolding(p, p.zoomAt.point, 8, 50);
      expect(distance(p.pose.eye, still.eye)).toBeLessThan(1e-6);
    };
    run(4);
    expect(distance(p.pose.eye, p.center)).toBeLessThan(NEAR + 1e-6);
    run(-4);
    expect(distance(p.pose.eye, p.center)).toBeGreaterThan(2 * far);
    expect([p.pose.yaw, p.pose.pitch]).toEqual([home.yaw, home.pitch]);
    at(p, 8, 50, 1);
    p.glide(1);
    expect(distance(p.pose.eye, p.center)).toBeLessThan(distance(home.eye, home.center) * 16);
  }
});

test('a screw focused in a 600 mm machine is zoomed right into, and back out to the whole machine', async () => {
  const { p } = await shown();
  const body = (lo: V3, hi: V3) => ({ bounds_lo: lo, bounds_hi: hi });
  const still = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0];
  p.state = {
    bundle: {
      manifest: {
        lo: [-300, -300, 0], hi: [300, 300, 600],
        instances: [{ body: 0, path: 'frame' }, { body: 1, path: 'screw' }],
        bodies: [body([-300, -300, 0], [300, 300, 600]), body([290, 290, 590], [294, 294, 600])],
      },
    },
    shown: [0, 1], xf: [...still, ...still],
    instances: [{ body: 0 }, { body: 1 }], drawnAs: (i: number) => [i],
  };
  expect(p.focusPart('screw', false)).toBe(true);
  expect(p.radius).toBeLessThan(10);
  const screw = [...p.center] as V3;
  for (let i = 0; i < 20; i++) {
    at(p, 40, 30, 1);
    p.glide(1);
  }
  expect(distance(p.pose.eye, screw)).toBeCloseTo(NEAR, 6);
  for (let i = 0; i < 60; i++) {
    at(p, 40, 30, -1);
    p.glide(1);
  }
  for (let corner = 0; corner < 8; corner++) {
    const [x, y] = project(p, [corner & 1 ? 300 : -300, corner & 2 ? 300 : -300, corner & 4 ? 600 : 0]);
    expect(x > 0 && x < W && y > 0 && y < H).toBe(true);
  }
});

test('a zoom takes over from a flight where it is; no zoom at all leaves it flying', async () => {
  const { p } = await shown();
  p.setView('back');
  p.glide(0.1);
  at(p, 10, 10, 0);
  expect(p.fly).not.toBeNull();
  const { yaw } = p.pose;
  at(p, 10, 10, 1);
  expect(p.fly).toBeNull();
  p.glide(1);
  expect(p.pose.yaw).toBe(yaw);
  at(p, NaN, 10, 1);
  p.zoom(1, Infinity, 0);
  p.glide(1);
  expect(p.pose.eye.every(Number.isFinite)).toBe(true);
});
