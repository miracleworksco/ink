import { expect, test } from 'bun:test';
import { getLensScale, pixelHit, poseAxes } from '../src/nav';
import { recordingPlayer } from './recording_gpu';

test('a half turn orbits the subject at constant distance with no jump at the yaw seam', () => {
  const { p } = recordingPlayer();
  p.setCameraPose([10, -80, 30], [10, 20, 30], false);
  p.setView('back');
  for (let i = 0; i < 16; i++) {
    p.glide(0.25 / 16);
    const { eye, center, yaw, pitch } = p.getCameraState();
    const forward = poseAxes({ eye, yaw, pitch })[2];
    for (let axis = 0; axis < 3; axis++) {
      expect(eye[axis] + 100 * forward[axis]).toBeCloseTo(center[axis], 9);
    }
  }
  expect(p.fly).toBeNull();
  expect(p.pose.yaw).toBe(90);
});

test('focus and a preset fit the long side of a rod initially seen end-on, even with a sidebar', () => {
  const { p } = recordingPlayer();
  const rod = { bounds_lo: [-100, -1, -1], bounds_hi: [100, 1, 1] };
  p.state = {
    bundle: { manifest: { instances: [{ body: 0, path: 'rod' }], bodies: [rod] } },
    instances: [{ body: 0 }], drawnAs: (i: number) => [i],
    shown: [0], xf: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0],
  };
  p.setCameraPose([500, 0, 0], [0, 0, 0], false);
  p.setFitInsets({ left: 0.25 });
  const start = p.getCameraState();
  expect(p.focusPart('rod', false, 'front')).toBe(true);
  const destination = p.getCameraState();
  expect(destination.yaw).toBe(-90);
  const halfWidth = -destination.eye[1] * getLensScale() * p.aspect();
  expect(destination.eye[0] - 0.5 * halfWidth).toBeLessThan(-100);
  expect(destination.eye[0] + halfWidth).toBeGreaterThan(100);
  p.restoreCameraState(start);
  expect(p.focusPart('rod', true, 'front')).toBe(true);
  expect(p.getCameraState()).toEqual(start);
  p.glide(0.125);
  p.focusPart('rod', true, 'front');
  p.glide(0.125);
  expect(p.getCameraState()).toEqual(destination);
  const epoch = p.dirtyEpoch;
  p.focusPart('rod', true, 'front');
  p.focusPart('rod', false, 'front');
  expect(p.fly).toBeNull();
  expect(p.dirtyEpoch).toBe(epoch);
});

test('repeating a preset keeps the original distance throughout the turn', () => {
  const { p } = recordingPlayer();
  p.setCameraPose([100, 0, 0], [0, 0, 0], false);
  p.setView('iso');
  const target = p.fly.to;
  p.glide(0.125);
  p.setView('iso');
  p.glide(0.125);
  expect(p.pose.eye).toEqual(target.eye);
  p.setView('iso');
  expect(p.fly).toBeNull();

  // A preset can also agree with an explicit camera flight already in progress.
  p.setCameraPose([0, -999, 0], [0, 0, 0], false);
  p.setCameraPose([999, 0, 0], [0, 0, 0]);
  p.setView('right');
  p.glide(0.125);
  p.setView('right');
  p.glide(0.125);
  expect(p.pose.eye).toEqual([999, 0, 0]);
  expect(p.fly).toBeNull();
});

test('retargeting starts from the displayed frame and taking over cancels the flight', () => {
  const { p } = recordingPlayer();
  p.setCameraPose([100, 0, 0], [0, 0, 0], false);
  p.setCameraPose([0, 300, 0], [0, 100, 0]);
  p.glide(0.125);
  const halfway = p.getCameraState();
  expect(halfway.center).toEqual([0, 50, 0]);
  p.setView({ yaw: halfway.yaw + 0.001, pitch: halfway.pitch });
  expect(p.getCameraState()).toEqual(halfway);
  p.glide(0.125);
  expect(p.pose.yaw).toBeCloseTo(halfway.yaw + 0.0005, 9);
  p.orbit(4, 0);
  const taken = p.getCameraState();
  expect(p.glide(1)).toBe(false);
  expect(p.getCameraState()).toEqual(taken);
});

test('parallel picks keep their lateral position at any depth and cube faces are square on', () => {
  const { p } = recordingPlayer();
  p.setCameraPose([100, 0, 0], [0, 0, 0], false);
  const before = p.getCameraState();
  p.setOrthographic(true);
  expect(p.getCameraState()).toEqual({ ...before, orthographic: true });
  const at = (depth: number, distance: number) => pixelHit(before, 300, 50, 400, 200, 2, depth, distance);
  expect(at(10, 100).slice(1)).toEqual(at(90, 100).slice(1));
  expect(at(10, 100)[1]).toBeCloseTo(100 * getLensScale());
  expect(at(10, 0)[1]).toBeLessThan(at(90, 0)[1]);
  p.setView('top', false);
  expect(p.getCameraState().pitch).toBe(90);
  p.setView('bottom', false);
  expect(p.getCameraState().pitch).toBe(-90);
});

test('a pose, view or zoom made of a non-number is refused, never kept as the camera', () => {
  const { p } = recordingPlayer();
  p.setCameraPose([0, -100, 0], [0, 0, 0], false);
  const start = p.getCameraState();
  p.setCameraPose([Infinity, 0, 0], [0, 0, 0], false);
  p.setCameraPose([NaN, 0, 0], [0, 0, 0], false);
  p.setCameraPose([1e308, 0, 0], [-1e308, 0, 0], false);
  p.setView({ yaw: NaN, pitch: 0 }, false);
  p.setView({ yaw: 0, pitch: Infinity }, true);
  p.zoom(NaN);
  p.glide(1);
  expect(p.getCameraState()).toEqual(start);
  // (Still driven after: the camera was never poisoned.)
  p.orbit(10, 0);
  expect(p.getCameraState().eye.every(Number.isFinite)).toBe(true);
});

test('a studio index that is a fraction or no number names a preset, never none', () => {
  const { p } = recordingPlayer();
  for (const [asked, shown] of [[1.4, 1], [2.6, 0], [-1, 2], [NaN, 0], [Infinity, 0], [4, 1]]) {
    p.setStudio(asked);
    expect(p.presetIndex).toBe(shown);
  }
});

test('destroy lets the device and the canvas go at once', () => {
  const { p } = recordingPlayer();
  const gone: string[] = [];
  p.device.destroy = () => gone.push('device');
  p.context = { unconfigure: () => gone.push('canvas') };
  p.destroy();
  expect(gone.sort()).toEqual(['canvas', 'device']);
});

test("the view is the whole model from a fit to the next move, a preset's or someone's own", () => {
  const { p } = recordingPlayer();
  p.state = { drawnBounds: () => [[0, 0, 0], [30, 20, 10]] };
  expect(p.showsWhole()).toBe(false);
  p.fitView(true, true);
  // On its way there too, and as the room around the picture changes.
  p.glide(0.01);
  p.setFitInsets({ left: 0.3 });
  expect(p.showsWhole()).toBe(true);
  const onTheWay = p.getCameraState();
  p.glide(10);
  expect(p.showsWhole()).toBe(true);
  for (const move of [() => p.orbit(20, 5), () => p.pan(20, 5), () => p.setView('top', false), () => p.setCameraPose([9, 9, 9], [0, 0, 0], false)]) {
    p.fitView(true, false);
    move();
    expect(p.showsWhole()).toBe(false);
  }
  p.restoreCameraState(onTheWay);
  expect(p.showsWhole()).toBe(true);
});
