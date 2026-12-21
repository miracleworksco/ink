import { recordingPlayer } from './recording_gpu';
import { expect, test } from 'bun:test';
import { snapshotSize } from '../src/display';

test('a single snapshot dimension preserves aspect below 64 pixels', () => {
  expect(snapshotSize(1460, 900, { width: 80 })).toEqual({ width: 80, height: 49 });
  expect(snapshotSize(900, 1440, { height: 80 })).toEqual({ width: 50, height: 80 });
});

test('a derived dimension always has at least one pixel', () => {
  expect(snapshotSize(16000, 1, { width: 80 })).toEqual({ width: 80, height: 1 });
  expect(snapshotSize(1, 16000, { height: 80 })).toEqual({ width: 1, height: 80 });
});

test('explicit dimensions are clamped independently and no size keeps the source', () => {
  expect(snapshotSize(1460, 900, { width: 80, height: 80 })).toEqual({ width: 80, height: 80 });
  expect(snapshotSize(1460, 900, { width: 1, height: 3000 })).toEqual({ width: 64, height: 2048 });
  expect(snapshotSize(1460, 900, { width: 1 })).toEqual({ width: 64, height: 39 });
  expect(snapshotSize(3000, 40)).toEqual({ width: 3000, height: 40 });
});

test('a studio PNG re-presents the retained frame before reading the canvas in the same turn', async () => {
  const { p, log } = recordingPlayer();
  const png = new Blob(['picture'], { type: 'image/png' });
  p.state = {};
  p.dirty = false;
  p.display.shownTex = { createView: () => ({}) };
  p.canvas.toBlob = (done: BlobCallback, type: string) => {
    expect(log.at(-1)).toBe('submit');
    log.push(type);
    done(png);
  };
  const capture = p.captureCanvasPng();
  expect(log.at(-1)).toBe('image/png');
  expect(await capture).toBe(png);
  p.dirty = true;
  await expect(p.captureCanvasPng()).rejects.toThrow('Picture is not ready');
  p.dirty = false;
  p.display.shownTex = null;
  await expect(p.captureCanvasPng()).rejects.toThrow('No displayed picture');
});
