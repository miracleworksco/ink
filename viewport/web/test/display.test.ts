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
