// The ops section's boolean DAGs (`opb == 254`) rewritten for the GPU in 64 registers (`opb == 253`),
// so WGSL compiles `inside()` with two scalar `u32`s and no local-memory spill (scene.rs mirrors it).

/**
 * Rewrite the `opb == 254` boolean DAG at `off` of `ops` (a copy, never a caller's bundle) in place
 * as `opb == 253` (64-register-allocated 3-byte steps: `[(kind<<6)|dst, a, b]`), so WGSL compiles
 * `inside()` with two scalar `u32`s and zero local-memory spill. False, `ops` part rewritten,
 * where the DAG needs more than 64 live registers or does not fit before `end`.
 */
export function rewriteOpsBlobReg64(ops: Uint8Array, off: number, end: number): boolean {
  if (!Number.isSafeInteger(off) || off < 0 || !Number.isSafeInteger(end) || end > ops.length ||
      off + 2 > end || ops[off] !== 254) return false;
  const cnt = ops[off + 1];
  if (off + 2 + cnt * 3 > end) return false;
  const base = off + 2;
  const lastUse = new Int16Array(256).fill(-1, 0, cnt);
  const regOf = new Int8Array(256).fill(-1, 0, cnt);
  for (let k = 0; k < cnt; k++) {
    const o = base + 3 * k;
    const kind = ops[o];
    const a = ops[o + 1];
    const b = ops[o + 2];
    if (kind === 3 || kind === 4) {
      if (a >= k || b >= k) return false;
      lastUse[a] = k;
      lastUse[b] = k;
    } else if (kind !== 2) {
      if (a >= k) return false;
      lastUse[a] = k;
    }
  }
  let freeLo = 0xffffffff;
  let freeHi = 0xffffffff;
  const allocReg = (): number => {
    if (freeLo !== 0) {
      const bit = freeLo & -freeLo;
      freeLo ^= bit;
      return 31 - Math.clz32(bit);
    }
    if (freeHi !== 0) {
      const bit = freeHi & -freeHi;
      freeHi ^= bit;
      return 63 - Math.clz32(bit);
    }
    return -1;
  };
  const freeReg = (r: number) => {
    if (r < 32) freeLo |= 1 << r;
    else freeHi |= 1 << (r - 32);
  };
  for (let k = 0; k < cnt; k++) {
    const o = base + 3 * k;
    const kind = ops[o];
    const a = ops[o + 1];
    const b = ops[o + 2];
    let encKind: number;
    let encA: number;
    let encB = 0;
    if (kind === 2) {
      encKind = 0;
      encA = a;
    } else {
      const ra = regOf[a];
      if (ra < 0) return false;
      encA = ra;
      if (kind === 3 || kind === 4) {
        const rb = regOf[b];
        if (rb < 0) return false;
        encKind = kind === 3 ? 1 : 2;
        encB = rb;
        if (lastUse[a] === k) { freeReg(ra); regOf[a] = -1; }
        if (lastUse[b] === k && regOf[b] >= 0) { freeReg(rb); regOf[b] = -1; }
      } else {
        encKind = 3;
        if (lastUse[a] === k) { freeReg(ra); regOf[a] = -1; }
      }
    }
    let dst = 0;
    if (k + 1 < cnt) {
      dst = allocReg();
      if (dst < 0) return false;
      if (lastUse[k] > k) {
        regOf[k] = dst;
      } else {
        freeReg(dst);
      }
    }
    ops[o] = (encKind << 6) | dst;
    ops[o + 1] = encA;
    ops[o + 2] = encB;
  }
  ops[off] = 253;
  return true;
}

/** A copy of geo bytes to write at byte `at`. */
export interface GeoWrite {
  at: number;
  bytes: Uint8Array<ArrayBuffer>;
}

/** Every byte of `base` written once: `over`'s, in turn and apart, in its own bytes' place. */
export function writesOver(base: Uint8Array<ArrayBuffer>, over: readonly GeoWrite[]): GeoWrite[] {
  const writes: GeoWrite[] = [];
  let at = 0;
  for (const w of over) {
    writes.push({ at, bytes: base.subarray(at, w.at) }, w);
    at = w.at + w.bytes.length;
  }
  return [...writes, { at, bytes: base.subarray(at) }];
}

/**
 * The `254` DAGs at byte offsets `offs` from `opsStart` (scene.rs `patch_ops`) rewritten in place in
 * `bytes`, a copy of geo from byte `from` (`rewriteOpsBlobReg64`; one already `253` is left).
 */
export function rewritePatchOpsReg64(bytes: Uint8Array, from: number, opsStart: number, offs: readonly number[]): boolean {
  for (const off of offs) {
    const at = opsStart + off - from;
    if (!Number.isSafeInteger(off) || off < 0 || at < 0 || at >= bytes.length) return false;
    if (bytes[at] === 253) {
      if (at + 2 > bytes.length || at + 2 + bytes[at + 1] * 3 > bytes.length) return false;
    } else if (!rewriteOpsBlobReg64(bytes, at, bytes.length)) return false;
  }
  return true;
}

/**
 * Copies of the geo sections holding `opb == 254` boolean DAGs (`geo[metaOps..treeAt]`, the ops
 * table's, and those a patch appended, `patchOps`), each rewritten as `253`
 * (`rewriteOpsBlobReg64`), for upload without mutating the caller's `SceneBundle` buffer.
 * `ok` iff every DAG fits in <= 64 live registers and within Bank 0.
 */
export function buildOpsReg64(
  geoBytes: Uint8Array,
  metaOps: number,
  treeAt: number,
  bank0Bytes: number,
  patchOps: readonly number[] = [],
): { ok: boolean; writes: GeoWrite[] } {
  const fail = { ok: false, writes: [] };
  const opsStart = metaOps * 4;
  const opsEnd = treeAt * 4;
  const end = Math.min(geoBytes.byteLength, bank0Bytes);
  if (!Number.isSafeInteger(metaOps) || !Number.isSafeInteger(treeAt) || metaOps < 0 || treeAt < metaOps ||
      !Number.isSafeInteger(end) || opsEnd > end) return fail;
  const writes: GeoWrite[] = [];
  if (opsEnd > opsStart + 4) {
    const dv = new DataView(geoBytes.buffer, geoBytes.byteOffset + opsStart, opsEnd - opsStart);
    const tableBytes = dv.getUint32(0, true);
    if (tableBytes !== 0) {
      if (tableBytes < 4 || (tableBytes & 3) !== 0 || tableBytes >= opsEnd - opsStart) return fail;
      const touched: number[] = [];
      for (let i = 0; i < tableBytes >>> 2; i++) {
        const off = dv.getUint32(i * 4, true);
        if (off + 2 > opsEnd - opsStart) return fail;
        const tag = geoBytes[opsStart + off];
        if (tag === 255) continue;
        if (tag === 253) {
          if (off + 2 + geoBytes[opsStart + off + 1] * 3 > opsEnd - opsStart) return fail;
          continue;
        }
        if (tag !== 254) return fail;
        touched.push(off);
      }
      if (touched.length > 0) {
        const opsCopy = new Uint8Array(geoBytes.subarray(opsStart, opsEnd));
        for (const off of touched) {
          if (!rewriteOpsBlobReg64(opsCopy, off, opsCopy.length)) return fail;
        }
        writes.push({ at: opsStart, bytes: opsCopy });
      }
    }
  }
  if (patchOps.length > 0) {
    // (From the word the first blob begins in: a patch names its `254` blobs alone, so after a
    // `255` blob the first lies at any byte, and `writeBuffer` takes whole words only.)
    let first = end;
    for (const off of patchOps) first = Math.min(first, opsStart + off);
    const from = first - (first % 4);
    if (end % 4 !== 0 || from < opsEnd || from >= end) return fail;
    const copy = new Uint8Array(geoBytes.subarray(from, end));
    if (!rewritePatchOpsReg64(copy, from, opsStart, patchOps)) return fail;
    writes.push({ at: from, bytes: copy });
  }
  return { ok: true, writes };
}
