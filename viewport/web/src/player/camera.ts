// The player's camera: fitting the scene or its parts, flights to views and poses, orbit, pan,
// zoom and the SpaceMouse (mirrors viewport/src/viewer/nav.rs).

import {
  depthOf,
  fitPose,
  growByCorners,
  getLensScale,
  orbitPose,
  panPose,
  pointAtDepth,
  poseAxes,
  turnedPose,
  viewPoseAt,
  type FitInsets,
  type Framing,
  type V3,
} from '../nav';
import { CAP, VIEW_PRESETS, capSpeeds, type SpaceMouseAction, type ViewPresetName } from '../spacemouse';
import { Renderer, type ZoomAnchor, type ZoomSurface } from '../renderer';

/** A zoom's gesture lasts this long after its last event, and while the pointer stays within so many CSS pixels. */
const ZOOM_GESTURE_MS = 200;
const ZOOM_GESTURE_PX = 3;

function sameFraming(a: Framing, b: Framing): boolean {
  return a.yaw === b.yaw && a.pitch === b.pitch && a.radius === b.radius &&
    a.eye.every((v, i) => v === b.eye[i] && a.center[i] === b.center[i]);
}

export interface CameraState {
  orthographic?: boolean;
  eye: V3;
  center: V3;
  yaw: number;
  pitch: number;
  radius: number;
  time: number;
  /** It shows the whole model as fitted, or was on its way there (`showsWhole`). */
  whole?: boolean;
}

/** The camera the user drives (`Renderer` glides it each frame: `glide`). */
export abstract class PlayerCamera extends Renderer {
  /** In close-ups, keep the surface just zoomed into still when the next orbit starts. */
  orbitZoomSurface = false;
  private capRotate = true;
  private capActive = false;
  private lastView: Framing | null = null;
  /** The whole model as last fitted. */
  protected whole?: Framing;
  protected fitInsets: FitInsets = {};

  setOrthographic(enabled: boolean): void {
    if (this.orthographic === enabled) return;
    this.orthographic = enabled;
    this.zoomAt = null;
    this.histValid = false;
    this.seedFrom = null;
    this.markDirty(false);
  }

  getFitInsets(): FitInsets {
    return this.fitInsets;
  }

  setFitInsets(insets: FitInsets): void {
    this.fitInsets = { ...insets };
  }

  resetHome(animate = true): void {
    this.fitView(true, animate);
  }

  /** The camera's glides (a wheel zoom, a flight) stopped. */
  protected stopGlide(): void {
    this.fly = null;
    this.zoomLeft = 0;
    this.zoomAt = null;
  }

  /** The camera to `to`: flown there (`animate`), else at once. */
  private flyTo(to: Framing, animate: boolean): void {
    this.zoomLeft = 0;
    this.zoomAt = null;
    // Repeating a destination must neither restart the flight nor discard a settled picture.
    if (animate && this.fly && sameFraming(this.fly.to, to)) return;
    const from = this.getCameraState();
    if (sameFraming(from, to)) {
      this.fly = null;
      return;
    }
    if (animate) {
      this.fly = { from, to, t: 0 };
    } else {
      this.fly = null;
      this.applyFraming(to);
    }
    this.markDirty(false);
  }

  private presetAngles(view: ViewPresetName): readonly [number, number] {
    // The perspective presets deliberately tilt a little to show depth.
    if (this.orthographic && (view === 'top' || view === 'bottom')) {
      return [VIEW_PRESETS[view][0], view === 'top' ? 90 : -90];
    }
    return VIEW_PRESETS[view];
  }

  fitView(home = false, animate = true, view?: ViewPresetName): void {
    if (!this.state) return;
    const [yaw, pitch] = view ? this.presetAngles(view) : home ? VIEW_PRESETS.iso : [this.pose.yaw, this.pose.pitch];
    const [lo, hi] = this.state.drawnBounds();
    const fitted = fitPose(lo, hi, this.aspect(), yaw, pitch, this.fitInsets);
    this.whole = { ...fitted.pose, center: fitted.center, radius: fitted.radius };
    this.flyTo(this.whole, animate);
  }

  /** Whether the camera is at the last fit of the whole model, or on its way there: anywhere else is someone's own view. */
  showsWhole(): boolean {
    return !!this.whole && sameFraming(this.whole, this.fly?.to ?? { ...this.pose, center: this.center, radius: this.radius });
  }

  setView(preset: ViewPresetName | { yaw: number; pitch: number }, animate = true): void {
    const [yaw, pitch] = typeof preset === 'string' ? this.presetAngles(preset) : [preset.yaw, preset.pitch];
    if (!Number.isFinite(yaw) || !Number.isFinite(pitch)) return;
    // Measuring the distance again from a rotated eye can change its last bit.
    const view = viewPoseAt(this.pose, this.center, yaw, pitch);
    const last = this.lastView;
    const repeated = last && last.yaw === view.yaw && last.pitch === view.pitch &&
      (this.fly ? this.fly.to === last : sameFraming(last, this.getCameraState()));
    const target = repeated ? last : { ...view, center: this.center, radius: this.radius };
    this.flyTo(target, animate);
    this.lastView = this.fly?.to ?? target;
  }

  getCameraState(): CameraState {
    return {
      orthographic: this.orthographic,
      eye: [...this.pose.eye] as V3,
      center: [...this.center] as V3,
      yaw: this.pose.yaw,
      pitch: this.pose.pitch,
      radius: this.radius,
      time: this.time,
      whole: this.showsWhole(),
    };
  }

  protected placeCamera(at: CameraState): void {
    this.center = [...at.center] as V3;
    this.radius = at.radius;
    this.pose = { eye: [...at.eye] as V3, yaw: at.yaw, pitch: at.pitch };
    this.whole = at.whole ? { ...this.pose, center: this.center, radius: this.radius } : undefined;
  }

  restoreCameraState(saved: CameraState): void {
    this.stopGlide();
    this.capActive = false;
    this.placeCamera(saved);
    if (saved.time !== this.time) {
      this.setTime(saved.time);
    }
    this.markDirty(false);
  }

  setCameraPose(eye: V3, target: V3, animate = true): void {
    const dx = target[0] - eye[0];
    const dy = target[1] - eye[1];
    const dz = target[2] - eye[2];
    const len = Math.hypot(dx, dy, dz);
    // (A pose made of a non-number would keep the camera there: every move after starts from it.)
    if (!(len >= 1e-6 && len < Infinity)) return;
    const fx = dx / len;
    const fy = dy / len;
    const fz = dz / len;
    const pitch = Math.max(-89.5, Math.min(89.5, (Math.asin(Math.max(-1, Math.min(1, -fz))) * 180) / Math.PI));
    const yaw = Math.hypot(fx, fy) > 1e-6 ? (Math.atan2(-fy, -fx) * 180) / Math.PI : this.pose.yaw;
    this.flyTo({ eye: [...eye], yaw, pitch, center: [...target], radius: this.radius }, animate);
  }

  focusInstances(indices: readonly number[], animate = true, view?: ViewPresetName): boolean {
    if (!this.state || indices.length === 0) return false;
    const m = this.state.bundle.manifest;
    const xf = this.state.xf;
    const lo: V3 = [Infinity, Infinity, Infinity];
    const hi: V3 = [-Infinity, -Infinity, -Infinity];
    for (const idx of indices) {
      for (const i of m.instances[idx] ? this.state.drawnAs(idx) : []) {
        growByCorners(xf, i * 12, m.bodies[this.state.shown[this.state.instances[i].body]], lo, hi);
      }
    }
    if (!Number.isFinite(lo[0]) || !Number.isFinite(hi[0])) return false;
    // Fit in the destination view. A rod seen end-on needs more room side-on.
    const [yaw, pitch] = view ? this.presetAngles(view) : [this.pose.yaw, this.pose.pitch];
    const fitted = fitPose(lo, hi, this.aspect(), yaw, pitch, this.fitInsets);
    this.flyTo({ ...fitted.pose, center: fitted.center, radius: fitted.radius }, animate);
    return true;
  }

  /** Whether the surface zoomed onto is still where it was read: not reloaded, moved, reshaped, hidden or cut anew since. */
  private zoomSurfaceStays(on: ZoomSurface | undefined): boolean {
    const { state } = this;
    if (!on || !state || on.slice !== this.slicePlane || state.overrides.get(on.inst)?.hidden) return false;
    if (on.time !== this.time && (state.deformingInstances()?.[on.inst] ?? 1)) return false;
    return on.xf.every((v, k) => v === state.xf[on.inst * 12 + k]);
  }

  orbit(dx: number, dy: number, pivot?: V3): void {
    if (!pivot && this.orbitZoomSurface && this.zoomAt?.inward && this.zoomSurfaceStays(this.zoomAt.surface)) {
      this.center = [...this.zoomAt.point];
    }
    this.stopGlide();
    this.pose = orbitPose(this.pose, pivot ?? this.center, dx, dy);
    this.markDirty('drag');
  }

  pan(dx: number, dy: number): void {
    this.stopGlide();
    const d = Math.hypot(
      this.pose.eye[0] - this.center[0],
      this.pose.eye[1] - this.center[1],
      this.pose.eye[2] - this.center[2],
    );
    const before = this.pose.eye;
    this.pose = panPose(this.pose, d, Math.max(this.canvas.clientHeight, 1), dx, dy);
    this.center = [
      this.center[0] + (this.pose.eye[0] - before[0]),
      this.center[1] + (this.pose.eye[1] - before[1]),
      this.center[2] + (this.pose.eye[2] - before[2]),
    ];
    this.markDirty('drag');
  }

  /**
   * Zooms in by `notches` of a wheel (out, negative), gliding there, about what the picture shows
   * at the pointer (`clientX`, `clientY`), which stays under it; with no pointer, about the target.
   */
  zoom(notches: number, clientX = NaN, clientY = NaN): void {
    if (!Number.isFinite(notches) || notches === 0) return;
    this.fly = null;
    this.aimZoom(clientX, clientY);
    if (this.zoomAt) this.zoomAt.inward = notches > 0;
    this.zoomLeft += notches * Math.log(1 - 0.2);
    this.markDirty(true);
  }

  /**
   * `zoomAt` for a zoom at the pointer: the gesture's own while it lasts, so zooming never jumps
   * between parts; else a point of the target's depth, till the surface there is read back
   * (`findZoomSurface`). Any depth holds the pixel still, so neither the wait nor the change shows.
   */
  private aimZoom(clientX: number, clientY: number): void {
    const now = performance.now();
    const was = this.zoomAt;
    if (was && (this.zoomLeft !== 0 || now - was.lastAt < ZOOM_GESTURE_MS) &&
        Math.hypot(clientX - was.clientX, clientY - was.clientY) <= ZOOM_GESTURE_PX) {
      was.lastAt = now;
      return;
    }
    this.zoomAt = null;
    if (!Number.isFinite(clientX) || !Number.isFinite(clientY)) return;
    const rect = this.canvas.getBoundingClientRect();
    const u = (clientX - rect.left) / rect.width;
    const v = (clientY - rect.top) / rect.height;
    if (!Number.isFinite(u) || !Number.isFinite(v)) return;
    const ahead = depthOf(this.pose, this.center);
    const across = this.orthographic ? Math.hypot(...this.pose.eye.map((e, i) => e - this.center[i])) : 0;
    const point = pointAtDepth(this.pose, u, v, this.aspect(), ahead > 0 ? ahead : this.radius, across);
    // (In parallel every depth zooms alike.)
    this.zoomAt = { clientX, clientY, lastAt: now, u, v, point, unread: !this.orthographic };
    if (!this.inFlight) this.findZoomSurface();
  }

  /** The zoom under way kept about the surface `depth` ahead of the eye under its pointer. */
  protected zoomOnto(at: ZoomAnchor, depth: number): void {
    at.point = pointAtDepth(this.pose, at.u, at.v, this.aspect(), depth);
    // The target scales with the zoom. Where it is at quite another depth than the surface, turning
    // and panning would soon be about nothing seen: it goes to that depth, in place in the picture.
    const ahead = depthOf(this.pose, this.center);
    if (ahead > depth / 2 && ahead < depth * 2) return;
    const { eye } = this.pose;
    const f = poseAxes(this.pose)[2];
    this.center = ahead > 0
      ? (eye.map((e, i) => e + ((this.center[i] - e) * depth) / ahead) as V3)
      : (eye.map((e, i) => e + f[i] * depth) as V3);
  }

  /** Whether the SpaceMouse cap is currently deflecting the camera. */
  get isSpaceMouseMoving(): boolean {
    return this.capActive;
  }

  /** Apply 3Dconnexion SpaceMouse 6-DOF axes & button actions (mirrors nav.rs `cap_step`). */
  applySpaceMouse(axes: readonly number[], actions: readonly SpaceMouseAction[], dtSec: number): boolean {
    let moved = false;
    for (const act of actions) {
      if (act.kind === 'fit') {
        this.fitView(false, true);
        moved = true;
      } else if (act.kind === 'view') {
        this.setView({ yaw: act.yaw, pitch: act.pitch }, true);
        moved = true;
      } else if (act.kind === 'lockRotation') {
        this.capRotate = !this.capRotate;
      }
    }
    const s = capSpeeds(axes, this.capRotate);
    if (s[0] !== 0 || s[1] !== 0 || s[2] !== 0 || s[3] !== 0 || s[5] !== 0) {
      const dt = Math.min(Math.max(dtSec, 0), CAP.maxDt);
      this.stopGlide();
      if (dt > 0) {
        const [r, u] = poseAxes(this.pose);
        const d = Math.hypot(
          this.center[0] - this.pose.eye[0],
          this.center[1] - this.pose.eye[1],
          this.center[2] - this.pose.eye[2],
        );
        const h = 2 * d * getLensScale();
        const k = -CAP.slide * h * dt;
        const sx = (r[0] * s[0] - u[0] * s[1]) * k;
        const sy = (r[1] * s[0] - u[1] * s[1]) * k;
        const sz = (r[2] * s[0] - u[2] * s[1]) * k;
        this.center = [this.center[0] + sx, this.center[1] + sy, this.center[2] + sz];
        this.pose = {
          ...this.pose,
          eye: [this.pose.eye[0] + sx, this.pose.eye[1] + sy, this.pose.eye[2] + sz],
        };
        this.zoomBy(this.center, Math.exp(CAP.zoom * s[2] * dt));
        const radToDeg = 180 / Math.PI;
        this.pose = turnedPose(
          this.pose,
          this.center,
          CAP.turn * s[5] * dt * radToDeg,
          CAP.turn * s[3] * dt * radToDeg,
        );
      }
      this.capActive = true;
      this.markDirty('drag');
      moved = true;
    } else if (this.capActive) {
      this.capActive = false;
      this.endDrag();
    }
    return moved;
  }
}
