// A scene's packed geometry [prg | tree | surf] on the GPU: Bank 0, a storage buffer, and past it
// `geo_hi`, an rgba32uint 2D array texture (1024x1024 = 16 MiB/layer, up to 4 GiB, 0 storage slots).

import { bindLimit } from './layout';

/** Bank 0's cap: 128 MiB (33,554,432 u32 words), clamped to the device's binding size. */
const GEO_BANK0_MAX_WORDS = 33_554_432;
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

/** `geo_hi` holding `hi`, the words past Bank 0 (none: one empty texel). */
export function makeGeoHi(device: GPUDevice, hi: Uint32Array | null): GPUTexture {
  const usage = GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_DST;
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
