import { describe, expect, test } from 'bun:test';
import { readFileSync } from 'fs';
import { parseBundleAsync } from '../src/bundle';
import { clearFrame, paint, recordingPlayer, settle, type FakeBuffer } from './recording_gpu';

const moving = () => parseBundleAsync(readFileSync(new URL('./moving.inkb', import.meta.url)).buffer as ArrayBuffer);

/** A player showing moving.inkb at rest, its canvas 80 x 60 CSS pixels drawn at 2x. */
async function shown() {
  const r = recordingPlayer({ width: 80, height: 60 }, { width: 160, height: 120 });
  await r.p.loadBundle(await moving());
  await r.p.compileReady;
  await settle(r.p);
  return r;
}

/** A synthetic picture: part 0 across columns 40..99 of rows 50..69, part 1 in front of some of it. */
function picture(p: Awaited<ReturnType<typeof shown>>['p']) {
  clearFrame(p);
  for (let y = 50; y < 70; y++) {
    for (let x = 40; x < 100; x++) paint(p, x, y, { inst: 0, t: 100 });
    for (let x = 60; x < 64; x++) paint(p, x, y, { inst: 1, t: 50 }); // part 1's solid in front
    paint(p, 70, y, { inst: 0, t: 100, veil: { inst: 1, t: 60 } }); // part 1's glass in front
    paint(p, 80, y, { inst: 1, t: 50, veil: { inst: 0, t: 40 } }); // part 0's glass in front of part 1
    paint(p, 90, y, { inst: 0, flags: 4 }); // not finished tracing
    paint(p, 120, y, { inst: 1, t: 50 });
  }
}

describe('locating a part in a resting picture', () => {
  test('the last pixel of a small canvas is inside its pick buffers', async () => {
    for (const [width, height] of [[64, 40], [40, 64]]) {
      const size = { width, height };
      const { p } = recordingPlayer(size, size);
      await p.loadBundle(await moving());
      await p.compileReady;
      await settle(p);
      expect([p.renderW, p.renderH]).toEqual([width, height]);
      paint(p, width - 1, height - 1, { inst: 0, t: 100 });
      expect((await p.pick(width - 0.5, height - 0.5))?.instance).toBe(0);
    }
  });

  test('pick and visible rows ignore exit and uncertainty bits but preserve the no-face sentinel', async () => {
    const { p } = await shown();
    clearFrame(p);
    const [jx, jy] = p.lastJitter;
    const x = (c: number) => (c + 0.5 + jx) / 2;
    const y = (55.5 + jy) / 2;
    for (const [i, inst] of [1, 0x20000001, 0x40000001, 0x60000001, -1].entries()) {
      paint(p, 40 + i, 55, { inst: 0, t: 100, veil: { inst, t: 40 } });
      expect((await p.pick(x(40 + i), y))?.instance).toBe(inst < 0 ? 0 : 1);
    }
    expect((await p.visibleRows(1, [y]))!.rows[0].runs).toEqual([[x(40), x(43)]]);
  });

  test('reads its visible runs and the scene in CSS pixels through the jitter, without selecting', async () => {
    const { p } = await shown();
    expect([p.renderW, p.renderH]).toEqual([160, 120]);
    // (A later resting sample: the first is drawn unjittered.)
    await p.step(1);
    picture(p);
    p.selectInstances([1]);
    const [jx, jy] = p.lastJitter as [number, number];
    expect(Math.abs(jx) + Math.abs(jy)).toBeGreaterThan(0);
    const x = (c: number) => (c + 0.5 + jx) / 2;
    const at = await p.visibleRows(0, [(55.5 + jy) / 2, (10.5 + jy) / 2]);
    expect(at).not.toBeNull();
    expect(at!.pixel).toEqual([0.5, 0.5]);
    expect(at!.rows.map((r) => r.y)).toEqual([(10.5 + jy) / 2, (55.5 + jy) / 2]);
    expect(at!.rows[0]).toEqual({ y: (10.5 + jy) / 2, runs: [], scene: null, complete: true });
    expect(at!.rows[1].complete).toBe(false);
    expect(at!.rows[1].runs).toEqual([[x(40), x(59)], [x(64), x(69)], [x(71), x(89)], [x(91), x(99)]]);
    expect(at!.rows[1].scene).toEqual([x(40), x(120)]);
    expect(p.getSelectedInstances()).toEqual([1]);
  });

  test('a part ghosted by an override is clicked through to the solid behind it; clear material is not', async () => {
    const { p } = await shown();
    clearFrame(p);
    const [jx, jy] = p.lastJitter;
    const x = (c: number) => (c + 0.5 + jx) / 2;
    const y = (55.5 + jy) / 2;
    const shell = { inst: 1, t: 40 };
    paint(p, 40, 55, { inst: 0, t: 100, veil: shell }); // a gear in the shell
    paint(p, 41, 55, { inst: -1, veil: shell }); // the shell alone
    const found = async () => {
      const at = [await p.pick(x(40), y), await p.pick(x(41), y)];
      const rows = await p.visibleRows(1, [y]);
      return [at.map((h) => h?.instance), rows!.rows[0].runs];
    };
    expect(await found()).toEqual([[1, 1], [[x(40), x(41)]]]);
    const eye = p.lastRenderPose.eye;
    p.state.overrides.set(1, { ghost: true });
    expect(await found()).toEqual([[0, 1], [[x(41), x(41)]]]);
    // (Measured there too, not on the ghost before it.)
    const { point } = (await p.pick(x(40), y))!;
    expect(Math.hypot(...point.map((v: number, i: number) => v - eye[i]))).toBeCloseTo(100, 6);
  });

  test('a pixel is in a run exactly where pick() there finds the part', async () => {
    const { p } = await shown();
    picture(p);
    const at = (await p.visibleRows(0, [28]))!;
    const row = at.rows[0];
    const inRun = (x: number) => row.runs.some(([a, b]) => x >= a - 1e-9 && x <= b + 1e-9);
    for (let c = 36; c < 104; c++) {
      const x = (c + 0.5 + p.lastJitter[0]) / 2;
      const hit = await p.pick(x, row.y);
      expect([c, (hit?.instance ?? -1) === 0]).toEqual([c, inRun(x)]);
    }
  });

  test('traces rows a native tile or LOD proxies drew again, reads those, and puts the picture back', async () => {
    for (const inexact of ['tile', 'lod'] as const) {
      const { p, log, hooks } = await shown();
      // The exact picture, kept aside; the G-buffer holds what the tile or proxies left (part 1 everywhere).
      picture(p);
      const exact = (p.gbuf as FakeBuffer).bytes().slice();
      const exactVeil = (p.veilBuf as FakeBuffer).bytes().slice();
      for (let y = 0; y < 120; y++) for (let x = 0; x < 160; x++) paint(p, x, y, { inst: 1 });
      const row = 160 * 32;
      hooks.trace = (y) => {
        (p.gbuf as FakeBuffer).bytes().set(exact.subarray(y * row, (y + 1) * row), y * row);
        (p.veilBuf as FakeBuffer).bytes().set(exactVeil.subarray(y * row, (y + 1) * row), y * row);
      };
      if (inexact === 'tile') p.hiResGbufDirty = true;
      else p.lastLodRad = 2;
      const before = (p.gbuf as FakeBuffer).bytes().slice();
      const veil = (p.veilBuf as FakeBuffer).bytes().slice();
      log.length = 0;
      const at = (await p.visibleRows(0, [10, 28, 30]))!;
      expect(at.rows.length).toBe(3);
      expect(at.rows.map((r) => r.runs.length)).toEqual([0, 4, 4]);
      const rounds = log.filter((l) => l.startsWith('write round@0'));
      expect(rounds.length).toBe(3);
      expect(log.filter((l) => l === '  pipeline eye').length).toBe(3);
      expect(log.filter((l) => l.startsWith('write cam@0')).length).toBe(inexact === 'tile' ? 1 : 0);
      expect((p.gbuf as FakeBuffer).bytes()).toEqual(before);
      expect((p.veilBuf as FakeBuffer).bytes()).toEqual(veil);
    }
  });

  test('says nothing while the picture moves, plays or changes under the read', async () => {
    const { p } = await shown();
    picture(p);
    p.playing = true;
    expect(await p.visibleRows(0, [28])).toBeNull();
    p.playing = false;
    p.focusPart('', true);
    expect(await p.visibleRows(0, [28])).not.toBeNull();
    p.setView('top');
    expect(await p.visibleRows(0, [28])).toBeNull();
    await settle(p);
    picture(p);
    const reading = p.visibleRows(0, [28]);
    p.orbit(3, 0);
    expect(await reading).toBeNull();
  });

  test('bounds row work and never occupies the click lock while awaiting a read', async () => {
    const { p } = await shown();
    picture(p);
    expect(await p.visibleRows(-1, [28])).toBeNull();
    expect(await p.visibleRows(2, [28])).toBeNull();
    const empty = await p.visibleRows(0, [NaN, -1, 60, Infinity]);
    expect(empty?.rows).toEqual([]);
    const read = p.visibleRows(0, Array.from({ length: 120 }, (_, i) => i / 2));
    expect(p.pickPending).toBe(false);
    const hit = p.pick(25, 28);
    expect((await read)?.rows).toHaveLength(64);
    expect((await hit)?.instance).toBe(0);
  });

  test('distinguishes an unfinished ray from a completed row with no visible target', async () => {
    const { p } = await shown();
    clearFrame(p);
    paint(p, 75, 55, { inst: 0, flags: 4 });
    const at = await p.visibleRows(0, [27.75, 28.25]);
    expect(at?.rows.map((row) => [row.complete, row.runs])).toEqual([[false, []], [true, []]]);
  });

  test('waits for a first resting frame and rejects a view change during the wait', async () => {
    const { p } = await shown();
    picture(p);
    p.restSample = 0;
    p.inFlight = true;
    const hit = p.pick(25, 28);
    p.restSample = 1;
    p.endInFlight();
    expect((await hit)?.instance).toBe(0);
    p.inFlight = true;
    const read = p.visibleRows(0, [28]);
    p.endInFlight();
    expect((await read)?.rows[0].runs).toHaveLength(4);
    p.inFlight = true;
    const late = p.visibleRows(0, [28]);
    p.orbit(3, 0);
    p.endInFlight();
    expect(await late).toBeNull();
  });

  test('a click during a resting render waits for the picture instead of reporting empty space', async () => {
    const { p } = await shown();
    picture(p);
    p.inFlight = true;
    const hit = p.pick(25, 28);
    p.endInFlight();
    expect((await hit)?.instance).toBe(0);

    p.inFlight = true;
    const stale = p.pick(25, 28);
    p.orbit(3, 0);
    p.endInFlight();
    expect(await stale).toBe('busy');
  });

  test('a click while the model plays is read once its frame is drawn, and one that cannot be says so', async () => {
    const { p } = await shown();
    picture(p);
    p.selectInstances([1]);
    // (Playing: every frame has just moved, and another is always being drawn.)
    p.markDirty(true);
    p.inFlight = true;
    const playing = p.pick(25, 28);
    p.endInFlight();
    expect((await playing)?.instance).toBe(0);
    expect(p.getSelectedInstances()).toEqual([0]);

    // Empty space is what was drawn there. A flight, an unfinished pixel or a pick already under way is not.
    clearFrame(p);
    const [jx, jy] = p.lastJitter;
    paint(p, 75, 55, { inst: 0, flags: 4 });
    p.selectInstances([1]);
    expect(await p.pick((75.5 + jx) / 2, (55.5 + jy) / 2)).toBe('busy');
    p.inFlight = true;
    p.fly = { from: p.getCameraState(), to: p.getCameraState(), t: 0 };
    expect(await p.pick(25, 28)).toBe('busy');
    p.fly = null;
    p.endInFlight();
    p.pickPending = true;
    expect(await p.pick(25, 28)).toBe('busy');
    p.pickPending = false;
    expect(p.getSelectedInstances()).toEqual([1]);
    expect(await p.pick(25, 28)).toBeNull();
    expect(p.getSelectedInstances()).toEqual([]);
  });
});
