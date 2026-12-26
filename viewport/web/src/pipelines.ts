// Shader modules and compute pipelines, kept across loads by their code: a reload of the same
// shaders compiles none. The code itself is not kept, once made: a printer's formulas are 11 MB of it.

import { COMPILE_BATCH, READ_FREE_MS } from './frame';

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

/** `s` told from any other text a page meets: its length and 64 bits of it. */
function textId(s: string): string {
  let a = 0x9e3779b9 | 0;
  let b = 0x85ebca6b | 0;
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    a = Math.imul(a ^ c, 0x01000193);
    b = Math.imul(b ^ c, 0x5bd1e995) ^ (b >>> 15);
  }
  return `${s.length}.${a >>> 0}.${b >>> 0}`;
}

/** The page's next picture begun, what the user did meanwhile known by then; no longer than a hidden page, which draws none, should wait. */
function nextFrame(): Promise<void> {
  return new Promise((r) => {
    setTimeout(r, 100);
    globalThis.requestAnimationFrame?.(() => r());
  });
}

export class PipelineCache {
  private base = new Map<string, Promise<GPUComputePipeline> | null>();
  private pipelines = new Map<string, Promise<GPUComputePipeline>>();
  private compiled = new WeakSet<Promise<GPUComputePipeline>>();
  /** Each code met since `made`, and its `textId`. */
  private ids = new Map<string, string>();
  private warmPaused = 0;
  /** Done when the last module asked for in turn is read (`computeInTurn`). */
  private reading: Promise<void> = Promise.resolve();
  /** How long the next waits after one that took `tookMs` to read (`READ_FREE_MS`): asked again while it waits. */
  readGap = (_tookMs: number) => 0;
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

  private key(entry: string, code: string): string {
    let id = this.ids.get(code);
    if (id === undefined) this.ids.set(code, (id = textId(code)));
    return `${entry}\0${id}`;
  }

  /** Pipelines asked for together are all made: their code, and the modules made of it, let go of. (One still to come makes its own again.) */
  made(): void {
    this.ids.clear();
    this.modules.clear();
  }

  /** A cache hit can still be compiling. Only a finished pipeline can skip the preview. */
  ready(entry: string, code: string): boolean {
    const key = this.key(entry, code);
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
  async warmBase(jobs: readonly { label: string; entry: string; code: string }[], ready: () => Promise<unknown> = async () => {}): Promise<void> {
    for (const { entry, code } of jobs) {
      const key = this.key(entry, code);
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
        // (Another load may have begun while it waited for nothing to move.)
        do {
          await this.waitUnpaused();
          await ready();
        } while (this.warmPaused > 0);
        if (!this.base.size || cursor >= jobs.length) break;
        await next();
      }
    }));
    this.made();
  }

  /** A compute pipeline, made once for its entry and code. */
  compute(label: string, entry: string, code: string): Promise<GPUComputePipeline> {
    const key = this.key(entry, code);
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

  /**
   * `compute` in the background, its code read only after what was asked so before it. A browser reads a module's
   * code on the thread that also draws: a load's background passes handed over at once held the picture till all were
   * read. In turn, a frame waits for one.
   */
  async computeInTurn(label: string, entry: string, code: string): Promise<GPUComputePipeline> {
    const before = this.reading;
    let read!: () => void;
    this.reading = new Promise((r) => (read = r));
    await before;
    const from = performance.now();
    try {
      return this.compute(label, entry, code);
    } finally {
      const next = async () => {
        const readAt = performance.now();
        const took = readAt - from;
        // (A press while it was read is not known yet: the next, begun at once, held up the first turn by as long again.)
        if (took > READ_FREE_MS) await nextFrame();
        const left = () => readAt + this.readGap(took) - performance.now();
        for (let ms = left(); ms > 0; ms = left()) await new Promise((r) => setTimeout(r, Math.min(ms, 15)));
        read();
      };
      Promise.resolve(this.modules.get(code)?.getCompilationInfo?.()).then(next, next);
    }
  }

  clear(): void {
    this.base.clear();
    this.pipelines.clear();
    this.made();
    this.reading = Promise.resolve();
    this.warmPaused = 0;
    for (const r of this.warmWaiters.splice(0)) r();
  }
}
