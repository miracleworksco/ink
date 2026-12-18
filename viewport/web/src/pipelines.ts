// Shader modules and compute pipelines, kept across loads by their code: a reload of the same
// shaders compiles none.

import { COMPILE_BATCH } from './frame';

/** Compiled pipelines (and shader modules) kept, least used dropped first. */
const MAX_CACHED_PIPELINES = 96;

/** Moves `key` to the most recently used end of `cache`, made by `make` where missing, dropping the least used past the cap. */
function kept<T>(cache: Map<string, T>, key: string, make: () => T): T {
  let made = cache.get(key);
  if (made) {
    cache.delete(key);
  } else {
    made = make();
  }
  cache.set(key, made);
  while (cache.size > MAX_CACHED_PIPELINES) {
    cache.delete(cache.keys().next().value!);
  }
  return made;
}

export class PipelineCache {
  private base = new Map<string, Promise<GPUComputePipeline> | null>();
  private pipelines = new Map<string, Promise<GPUComputePipeline>>();
  private compiled = new WeakSet<Promise<GPUComputePipeline>>();
  private warmPaused = 0;
  private warmWaiters: (() => void)[] = [];

  /** Pause speculative `warmBase` launches while a scene load or first picture is in flight. */
  pauseWarm(): void {
    this.warmPaused++;
  }

  /** Resume speculative `warmBase` launches once foreground scene compilation and first draw finish. */
  resumeWarm(): void {
    if (this.warmPaused > 0 && --this.warmPaused === 0) {
      for (const r of this.warmWaiters.splice(0)) r();
    }
  }

  private waitUnpaused(): Promise<void> | undefined {
    if (this.warmPaused === 0) return undefined;
    return new Promise<void>((r) => this.warmWaiters.push(r));
  }

  /** A cache hit can still be compiling. Only a finished pipeline can skip the preview. */
  ready(entry: string, code: string): boolean {
    const key = `${entry}\0${code}`;
    const made = this.base.get(key) ?? this.pipelines.get(key);
    return !!made && this.compiled.has(made);
  }

  constructor(
    private device: GPUDevice,
    /** Shader modules by code: passes of one text (its entries) share one. */
    private modules = new Map<string, GPUShaderModule>(),
  ) {}

  /** `code`'s shader module, made once while kept. */
  module(label: string, code: string): GPUShaderModule {
    return kept(this.modules, code, () => this.device.createShaderModule({ label, code }));
  }

  /** Reserve the library outside the formula LRU. Start one job so a load can immediately
   * submit its first picture, then leave half the compile slots free for scene work. */
  async warmBase(jobs: readonly { label: string; entry: string; code: string }[]): Promise<void> {
    for (const { entry, code } of jobs) {
      const key = `${entry}\0${code}`;
      if (this.base.has(key)) continue;
      // A foreground load may already have requested this shader before the warmup timer fired.
      this.base.set(key, this.pipelines.get(key) ?? null);
      this.pipelines.delete(key);
    }
    let cursor = 0;
    const next = () => {
      const { label, entry, code } = jobs[cursor++];
      return this.compute(label, entry, code).catch(() => {});
    };
    if (jobs.length) {
      await this.waitUnpaused();
      if (!this.base.size) return;
      await next();
    }
    await Promise.all(Array.from({ length: COMPILE_BATCH / 2 }, async () => {
      while (this.base.size && cursor < jobs.length) {
        await this.waitUnpaused();
        if (!this.base.size || cursor >= jobs.length) break;
        await next();
      }
    }));
  }

  /** A compute pipeline, made once for its entry and code. */
  compute(label: string, entry: string, code: string): Promise<GPUComputePipeline> {
    const key = `${entry}\0${code}`;
    const make = () => {
      const made = this.device.createComputePipelineAsync({ label, layout: 'auto', compute: { module: this.module(label, code), entryPoint: entry } });
      // (A failure is not kept: the next load tries again.)
      made.then(() => this.compiled.add(made), () => {
        if (this.base.get(key) === made) this.base.set(key, null);
        if (this.pipelines.get(key) === made) this.pipelines.delete(key);
      });
      return made;
    };
    const base = this.base.get(key);
    if (base === undefined) return kept(this.pipelines, key, make);
    if (base) return base;
    const made = make();
    this.base.set(key, made);
    return made;
  }

  clear(): void {
    this.base.clear();
    this.pipelines.clear();
    this.modules.clear();
    this.warmPaused = 0;
    for (const r of this.warmWaiters.splice(0)) r();
  }
}
