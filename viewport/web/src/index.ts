// Bare-bones embeddable WebGPU SDF viewport entry point for an app's viewer.

import {
  engineBundleUrl,
  gunzip,
  parseBundle,
  parseBundleAsync,
  parseBundleOrDelta,
  parseBundleOrDeltaAsync,
  parseDelta,
  parseDeltaAsync,
  readBundleAsync,
  readBundleOrDeltaAsync,
  receiveBundle,
  type PendingBundle,
  type SceneBundle,
  type SceneDelta,
} from './bundle';
import { affineBox, composeXf, type FitInsets, type PartOverride } from './nav';
import {
  WebGpuPlayer,
  type FrameStats,
  type LoadBundleOptions,
  type PartOverrideMap,
  type PickResult,
  type SlicePlane,
} from './player';
import { type OverlayArrow } from './arrows';
import { normalizeQualityTier, type LegacyQualityTier, type QualityTier, type ResolvedQualityTier } from './quality';
import {
  colormapSrgb,
  niceTicks,
  normalizeScalar,
  parseInkvAsync,
  type Colormap,
  type FocusTarget,
  type PolylineOverlay,
  type ScalarFieldOverlay,
  type ScalarVolume,
  type SimOverlay,
  type VectorOverlay,
  type WitnessGeometry,
  type WitnessOverlay,
  type WitnessSeverity,
} from './overlay';
import { ColorbarHud } from './overlay_colorbar';
import {
  isSpaceMouseHidDevice,
  SpaceMouse,
  VENDOR_3DCONNEXION,
  VENDOR_LOGITECH,
  type HidDeviceDescriptor,
  type ViewPresetName,
} from './spacemouse';
import { STUDIO_PRESETS } from './studio';
import { pinchNotches, wheelNotches, wheelPan } from './wheel';

export {
  affineBox,
  composeXf,
  gunzip,
  parseBundle,
  parseBundleAsync,
  parseBundleOrDelta,
  parseBundleOrDeltaAsync,
  parseDelta,
  parseDeltaAsync,
  readBundleAsync,
  readBundleOrDeltaAsync,
  WebGpuPlayer,
  normalizeQualityTier,
  SpaceMouse,
  isSpaceMouseHidDevice,
  VENDOR_3DCONNEXION,
  VENDOR_LOGITECH,
  STUDIO_PRESETS,
  parseInkvAsync,
  colormapSrgb,
  niceTicks,
  normalizeScalar,
};
export type {
  PendingBundle,
  SceneBundle,
  SceneDelta,
  FrameStats,
  PickResult,
  QualityTier,
  LegacyQualityTier,
  ResolvedQualityTier,
  ViewPresetName,
  HidDeviceDescriptor,
  FitInsets,
  PartOverride,
  PartOverrideMap,
  SlicePlane,
  OverlayArrow,
  LoadBundleOptions,
  Colormap,
  FocusTarget,
  PolylineOverlay,
  ScalarFieldOverlay,
  ScalarVolume,
  SimOverlay,
  VectorOverlay,
  WitnessGeometry,
  WitnessOverlay,
  WitnessSeverity,
};

export type StudioPresetName = 'lightbox' | 'dark' | 'workshop';

export interface ViewportOptions {
  /** Initial studio lighting preset (index or name). Default: 'lightbox'. */
  studio?: number | StudioPresetName;
  /** Maximum devicePixelRatio cap (default 2). */
  maxDpr?: number;
  /** Bind default keyboard shortcuts (H/F home, S studio, Space play, M connect SpaceMouse). Default: true. */
  keyboard?: boolean;
  /** Advance host animation before each frame, even while a previous step or capture is in progress. */
  onFrame?: FrameRequestCallback;
  /** Opt into stopping the clock after the picture settles. A change to the player wakes it. */
  canSleep?: () => boolean;
  /** Called whenever a user clicks a part (or null on background). */
  onPick?: (hit: PickResult | null) => void;
  /** Called when studio preset changes (useful for syncing host theme). */
  onStudioChange?: (preset: { index: number; name: string; dark: boolean }) => void;
  /** Optional normalized viewport insets [0..0.45] reserved for host HUD chrome during fit/home framing. */
  fitInsets?: FitInsets;
  /** Enable progressive native-resolution (e.g. 5K) tiled crisp snap-back when settled. Default: true. */
  nativeHiRes?: boolean;
  /** Weak-GPU / low-power interactive shading mode ('auto' | true | false). Default: 'auto'. */
  lowPowerMode?: 'auto' | boolean;
  /**
   * How the picture spends the GPU, cheapest first: 'performance' (studio light, no cast shadows,
   * one glass layer), 'standard' (cast shadows, every glass layer, 4K-class motion detail),
   * 'studio' (full-resolution moving shadows and ray-traced AO), or 'auto' to step among them by
   * measured frame time (from 'performance'). Each draws the same effects moving and at rest:
   * stopping only sharpens. The old names 'low' and 'light', 'medium', 'high' and 'balanced', and
   * 'ultra' are taken as 'performance', 'standard' and 'studio' (`normalizeQualityTier`). Default: 'auto'.
   */
  quality?: QualityTier | LegacyQualityTier;
  /** Called whenever the quality, or the one 'auto' resolved to, changes. */
  onQualityChange?: (info: { tier: QualityTier; resolved: ResolvedQualityTier }) => void;
  /** Called when SpaceMouse input starts/ends moving the camera or triggers a view button. */
  onSpaceMouseInput?: (phase: 'move' | 'end' | 'action') => void;
  /** Called on uncaptured WebGPU validation errors or device loss. */
  onError?: (message: string) => void;
  /** Called with the paths of the parts that could not be drawn whole in the view at rest, and with none once a view is whole. */
  onUndrawn?: (paths: string[]) => void;
}

export interface SnapshotCaptureOptions {
  view?: ViewPresetName;
  camera?: { eye: [number, number, number]; target: [number, number, number] };
  focus?: string;
  slice?: SlicePlane;
  t?: number;
  /** Isolate only parts matching these paths/subsystems (hiding all other parts during capture). */
  only?: string[];
  /** Hide parts matching these paths/subsystems during capture. */
  hide?: string[];
  /** Alternate scene bundle (e.g. from `/snapshot-bundle/{id}` for `target`) rendered without disturbing the open scene. */
  bundle?: string | ArrayBuffer | SceneBundle;
  width?: number;
  height?: number;
}

export interface SnapshotCaptureResult {
  pngBase64: string;
  width: number;
  height: number;
}

export interface ViewportHandle {
  readonly player: WebGpuPlayer;
  readonly spaceMouse: SpaceMouse;
  /** `PartOverride.transform` (an SE(3) delta left-multiplied onto a part's placement) is honored. */
  readonly supportsTransformOverrides: true;
  /**
   * Load a bundle, or apply a delta (`INKD`) from the scene shown, plain or gzipped (a bundle's
   * passes compiling while its payload inflates). A URL's response's `x-ink-bundle-revision` is
   * its revision (`bundleRevision`); a delta that does not apply is fetched again without the
   * URL's `base`, as the whole bundle.
   */
  load(source: string | ArrayBuffer | SceneBundle | PendingBundle | SceneDelta, options?: LoadBundleOptions): Promise<void>;
  /** What a response's body sends, to be loaded (`receiveBundle`): `heard` is called as each piece of it comes. */
  receive(body: ReadableStream<Uint8Array>, heard?: () => void): Promise<ArrayBuffer | PendingBundle>;
  /** The revision of the scene shown, if known: ask for `?base=<it>` to be sent a delta. */
  readonly bundleRevision: number | null;
  setStudio(preset: number | StudioPresetName): void;
  cycleStudio(): void;
  setView(preset: ViewPresetName | { yaw: number; pitch: number }, animate?: boolean): void;
  setCameraPose(eye: [number, number, number], target: [number, number, number], animate?: boolean): void;
  focusPart(query: string, animate?: boolean, view?: ViewPresetName): boolean;
  selectPart(query: string | null): number[];
  selectInstance(index: number | null): void;
  selectInstances(indices: readonly number[]): void;
  setPartOverrides(overrides: PartOverrideMap): void;
  clearPartOverrides(): void;
  setSlicePlane(plane: SlicePlane | null): void;
  setArrows(arrows: readonly OverlayArrow[]): void;
  clearArrows(): void;
  setSimOverlays(overlays: readonly SimOverlay[]): void;
  clearSimOverlays(): void;
  focusWitness(overlayId: string, witnessId: string, animate?: boolean): boolean;
  /** Configure hierarchical LOD proxy threshold in pixels ('auto' or explicit px; 0 disables). */
  setLod(mode: number | 'auto'): void;
  /** Enable or disable progressive native-resolution (5K) tiled crisp snap-back when settled. */
  setNativeHiRes(enabled: boolean): void;
  /** Configure weak-GPU / low-power interactive shading mode ('auto' | true | false). */
  setLowPowerMode(mode: 'auto' | boolean): void;
  /** Set how the picture spends the GPU ('auto' | 'performance' | 'standard' | 'studio'; an old name as its new one). */
  setQuality(tier: QualityTier | LegacyQualityTier): void;
  /** The quality asked for. */
  getQuality(): QualityTier;
  /** The quality pictures are drawn at now ('auto' resolved). */
  getResolvedQuality(): ResolvedQualityTier;
  /** Update normalized viewport insets reserved for host HUD chrome during fit/home framing. */
  setFitInsets(insets: FitInsets): void;
  resetHome(animate?: boolean): void;
  setTime(seconds: number): void;
  setPlaying(playing: boolean): void;
  /** Selects the part at a point of the page: null over empty space, 'busy' where the picture could not be read. */
  pick(clientX: number, clientY: number): Promise<PickResult | 'busy' | null>;
  /** Scrolling pans, as two fingers on a trackpad ask, and a pinch (or Ctrl and the wheel) zooms. Off until asked. */
  setScrollPans(enabled: boolean): void;
  captureSnapshot(options?: SnapshotCaptureOptions): Promise<SnapshotCaptureResult>;
  /** Prompt browser WebHID picker to pair a 3Dconnexion SpaceMouse (macOS & Linux). */
  connectSpaceMouse(): Promise<boolean>;
  destroy(): void;
}

/** Safari's own event for a pinch, which no other browser sends. */
interface GestureEvent extends MouseEvent {
  /** How far apart the fingers are, of when they began. */
  readonly scale: number;
}

function resolveStudio(preset?: number | StudioPresetName): number {
  if (typeof preset === 'number') return preset;
  if (preset === 'dark') return 1;
  if (preset === 'workshop') return 2;
  return 0;
}

/** Makes the next viewport's device and shaders ahead (`WebGpuPlayer.prepare`). */
export function prepareViewport(): Promise<void> {
  return WebGpuPlayer.prepare();
}

export async function createViewport(
  canvas: HTMLCanvasElement,
  options: ViewportOptions = {},
): Promise<ViewportHandle> {
  const maxDpr = options.maxDpr ?? 2;
  const syncSize = () => {
    const dpr = Math.min(window.devicePixelRatio || 1, maxDpr);
    const rect = canvas.getBoundingClientRect();
    const w = Math.max(1, Math.round((rect.width || window.innerWidth) * dpr));
    const h = Math.max(1, Math.round((rect.height || window.innerHeight) * dpr));
    if (canvas.width !== w || canvas.height !== h) {
      canvas.width = w;
      canvas.height = h;
      return true;
    }
    return false;
  };
  syncSize();

  const player = await WebGpuPlayer.create(canvas, { onError: options.onError, onUndrawn: options.onUndrawn });
  try {
    if (options.studio !== undefined) player.setStudio(resolveStudio(options.studio));
    if (options.fitInsets) player.setFitInsets(options.fitInsets);
    if (options.nativeHiRes !== undefined) player.setNativeHiRes(options.nativeHiRes);
    if (options.lowPowerMode !== undefined) player.setLowPowerMode(options.lowPowerMode);
    if (options.onQualityChange) player.setOnQualityChange(options.onQualityChange);
    if (options.quality !== undefined) player.setQuality(options.quality);
  } catch (e) {
    // (An option refused, an unknown quality: the device opened for it is let go, not leaked.)
    player.destroy();
    throw e;
  }
  let alive = true;
  let rafId: number | null = null;
  let prev = 0;
  const wake = () => {
    if (!alive || rafId !== null) return;
    prev = performance.now();
    rafId = requestAnimationFrame(loop);
  };
  // Native and HID reports wake the clock. A gamepad needs polling for as long as it is present.
  const spaceMouse = new SpaceMouse(wake);
  const colorbar = new ColorbarHud(canvas);
  let activeScalar: { title: string; scalar: ScalarFieldOverlay } | null = null;
  player.setOnScalarOverlayChange((next) => {
    activeScalar = next;
    colorbar.update(activeScalar, STUDIO_PRESETS[player.presetIndex].dark);
  });

  const notifyStudio = () => {
    const p = STUDIO_PRESETS[player.presetIndex];
    colorbar.update(activeScalar, p.dark);
    options.onStudioChange?.({ index: player.presetIndex, name: p.name, dark: p.dark });
  };

  notifyStudio();

  // Sync canvas backing size at the start of every rAF tick before rendering so
  // smooth CSS sidebar animations never lag a frame behind or flash mid-frame.
  const onContainerResize = () => {
    player.markDirty(true);
  };
  const ro = typeof ResizeObserver !== 'undefined'
    ? new ResizeObserver(onContainerResize)
    : null;
  ro?.observe(canvas);
  window.addEventListener('resize', onContainerResize);

  // Pointer orbit / pan / wheel zoom (Shift: pan) / click-to-pick, by one pointer at a time: a second finger
  // neither steals the drag nor jumps the camera (a new primary pointer starts one, so a lost
  // pointerup never wedges it), and a drag the browser cancels ends.
  let dragId: number | null = null;
  let panning = false;
  let moved = false;
  let lastX = 0;
  let lastY = 0;

  const onPointerDown = (e: PointerEvent) => {
    if (dragId !== null && !e.isPrimary) return;
    dragId = e.pointerId;
    panning = e.button === 1 || e.button === 2 || e.shiftKey;
    moved = false;
    lastX = e.clientX;
    lastY = e.clientY;
    canvas.classList.add('dragging');
    canvas.setPointerCapture(e.pointerId);
  };
  const onPointerMove = (e: PointerEvent) => {
    if (e.pointerId !== dragId) return;
    const dx = e.clientX - lastX;
    const dy = e.clientY - lastY;
    // (A click's hand shakes a little: that turns nothing.)
    if (!moved && Math.hypot(dx, dy) <= 2) return;
    moved = true;
    lastX = e.clientX;
    lastY = e.clientY;
    if (panning) player.pan(dx, dy);
    else player.orbit(dx, dy);
  };
  const letGo = () => {
    dragId = null;
    canvas.classList.remove('dragging');
    player.endDrag();
  };
  /** The drag by `e`'s pointer ended: whether it was one (and so may pick). */
  const endDrag = (e: PointerEvent) => {
    if (e.pointerId !== dragId) return false;
    letGo();
    return true;
  };
  const onPointerUp = async (e: PointerEvent) => {
    if (endDrag(e) && !moved && e.button === 0) {
      const hit = await player.pick(e.clientX, e.clientY);
      if (alive && hit !== 'busy') options.onPick?.(hit);
    }
  };
  const onPointerCancel = (e: PointerEvent) => {
    endDrag(e);
  };
  const onContextMenu = (e: MouseEvent) => e.preventDefault();
  let scrollPans = false;
  const onWheel = (e: WheelEvent) => {
    e.preventDefault();
    // (A pinch told as gestures too is zoomed by those.)
    if (e.ctrlKey && pinchScale !== null) return;
    // (A trackpad scrolls in pixels: lines and pages are a mouse wheel's notches, which zoom.)
    const pans = e.shiftKey || (scrollPans && e.deltaMode === 0);
    if (pans && !e.ctrlKey) player.pan(...wheelPan(e));
    else player.zoom(wheelNotches(e), e.clientX, e.clientY);
  };
  // Safari tells a pinch as gesture events, and would zoom the page. One made with two fingers on
  // the screen takes over from the first's drag.
  let pinchScale: number | null = null;
  const onGestureStart = (e: Event) => {
    e.preventDefault();
    pinchScale = 1;
    if (dragId !== null) letGo();
  };
  const onGestureChange = (e: Event) => {
    e.preventDefault();
    const { scale, clientX, clientY } = e as GestureEvent;
    if (pinchScale === null || !(scale > 0 && scale < Infinity)) return;
    player.zoom(pinchNotches(Math.log(scale / pinchScale)), clientX, clientY);
    pinchScale = scale;
  };
  const onGestureEnd = (e: Event) => {
    e.preventDefault();
    pinchScale = null;
  };

  canvas.addEventListener('pointerdown', onPointerDown);
  canvas.addEventListener('pointermove', onPointerMove);
  canvas.addEventListener('pointerup', onPointerUp);
  canvas.addEventListener('pointercancel', onPointerCancel);
  canvas.addEventListener('lostpointercapture', onPointerCancel);
  canvas.addEventListener('contextmenu', onContextMenu);
  canvas.addEventListener('wheel', onWheel, { passive: false });
  canvas.addEventListener('gesturestart', onGestureStart, { passive: false });
  canvas.addEventListener('gesturechange', onGestureChange, { passive: false });
  canvas.addEventListener('gestureend', onGestureEnd, { passive: false });

  let hasMotion = false;
  const onKeyDown = (e: KeyboardEvent) => {
    // (A chord is the browser's or the host's, Ctrl+S or Cmd+F, and so is a key typed into a field.)
    if (e.ctrlKey || e.metaKey || e.altKey || e.defaultPrevented || e.isComposing) return;
    const t = e.target as HTMLElement | null;
    if (t && (t.isContentEditable || ['INPUT', 'TEXTAREA', 'SELECT'].includes(t.tagName))) return;
    if (e.key === 'h' || e.key === 'H' || e.key === 'f' || e.key === 'F') {
      player.resetHome(true);
    } else if (e.key === 's' || e.key === 'S') {
      player.cycleStudio();
      notifyStudio();
    } else if (e.key === 'm' || e.key === 'M') {
      void spaceMouse.connect();
    } else if (e.key === ' ' && hasMotion) {
      e.preventDefault();
      player.playing = !player.playing;
      player.markDirty(false);
    }
  };
  if (options.keyboard !== false) {
    window.addEventListener('keydown', onKeyDown);
  }

  let stepBusy = false;
  let wasSpaceMouseMoving = false;
  const loop = (timestamp: number) => {
    if (!alive) return;
    rafId = requestAnimationFrame(loop);
    options.onFrame?.(timestamp);
    if (!alive || stepBusy) return;
    const now = performance.now();
    const dt = Math.min((now - prev) / 1000, 0.1);
    prev = now;

    if (player.autoLoop) {
      if (syncSize()) {
        player.markDirty(true);
      }
      const { axes, actions, gamepad } = spaceMouse.poll();
      player.applySpaceMouse(axes, actions, dt);
      const movingNow = player.isSpaceMouseMoving;
      if (movingNow) {
        if (!wasSpaceMouseMoving) options.onSpaceMouseInput?.('move');
      } else if (wasSpaceMouseMoving) {
        options.onSpaceMouseInput?.('end');
      } else if (actions.length > 0) {
        options.onSpaceMouseInput?.('action');
      }
      wasSpaceMouseMoving = movingNow;
      if (!gamepad && !movingNow && options.canSleep?.() && !player.needsFrame()) {
        cancelAnimationFrame(rafId);
        rafId = null;
        return;
      }
      stepBusy = true;
      void player.step(dt).finally(() => {
        stepBusy = false;
      });
    }
  };
  if (options.canSleep) {
    player.requestFrame = wake;
    window.addEventListener('gamepadconnected', wake);
  }
  wake();

  return {
    player,
    spaceMouse,
    supportsTransformOverrides: true as const,
    async load(source, loadOptions) {
      if (typeof source === 'string') {
        const got = async (url: string) => {
          const resp = await fetch(engineBundleUrl(url));
          if (!resp.ok) throw new Error(`Failed to fetch ${url}: ${resp.status} ${resp.statusText}`);
          const rawRev = resp.headers.get('x-ink-bundle-revision');
          const parsedRev = rawRev !== null && rawRev.trim() !== '' ? Number(rawRev) : NaN;
          const sent = resp.body ? await receiveBundle(resp.body) : await resp.arrayBuffer();
          const read = sent instanceof ArrayBuffer ? await readBundleOrDeltaAsync(sent) : { kind: 'full' as const, bundle: sent };
          return { read, revision: Number.isFinite(parsedRev) ? parsedRev : undefined };
        };
        let { read, revision } = await got(source);
        if (read.kind === 'delta') {
          if (await player.applyDelta(read.delta)) {
            hasMotion = Boolean(read.delta.manifest.time_span);
            return;
          }
          const baseHref = typeof location !== 'undefined' ? location.href : 'http://localhost';
          const whole = new URL(source, baseHref);
          whole.searchParams.delete('base');
          ({ read, revision } = await got(whole.toString()));
          if (read.kind === 'delta') throw new Error(`${whole} sent a delta, not a bundle`);
        }
        hasMotion = Boolean(read.bundle.manifest.time_span);
        await player.loadBundle(read.bundle, { revision, ...loadOptions });
        return;
      }
      const read = source instanceof ArrayBuffer
        ? await readBundleOrDeltaAsync(source)
        : 'patch' in source ? { kind: 'delta' as const, delta: source } : { kind: 'full' as const, bundle: source };
      if (read.kind === 'delta') {
        if (!(await player.applyDelta(read.delta))) throw new Error('a delta from another revision than the one shown');
        hasMotion = Boolean(read.delta.manifest.time_span);
        return;
      }
      hasMotion = Boolean(read.bundle.manifest.time_span);
      await player.loadBundle(read.bundle, loadOptions);
    },
    receive: receiveBundle,
    get bundleRevision() {
      return player.bundleRevision;
    },
    setStudio(preset) {
      player.setStudio(resolveStudio(preset));
      notifyStudio();
    },
    cycleStudio() {
      player.cycleStudio();
      notifyStudio();
    },
    setView(preset, animate = true) {
      player.setView(preset, animate);
    },
    setCameraPose(eye, target, animate = true) {
      player.setCameraPose(eye, target, animate);
    },
    focusPart(query, animate = true, view) {
      return player.focusPart(query, animate, view);
    },
    selectPart(query) {
      return player.selectPart(query);
    },
    selectInstance(index) {
      player.selectInstance(index);
    },
    selectInstances(indices) {
      player.selectInstances(indices);
    },
    setPartOverrides(overrides) {
      player.setPartOverrides(overrides);
    },
    clearPartOverrides() {
      player.clearPartOverrides();
    },
    setSlicePlane(plane) {
      player.setSlicePlane(plane);
    },
    setArrows(arrows) {
      player.setArrows(arrows);
    },
    clearArrows() {
      player.clearArrows();
    },
    setSimOverlays(overlays) {
      player.setSimOverlays(overlays);
    },
    clearSimOverlays() {
      player.clearSimOverlays();
    },
    focusWitness(overlayId, witnessId, animate = true) {
      return player.focusWitness(overlayId, witnessId, animate);
    },
    setLod(mode) {
      player.setLod(mode);
    },
    setNativeHiRes(enabled) {
      player.setNativeHiRes(enabled);
    },
    setLowPowerMode(mode) {
      player.setLowPowerMode(mode);
    },
    setQuality(tier) {
      player.setQuality(tier);
    },
    getQuality() {
      return player.getQuality();
    },
    getResolvedQuality() {
      return player.getResolvedQuality();
    },
    setFitInsets(insets) {
      player.setFitInsets(insets);
    },
    resetHome(animate = true) {
      player.resetHome(animate);
    },
    setTime(seconds) {
      player.setTime(seconds);
    },
    setPlaying(playing) {
      player.playing = playing;
      player.markDirty(false);
    },
    pick(clientX, clientY) {
      return player.pick(clientX, clientY);
    },
    setScrollPans(enabled) {
      scrollPans = enabled;
    },
    async captureSnapshot(snapshotOptions) {
      const onlyList = (snapshotOptions?.only ?? []).map((s) => s.trim()).filter(Boolean);
      const hideList = (snapshotOptions?.hide ?? []).map((s) => s.trim()).filter(Boolean);
      const hasVisibilityOverride = onlyList.length > 0 || hideList.length > 0;
      const hasSliceOverride = Boolean(snapshotOptions?.slice);
      const hasBundleOverride = snapshotOptions?.bundle !== undefined;
      const hasCameraOverride = Boolean(
        hasBundleOverride ||
        hasVisibilityOverride ||
        snapshotOptions?.focus ||
        snapshotOptions?.view ||
        snapshotOptions?.camera ||
        typeof snapshotOptions?.t === 'number',
      );
      const savedBundle = hasBundleOverride ? await player.readLoadedBundle() : null;
      const savedCamera = hasCameraOverride ? player.getCameraState() : null;
      const savedSlice = hasSliceOverride || hasBundleOverride ? player.getSlicePlane() : undefined;
      const savedOverrides = hasVisibilityOverride || hasBundleOverride ? player.getPartOverridesSnapshot() : undefined;
      const savedSelected = hasBundleOverride ? player.getSelectedInstances() : null;
      const savedPlaying = hasBundleOverride ? player.playing : false;
      const savedFitInsets = player.getFitInsets();
      try {
        player.setFitInsets({});
        if (snapshotOptions?.bundle !== undefined) {
          const src = snapshotOptions.bundle;
          const read = typeof src === 'string'
            ? await (async () => {
                const resp = await fetch(src);
                if (!resp.ok) throw new Error(`Failed to fetch snapshot bundle ${src}: ${resp.status} ${resp.statusText}`);
                return readBundleOrDeltaAsync(await resp.arrayBuffer());
              })()
            : src instanceof ArrayBuffer
              ? await readBundleOrDeltaAsync(src)
              : { kind: 'full' as const, bundle: src };
          if (read.kind !== 'full') throw new Error('Snapshot target bundle must be a full INKB bundle.');
          await player.loadBundle(read.bundle, { preserveCamera: false });
        }
        if (typeof snapshotOptions?.t === 'number') {
          player.setTime(snapshotOptions.t);
        }
        let focused = false;
        if (hasVisibilityOverride) {
          const nInst = player.getInstanceCount();
          const hiddenSet = new Set<number>();
          let visibleIndices: number[] | null = null;
          if (onlyList.length > 0) {
            const kept = new Set<number>();
            for (const q of onlyList) {
              for (const idx of player.matchParts(q)) kept.add(idx);
            }
            if (kept.size === 0) {
              const sample = player.getInstancePaths().slice(0, 8).join(', ');
              throw new Error(`No parts matched snapshot only=${JSON.stringify(onlyList)} (sample parts: ${sample})`);
            }
            for (let i = 0; i < nInst; i++) {
              if (!kept.has(i)) hiddenSet.add(i);
            }
            visibleIndices = Array.from(kept);
          }
          if (hideList.length > 0) {
            for (const q of hideList) {
              for (const idx of player.matchParts(q)) hiddenSet.add(idx);
            }
            if (visibleIndices) {
              visibleIndices = visibleIndices.filter((i) => !hiddenSet.has(i));
            }
          }
          const overrides = new Map<number, PartOverride>();
          for (const idx of hiddenSet) {
            overrides.set(idx, { hidden: true });
          }
          player.setPartOverrides(overrides);
          if (visibleIndices && visibleIndices.length > 0 && !snapshotOptions?.focus && !snapshotOptions?.camera) {
            focused = player.focusInstances(visibleIndices, false, snapshotOptions?.view);
          }
        }
        if (snapshotOptions?.slice) {
          player.setSlicePlane(snapshotOptions.slice);
        }
        if (snapshotOptions?.focus) {
          focused = player.focusPart(snapshotOptions.focus, false, snapshotOptions.view);
        }
        if (!focused && snapshotOptions?.view) {
          player.setView(snapshotOptions.view, false);
        }
        if (snapshotOptions?.camera) {
          player.setCameraPose(snapshotOptions.camera.eye, snapshotOptions.camera.target, false);
        }
        return await player.capturePng({
          width: snapshotOptions?.width,
          height: snapshotOptions?.height,
        });
      } finally {
        player.setFitInsets(savedFitInsets);
        if (savedBundle) {
          await player.loadBundle(savedBundle.bundle, {
            preserveCamera: false,
            revision: savedBundle.revision ?? undefined,
          });
          if (savedSelected && savedSelected.length > 0) {
            player.selectInstances(savedSelected);
          }
          if (savedPlaying) {
            player.playing = true;
            player.markDirty(false);
          }
        }
        if (savedOverrides !== undefined) {
          player.restorePartOverridesSnapshot(savedOverrides);
        }
        if (savedSlice !== undefined) {
          player.setSlicePlane(savedSlice);
        }
        if (savedCamera) {
          player.restoreCameraState(savedCamera);
        }
      }
    },
    connectSpaceMouse() {
      return spaceMouse.connect();
    },
    destroy() {
      alive = false;
      if (rafId !== null) cancelAnimationFrame(rafId);
      player.requestFrame = undefined;
      window.removeEventListener('gamepadconnected', wake);
      ro?.disconnect();
      window.removeEventListener('resize', onContainerResize);
      window.removeEventListener('keydown', onKeyDown);
      canvas.removeEventListener('pointerdown', onPointerDown);
      canvas.removeEventListener('pointermove', onPointerMove);
      canvas.removeEventListener('pointerup', onPointerUp);
      canvas.removeEventListener('pointercancel', onPointerCancel);
      canvas.removeEventListener('lostpointercapture', onPointerCancel);
      canvas.removeEventListener('contextmenu', onContextMenu);
      canvas.removeEventListener('wheel', onWheel);
      canvas.removeEventListener('gesturestart', onGestureStart);
      canvas.removeEventListener('gesturechange', onGestureChange);
      canvas.removeEventListener('gestureend', onGestureEnd);
      colorbar.remove();
      spaceMouse.destroy();
      player.destroy();
    },
  };
}
