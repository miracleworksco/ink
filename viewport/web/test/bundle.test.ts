// Bundles and deltas read plain (`INKB` 2, `INKD` 1) and gzipped (`INKB` 3, `INKD` 2: bundle.rs
// `framed`), and a bundle Rust exported (`moving.inkb`: export_scene of tests/ink/moving.ink).
import { compileMoment } from '../src/nav/moment';
import { SceneState } from '../src/nav/scene';
import { describe, expect, test } from 'bun:test';
import { deflateRawSync, constants, crc32 } from 'node:zlib';
import {
  GUNZIP_MOST,
  gunzipMost,
  withoutGeometry,
  gunzip,
  parseBundle,
  parseBundleAsync,
  parseBundleOrDeltaAsync,
  parseDelta,
  parseDeltaAsync,
  readBundleAsync,
  receiveBundle,
  type SceneBundle,
} from '../src/bundle';

/** `[magic | version | json_len | bin_len | json, padded to 16 | bin]`, each gzipped where `gz`. */
function framed(magic: string, version: number, manifest: object, bin: Uint8Array, gz: boolean): ArrayBuffer {
  const plainJson = new TextEncoder().encode(JSON.stringify(manifest));
  const json = gz ? Bun.gzipSync(plainJson) : plainJson;
  const body = gz ? Bun.gzipSync(bin) : bin;
  const at = (16 + json.length + 15) & ~15;
  const out = new Uint8Array(at + body.length);
  out.set(new TextEncoder().encode(magic), 0);
  const v = new DataView(out.buffer);
  v.setUint32(4, version, true);
  v.setUint32(8, json.length, true);
  v.setUint32(12, body.length, true);
  out.set(json, 16);
  out.set(body, at);
  return out.buffer;
}

/** bundle.rs `gzip`: one member, its chunks raw deflate, each but the last ending on a sync flush. */
function chunkedGzip(bytes: Uint8Array, chunk: number): Uint8Array {
  const parts: Uint8Array[] = [Uint8Array.from([0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff])];
  for (let at = 0; at < bytes.length; at += chunk) {
    const last = at + chunk >= bytes.length;
    parts.push(deflateRawSync(bytes.subarray(at, at + chunk), { level: 4, finishFlush: last ? constants.Z_FINISH : constants.Z_SYNC_FLUSH }));
  }
  const trailer = new DataView(new ArrayBuffer(8));
  trailer.setUint32(0, Bun.hash.crc32(bytes), true);
  trailer.setUint32(4, bytes.length, true);
  parts.push(new Uint8Array(trailer.buffer));
  return Uint8Array.from(parts.flatMap((p) => Array.from(p)));
}

const body = { n: [8, 8, 8, 0], anchor: [4, 4, 4, 0], lo: [0, 0, 0], unit: [1, 1, 1], root: 0, depth: 1, la: 255, empty: false, bounds_lo: [0, 0, 0], bounds_hi: [8, 8, 8] };
const changing = (geoBytes: number, motion: object | null) => ({
  name: 'm', lo: [0, 0, 0], hi: [8, 8, 8], cell: 0.01, clear_needs_formulas: false,
  bodies: [body], shown: [0],
  instances: [{ path: 'a', body: 0, look: 0, clear: false, xf: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0] }],
  looks: [[0.5, 0.5, 0.5, 0, 0.5, 0, 0, 0]], moving_parts: [], time_span: motion ? [0, 1] : null, motion, geo_bytes: geoBytes,
});
/** 2 frames of one moving instance's transform after 16 geo words, then 2 frames of 4 moment words. */
const motion = { times: [0, 1], moving_instances: [0], xf_offset: 64, moments_offset: 160, moment_words: 4 };

/** A bundle's payload: geo words counting up, then `motion`'s transforms and moments. */
function payload(): Uint8Array {
  const words = new Uint32Array(16 + 24 + 8);
  words.forEach((_, i) => (words[i] = i * 0x01010101));
  new Float32Array(words.buffer, 64, 24).forEach((_, i, a) => (a[i] = i / 4));
  return new Uint8Array(words.buffer);
}
const bundleManifest = {
  ...changing(64, motion),
  meta_aidx: 4, meta_ops: 4, prg_len: 12, tree_at: 12, surf_at: 14, moment_at: 12, moment_words: 4, grids_at: 12, fence_at: 12,
  has_moving: true, marched: 0, interp: null, geo_offset: 0,
};
const deltaManifest = {
  ...changing(64 + 32, null),
  base_revision: 3, revision: 4, geo_mode: 'append', base_geo_words: 16, patch_geo_offset: 0, patch_geo_bytes: 32, patch_ops_offsets: [],
};

/** A bundle's payload and motion, as one parser read them. */
function seen(b: SceneBundle) {
  return {
    manifest: b.manifest,
    geo: Array.from(new Uint8Array(b.buffer, b.binOffset + b.manifest.geo_offset, b.manifest.geo_bytes)),
    xf: Array.from(b.motionXf ?? []),
    moments: Array.from(b.motionMoments ?? []),
  };
}

describe('plain and gzipped bundles', () => {
  test('word ranges stay inside the declared payload, including motion and delta views', async () => {
    for (const change of [{ geo_offset: -4 }, { geo_offset: 1 }, { geo_bytes: 63 }, { moment_at: 13 },
      { motion: { ...motion, xf_offset: -4 } }]) {
      expect(() => parseBundle(framed('INKB', 2, { ...bundleManifest, ...change }, payload(), false))).toThrow(/word range/);
    }
    const plain = framed('INKB', 2, bundleManifest, payload(), false);
    new DataView(plain).setUint32(12, payload().length - 1, true);
    expect(() => parseBundle(plain)).toThrow(/word range/);
    await expect(parseBundleAsync(plain)).rejects.toThrow(/word range/);
    for (const change of [{ patch_geo_offset: -4 }, { patch_geo_bytes: 31, geo_bytes: 95 }, { base_geo_words: 15.5, geo_bytes: 94 }]) {
      const frame = framed('INKD', 2, { ...deltaManifest, ...change }, new Uint8Array(32), true);
      await expect(parseDeltaAsync(frame)).rejects.toThrow();
    }
  });

  test('a bundle reads alike plain (2) and gzipped (3)', async () => {
    const plain = framed('INKB', 2, bundleManifest, payload(), false);
    const gz = framed('INKB', 3, bundleManifest, payload(), true);
    expect(gz.byteLength).toBeLessThan(plain.byteLength);
    const want = seen(parseBundle(plain));
    expect(want.xf.slice(0, 3)).toEqual([0, 0.25, 0.5]);
    expect(want.moments.length).toBe(8);
    expect(seen(await parseBundleAsync(plain))).toEqual(want);
    expect(seen(await parseBundleAsync(gz))).toEqual(want);
    const read = await parseBundleOrDeltaAsync(gz);
    if (read.kind !== 'full') throw new Error('a bundle');
    expect(seen(read.bundle)).toEqual(want);
    expect(() => parseBundle(gz)).toThrow(/parseBundleAsync/);
  });

  test('a delta reads alike plain (1) and gzipped (2)', async () => {
    const patch = Uint8Array.from({ length: 32 }, (_, i) => 255 - i);
    const plain = framed('INKD', 1, deltaManifest, patch, false);
    const gz = framed('INKD', 2, deltaManifest, patch, true);
    for (const d of [parseDelta(plain), await parseDeltaAsync(plain), await parseDeltaAsync(gz)]) {
      expect(d.manifest).toEqual(deltaManifest as never);
      expect(Array.from(d.patch)).toEqual(Array.from(patch));
    }
    const read = await parseBundleOrDeltaAsync(gz);
    if (read.kind !== 'delta') throw new Error('a delta');
    expect(read.delta.manifest.revision).toBe(4);
    expect(() => parseDelta(gz)).toThrow(/parseDeltaAsync/);
    await expect(parseDeltaAsync(framed('INKD', 7, deltaManifest, patch, true))).rejects.toThrow(/version: 7/);
  });

  test('a bundle in pieces: its manifest, then its payload inflated', async () => {
    const pending = await readBundleAsync(framed('INKB', 3, bundleManifest, payload(), true));
    expect(pending.manifest.prg_len).toBe(12);
    expect(seen(await pending.bundle).geo).toEqual(Array.from(payload().subarray(0, 64)));
    // (A payload that does not inflate: the manifest still read, the bundle refused.)
    const broken = new Uint8Array(framed('INKB', 3, bundleManifest, payload(), true));
    broken.fill(0x55, broken.length - 40, broken.length - 8);
    const torn = await readBundleAsync(broken.buffer);
    expect(torn.manifest.prg_len).toBe(12);
    await expect(torn.bundle).rejects.toThrow();
  });

  test('a gzip of sync-flushed chunks, one member, inflates whole', async () => {
    const bytes = Uint8Array.from({ length: 300_001 }, (_, i) => (i % 89 < 50 ? i >> 12 : (i * 2654435761) >>> 24));
    const gz = chunkedGzip(bytes, 65536);
    expect(gz.length).toBeLessThan(bytes.length);
    const got = await gunzip(gz);
    expect(got.length).toBe(bytes.length);
    expect(Buffer.compare(Buffer.from(got), Buffer.from(bytes))).toBe(0);
    expect((await gunzip(Bun.gzipSync(new Uint8Array(0)))).length).toBe(0);
  });
});

describe('a bundle still being sent', () => {
  const plain = () => framed('INKB', 2, bundleManifest, payload(), false);
  /** `bytes` sent `size` at a time, each piece once `next` is called. */
  const sending = (bytes: ArrayBuffer, size: number, whole = bytes.byteLength) => {
    let to!: ReadableStreamDefaultController<Uint8Array>;
    const body = new ReadableStream<Uint8Array>({ start: (c) => void (to = c) });
    let at = 0;
    const next = () => {
      if (at < whole) to.enqueue(new Uint8Array(bytes, at, Math.min(size, whole - at)).slice());
      at += size;
      if (at >= whole) to.close();
    };
    return { body, next, fail: (why: Error) => to.error(why), rest: () => { while (at < whole) next(); } };
  };

  test('is read once its manifest is here, each of its bytes once it is sent', async () => {
    const bytes = plain();
    for (const size of [1, 7, 16, bytes.byteLength]) {
      const s = sending(bytes, size);
      const got = receiveBundle(s.body);
      s.rest();
      const read = await got;
      if (read instanceof ArrayBuffer) throw new Error('a bundle');
      expect(seen(await read.bundle)).toEqual(seen(parseBundle(bytes)));
    }
    const payloadAt = bytes.byteLength - payload().length;
    const s = sending(bytes, payloadAt);
    const got = receiveBundle(s.body);
    s.next();
    const read = await got;
    if (read instanceof ArrayBuffer) throw new Error('a bundle');
    expect(read.manifest.prg_len).toBe(12);
    let here = 0;
    const { arriving } = read;
    const some = arriving!.upTo!(payloadAt + 8).then(() => here++);
    await arriving!.upTo!(payloadAt);
    await Bun.sleep(0);
    expect(here).toBe(0);
    s.next();
    await some;
    expect(Array.from(new Uint8Array(arriving!.buffer, payloadAt, 8))).toEqual(Array.from(payload().subarray(0, 8)));
  });

  test('a delta, a gzipped bundle and what is neither come whole', async () => {
    for (const bytes of [
      framed('INKD', 1, deltaManifest, new Uint8Array(32), false),
      framed('INKB', 3, bundleManifest, payload(), true),
      new TextEncoder().encode('no such model, and why').buffer as ArrayBuffer,
      new TextEncoder().encode('INKB').buffer as ArrayBuffer,
    ]) {
      const s = sending(bytes, 5);
      const got = receiveBundle(s.body);
      s.rest();
      expect(new Uint8Array((await got) as ArrayBuffer)).toEqual(new Uint8Array(bytes));
    }
  });

  test('one cut short, or whose sending fails, is refused: what waits for its bytes too', async () => {
    const bytes = plain();
    const end = bytes.byteLength;
    const early = sending(bytes, 16, 40);
    const none = receiveBundle(early.body);
    early.rest();
    await expect(none).rejects.toThrow(/Truncated/);
    for (const [why, stop] of [
      [/Truncated/, (s: ReturnType<typeof sending>) => s.rest()],
      [/gone/, (s: ReturnType<typeof sending>) => s.fail(new Error('gone'))],
    ] as const) {
      const s = sending(bytes, end - 100, end - 1);
      const got = receiveBundle(s.body);
      s.next();
      const read = await got;
      if (read instanceof ArrayBuffer) throw new Error('a bundle');
      const waits = read.arriving!.upTo!(end);
      stop(s);
      await expect(waits).rejects.toThrow(why);
      await expect(read.bundle).rejects.toThrow(why);
      await expect(read.arriving!.upTo!(end)).rejects.toThrow(why);
      await read.arriving!.upTo!(end - 100);
    }
    // One whose header's lengths no page could hold: refused, and no more of it is taken.
    const vast = plain();
    new Uint32Array(vast, 8, 2).fill(0xffffffff);
    let stopped = false;
    const body = new ReadableStream<Uint8Array>({ start: (c) => c.enqueue(new Uint8Array(vast)), cancel: () => void (stopped = true) });
    await expect(receiveBundle(body)).rejects.toThrow();
    expect(stopped).toBe(true);
  });
});

describe('a hostile or torn file', () => {
  test("a gzip trailer's size is a hint: never a buffer larger than its bytes could inflate to", async () => {
    const gz = Bun.gzipSync(new Uint8Array([1, 2, 3]));
    // (An 18-byte claim of 4 GiB: the stream refuses the length when it ends, after the buffer is made.)
    new DataView(gz.buffer, gz.byteOffset).setUint32(gz.length - 4, 0xffffffff, true);
    const Real = globalThis.Uint8Array;
    let largest = 0;
    globalThis.Uint8Array = new Proxy(Real, {
      construct(target, args, newTarget) {
        if (typeof args[0] === 'number') largest = Math.max(largest, args[0]);
        return Reflect.construct(target, args, newTarget);
      },
    });
    // (Its buffer is made before its first await: only what gunzip itself sizes is counted.)
    let inflating: Promise<unknown>;
    try {
      inflating = gunzip(gz);
    } finally {
      globalThis.Uint8Array = Real;
    }
    await expect(inflating).rejects.toThrow();
    expect(largest).toBeLessThanOrEqual(gz.length * 1032);
  });

  test('a bundle without its geometry keeps its motion, in buffers of its own', () => {
    const bundle = parseBundle(framed('INKB', 2, bundleManifest, payload(), false));
    const bare = withoutGeometry(bundle);
    expect(bare.manifest).toBe(bundle.manifest);
    expect(bare.buffer.byteLength).toBe(0);
    for (const k of ['motionXf', 'motionGroupXf', 'motionMemberRel', 'motionMoments'] as const) {
      expect(bare[k]).toEqual(bundle[k]);
      if (bare[k]) expect(bare[k]!.buffer.byteLength).toBe(bare[k]!.byteLength);
    }
    // (Its own already: not copied again.)
    expect(withoutGeometry(bare).motionXf).toBe(bare.motionXf);
  });

  test('a gzip as large as a real model may inflate past GUNZIP_MOST', () => {
    expect([0, 1 << 20, 32 << 20].map(gunzipMost)).toEqual([GUNZIP_MOST, GUNZIP_MOST, GUNZIP_MOST]);
    expect(gunzipMost(182e6)).toBeGreaterThan(334e6);
    expect(gunzipMost(4e9)).toBe(1 << 30);
  });

  test('a gzip inflating past GUNZIP_MOST is refused as it streams, never buffered past it', async () => {
    // (One member of MiB-long runs of zeros, each about 1 KiB of sync-flushed deflate, then `tail` zeros.)
    const mib = new Uint8Array(1 << 20);
    const run = deflateRawSync(mib, { finishFlush: constants.Z_SYNC_FLUSH });
    const bomb = (tail: number) => {
      const runs = GUNZIP_MOST >> 20;
      let crc = 0;
      for (let i = 0; i < runs; i++) crc = crc32(mib, crc);
      crc = crc32(new Uint8Array(tail), crc);
      const last = deflateRawSync(new Uint8Array(tail), { finishFlush: constants.Z_FINISH });
      const out = new Uint8Array(10 + runs * run.length + last.length + 8);
      out.set([0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff]);
      for (let i = 0; i < runs; i++) out.set(run, 10 + i * run.length);
      out.set(last, 10 + runs * run.length);
      const trailer = new DataView(out.buffer, out.length - 8);
      trailer.setUint32(0, crc, true);
      trailer.setUint32(4, GUNZIP_MOST + tail, true);
      return out;
    };
    const Real = globalThis.Uint8Array;
    let largest = 0;
    globalThis.Uint8Array = new Proxy(Real, {
      construct(target, args, newTarget) {
        if (typeof args[0] === 'number') largest = Math.max(largest, args[0]);
        return Reflect.construct(target, args, newTarget);
      },
    });
    try {
      expect((await gunzip(bomb(0))).length).toBe(GUNZIP_MOST);
      await expect(gunzip(bomb(1))).rejects.toThrow(/inflates past 256 MiB/);
    } finally {
      globalThis.Uint8Array = Real;
    }
    expect(largest).toBeLessThanOrEqual(GUNZIP_MOST);
  });

  test("a manifest's cross-references out of range are refused as it is read, not as it is drawn", async () => {
    const inst = bundleManifest.instances[0];
    for (const [change, why] of [
      [{ instances: [{ ...inst, body: 1 }] }, /instance slot 1 of 1/],
      [{ instances: [{ ...inst, body: -1 }] }, /instance slot -1/],
      [{ instances: [{ ...inst, xf: inst.xf.slice(0, 11) }] }, /11 words/],
      [{ shown: [3] }, /shown body 3 of 1/],
      [{ moving_parts: [{ body: 2, bodies: [0] }] }, /moving part slot 2/],
      [{ moving_parts: [{ body: 0, bodies: [0, 5] }] }, /moving part body 5/],
      [{ motion: { ...motion, moving_instances: [1] } }, /moving instance 1 of 1/],
      [{ motion: { ...motion, times: [], moment_words: 0 } }, /motion without times/],
      [{ motion: { ...motion, rigid_groups: [[0, 7]], group_xf_offset: 64, member_rel_offset: 64 } }, /rigid group member 7/],
    ] as const) {
      const manifest = { ...bundleManifest, ...change };
      expect(() => parseBundle(framed('INKB', 2, manifest, payload(), false))).toThrow(why);
      await expect(parseBundleAsync(framed('INKB', 3, manifest, payload(), true))).rejects.toThrow(why);
    }
    const delta = framed('INKD', 2, { ...deltaManifest, instances: [{ ...inst, body: 4 }] }, new Uint8Array(32), true);
    await expect(parseDeltaAsync(delta)).rejects.toThrow(/instance slot 4/);
  });
});

describe('a bundle Rust exported', () => {
  test('moving.inkb reads to the payload Rust wrote', async () => {
    const file = await Bun.file(new URL('./moving.inkb', import.meta.url)).arrayBuffer();
    expect(new DataView(file).getUint32(4, true)).toBe(3);
    const b = await parseBundleAsync(file);
    const m = b.manifest;
    expect([m.name, m.meta_aidx, m.meta_ops, m.tree_at, m.surf_at, m.geo_bytes, m.instances.length]).toEqual(['moving', 19, 55, 228, 10254, 41076, 2]);
    expect(m.motion?.times.length).toBe(5);
    expect(b.motionMoments?.length).toBe(5 * m.motion!.moment_words);
    const bytes = new Uint8Array(b.buffer, b.binOffset);
    // (bundle.rs `decode`'s payload of this file: its SHA-256.)
    expect(new Bun.CryptoHasher('sha256').update(bytes).digest('hex')).toBe('10a45492a7e30d1b4630661085741e2cc23453243eb3ae16cbe33fb8d917a5bb');
  });
});

test('belt phase follows t modulo 2 through wraps between rigid frames', () => {
  // t - 2 * floor(t / 2). The two sampled rows both read zero.
  const moment_program = { steps: [[4], [0, 2], [18, 0, 1], [14, 2], [17, 1, 3], [16, 0, 4]], outputs: [5] };
  const m = { ...motion, times: [-4, 4], moving_instances: [], moment_words: 1, moment_program };
  const manifest = { ...bundleManifest, moment_words: 1, time_span: m.times, motion: m };
  const scene = new SceneState(parseBundle(framed('INKB', 2, manifest, new Uint8Array(168), false)));
  for (const t of [-2.001, -2, -0.25, 0, 1.999999999, 2, 2.001, 3.5]) {
    const words = scene.setTime(t).moments!;
    expect(new Float32Array(words.buffer)[0]).toBe(Math.fround(t - 2 * Math.floor(t / 2)));
  }
});

test('scalar opcodes 5 through 24 match native value_of and moment_word', () => {
  // Reference singles from Rust, including undefined operations and ln(0).
  const outputs = Array.from({ length: 20 }, (_, i) => i + 3);
  function evaluate(t: number) {
    const steps = [[4], [0, t * 97 / 113], [0, 0.5], ...outputs.map(i => [i + 2, 0, 1, 2])];
    return Array.from(new Float32Array(compileMoment({ steps, outputs })(t).buffer));
  }
  expect(evaluate(-1)).toEqual([
    1, 1, 0, 1, 0.3678794503211975, 0, -0.8414709568023682, 0.5403022766113281, -1.5574077367782593, -1,
    -1.8584070205688477, -0.14159291982650757, 0.8584070801734924, 1.1649484634399414, -1, -0.8584070801734924,
    -2.280150890350342, 0, -0.8584070801734924, -0.8584070801734924,
  ]);
  expect(evaluate(0)).toEqual([-0, 0, 0, 0, 1, -3.4028234663852886e38, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0.5]);
  expect(evaluate(1).slice(-4)).toEqual([0.8614417314529419, 1, 1.3179008960723877, 0.5]);
});

test('rigid group playback follows short lift keys on a 150 second timeline', () => {
  for (const peak of [37.5, 37.5625, 37.625]) {
    const times = [0, peak - 0.06, peak - 0.03, peak, peak + 0.03, peak + 0.06, 150];
    const track = times.flatMap((t, i) => [1, 0, 0, 10 + t, 0, 1, 0, 20, 0, 0, 1, [0, 0, 1.5, 3, 1.5, 0, 0][i]]);
    const group = { times, moving_instances: [0], rigid_groups: [[0]], group_xf_offset: 64, member_rel_offset: 64 + track.length * 4 };
    const manifest = { ...bundleManifest, motion: group, moment_words: 0, time_span: [0, 150] };
    const data = new Float32Array([...Array(16).fill(0), ...track, ...manifest.instances[0].xf]);
    const scene = new SceneState(parseBundle(framed('INKB', 2, manifest, new Uint8Array(data.buffer), false)));
    for (const [dt, z] of [[0, 3], [-0.015, 2.25], [0.015, 2.25], [0.1, 0]]) {
      scene.setTime(peak + dt);
      expect(scene.baseXf[11]).toBeCloseTo(z, 5);
    }
  }
});
