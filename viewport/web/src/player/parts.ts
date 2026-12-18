// The player's parts: which are selected, overridden (placed, recolored, hidden), cut by a plane,
// arrowed, or overlaid with a simulation's fields, and focusing them.

import type { SceneManifest } from '../bundle';
import { type PartOverride, type V3, cloneOverride, type OverrideDiff } from '../nav';
import { type SlicePlane } from '../renderer';
import type { ScalarFieldOverlay, SimOverlay } from '../overlay';
import { cleanArrows, type OverlayArrow } from '../arrows';
import { type Pass, type PassJob } from '../shader_plan';
import type { ViewPresetName } from '../spacemouse';
import { PlayerCamera } from './camera';

export type PartOverrideMap = Record<string, PartOverride> | Map<number | string, PartOverride>;

export type OverrideEntry = { exactPath?: string; query?: string; index?: number; override: PartOverride };

/** Copies of `entries`, each override its own (`cloneOverride`). */
const cloneEntries = (entries: OverrideEntry[]): OverrideEntry[] => entries.map((e) => ({ ...e, override: cloneOverride(e.override) }));

/** What the user asks of the parts shown. */
export abstract class PlayerParts extends PlayerCamera {
  protected lastSelectedPaths: string[] = [];
  protected pendingSelectedQuery: string | null = null;
  protected pendingSelectedIndices: number[] | null = null;
  protected lastOverrideEntries: OverrideEntry[] | null = null;
  protected sheetsOverrideJob: PassJob | null = null;
  protected sheetsOverrideLoading = false;
  protected onScalarOverlayChange?: (active: { title: string; scalar: ScalarFieldOverlay } | null) => void;

  getSlicePlane(): SlicePlane | null {
    if (!this.slicePlane) return null;
    return {
      origin: [...this.slicePlane.origin] as V3,
      normal: [...this.slicePlane.normal] as V3,
    };
  }

  getPartOverridesSnapshot(): OverrideEntry[] | null {
    return this.lastOverrideEntries ? cloneEntries(this.lastOverrideEntries) : null;
  }

  restorePartOverridesSnapshot(entries: OverrideEntry[] | null): void {
    if (!this.state) return;
    if (!entries || entries.length === 0) {
      this.clearPartOverrides();
      return;
    }
    this.overridesChanged(this.restoreOverrides(entries));
  }

  /** The selected instances' paths. */
  protected selectedPaths(): string[] {
    const instances = this.state!.bundle.manifest.instances;
    return Array.from(this.selectedSet).map((i) => instances[i]?.path).filter((p): p is string => Boolean(p));
  }

  /** `indices` (each a valid instance, once) added to the selection's set and bits. */
  private addSelected(indices: Iterable<number>): void {
    for (const idx of indices) {
      if (!this.selectedSet.has(idx)) {
        this.selectedSet.add(idx);
        this.selectedWords[idx >>> 5] |= 1 << (idx & 31);
      }
    }
    this.selectedCount = this.selectedSet.size;
    this.selectedInst = this.selectedCount > 0 ? this.selectedSet.values().next().value! : -1;
  }

  /** The instances at `paths` (or explicit `indices`) selected, in a selection buffer for `instances`. */
  protected selectPaths(instances: SceneManifest['instances'], paths: string[] | null, indices?: readonly number[] | null): void {
    const selWordCount = Math.max(4, Math.ceil(Math.max(instances.length, 1) / 32));
    this.selectedWords = new Uint32Array(selWordCount);
    this.selectedBuf?.destroy();
    this.selectedBuf = this.storageBuf('selected-bits', selWordCount * 4);
    this.selectedSet.clear();
    this.selectedCount = 0;
    this.selectedInst = -1;
    if (indices && indices.length > 0) {
      this.addSelected(indices.filter((idx) => Number.isInteger(idx) && idx >= 0 && idx < instances.length));
    } else if (paths && paths.length > 0) {
      const pathToIdx = new Map<string, number>();
      for (let i = 0; i < instances.length; i++) {
        pathToIdx.set(instances[i].path, i);
      }
      this.addSelected(paths.map((p) => pathToIdx.get(p)).filter((i): i is number => i !== undefined));
    }
    this.device.queue.writeBuffer(this.selectedBuf, 0, this.selectedWords);
    this.lastSelectedPaths = this.selectedPaths();
  }

  matchParts(query: string): number[] {
    if (!this.state) return [];
    const trimmed = query.trim();
    if (!trimmed) return [];
    const m = this.state.bundle.manifest;
    if (trimmed === '*') {
      return Array.from({ length: m.instances.length }, (_, i) => i);
    }
    const needle = trimmed.toLowerCase();
    const paths = m.instances.map((inst) => inst.path.toLowerCase());
    // Exact or path-prefix/suffix match first; fall back to substring match.
    const exact = paths.flatMap((p, i) => (p === needle || p.startsWith(`${needle}/`) || p.endsWith(`/${needle}`) ? [i] : []));
    return exact.length > 0 ? exact : paths.flatMap((p, i) => (p.includes(needle) ? [i] : []));
  }

  getSelectedInstances(): number[] {
    return Array.from(this.selectedSet);
  }

  selectInstances(indices: readonly number[]): void {
    if (!this.state || !this.selectedBuf) {
      this.pendingSelectedQuery = null;
      this.lastSelectedPaths = [];
      const clean = indices.filter((raw) => Number.isInteger(raw) && raw >= 0);
      this.pendingSelectedIndices = clean.length > 0 ? clean : null;
      return;
    }
    this.pendingSelectedQuery = null;
    this.pendingSelectedIndices = null;
    // Repeated clicks on the same part need no new outline.
    if (indices.length <= 1 && indices.length === this.selectedCount && (indices[0] ?? -1) === this.selectedInst) return;
    const nInst = this.state.bundle.manifest.instances.length;
    this.selectedSet.clear();
    this.selectedWords.fill(0);
    this.addSelected(indices.filter((idx) => Number.isInteger(idx) && idx >= 0 && idx < nInst));
    this.lastSelectedPaths = this.selectedPaths();
    this.device.queue.writeBuffer(this.selectedBuf, 0, this.selectedWords);
    this.recomposite();
  }

  selectInstance(index: number | null): void {
    this.selectInstances(index === null ? [] : [index]);
  }

  selectPart(query: string | null): number[] {
    if (!query || !query.trim()) {
      this.selectInstances([]);
      return [];
    }
    if (!this.state) {
      this.pendingSelectedQuery = query.trim();
      this.pendingSelectedIndices = null;
      this.lastSelectedPaths = [];
      return [];
    }
    const matches = this.matchParts(query);
    this.selectInstances(matches);
    return matches;
  }

  protected restoreOverrides(entries: OverrideEntry[]): OverrideDiff {
    if (!this.state) return { structural: false, dirtyTransformInsts: [] };
    const m = this.state.bundle.manifest;
    const pathToIndices = new Map<string, number[]>();
    for (let i = 0; i < m.instances.length; i++) {
      const p = m.instances[i].path;
      let list = pathToIndices.get(p);
      if (!list) {
        list = [];
        pathToIndices.set(p, list);
      }
      list.push(i);
    }
    const resolved = new Map<number, PartOverride>();
    const normalized: OverrideEntry[] = [];
    for (const entry of entries) {
      if (entry.exactPath !== undefined) {
        for (const idx of pathToIndices.get(entry.exactPath) ?? []) resolved.set(idx, entry.override);
        normalized.push({ exactPath: entry.exactPath, override: cloneOverride(entry.override) });
      } else if (entry.query !== undefined) {
        const hits = this.matchParts(entry.query);
        if (hits.length === 0 && entry.index !== undefined) {
          const idx = entry.index;
          if (Number.isInteger(idx) && idx >= 0 && idx < m.instances.length) {
            resolved.set(idx, entry.override);
            normalized.push({ exactPath: m.instances[idx].path, override: cloneOverride(entry.override) });
          }
        } else {
          for (const idx of hits) resolved.set(idx, entry.override);
          normalized.push({ query: entry.query, override: cloneOverride(entry.override) });
        }
      } else if (entry.index !== undefined) {
        const idx = entry.index;
        if (Number.isInteger(idx) && idx >= 0 && idx < m.instances.length) {
          resolved.set(idx, entry.override);
          normalized.push({ exactPath: m.instances[idx].path, override: cloneOverride(entry.override) });
        }
      }
    }
    const diff = this.state.setOverrides(resolved.entries());
    this.lastOverrideEntries = normalized.length > 0 ? normalized : null;
    return diff;
  }

  private applyOverrideMapToState(overrides: PartOverrideMap): OverrideDiff {
    if (!this.state) return { structural: false, dirtyTransformInsts: [] };
    const instances = this.state.bundle.manifest.instances;
    const resolved = new Map<number, PartOverride>();
    const ordered: OverrideEntry[] = [];
    const entries: Iterable<[number | string, PartOverride]> =
      overrides instanceof Map ? overrides.entries() : Object.entries(overrides);
    const byIndex = (idx: number, ov: PartOverride) => {
      if (!Number.isInteger(idx) || idx < 0 || idx >= instances.length) return;
      resolved.set(idx, ov);
      const path = instances[idx]?.path;
      if (path) ordered.push({ exactPath: path, override: ov });
    };
    for (const [key, ov] of entries) {
      if (typeof key === 'number') {
        byIndex(key, ov);
        continue;
      }
      const trimmed = key.trim();
      const matches = this.matchParts(trimmed);
      // (A key of digits alone that names no part is an instance's index.)
      if (/^\d+$/.test(trimmed) && matches.length === 0) {
        byIndex(Number(trimmed), ov);
      } else {
        for (const mIdx of matches) resolved.set(mIdx, ov);
        ordered.push({ query: key, override: ov });
      }
    }
    const diff = this.state.setOverrides(resolved.entries());
    this.lastOverrideEntries = ordered.length > 0 ? cloneEntries(ordered) : null;
    return diff;
  }

  protected ensureSheetsOverride(): void {
    const job = this.sheetsOverrideJob;
    if (!job || this.passes.sheetsOverride || this.sheetsOverrideLoading || this.destroyed) return;
    this.sheetsOverrideLoading = true;
    const gen = this.generation;
    void this.pipes.compute(job.label, job.entry, job.code)
      .then((pipeline) => {
        this.sheetsOverrideLoading = false;
        if (this.stale(gen)) return;
        const pass: Pass = { pipeline, bindings: job.bindings, group: null };
        if (this.roomPixels > 0) this.bindPass(pass);
        this.passes.sheetsOverride = pass;
        if (this.state && this.state.hasAppearanceOverrides()) this.markDirty(false);
      })
      .catch(() => {
        this.sheetsOverrideLoading = false;
      });
  }

  setPartOverrides(overrides: PartOverrideMap): void {
    if (!this.state) {
      // Preserve override updates (string queries and numeric indices alike) arriving while a reload awaits decompression/compile.
      const ordered: OverrideEntry[] = [];
      const entries: Iterable<[number | string, PartOverride]> =
        overrides instanceof Map ? overrides.entries() : Object.entries(overrides);
      for (const [key, ov] of entries) {
        if (typeof key === 'number') {
          ordered.push({ index: key, override: cloneOverride(ov) });
        } else {
          const trimmed = key.trim();
          if (/^\d+$/.test(trimmed)) {
            ordered.push({ query: key, index: Number(trimmed), override: cloneOverride(ov) });
          } else if (trimmed) {
            ordered.push({ query: key, override: cloneOverride(ov) });
          }
        }
      }
      this.lastOverrideEntries = ordered.length > 0 ? ordered : null;
      return;
    }
    this.overridesChanged(this.applyOverrideMapToState(overrides));
  }

  clearPartOverrides(): void {
    this.lastOverrideEntries = null;
    if (!this.state) return;
    const diff = this.state.clearOverrides();
    this.overridesChanged(diff);
  }

  /**
   * After the state's overrides changed: where only placements (`transform`/`offset`) did and the
   * tables are on the GPU, the parts are re-placed now (so `focusInstances` and the like see them)
   * and their leaves refit next frame, the history carried by their rigid motion; else the tables
   * are rebuilt and the history dropped.
   */
  private overridesChanged(diff: OverrideDiff): void {
    if (!this.state) return;
    if (this.state.hasAppearanceOverrides()) this.ensureSheetsOverride();
    // (Re-placed now in any case, so `focusInstances` and the like see where the parts went.)
    if (diff.dirtyTransformInsts.length > 0) this.state.updateDirtyInstances(diff.dirtyTransformInsts);
    if (!diff.structural && !this.overridesDirty && this.tablesBuf) {
      if (diff.dirtyTransformInsts.length > 0) {
        for (const i of diff.dirtyTransformInsts) this.dirtyOverrideInsts.add(i);
        this.overrideTransformVersion++;
        this.motionDirty = true;
        this.markDirty(true);
      }
      return;
    }
    this.overridesDirty = true;
    this.dirtyOverrideInsts.clear();
    this.histValid = false;
    this.markDirty(true);
  }

  /** Solids cut through show their material on the plane; the floor is not cut. Kept through reloads. */
  setSlicePlane(plane: SlicePlane | null): void {
    let next: SlicePlane | null = null;
    if (plane && plane.origin.every(Number.isFinite) && plane.normal.every(Number.isFinite)) {
      const len = Math.hypot(plane.normal[0], plane.normal[1], plane.normal[2]);
      if (len > 0 && Number.isFinite(len)) {
        next = {
          origin: [plane.origin[0], plane.origin[1], plane.origin[2]],
          normal: [plane.normal[0] / len, plane.normal[1] / len, plane.normal[2] / len],
        };
      }
    }
    const prev = this.slicePlane;
    const offset = (s: SlicePlane) => s.origin[0] * s.normal[0] + s.origin[1] * s.normal[1] + s.origin[2] * s.normal[2];
    const same = prev === null || next === null
      ? prev === next
      : Math.hypot(prev.normal[0] - next.normal[0], prev.normal[1] - next.normal[1], prev.normal[2] - next.normal[2]) <= 1e-6 &&
        Math.abs(offset(prev) - offset(next)) <= 1e-5;
    if (same) return;
    this.slicePlane = next;
    this.groundDirty = true;
    this.histValid = false;
    this.seedFrom = null;
    this.markDirty(true);
  }

  setArrows(arrows: readonly OverlayArrow[]): void {
    this.arrows.explicit = cleanArrows(arrows);
    this.syncCombinedArrows();
  }

  clearArrows(): void {
    if (this.arrows.explicit.length === 0) return;
    this.arrows.explicit = [];
    this.syncCombinedArrows();
  }

  /** The arrows drawn: the caller's and the sim overlays' vectors (their pipelines made with the first). */
  private combineArrows(): void {
    this.arrows.combine(this.simOverlay.vectors, () => this.recomposite());
  }

  private syncCombinedArrows(): void {
    this.combineArrows();
    this.recomposite();
  }

  setOnScalarOverlayChange(cb: (active: { title: string; scalar: ScalarFieldOverlay } | null) => void): void {
    this.onScalarOverlayChange = cb;
    cb(this.simOverlay.activeScalar);
  }

  setSimOverlays(overlays: readonly SimOverlay[]): void {
    const hadScalar = this.simOverlay.hasScalar();
    if (this.state) {
      this.simOverlay.setPartPaths(this.state.bundle.manifest.instances.map((i) => i.path));
    }
    this.simOverlay.setOverlays(overlays, () => {
      if (this.simOverlay.hasScalar()) {
        this.histValid = false;
        this.markDirty(false);
      } else {
        this.recomposite();
      }
    });
    this.onScalarOverlayChange?.(this.simOverlay.activeScalar);
    if (hadScalar || this.simOverlay.hasScalar()) {
      this.combineArrows();
      this.histValid = false;
      this.markDirty(false);
    } else {
      this.syncCombinedArrows();
    }
  }

  clearSimOverlays(): void {
    if (this.simOverlay.overlays.length === 0) return;
    this.setSimOverlays([]);
  }

  getSimOverlays(): readonly SimOverlay[] {
    return this.simOverlay.overlays;
  }

  focusWitness(overlayId: string, witnessId: string, animate = true): boolean {
    const ov = this.simOverlay.overlays.find((o) => o.id === overlayId);
    const w = ov?.witnesses?.find((x) => x.id === witnessId);
    if (!w) return false;
    this.simOverlay.setFocusedWitness([overlayId, witnessId], () => this.recomposite());
    const center: [number, number, number] = w.camera_focus?.target_mm ?? (
      w.geometry.kind === 'segment'
        ? [0.5 * (w.geometry.a_mm[0] + w.geometry.b_mm[0]), 0.5 * (w.geometry.a_mm[1] + w.geometry.b_mm[1]), 0.5 * (w.geometry.a_mm[2] + w.geometry.b_mm[2])]
        : w.geometry.at_mm
    );
    const rad = Math.max(0.5, w.camera_focus?.radius_mm ?? w.radius_mm ?? 2);
    const halfTan = Math.tan((0.5 * 35 * Math.PI) / 180);
    const dist = Math.max(rad / (0.28 * halfTan), Math.max(2, this.radius * 0.04));
    let dir: [number, number, number] | null = w.camera_focus?.direction ?? null;
    if (!dir) {
      const yawR = (this.pose.yaw * Math.PI) / 180;
      const pitchR = (this.pose.pitch * Math.PI) / 180;
      dir = [Math.cos(pitchR) * Math.cos(yawR), Math.cos(pitchR) * Math.sin(yawR), Math.sin(pitchR)];
    }
    const len = Math.hypot(dir[0], dir[1], dir[2]) || 1;
    const eye: [number, number, number] = [
      center[0] + (dir[0] / len) * dist,
      center[1] + (dir[1] / len) * dist,
      center[2] + (dir[2] / len) * dist,
    ];
    this.setCameraPose(eye, center, animate);
    return true;
  }

  focusPart(query: string, animate = true, view?: ViewPresetName): boolean {
    if (!this.state) return false;
    const trimmed = query.trim();
    if (!trimmed) {
      this.fitView(false, animate, view);
      return true;
    }
    return this.focusInstances(this.matchParts(trimmed), animate, view);
  }

}
