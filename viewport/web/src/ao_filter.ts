// Edge-aware tiled bilateral AO filters (ao_filter.wgsl): a resting picture's 2-pass A-Trous, a
// moving one's single-pass workgroup-tiled separable 3x3 (`filter_fast`). Made with AO (`make`).

import aoFilterWgsl from './ao_filter.wgsl?raw';
import type { FrameEncoder } from './frame';
import type { PipelineCache } from './pipelines';

export class AoFilters {
  private pipes: [GPUComputePipeline, GPUComputePipeline, GPUComputePipeline] | null = null;
  /** On the frame's `gbuf` and `todo` (`bind`): none till the pipelines are made. */
  private groups: [GPUBindGroup, GPUBindGroup, GPUBindGroup] | null = null;
  private uniform: GPUBuffer;
  private destroyed = false;

  constructor(private device: GPUDevice) {
    this.uniform = device.createBuffer({ label: 'ao-filter', size: 16, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
  }

  get made(): boolean {
    return this.pipes !== null;
  }

  get bound(): boolean {
    return this.groups !== null;
  }

  /** The pipelines, made once (`onMade`: then, to bind them). */
  make(cache: PipelineCache, onMade: () => void): Promise<void> {
    if (this.pipes) return Promise.resolve();
    const module = cache.module('ao-filter', aoFilterWgsl);
    const make = (label: string, entryPoint: string) =>
      this.device.createComputePipelineAsync({ label, layout: 'auto', compute: { module, entryPoint } });
    return Promise.all([
      make('ao-filter-1', 'filter_to_scratch'),
      make('ao-filter-2', 'filter_to_gbuf'),
      make('ao-filter-fast', 'filter_fast'),
    ]).then((pipes) => {
      if (this.destroyed || this.pipes) return;
      this.pipes = pipes;
      onMade();
    });
  }

  /** The bind groups on the frame's buffers (none until the pipelines are made). */
  bind(gbuf: GPUBuffer | null, todo: GPUBuffer | null): void {
    if (!this.pipes || !gbuf || !todo) return;
    const group = (pipe: GPUComputePipeline, withScratch: boolean) =>
      this.device.createBindGroup({
        layout: pipe.getBindGroupLayout(0),
        entries: withScratch
          ? [
              { binding: 0, resource: { buffer: this.uniform } },
              { binding: 1, resource: { buffer: gbuf } },
              { binding: 2, resource: { buffer: todo } },
            ]
          : [
              { binding: 0, resource: { buffer: this.uniform } },
              { binding: 1, resource: { buffer: gbuf } },
            ],
      });
    this.groups = [group(this.pipes[0], true), group(this.pipes[1], true), group(this.pipes[2], false)];
  }

  /** The frame's buffers are made again: the groups are, with them (`bind`). */
  unbind(): void {
    this.groups = null;
  }

  /** The picture's size, `w` x `h`. */
  write(w: number, h: number): void {
    this.device.queue.writeBuffer(this.uniform, 0, new Uint32Array([w, h, 0, 0]));
  }

  /** The filters over `w16` x `h8` workgroups: a moving picture's one pass (`fast`), else the two. */
  encode(fe: FrameEncoder, enc: GPUCommandEncoder, fast: boolean, w16: number, h8: number): void {
    const [p1, p2, pFast] = this.pipes!;
    const [g1, g2, gFast] = this.groups!;
    const steps: [string, GPUComputePipeline, GPUBindGroup][] = fast ? [['ao-filter', pFast, gFast]] : [['ao-filter-1', p1, g1], ['ao-filter-2', p2, g2]];
    for (const [label, pipe, group] of steps) {
      const cp = fe.begin(enc, label);
      cp.setPipeline(pipe);
      cp.setBindGroup(0, group);
      cp.dispatchWorkgroups(w16, h8, 1);
      fe.done(cp);
    }
  }

  destroy(): void {
    this.destroyed = true;
    this.uniform.destroy();
  }
}
