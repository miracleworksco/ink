// A scene's packed geometry [prg | tree | surf] on the GPU: Bank 0, a storage buffer, and past it
// `geo_hi`, an rgba32uint 2D array texture (1024x1024 = 16 MiB/layer, up to 4 GiB, 0 storage slots).

import { bindLimit } from './layout';
import type { GeoWrite } from './ops_reg64';

/**
 * Bank 0's cap: all a box's word can name (28 bits: 1 GiB), as frame.rs `GEO_BANK0_MAX_WORDS`; a device that binds less
 * has the rest in `geo_hi`, which takes other shaders, slower ones.
 */
const GEO_BANK0_MAX_WORDS = 1 << 28;
const GEO_TEX_WIDTH = 1024;
const GEO_TEX_HEIGHT = 1024;
const GEO_TEX_LAYER_TEXELS = GEO_TEX_WIDTH * GEO_TEX_HEIGHT;

/** The most words Bank 0 holds on `device`. */
export function bank0Words(device: GPUDevice): number {
  return Math.max(4, Math.min(GEO_BANK0_MAX_WORDS, Math.floor(bindLimit(device) / 4)) & ~3);
}

/** Bank 0's words of a scene's `geoBytes` (`geoSplit`), and the most it holds (`limitWords`). */
export function geoSplitOf(device: GPUDevice, geoBytes: number): { geoSplit: number; limitWords: number } {
  const totalGeoWords = geoBytes / 4;
  const limitWords = bank0Words(device);
  return { geoSplit: totalGeoWords <= limitWords ? totalGeoWords : limitWords, limitWords };
}

/** A geo buffer's size for `bytes` of words: a quarter more (at most 8 MiB) for deltas', within `limit`. */
export function geoRoom(bytes: number, limit: number): number {
  return Math.max(16, Math.min(limit, bytes + Math.min(bytes >>> 2, 8 * 1024 * 1024)) & ~3);
}

/**
 * The most of a scene written or read at once. The browser and its GPU process each hold a write till the GPU has
 * taken it, so a whole printer's at once was 308 MB more in both.
 */
const GEO_PIECE = 32 << 20;
/** The most written at a time, of one still being sent to the page too. */
const GEO_WRITE = 8 << 20;

/** `writes` made to `buf` in turn, a piece at a time, each once its bytes are `here`; false, the rest unwritten, once `stale`. */
export async function writeGeo(
  device: GPUDevice,
  buf: GPUBuffer,
  writes: readonly GeoWrite[],
  stale: () => boolean,
  here: (piece: Uint8Array) => Promise<void> | null = () => null,
): Promise<boolean> {
  let held = 0;
  for (const { at, bytes } of writes) {
    for (let i = 0; i < bytes.length; ) {
      if (held === GEO_PIECE) {
        await device.queue.onSubmittedWorkDone();
        if (stale()) return false;
        held = 0;
      }
      const piece = bytes.subarray(i, i + Math.min(GEO_WRITE, GEO_PIECE - held)) as Uint8Array<ArrayBuffer>;
      const coming = here(piece);
      if (coming) {
        await coming;
        if (stale()) return false;
      }
      device.queue.writeBuffer(buf, at + i, piece);
      i += piece.length;
      held += piece.length;
    }
  }
  return true;
}

/** The first `bytes` of a scene's geometry as the GPU holds it: `split` words in Bank 0, the rest in `geo_hi`; null once `stale`, its buffers another's or gone. */
export async function readGeo(
  device: GPUDevice,
  bank0: GPUBuffer,
  hi: GPUTexture | null,
  split: number,
  bytes: number,
  stale: () => boolean,
): Promise<Uint8Array<ArrayBuffer> | null> {
  const out = new Uint8Array(bytes);
  // (A layer of `geo_hi`: 16 MiB.)
  const staged = device.createBuffer({ label: 'geo-read', size: GEO_PIECE, usage: GPUBufferUsage.MAP_READ | GPUBufferUsage.COPY_DST });
  try {
    const read = async (at: number, n: number, copy: (enc: GPUCommandEncoder) => void) => {
      const enc = device.createCommandEncoder({ label: 'geo-read' });
      copy(enc);
      device.queue.submit([enc.finish()]);
      await staged.mapAsync(GPUMapMode.READ, 0, (n + 7) & ~7);
      out.set(new Uint8Array(staged.getMappedRange(0, (n + 7) & ~7), 0, n), at);
      staged.unmap();
      return !stale();
    };
    const low = Math.min(split * 4, bytes);
    for (let at = 0; at < low; at += GEO_PIECE) {
      const n = Math.min(GEO_PIECE, low - at);
      if (!(await read(at, n, (enc) => enc.copyBufferToBuffer(bank0, at, staged, 0, n)))) return null;
    }
    const layer = GEO_TEX_LAYER_TEXELS * 16;
    for (let at = low, z = 0; at < bytes; at += layer, z++) {
      const whole = await read(at, Math.min(layer, bytes - at), (enc) =>
        enc.copyTextureToBuffer({ texture: hi!, origin: [0, 0, z] }, { buffer: staged, bytesPerRow: GEO_TEX_WIDTH * 16, rowsPerImage: hi!.height }, [GEO_TEX_WIDTH, hi!.height, 1]));
      if (!whole) return null;
    }
    return out;
  } finally {
    staged.destroy();
  }
}

/** `geo_hi` holding `hi`, the words past Bank 0 (none: one empty texel); null once `stale`. */
export async function makeGeoHi(device: GPUDevice, hi: Uint32Array | null, stale: () => boolean = () => false): Promise<GPUTexture | null> {
  const usage = GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST | GPUTextureUsage.COPY_SRC;
  const maxLayers = Math.max(1, device.limits.maxTextureArrayLayers ?? 256);
  if (!hi) {
    const tex = device.createTexture({ label: 'geo-hi-empty', size: [1, 1, Math.min(2, maxLayers)], format: 'rgba32uint', usage });
    device.queue.writeTexture({ texture: tex }, new Uint32Array(4), { bytesPerRow: 16, rowsPerImage: 1 }, [1, 1, 1]);
    return tex;
  }
  const hiWords = hi.length;
  const texels = Math.ceil(hiWords / 4);
  const layers = Math.ceil(texels / GEO_TEX_LAYER_TEXELS);
  if (layers > maxLayers) {
    throw new Error(
      `Geometry overflow needs ${layers} layers of 16 MiB, exceeding device maxTextureArrayLayers (${maxLayers})`,
    );
  }
  // Keep at least two layers so 2d-array views never hit single-layer 2D texture heuristics on GLES backends.
  const allocLayers = Math.min(Math.max(layers, 2), maxLayers);
  const h = layers > 1 ? GEO_TEX_HEIGHT : Math.ceil(texels / GEO_TEX_WIDTH);
  const tex = device.createTexture({ label: 'geo-hi', size: [GEO_TEX_WIDTH, h, allocLayers], format: 'rgba32uint', usage });
  const layerWords = GEO_TEX_WIDTH * h * 4;
  let scratch: Uint32Array | null = null;
  for (let l = 0; l < layers; l++) {
    // (Two layers at once, as `writeGeo`'s pieces.)
    if (l > 0 && l % (GEO_PIECE / (GEO_TEX_LAYER_TEXELS * 16)) === 0) {
      await device.queue.onSubmittedWorkDone();
      if (stale()) {
        tex.destroy();
        return null;
      }
    }
    const start = l * GEO_TEX_LAYER_TEXELS * 4;
    const end = Math.min(start + layerWords, hiWords);
    let src: Uint32Array;
    if (end - start === layerWords) {
      src = hi.subarray(start, end);
    } else {
      if (!scratch || scratch.length !== layerWords) scratch = new Uint32Array(layerWords);
      scratch.fill(0);
      scratch.set(hi.subarray(start, end), 0);
      src = scratch;
    }
    device.queue.writeTexture(
      { texture: tex, origin: [0, 0, l] },
      src.buffer,
      { offset: src.byteOffset, bytesPerRow: GEO_TEX_WIDTH * 16, rowsPerImage: h },
      [GEO_TEX_WIDTH, h, 1],
    );
  }
  return tex;
}

/** Update whole texels, retaining the original geometry on either side of the moving words. */
export function writeGeoHi(device: GPUDevice, tex: GPUTexture, hi: Uint32Array, hiStart: number, update: Uint32Array): void {
  if (!update.length) return;
  const hiEnd = hiStart + update.length;
  if (!Number.isSafeInteger(hiStart) || hiStart < 0 || hiEnd > hi.length) throw new Error('Motion outside geometry');
  const t1 = (hiEnd + 3) >>> 2;
  for (let cur = hiStart >>> 2; cur < t1; ) {
    const layer = Math.floor(cur / GEO_TEX_LAYER_TEXELS);
    const rem = cur - layer * GEO_TEX_LAYER_TEXELS;
    const y = Math.floor(rem / GEO_TEX_WIDTH);
    const x = rem - y * GEO_TEX_WIDTH;
    const rowEnd = Math.min(cur + (GEO_TEX_WIDTH - x), t1);
    const count = rowEnd - cur;
    const texels = new Uint32Array(count * 4);
    for (let i = 0; i < count * 4; i++) {
      const index = cur * 4 + i;
      if (index < hi.length) texels[i] = index >= hiStart && index < hiEnd ? update[index - hiStart] : hi[index];
    }
    device.queue.writeTexture({ texture: tex, origin: [x, y, layer] }, texels, { bytesPerRow: count * 16, rowsPerImage: 1 }, [count, 1, 1]);
    cur = rowEnd;
  }
}
