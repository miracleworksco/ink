// Binary scene bundle (.inkb) and delta (INKD) parsers matching viewport/src/bundle.rs: a
// bundle's version 3 (a delta's 2) gzipped, read by `parseBundleAsync` and the like; versions 2
// (a delta's 1) plain, read by either.

import { MOST_PLACED } from './nav/tables';

export interface BodyPlacing {
  n: [number, number, number, number];
  anchor: [number, number, number, number];
  lo: [number, number, number];
  unit: [number, number, number];
  root: number;
  depth: number;
  la: number;
  empty: boolean;
  bounds_lo: [number, number, number];
  bounds_hi: [number, number, number];
}

export interface InstanceMeta {
  path: string;
  body: number;
  look: number;
  clear: boolean;
  xf: number[]; // 12 floats (3x4 row-major)
}

export interface MovingPartMeta {
  body: number;
  bodies: number[]; // placing indices per time window
  /** Its whole formula in `compiled_ranges`, which says at each moment which of the window's cells hold any of it; null or absent: not known. */
  ranged?: number | null;
}

export interface InterpConfig {
  wide: boolean;
  slots: number;
  slope_slots: number;
  paint_wide?: boolean;
  /** The paints' narrow programs' registers, their spill slots, whether one reads a grid (interp.rs `Text`; absent in older bundles). */
  paint_regs?: number;
  paint_slots?: number;
  paint_grids?: boolean;
}

/** Formulas the interpreter marches beside the compiled groups (shapes.rs `Moving::interpreted`). */
export interface HybridConfig {
  /** Optional sampled implementation of precisely these ids for moving frames. */
  moving?: string | null;
  ids: number[];
  wide: boolean;
  slots: number;
  slope_slots: number;
}

export interface MotionMeta {
  /** Native scalar opcodes followed by operand indices (op 0 takes a literal). */
  moment_program?: { steps: number[][]; outputs: number[] };
  times: number[];
  moving_instances: number[];
  xf_offset: number;
  moments_offset: number;
  moment_words: number;
  // Optional rigid-group compressed motion: leader xf per group + constant relative xf per member.
  rigid_groups?: number[][];
  group_xf_offset?: number;
  member_rel_offset?: number;
}

/** A belt or chain drawn as its pieces (bundle.rs `belts`): `members` are each `[slot in shown, ...where]`. */
export interface BeltMeta {
  /** The instance listed for it, never drawn itself. */
  stands_for: number;
  /** What its pieces ride (train.rs `Train`); absent, each stands still where its 12 words say. */
  path?: {
    /** The first of its `frames`: one a path piece, an open path's end, then the shift. */
    first: number;
    /** A run `[]`, or a wrap `[radius, mm of path a radian, way round]`. */
    segs: number[][];
    stretch: number[];
    closed: boolean;
  };
  /** A wire that hangs, in place of a path: its members are the rods it is drawn as (nav/strands.ts). */
  strand?: {
    radius: number;
    /** The moments its centre line is given at; none: it stays as it is given once. */
    times: number[];
    /** Where in the payload that is: `members + 1` places of 3 f32 for each moment. */
    offset: number;
    /** The parts its two ends are on, by path. */
    on?: [string, string] | null;
  };
  members: number[][];
}

export interface BeltsMeta {
  /** Where each frame of their paths is, or where it is from the rigid group it rides. */
  frames: Array<{ xf: number[]; group?: number | null }>;
  belts: BeltMeta[];
  /** Whether anything drawn is marched by a formula: the belts these stand for may be, in what an older player draws. */
  formulas: boolean;
}

export interface SceneManifest {
  name: string;
  lo: [number, number, number];
  hi: [number, number, number];
  cell: number;
  meta_aidx: number;
  meta_ops: number;
  prg_len: number;
  tree_at: number;
  surf_at: number;
  moment_at: number;
  moment_words: number;
  grids_at: number;
  fence_at: number;
  has_moving: boolean;
  clear_needs_formulas?: boolean;
  /** A clear body is drawn from formulas (its refused boxes, a part's windows), not its paint alone; absent (older bundles): `clear_needs_formulas`. */
  clear_has_formulas?: boolean;
  marched: number;
  interp: InterpConfig | null;
  compiled_groups?: string[];
  hybrid?: HybridConfig | null;
  compiled_empty?: string | null;
  compiled_paint?: string | null;
  /** The ranges of the formulas `moving_parts` names (`ranged`): lit/formula_live.wgsl. */
  compiled_ranges?: string | null;
  bodies: BodyPlacing[];
  shown: number[];
  instances: InstanceMeta[];
  looks: number[][]; // each 8 floats: [r, g, b, metal, rough, clear, finish (looks.rs `Finish`: grain, glow), paint k + 1 (bits)]
  moving_parts: MovingPartMeta[];
  /** Bodies whose shape or paint changes with time (shapes.rs `Moving::deforming`); absent (older bundles): unknown. */
  deforming_bodies?: number[];
  time_span: [number, number] | null;
  motion: MotionMeta | null;
  /** Belts and chains drawn as their pieces (nav/belts.ts). */
  belts?: BeltsMeta;
  geo_offset: number;
  geo_bytes: number;
  /** Ops blobs (`254`) a patch appended after `surf`, as byte offsets from `meta_ops * 4` (scene.rs `patch_ops`). */
  patch_ops_offsets?: number[];
}

/** What a patch may change (bundle.rs `changing`): replaces those fields of the manifest it applies to. */
export type ChangingManifest = Pick<
  SceneManifest,
  | 'name'
  | 'lo'
  | 'hi'
  | 'cell'
  | 'clear_needs_formulas'
  | 'clear_has_formulas'
  | 'bodies'
  | 'shown'
  | 'instances'
  | 'looks'
  | 'moving_parts'
  | 'deforming_bodies'
  | 'time_span'
  | 'motion'
  | 'belts'
  | 'geo_bytes'
>;

/** A delta (bundle.rs `encode_delta`) from the scene a client holds as `base_revision`. */
export interface DeltaManifest extends ChangingManifest {
  /** The base revision owns the motion arrays. This delta still replaces their metadata. */
  motion_kept?: boolean;
  base_revision: number;
  revision: number;
  geo_mode: 'unchanged' | 'append';
  /** The geo word the patch's words start at: the scene's words before, all kept. */
  base_geo_words: number;
  patch_geo_offset: number;
  patch_geo_bytes: number;
  patch_ops_offsets: number[];
}

interface Motion {
  motionXf: Float32Array | null;
  motionGroupXf: Float32Array | null;
  motionMemberRel: Float32Array | null;
  motionMoments: Uint32Array | null;
  /** For each of the manifest's belts, the centre lines of one that is a strand (`BeltMeta.strand`). */
  strands: Array<Float32Array | null>;
}

export interface SceneBundle extends Motion {
  manifest: SceneManifest;
  buffer: ArrayBuffer;
  binOffset: number;
}

/** `b` without its geometry, for once the GPU has it (a wired printer's is 308 MB): its motion's tables copied out of the buffer they are in. */
export function withoutGeometry(b: SceneBundle): SceneBundle {
  const own = <T extends Float32Array | Uint32Array>(a: T | null) => (a && a.byteLength < a.buffer.byteLength ? (a.slice() as T) : a);
  return {
    manifest: b.manifest,
    buffer: new ArrayBuffer(0),
    binOffset: 0,
    motionXf: own(b.motionXf),
    motionGroupXf: own(b.motionGroupXf),
    motionMemberRel: own(b.motionMemberRel),
    motionMoments: own(b.motionMoments),
    strands: b.strands.map(own),
  };
}

/**
 * A bundle whose manifest is read and whose payload may still be inflating (`readBundleAsync`):
 * `WebGpuPlayer.loadBundle` compiles its passes meanwhile.
 */
export interface PendingBundle {
  manifest: SceneManifest;
  bundle: Promise<SceneBundle>;
  /** One still being sent (`receiveBundle`): its bytes go to the GPU as they come. */
  arriving?: ArrivingPayload;
}

/** A payload, or one being sent: at `binOffset` of `buffer`, `binLen` bytes, the first `end` bytes of `buffer` there once `upTo(end)` is done. */
export interface ArrivingPayload {
  buffer: ArrayBuffer;
  binOffset: number;
  binLen: number;
  /** Refused where the sending ends before that; left out where all of it is here. */
  upTo?(end: number): Promise<void>;
}

export interface SceneDelta extends Motion {
  manifest: DeltaManifest;
  /** The words to write at geo word `base_geo_words` (empty when `unchanged`). */
  patch: Uint8Array<ArrayBuffer>;
}

function magicOf(buffer: ArrayBuffer): string {
  const b = new Uint8Array(buffer, 0, Math.min(4, buffer.byteLength));
  return String.fromCharCode(...b);
}

/** Each magic's versions: plain, and gzipped (bundle.rs `framed`). */
const VERSIONS = { INKB: { plain: 2, gzipped: 3 }, INKD: { plain: 1, gzipped: 2 } } as const;

/** A header's lengths, and where its payload begins. */
function lengths(buffer: ArrayBuffer): { jsonLen: number; binLen: number; binOffset: number } {
  const view = new DataView(buffer);
  const jsonLen = view.getUint32(8, true);
  return { jsonLen, binLen: view.getUint32(12, true), binOffset: 16 + Math.ceil(jsonLen / 16) * 16 };
}

/** `[magic | version | json_len | bin_len | json, padded to 16 | bin]` (bundle.rs `framed`). */
function header(buffer: ArrayBuffer, magic: keyof typeof VERSIONS, gzipped: boolean | null) {
  const got = magicOf(buffer);
  if (got !== magic || buffer.byteLength < 16) {
    throw new Error(`Invalid scene bundle magic: ${got} (expected ${magic})`);
  }
  const view = new DataView(buffer);
  const version = view.getUint32(4, true);
  const { plain, gzipped: packed } = VERSIONS[magic];
  if (version === packed && gzipped === false) {
    throw new Error(`${magic} version ${version} is gzipped: read it with parseBundleAsync, parseDeltaAsync or parseBundleOrDeltaAsync`);
  }
  if (version !== plain && version !== packed) {
    throw new Error(`Unsupported ${magic} version: ${version} (expected ${plain} or ${packed})`);
  }
  const { jsonLen, binLen, binOffset } = lengths(buffer);
  if (binOffset + binLen > buffer.byteLength) {
    throw new Error(`Truncated scene bundle (${buffer.byteLength} < ${binOffset + binLen})`);
  }
  return { gzipped: version === packed, jsonLen, binLen, binOffset };
}

/** A plain bundle's or delta's manifest and payload. */
function framed<M>(buffer: ArrayBuffer, magic: keyof typeof VERSIONS): { manifest: M; payload: Payload } {
  const { jsonLen, binOffset, binLen } = header(buffer, magic, false);
  const manifest: M = JSON.parse(new TextDecoder().decode(new Uint8Array(buffer, 16, jsonLen)));
  return { manifest, payload: { buffer, binOffset, binLen } };
}

/** A payload, inflated where gzipped: at `binOffset` of `buffer`. */
interface Payload {
  binLen: number;
  buffer: ArrayBuffer;
  binOffset: number;
}

/** A bundle's or delta's manifest, plain or gzipped, and its payload: still inflating once the manifest is read. */
async function framedAsync<M extends object>(
  buffer: ArrayBuffer,
  magic: keyof typeof VERSIONS,
): Promise<{ manifest: M; payload: Promise<Payload> }> {
  const { gzipped, jsonLen, binLen, binOffset } = header(buffer, magic, null);
  if (!gzipped) {
    const { manifest, payload } = framed<M>(buffer, magic);
    return { manifest, payload: Promise.resolve(payload) };
  }
  // (The manifest alone first: inflated beside the payload, it waits as long as the payload.)
  const manifest: M = JSON.parse(new TextDecoder().decode(await gunzip(new Uint8Array(buffer, 16, jsonLen))));
  const payload = gunzip(new Uint8Array(buffer, binOffset, binLen)).then((bytes) => ({ buffer: bytes.buffer, binOffset: 0, binLen: bytes.byteLength }));
  payload.catch(() => {});
  return { manifest, payload };
}

/** The most one byte of deflate inflates to (RFC 1951: a 258-byte match per 2 bits, about 1032). */
const DEFLATE_MOST = 1032;

/**
 * The most a small gzip inflates to, 256 MiB: past it a hostile file of a few hundred KB would take what a tab can hold.
 * One of a real model's size may be more (`gunzipMost`): a wired printer's 182 MB hold 334 (2026-12).
 */
export const GUNZIP_MOST = 256 << 20;

/** The most a gzip of `n` bytes inflates to: `GUNZIP_MOST`, or 8 times itself where that is more, up to 1 GiB. */
export function gunzipMost(n: number): number {
  return Math.min(Math.max(GUNZIP_MOST, 8 * n), 1 << 30);
}

/**
 * `bytes` inflated (RFC 1952 gzip, one member), by the platform's `DecompressionStream`, into
 * a buffer of the size the gzip's trailer gives; refused, its stream cancelled, as soon as it
 * inflates past `gunzipMost`.
 */
export async function gunzip(bytes: Uint8Array): Promise<Uint8Array<ArrayBuffer>> {
  const n = bytes.length;
  // (The trailer is the sender's word: never more than deflate's most, 1032 to 1, is taken from it.)
  const said = n >= 18 ? (bytes[n - 4] | (bytes[n - 3] << 8) | (bytes[n - 2] << 16) | (bytes[n - 1] << 24)) >>> 0 : 0;
  const most = gunzipMost(n);
  const size = Math.min(said, n * DEFLATE_MOST, most);
  const ds = new DecompressionStream('gzip');
  const writer = ds.writable.getWriter();
  writer.write(bytes as Uint8Array<ArrayBuffer>).then(() => writer.close()).catch(() => {});
  const reader = ds.readable.getReader();
  let out = new Uint8Array(size);
  let at = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    if (at + value.length > most) {
      reader.cancel().catch(() => {});
      throw new Error(`gzip inflates past ${most >> 20} MiB: refused`);
    }
    if (at + value.length > out.length) {
      // (A trailer's size is modulo 4 GiB, and capped above.)
      const grown = new Uint8Array(Math.min(Math.max(out.length * 2, at + value.length), most));
      grown.set(out.subarray(0, at));
      out = grown;
    }
    out.set(value, at);
    at += value.length;
  }
  return at === out.length ? out : out.slice(0, at);
}

/** Offsets in a frame are relative to its binary payload, never its header or trailing bytes. */
function wordRange(offset: number, bytes: number, limit: number): void {
  if (!Number.isSafeInteger(offset) || offset < 0 || offset % 4 !== 0 ||
      !Number.isSafeInteger(bytes) || bytes < 0 || bytes % 4 !== 0 || offset + bytes > limit) {
    throw new Error(`Invalid word range: ${bytes} bytes at ${offset} in ${limit} bytes`);
  }
}

/**
 * The cross-references a scene's manifest makes (bundle.rs `scene_manifest` writes them in range):
 * an instance's slot in `shown`, a slot's body, a moving part's slot and bodies, an instance that
 * moves. A torn or hostile file is refused here rather than failing as it is drawn.
 */
function checkScene(m: ChangingManifest): void {
  const index = (what: string, i: unknown, n: number) => {
    if (!Number.isInteger(i) || (i as number) < 0 || (i as number) >= n) throw new Error(`Invalid scene: ${what} ${String(i)} of ${n}`);
  };
  const slots = m.shown.length;
  for (const b of m.shown) index('shown body', b, m.bodies.length);
  for (const inst of m.instances) {
    index('instance slot', inst.body, slots);
    if (inst.xf.length !== 12) throw new Error(`Invalid scene: ${inst.xf.length} words in a placement, not 12`);
  }
  for (const mp of m.moving_parts) {
    index('moving part slot', mp.body, slots);
    for (const b of mp.bodies) index('moving part body', b, m.bodies.length);
  }
  if (m.motion) {
    if (m.motion.times.length === 0) throw new Error('Invalid scene: motion without times');
    for (const i of m.motion.moving_instances) index('moving instance', i, m.instances.length);
    for (const g of m.motion.rigid_groups ?? []) for (const i of g) index('rigid group member', i, m.instances.length);
  }
  if (m.belts) checkBelts(m, m.belts, index);
}

/** The same of the belts' pieces: every number that places one, and what it is placed from. */
function checkBelts(m: ChangingManifest, { frames, belts }: BeltsMeta, index: (what: string, i: unknown, n: number) => void): void {
  const numbers = (what: string, v: number[], ...lengths: number[]) => {
    if (!Array.isArray(v) || !lengths.includes(v.length) || !v.every(Number.isFinite)) throw new Error(`Invalid scene: a belt's ${what}`);
  };
  const lists = (what: string, ...v: unknown[]) => {
    if (!v.every(Array.isArray)) throw new Error(`Invalid scene: ${what} that are no list`);
  };
  lists("belts' frames", frames, belts);
  const groups = m.motion?.rigid_groups?.length ?? 0;
  for (const f of frames) {
    numbers('frame', f.xf, 12);
    if (f.group != null) index("belt frame's group", f.group, groups);
  }
  const told = new Set<number>();
  let drawn = m.instances.length;
  for (const { stands_for, path, strand, members } of belts) {
    index('belt', stands_for, m.instances.length);
    if (told.has(stands_for)) throw new Error(`Invalid scene: belt ${stands_for} twice`);
    told.add(stands_for);
    lists("a belt's pieces", members);
    drawn += members.length;
    // (Listed for a few bytes each: past what a tree of them holds, they would only fill the page's memory.)
    if (drawn > MOST_PLACED) throw new Error(`Invalid scene: ${drawn} instances, more than the ${MOST_PLACED} it can draw`);
    for (const b of members) index("belt piece's slot", b[0], m.shown.length);
    if (strand) {
      lists("a strand's moments", strand.times);
      numbers('strand', [strand.radius, strand.offset, ...strand.times], strand.times.length + 2);
      if (!(strand.radius > 0) || strand.times.some((t, k) => k > 0 && t <= strand.times[k - 1])) throw new Error('Invalid scene: a strand');
      continue;
    }
    if (path === undefined) {
      for (const b of members) numbers('piece', b, 13);
      continue;
    }
    lists("a belt's path", path?.segs);
    const n = path.segs.length;
    if (!m.motion || n === 0) throw new Error('Invalid scene: a belt that rides no path');
    index("belt's first frame", path.first, frames.length);
    index("belt's last frame", path.first + n + (path.closed ? 0 : 1), frames.length);
    for (const s of path.segs) {
      numbers('path', s, 0, 3);
      if (s.length > 0 && !(s[1] > 0 && Math.abs(s[2]) === 1)) throw new Error("Invalid scene: a belt's wrap");
    }
    numbers('stretch', path.stretch, n);
    if (!path.stretch.every((s) => s > 0)) throw new Error("Invalid scene: a belt's stretch");
    for (const b of members) {
      numbers('piece', b, 2, 3, 5);
      if (b.length < 5) continue;
      index("belt piece's stretch of path", b[1], n);
      index("belt piece's place in it", b[2], b[3]);
    }
  }
}

export function checkGeometry(manifest: SceneManifest, binLen: number): void {
  wordRange(manifest.geo_offset, manifest.geo_bytes, binLen);
  wordRange(manifest.moment_at * 4, manifest.moment_words * 4, manifest.geo_bytes);
}

function bundleOf(manifest: SceneManifest, payload: Payload): SceneBundle {
  const { buffer, binOffset } = payload;
  checkGeometry(manifest, payload.binLen);
  checkScene(manifest);
  return { manifest, buffer, binOffset, ...motionOf(manifest, payload) };
}

/** A plain bundle (`INKB` version 2); a gzipped one: `parseBundleAsync`. */
export function parseBundle(buffer: ArrayBuffer): SceneBundle {
  const { manifest, payload } = framed<SceneManifest>(buffer, 'INKB');
  return bundleOf(manifest, payload);
}

/** A bundle, plain or gzipped, its manifest read and its payload still inflating. */
export async function readBundleAsync(buffer: ArrayBuffer): Promise<PendingBundle> {
  const { manifest, payload } = await framedAsync<SceneManifest>(buffer, 'INKB');
  const bundle = payload.then((p) => bundleOf(manifest, p));
  bundle.catch(() => {});
  return { manifest, bundle };
}

/**
 * What `body` sends: a plain bundle once its manifest is here, its payload still on its way; anything else (a delta, a
 * gzipped bundle) whole. An engine on this machine sends a printer's 194 MB in a sixth of a second, in which its
 * passes are planned and most of it is handed to the GPU.
 */
export async function receiveBundle(body: ReadableStream<Uint8Array>, heard?: () => void): Promise<ArrayBuffer | PendingBundle> {
  const reader = body.getReader();
  const stop = () => void reader.cancel().catch(() => {});
  try {
    let got = 0;
    const first: Uint8Array[] = [];
    const more = async (end: number) => {
      while (got < end) {
        const { done, value } = await reader.read();
        if (done) break;
        heard?.();
        first.push(value);
        got += value.length;
      }
      return await new Blob(first as BlobPart[]).arrayBuffer();
    };
    const head = await more(16);
    if (got < 16 || magicOf(head) !== 'INKB' || new DataView(head).getUint32(4, true) !== VERSIONS.INKB.plain) return await more(Infinity);
    const { jsonLen, binLen, binOffset } = lengths(head);
    const size = binOffset + binLen;
    const all = new Uint8Array(size);
    all.set(new Uint8Array(head, 0, Math.min(got, size)));
    const read = async () => {
      const { done, value } = await reader.read();
      if (done) throw new Error(`Truncated scene bundle (${got} < ${size})`);
      heard?.();
      all.set(value.subarray(0, size - got), got);
      got += value.length;
    };
    let next = Promise.resolve();
    const sent = (async () => {
      while (got < size) await (next = read());
    })().finally(stop);
    sent.catch(() => {});
    const upTo = async (end: number) => {
      while (got < size && !(got >= end)) await next;
    };
    await upTo(16 + jsonLen);
    const manifest: SceneManifest = JSON.parse(new TextDecoder().decode(new Uint8Array(all.buffer, 16, jsonLen)));
    const payload = { buffer: all.buffer, binOffset, binLen };
    const bundle = sent.then(() => bundleOf(manifest, payload));
    bundle.catch(() => {});
    return { manifest, bundle, arriving: { ...payload, upTo } };
  } catch (why) {
    stop();
    throw why;
  }
}

/** A bundle, plain or gzipped. */
export async function parseBundleAsync(buffer: ArrayBuffer): Promise<SceneBundle> {
  return (await readBundleAsync(buffer)).bundle;
}

/** A plain delta (`INKD` version 1); a gzipped one: `parseDeltaAsync`. */
export function parseDelta(buffer: ArrayBuffer): SceneDelta {
  const { manifest, payload } = framed<DeltaManifest>(buffer, 'INKD');
  return deltaOf(manifest, payload);
}

/** A delta, plain or gzipped. */
export async function parseDeltaAsync(buffer: ArrayBuffer): Promise<SceneDelta> {
  const { manifest, payload } = await framedAsync<DeltaManifest>(buffer, 'INKD');
  return deltaOf(manifest, await payload);
}

function deltaOf(manifest: DeltaManifest, payload: Payload): SceneDelta {
  const { buffer, binOffset, binLen } = payload;
  wordRange(manifest.patch_geo_offset, manifest.patch_geo_bytes, binLen);
  const at = binOffset + manifest.patch_geo_offset;
  if (!Number.isSafeInteger(manifest.base_geo_words) || manifest.base_geo_words < 0 ||
      manifest.base_geo_words * 4 + manifest.patch_geo_bytes !== manifest.geo_bytes) {
    throw new Error(`A delta's patch at word ${manifest.base_geo_words} does not end its scene's ${manifest.geo_bytes} bytes`);
  }
  checkScene(manifest);
  const patch = new Uint8Array(buffer, at, manifest.patch_geo_bytes);
  return { manifest, patch, ...motionOf(manifest, payload) };
}

/** A plain bundle or delta, by its magic. */
export function parseBundleOrDelta(buffer: ArrayBuffer): { kind: 'full'; bundle: SceneBundle } | { kind: 'delta'; delta: SceneDelta } {
  return magicOf(buffer) === 'INKD' ? { kind: 'delta', delta: parseDelta(buffer) } : { kind: 'full', bundle: parseBundle(buffer) };
}

/** A bundle (its payload maybe still inflating: `readBundleAsync`) or a delta, plain or gzipped. */
export async function readBundleOrDeltaAsync(
  buffer: ArrayBuffer,
): Promise<{ kind: 'full'; bundle: PendingBundle } | { kind: 'delta'; delta: SceneDelta }> {
  return magicOf(buffer) === 'INKD'
    ? { kind: 'delta', delta: await parseDeltaAsync(buffer) }
    : { kind: 'full', bundle: await readBundleAsync(buffer) };
}

/** A bundle or a delta, plain or gzipped, by its magic. */
export async function parseBundleOrDeltaAsync(
  buffer: ArrayBuffer,
): Promise<{ kind: 'full'; bundle: SceneBundle } | { kind: 'delta'; delta: SceneDelta }> {
  const read = await readBundleOrDeltaAsync(buffer);
  return read.kind === 'full' ? { kind: 'full', bundle: await read.bundle.bundle } : read;
}

function motionOf(manifest: Pick<DeltaManifest, 'motion' | 'motion_kept' | 'belts'>, { buffer, binOffset, binLen }: Payload): Motion {
  const row = (offset: number, words: number): [ArrayBuffer, number, number] => {
    wordRange(offset, words * 4, binLen);
    return [buffer, binOffset + offset, words];
  };
  let motionXf: Float32Array | null = null;
  let motionGroupXf: Float32Array | null = null;
  let motionMemberRel: Float32Array | null = null;
  let motionMoments: Uint32Array | null = null;
  if (manifest.motion && !manifest.motion_kept) {
    const m = manifest.motion;
    const nTimes = m.times.length;
    const nMoving = m.moving_instances.length;
    if (m.rigid_groups && m.rigid_groups.length > 0 && m.group_xf_offset !== undefined && m.member_rel_offset !== undefined) {
      motionGroupXf = new Float32Array(...row(m.group_xf_offset, nTimes * m.rigid_groups.length * 12));
      const totalMembers = m.rigid_groups.reduce((s, g) => s + g.length, 0);
      motionMemberRel = new Float32Array(...row(m.member_rel_offset, totalMembers * 12));
    } else if (nMoving > 0) {
      motionXf = new Float32Array(...row(m.xf_offset, nTimes * nMoving * 12));
    }
    if (m.moment_words > 0) {
      motionMoments = new Uint32Array(...row(m.moments_offset, nTimes * m.moment_words));
    }
  }

  // (A strand's are sent with every delta, the motion's tables kept or not.)
  const strands = (manifest.belts?.belts ?? []).map(({ strand, members }) =>
    // (A copy: it is far smaller than the payload it would keep.)
    strand ? new Float32Array(...row(strand.offset, Math.max(strand.times.length, 1) * (members.length + 1) * 3)).slice() : null,
  );
  return { motionXf, motionGroupXf, motionMemberRel, motionMoments, strands };
}

/** Opt into the local engine's plain frames and, for deltas, reuse of motion tables.
 * Leave remote, signed and static asset URLs alone. Explicit query options win. */
export function engineBundleUrl(source: string, base = globalThis.location?.href): string {
  const url = new URL(source, base ?? 'http://localhost/');
  if (url.pathname !== '/bundle' || !['localhost', '127.0.0.1', '[::1]'].includes(url.hostname)) return source;
  if (!url.searchParams.has('plain')) url.searchParams.set('plain', '1');
  if (url.searchParams.has('base') && !url.searchParams.has('keep_motion')) url.searchParams.set('keep_motion', '1');
  return url.href;
}
