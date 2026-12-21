// `createViewport`'s own input, on a stand-in player and canvas (no GPU or DOM under `bun test`):
// one pointer drags at a time and a cancelled drag ends, shortcuts leave chords and fields alone,
// and a refused option lets the device go.
import { afterEach, beforeEach, expect, test } from 'bun:test';
import { createViewport, type ViewportOptions } from '../src/index';
import { WebGpuPlayer } from '../src/player';

const g = globalThis as Record<string, unknown>;
const realCreate = WebGpuPlayer.create;
const saved = { window: g.window, raf: g.requestAnimationFrame, caf: g.cancelAnimationFrame };
let win: EventTarget & Record<string, unknown>;
/** What the last viewport made asked of its player, even where opening it failed. */
let calls: string[] = [];

beforeEach(() => {
  win = Object.assign(new EventTarget(), { devicePixelRatio: 1, innerWidth: 64, innerHeight: 48 });
  g.window = win;
  g.requestAnimationFrame = () => 0;
  g.cancelAnimationFrame = () => {};
});
afterEach(() => {
  WebGpuPlayer.create = realCreate;
  g.window = saved.window;
  g.requestAnimationFrame = saved.raf;
  g.cancelAnimationFrame = saved.caf;
});

/** A viewport on a player that logs each call made of it, and the canvas it listens on. */
async function viewport(options: ViewportOptions = {}) {
  calls = [];
  const player = new Proxy({ presetIndex: 0, autoLoop: false, playing: false } as Record<string | symbol, unknown>, {
    get: (o, k) =>
      k in o || k === 'then'
        ? o[k]
        : (...a: unknown[]) => {
            calls.push(`${String(k)}(${a.join(',')})`);
            if (k === 'setQuality' && a[0] === 'bogus') throw new Error('unknown quality: bogus');
            return k === 'pick' ? Promise.resolve(null) : undefined;
          },
  });
  WebGpuPlayer.create = (async () => player) as unknown as typeof WebGpuPlayer.create;
  const canvas = Object.assign(new EventTarget(), {
    width: 64,
    height: 48,
    parentElement: null,
    classList: { add() {}, remove() {} },
    setPointerCapture() {},
    getBoundingClientRect: () => ({ left: 0, top: 0, width: 64, height: 48 }),
  });
  const vp = await createViewport(canvas as unknown as HTMLCanvasElement, options);
  const moves = () => calls.filter((c) => c.startsWith('orbit') || c.startsWith('pan'));
  return { vp, canvas, moves };
}

/** A pointer event; a finger down beside another's is not primary. */
const pointer = (type: string, pointerId: number, clientX: number, clientY: number, isPrimary = true) =>
  Object.assign(new Event(type), { pointerId, clientX, clientY, button: 0, shiftKey: false, isPrimary });

const key = (k: string, mods: Record<string, unknown> = {}, target?: object) => {
  const e = Object.assign(new Event('keydown', { cancelable: true }), { key: k, ctrlKey: false, metaKey: false, altKey: false }, mods);
  if (target) Object.defineProperty(e, 'target', { value: target });
  return e;
};

test('a drag the browser cancels ends: the pointer hovering after moves nothing', async () => {
  const { vp, canvas, moves } = await viewport();
  canvas.dispatchEvent(pointer('pointerdown', 1, 10, 10));
  canvas.dispatchEvent(pointer('pointermove', 1, 20, 10));
  expect(moves()).toEqual(['orbit(10,0)']);
  canvas.dispatchEvent(pointer('pointercancel', 1, 20, 10));
  canvas.dispatchEvent(pointer('pointermove', 1, 60, 40));
  expect(moves()).toEqual(['orbit(10,0)']);
  // (Capture lost without a cancel, as when the element is hidden, ends it too.)
  canvas.dispatchEvent(pointer('pointerdown', 1, 0, 0));
  canvas.dispatchEvent(pointer('lostpointercapture', 1, 0, 0));
  canvas.dispatchEvent(pointer('pointermove', 1, 30, 0));
  expect(moves()).toEqual(['orbit(10,0)']);
  vp.destroy();
});

test('a second finger neither steals the drag nor jumps the camera', async () => {
  const { vp, canvas, moves } = await viewport();
  canvas.dispatchEvent(pointer('pointerdown', 1, 0, 0));
  canvas.dispatchEvent(pointer('pointerdown', 2, 300, 300, false));
  canvas.dispatchEvent(pointer('pointermove', 2, 310, 310, false));
  canvas.dispatchEvent(pointer('pointermove', 1, 5, 0));
  expect(moves()).toEqual(['orbit(5,0)']);
  // (The second's lift is no click: the first's drag goes on.)
  canvas.dispatchEvent(pointer('pointerup', 2, 310, 310, false));
  canvas.dispatchEvent(pointer('pointermove', 1, 9, 0));
  expect(moves()).toEqual(['orbit(5,0)', 'orbit(4,0)']);
  expect(calls.filter((c) => c.startsWith('endDrag') || c.startsWith('pick'))).toEqual([]);
  // (A primary pointer down after a pointerup never came starts its own drag.)
  canvas.dispatchEvent(pointer('pointerdown', 3, 50, 50));
  canvas.dispatchEvent(pointer('pointermove', 3, 52, 50));
  expect(moves().at(-1)).toBe('orbit(2,0)');
  vp.destroy();
});

test("shortcuts leave chords (Ctrl+S, Cmd+F) and what is typed into a field to the browser and host", async () => {
  const { vp } = await viewport();
  const studio = () => calls.filter((c) => c.startsWith('cycleStudio')).length;
  const home = () => calls.filter((c) => c.startsWith('resetHome')).length;
  win.dispatchEvent(key('s', { ctrlKey: true }));
  win.dispatchEvent(key('f', { metaKey: true }));
  win.dispatchEvent(key('h', { altKey: true }));
  win.dispatchEvent(key('s', {}, { tagName: 'DIV', isContentEditable: true }));
  win.dispatchEvent(key('s', {}, { tagName: 'SELECT', isContentEditable: false }));
  expect([studio(), home()]).toEqual([0, 0]);
  win.dispatchEvent(key('s'));
  win.dispatchEvent(key('f'));
  expect([studio(), home()]).toEqual([1, 1]);
  vp.destroy();
});

test('an option refused as the viewport opens lets its device go', async () => {
  const opened = viewport({ quality: 'bogus' as ViewportOptions['quality'] });
  await expect(opened).rejects.toThrow(/unknown quality/);
  expect(calls.filter((c) => c.startsWith('destroy'))).toEqual(['destroy()']);
});
