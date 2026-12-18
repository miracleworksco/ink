// Shared plugin-to-viewer visualization contract (`SimOverlay`) + `.inkv` binary decoder
// and minimal scientific colorbar DOM renderer for WebGPU.

import { gunzip } from './bundle';

export type Colormap = 'viridis' | 'inferno' | 'coolwarm' | 'turbo';
export type WitnessSeverity = 'error' | 'warning' | 'info';

export interface ScalarVolume {
  origin_mm: [number, number, number];
  step_mm: [number, number, number];
  dims: [number, number, number];
  values: Float32Array | number[];
}

export interface ScalarFieldOverlay {
  units: string;
  min: number;
  max: number;
  center?: number | null;
  colormap: Colormap;
  opacity?: number;
  volume?: ScalarVolume | null;
  part_values?: Record<string, number>;
  part_filter?: string[];
  fluid?: boolean;
}

export interface VectorOverlay {
  origin_mm: [number, number, number];
  vector_mm: [number, number, number];
  color: [number, number, number];
}

export interface PolylineOverlay {
  points_mm: [number, number, number][];
  values?: number[];
  colormap?: Colormap;
  min?: number;
  max?: number;
  color?: [number, number, number];
  radius_mm?: number;
  directed?: boolean;
  animated?: boolean;
}

export type WitnessGeometry =
  | { kind: 'point'; at_mm: [number, number, number] }
  | { kind: 'segment'; a_mm: [number, number, number]; b_mm: [number, number, number] };

export interface FocusTarget {
  target_mm: [number, number, number];
  radius_mm: number;
  direction?: [number, number, number] | null;
}

export interface WitnessOverlay {
  id: string;
  label: string;
  detail?: string;
  severity: WitnessSeverity;
  geometry: WitnessGeometry;
  radius_mm: number;
  parts?: string[];
  camera_focus?: FocusTarget | null;
}

export interface SimOverlay {
  id: string;
  title: string;
  visible?: boolean;
  scalar?: ScalarFieldOverlay | null;
  vectors?: VectorOverlay[];
  polylines?: PolylineOverlay[];
  witnesses?: WitnessOverlay[];
}

export function colormapId(c: Colormap): number {
  switch (c) {
    case 'inferno': return 1;
    case 'coolwarm': return 2;
    case 'turbo': return 3;
    default: return 0;
  }
}

export function severityId(s: WitnessSeverity): number {
  switch (s) {
    case 'warning': return 1;
    case 'info': return 2;
    default: return 0;
  }
}

export function severitySrgb(s: WitnessSeverity): [number, number, number] {
  switch (s) {
    case 'warning': return [0.769, 0.482, 0.078]; // #C47B14
    case 'info': return [0.149, 0.651, 0.784];    // #26A6C8
    default: return [0.788, 0.165, 0.165];        // #C92A2A
  }
}

export function effectiveCenter(s: ScalarFieldOverlay): number {
  if (typeof s.center === 'number' && Number.isFinite(s.center) && s.center > s.min && s.center < s.max) {
    return s.center;
  }
  if (s.colormap === 'coolwarm' && s.min < 0 && s.max > 0) return 0;
  return 0.5 * (s.min + s.max);
}

export function normalizeScalar(v: number, min: number, max: number, colormap: Colormap, center: number): number {
  if (!Number.isFinite(v) || !Number.isFinite(min) || !Number.isFinite(max) || !(max > min)) {
    return 0.5;
  }
  if (colormap === 'coolwarm' && Number.isFinite(center) && center > min && center < max) {
    if (v <= center) return Math.min(0.5, Math.max(0, 0.5 * (v - min) / (center - min)));
    return Math.min(1, Math.max(0.5, 0.5 + 0.5 * (v - center) / (max - center)));
  }
  return Math.min(1, Math.max(0, (v - min) / (max - min)));
}

const VIRIDIS: [number, number, number][] = [
  [0.2670, 0.0049, 0.3294], [0.2826, 0.1409, 0.4575], [0.2539, 0.2653, 0.5299],
  [0.2068, 0.3718, 0.5531], [0.1636, 0.4711, 0.5581], [0.1276, 0.5669, 0.5506],
  [0.1347, 0.6586, 0.5176], [0.2669, 0.7488, 0.4406], [0.4775, 0.8214, 0.3182],
  [0.7414, 0.8734, 0.1496], [0.9932, 0.9062, 0.1439],
];
const INFERNO: [number, number, number][] = [
  [0.0015, 0.0005, 0.0139], [0.0874, 0.0446, 0.2248], [0.2582, 0.0386, 0.4064],
  [0.4163, 0.0902, 0.4329], [0.5783, 0.1480, 0.4044], [0.7357, 0.2159, 0.3302],
  [0.8650, 0.3168, 0.2261], [0.9545, 0.4687, 0.1190], [0.9876, 0.6453, 0.0399],
  [0.9644, 0.8439, 0.2734], [0.9884, 0.9984, 0.6449],
];
const COOLWARM: [number, number, number][] = [
  [0.2298, 0.2987, 0.7537], [0.3827, 0.5060, 0.9163], [0.5529, 0.6902, 0.9961],
  [0.7222, 0.8141, 0.9765], [0.8654, 0.8654, 0.8654], [0.9592, 0.7686, 0.6784],
  [0.9570, 0.5961, 0.4784], [0.8706, 0.3765, 0.3020], [0.7057, 0.0156, 0.1502],
];

function sampleRamp(stops: [number, number, number][], t: number): [number, number, number] {
  const n = stops.length - 1;
  const s = Math.min(1, Math.max(0, t)) * n;
  const i = Math.min(Math.floor(s), n - 1);
  const f = s - i;
  const a = stops[i];
  const b = stops[i + 1];
  return [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f, a[2] + (b[2] - a[2]) * f];
}

export function colormapSrgb(colormap: Colormap, t: number): [number, number, number] {
  const x = Math.min(1, Math.max(0, t));
  if (colormap === 'inferno') return sampleRamp(INFERNO, x);
  if (colormap === 'coolwarm') return sampleRamp(COOLWARM, x);
  if (colormap === 'turbo') {
    const x2 = x * x, x3 = x2 * x, x4 = x2 * x2, x5 = x4 * x;
    const r = 0.13572138 + 4.6153926 * x - 42.66032258 * x2 + 132.13108234 * x3 - 152.94239396 * x4 + 59.28637943 * x5;
    const g = 0.09140261 + 2.19418839 * x + 4.84296658 * x2 - 14.18503333 * x3 + 4.27729857 * x4 + 2.82956604 * x5;
    const b = 0.10667330 + 12.64194608 * x - 60.58204836 * x2 + 110.36276771 * x3 - 89.90310912 * x4 + 27.34824973 * x5;
    return [Math.min(1, Math.max(0, r)), Math.min(1, Math.max(0, g)), Math.min(1, Math.max(0, b))];
  }
  return sampleRamp(VIRIDIS, x);
}

function niceStep(raw: number): number {
  const exp = Math.floor(Math.log10(Math.abs(raw)));
  const mag = 10 ** exp;
  const frac = raw / mag;
  const nice = frac <= 1.5 ? 1 : frac <= 3 ? 2 : frac <= 7 ? 5 : 10;
  return nice * mag;
}

function decimalsForStep(step: number): number {
  if (!Number.isFinite(step) || step <= 0 || step >= 1) return 0;
  return Math.min(4, Math.ceil(-Math.log10(step)));
}

export function formatTick(value: number, decimals: number): string {
  const v = Math.abs(value) < 0.5 * 10 ** -decimals ? 0 : value;
  const s = v.toFixed(decimals);
  return s.startsWith('-') ? `\u2212${s.slice(1)}` : s;
}

export function niceTicks(min: number, max: number, colormap: Colormap, center: number, targetCount = 5): { t: number; label: string }[] {
  if (!Number.isFinite(min) || !Number.isFinite(max)) return [{ t: 0.5, label: '—' }];
  const span = max - min;
  if (!(span > 1e-12)) {
    return [{ t: 0.5, label: formatTick(min, decimalsForStep(Math.max(Math.abs(min), 1) * 0.1)) }];
  }
  const step = niceStep(span / Math.max(1, targetCount - 1));
  let dec = decimalsForStep(step);
  if (dec === 0 && span < 10) dec = 1;
  const first = Math.ceil(min / step);
  const last = Math.floor(max / step);
  const edgeTol = 0.16 * span;
  const vals: number[] = [min];
  if (last >= first && last - first <= 12) {
    for (let k = first; k <= last; k++) {
      const v = k * step;
      if (v > min + edgeTol && v < max - edgeTol) vals.push(v);
    }
  }
  vals.push(max);
  if (colormap === 'coolwarm' && Number.isFinite(center) && center > min + edgeTol && center < max - edgeTol) {
    if (vals.every((v) => Math.abs(v - center) > 0.12 * span)) {
      vals.push(center);
      vals.sort((a, b) => a - b);
    }
  }
  const out: { t: number; label: string }[] = [];
  for (const v of vals) {
    const t = normalizeScalar(v, min, max, colormap, center);
    const isEndpoint = Math.abs(v - min) <= 1e-12 * Math.max(span, 1) || Math.abs(v - max) <= 1e-12 * Math.max(span, 1);
    let tickDec = dec;
    if (isEndpoint && tickDec < 4) {
      const scale = 10 ** tickDec;
      if (Math.abs(v - Math.round(v * scale) / scale) > 1e-3 * span) {
        tickDec += 1;
      }
    }
    const label = formatTick(v, tickDec);
    const prev = out[out.length - 1];
    if (prev && (prev.label === label || Math.abs(t - prev.t) < 0.13)) continue;
    out.push({ t, label });
  }
  return out;
}

/**
 * A cut plane written as the native viewer's `--slice` takes it, `OX,OY,OZ:NX,NY,NZ` (mm, the normal
 * toward the half kept); null where the text is not six finite numbers or the normal is zero.
 */
export function parseSlice(text: string | null): { origin: [number, number, number]; normal: [number, number, number] } | null {
  const halves = (text ?? '').split(':').map((half) => half.split(',').map((n) => (n.trim() === '' ? NaN : Number(n))));
  if (halves.length !== 2 || halves.some((v) => v.length !== 3 || !v.every(Number.isFinite))) return null;
  const [origin, normal] = halves as [[number, number, number], [number, number, number]];
  return normal.some((n) => n !== 0) ? { origin, normal } : null;
}

/** Decode a portable `.inkv` binary container (or JSON fallback) into a `SimOverlay`. */
export async function parseInkvAsync(buf: ArrayBuffer): Promise<SimOverlay> {
  const bytes = new Uint8Array(buf);
  if (bytes.length >= 4 && bytes[0] === 0x49 && bytes[1] === 0x4e && bytes[2] === 0x4b && bytes[3] === 0x56) {
    if (bytes.length < 16) throw new Error('INKV payload shorter than 16-byte header');
    const view = new DataView(buf);
    const version = view.getUint32(4, true);
    if (version !== 1) throw new Error(`Unsupported INKV version ${version}`);
    const jsonLen = view.getUint32(8, true);
    const binLen = view.getUint32(12, true);
    const binStart = 16 + Math.ceil(jsonLen / 16) * 16;
    if (binStart + binLen > bytes.length) throw new Error('Truncated INKV payload');
    const [jsonRaw, binRaw] = await Promise.all([
      gunzip(bytes.subarray(16, 16 + jsonLen)),
      gunzip(bytes.subarray(binStart, binStart + binLen)),
    ]);
    const header = JSON.parse(new TextDecoder().decode(jsonRaw));
    if (binRaw.byteLength % 4) throw new Error('Partial INKV float');
    const floats = new Float32Array(binRaw.buffer, binRaw.byteOffset, binRaw.byteLength / 4);
    const range = (at: number, count: number) => {
      if (!Number.isSafeInteger(at) || at < 0 || !Number.isSafeInteger(count) || count < 0 || at + count > floats.length) {
        throw new Error('Invalid INKV float range');
      }
      return floats.subarray(at, at + count);
    };

    const scalar: ScalarFieldOverlay | null = header.scalar
      ? {
          units: header.scalar.units ?? '',
          min: header.scalar.min,
          max: header.scalar.max,
          center: header.scalar.center ?? null,
          colormap: header.scalar.colormap ?? 'viridis',
          opacity: header.scalar.opacity ?? 1.0,
          volume: header.scalar.volume
            ? {
                origin_mm: header.scalar.volume.origin_mm,
                step_mm: header.scalar.volume.step_mm,
                dims: header.scalar.volume.dims,
                values: range(header.scalar.volume.float_offset, header.scalar.volume.float_len).slice(),
              }
            : null,
          part_values: header.scalar.part_values ?? {},
          part_filter: header.scalar.part_filter ?? [],
          fluid: Boolean(header.scalar.fluid),
        }
      : null;

    const polylines: PolylineOverlay[] = (header.polylines ?? []).map((p: Record<string, unknown>) => {
      const pts: [number, number, number][] = [];
      const pOff = Number(p.points_offset ?? 0);
      const pCount = Number(p.point_count ?? 0);
      const points = range(pOff, pCount * 3);
      for (let i = 0; i < points.length; i += 3) {
        pts.push([points[i], points[i + 1], points[i + 2]]);
      }
      const vOff = Number(p.values_offset ?? 0);
      const vCount = Number(p.value_count ?? 0);
      const values = Array.from(range(vOff, vCount));
      return {
        points_mm: pts,
        values,
        colormap: (p.colormap as Colormap) ?? 'viridis',
        min: Number(p.min ?? 0),
        max: Number(p.max ?? 1),
        color: (p.color as [number, number, number]) ?? [0.106, 0.478, 0.620],
        radius_mm: Number(p.radius_mm ?? 0.4),
        directed: Boolean(p.directed),
        animated: Boolean(p.animated),
      };
    });

    return {
      id: header.id,
      title: header.title,
      visible: header.visible ?? true,
      scalar,
      vectors: header.vectors ?? [],
      polylines,
      witnesses: header.witnesses ?? [],
    };
  }
  return JSON.parse(new TextDecoder().decode(bytes)) as SimOverlay;
}

/** Generate a CSS linear-gradient string (top = max, bottom = min) for the minimal colorbar. */
export function colormapCssGradient(colormap: Colormap): string {
  const stops: string[] = [];
  for (let i = 0; i <= 10; i++) {
    const t = 1 - i / 10;
    const [r, g, b] = colormapSrgb(colormap, t);
    stops.push(`rgb(${Math.round(r * 255)}, ${Math.round(g * 255)}, ${Math.round(b * 255)}) ${i * 10}%`);
  }
  return `linear-gradient(to bottom, ${stops.join(', ')})`;
}
