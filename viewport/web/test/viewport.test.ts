// `createViewport`'s own input, on a stand-in player and canvas (no GPU or DOM under `bun test`):
// one pointer drags at a time and a cancelled drag ends, shortcuts leave chords and fields alone,
// and a refused option lets the device go.
import { afterEach, beforeEach, expect, test } from 'bun:test';
import { createViewport, type ViewportOptions } from '../src/index';
import { WebGpuPlayer } from '../src/player';
import { recordingPlayer } from './recording_gpu';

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
async function viewport(options: ViewportOptions = {}, real?: WebGpuPlayer) {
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
  WebGpuPlayer.create = (async () => real ?? player) as unknown as typeof WebGpuPlayer.create;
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

test('the host clock ticks before each step and keeps ticking while a step is busy', async () => {
  let frame!: FrameRequestCallback;
  g.requestAnimationFrame = (callback: FrameRequestCallback) => {
    frame = callback;
    return 1;
  };
  const ticks: number[] = [];
  const steps: number[] = [];
  const { vp } = await viewport({ onFrame: (now) => ticks.push(now) });
  const busy = Promise.withResolvers<null>();
  vp.player.autoLoop = true;
  vp.player.step = () => {
    steps.push(ticks.at(-1)!);
    return busy.promise;
  };
  frame(10);
  frame(20);
  expect(ticks).toEqual([10, 20]);
  expect(steps).toEqual([10]);
  busy.resolve(null);
  await busy.promise;
  vp.player.autoLoop = false; // A snapshot owns the player, but the playhead keeps going.
  frame(30);
  vp.player.autoLoop = true;
  frame(40);
  expect(steps).toEqual([10, 40]);
  vp.destroy();
  frame(50);
  expect(ticks).toEqual([10, 20, 30, 40]);
});

test('a settled host stops requesting frames and wakes for playback, resize and device input', async () => {
  let next: FrameRequestCallback | null = null;
  g.requestAnimationFrame = (cb: FrameRequestCallback) => {
    expect(next).toBeNull();
    next = cb;
    return 1;
  };
  g.cancelAnimationFrame = () => { next = null; };
  const tick = async () => {
    const frame = next!;
    next = null;
    frame(performance.now());
    await Promise.resolve();
  };
  let playing = false;
  const { vp } = await viewport({ canSleep: () => !playing }, recordingPlayer().p);
  await tick();
  expect(next).toBeNull();
  playing = true;
  vp.setPlaying(false); // The host takes the clock and advances time itself.
  await tick();
  playing = false;
  await tick();
  expect(next).toBeNull();
  win.dispatchEvent(new Event('resize'));
  win.dispatchEvent(new Event('resize'));
  await tick();
  expect(next).toBeNull();
  vp.spaceMouse.pushExternalInput([]);
  await tick();
  expect(next).toBeNull();
  vp.destroy();
  win.dispatchEvent(new Event('gamepadconnected'));
  expect(next).toBeNull();
});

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

test('a click by an unsteady hand picks and turns nothing; a slow drag turns all the way, and picks nothing', async () => {
  const { vp, canvas, moves } = await viewport();
  const picks = () => calls.filter((c) => c.startsWith('pick')).length;
  const before = picks();
  canvas.dispatchEvent(pointer('pointerdown', 1, 10, 10));
  canvas.dispatchEvent(pointer('pointermove', 1, 11, 11));
  canvas.dispatchEvent(pointer('pointermove', 1, 10, 10));
  canvas.dispatchEvent(pointer('pointerup', 1, 10, 10));
  expect(moves()).toEqual([]);
  expect(picks()).toBe(before + 1);
  canvas.dispatchEvent(pointer('pointerdown', 1, 10, 10));
  for (let x = 11; x <= 15; x++) canvas.dispatchEvent(pointer('pointermove', 1, x, 10));
  canvas.dispatchEvent(pointer('pointerup', 1, 15, 10));
  expect(moves()).toEqual(['orbit(3,0)', 'orbit(1,0)', 'orbit(1,0)']);
  expect(picks()).toBe(before + 1);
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
  canvas.dispatchEvent(pointer('pointermove', 3, 54, 50));
  expect(moves().at(-1)).toBe('orbit(4,0)');
  vp.destroy();
});

/** A wheel or gesture event at (40, 12), as cancelable as the browser's. */
const at = (type: string, fields: Record<string, unknown>) =>
  Object.assign(new Event(type, { cancelable: true }), { clientX: 40, clientY: 12, deltaX: 0, deltaY: 0, deltaMode: 0, ctrlKey: false }, fields);

test('a wheel, a trackpad and a pinch each zoom at the pointer, by what they mean, and never scroll or zoom the page', async () => {
  const { vp, canvas } = await viewport();
  const zoomed = (type: string, fields: Record<string, unknown>) => {
    const from = calls.length;
    const e = at(type, fields);
    canvas.dispatchEvent(e);
    expect(e.defaultPrevented).toBe(true);
    return calls.slice(from).filter((c) => c.startsWith('zoom')).map((c) => {
      const [n, x, y] = c.slice(5, -1).split(',').map(Number);
      expect([x, y]).toEqual([40, 12]);
      return n;
    });
  };
  expect(zoomed('wheel', { deltaY: -100 })).toEqual([1]);
  expect(zoomed('wheel', { deltaY: 3, deltaMode: 1 })).toEqual([-1]);
  expect(zoomed('wheel', { deltaY: -7 })[0]).toBeCloseTo(0.07, 12);
  // (A pinch magnifies as the fingers do: 100 ln(1.1) pixels, or a gesture's scale, is 1.1x.)
  const tenth = Math.log(1.1) / -Math.log(0.8);
  expect(zoomed('wheel', { deltaY: -100 * Math.log(1.1), ctrlKey: true })[0]).toBeCloseTo(tenth, 12);
  expect(zoomed('gesturestart', { scale: 1 })).toEqual([]);
  expect(zoomed('gesturechange', { scale: 1.1 })[0]).toBeCloseTo(tenth, 12);
  expect(zoomed('gesturechange', { scale: 1 })[0]).toBeCloseTo(-tenth, 12);
  // (A pinch told both ways zooms once.)
  expect(zoomed('wheel', { deltaY: -5, ctrlKey: true })).toEqual([]);
  expect(zoomed('gestureend', { scale: 1 })).toEqual([]);
  // (Pent-up scroll is no leap.)
  expect(zoomed('wheel', { deltaY: -1e6 })).toEqual([4]);
  expect(zoomed('wheel', { deltaY: 9, deltaMode: 2 })).toEqual([-4]);
  expect(zoomed('wheel', { deltaY: -1e6, ctrlKey: true })).toEqual([1.5]);
  vp.destroy();
});

test('Shift and a wheel pan as a page scrolls, across or down', async () => {
  const { vp, canvas, moves } = await viewport();
  for (const e of [{ deltaX: 100 }, { deltaY: -3, deltaMode: 1 }, { deltaX: -8, deltaY: 6 }, { deltaY: 1e6 }]) {
    canvas.dispatchEvent(at('wheel', { shiftKey: true, ...e }));
  }
  expect(moves().map((c) => c.slice(4, -1).split(',').map((n) => Number(n) + 0))).toEqual([[-100, 0], [0, 100], [8, -6], [0, -400]]);
  expect(calls.filter((c) => c.startsWith('zoom'))).toEqual([]);
  // (With Ctrl it is still a pinch.)
  canvas.dispatchEvent(at('wheel', { shiftKey: true, ctrlKey: true, deltaY: -5 }));
  expect(calls.filter((c) => c.startsWith('zoom')).length).toBe(1);
  vp.destroy();
});

test('asked to, two fingers scrolling pan and a pinch or a mouse wheel still zooms', async () => {
  const { vp, canvas, moves } = await viewport();
  const zooms = () => calls.filter((c) => c.startsWith('zoom')).length;
  canvas.dispatchEvent(at('wheel', { deltaX: 30, deltaY: -12 }));
  expect([moves(), zooms()]).toEqual([[], 1]);
  vp.setScrollPans(true);
  canvas.dispatchEvent(at('wheel', { deltaX: 30, deltaY: -12 }));
  expect([moves(), zooms()]).toEqual([['pan(-30,12)'], 1]);
  canvas.dispatchEvent(at('wheel', { deltaY: -5, ctrlKey: true }));
  canvas.dispatchEvent(at('wheel', { deltaY: -3, deltaMode: 1 }));
  expect([moves().length, zooms()]).toEqual([1, 3]);
  vp.setScrollPans(false);
  canvas.dispatchEvent(at('wheel', { deltaY: -100 }));
  expect([moves().length, zooms()]).toEqual([1, 4]);
  vp.destroy();
});

test('two fingers pinching take over from the first one\'s drag, which then turns nothing', async () => {
  const { vp, canvas, moves } = await viewport();
  canvas.dispatchEvent(pointer('pointerdown', 1, 0, 0));
  canvas.dispatchEvent(at('gesturestart', { scale: 1 }));
  canvas.dispatchEvent(pointer('pointermove', 1, 20, 0));
  canvas.dispatchEvent(pointer('pointerup', 1, 20, 0));
  expect(moves()).toEqual([]);
  expect(calls.filter((c) => c.startsWith('endDrag') || c.startsWith('pick'))).toEqual(['endDrag()']);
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
