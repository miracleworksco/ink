// The floor's ambient shade: a small map of the floor under the model, made when a part moves
// (never per picture: it is the same from every eye) and read by the shade (shade.wgsl `//G:`).
// Three passes: `ground_cast` (lit/ground.wgsl: two rays a texel, the scene's own walk, so its
// pipeline is the scene's and the player makes it), then `ground_gather` and `ground_smooth`
// (lit/ground_ao.wgsl, shared with the desktop's lit/ground.rs: no rays).

import groundAoWgsl from '../../src/lit/ground_ao.wgsl?raw';

/** The map's side, texels: 256 x 256 of 8 bytes, twice (0.5 MiB each). */
const GROUND_SIZE = 256;

export class GroundShade {
  /**
   * The map: what `ground_cast` writes (each texel's slab, binding 31) and, when `bake` is done,
   * what the shade reads (the floor's shade there, 0 to 1, binding 30). One texture for both: the
   * slabs are no use once gathered.
   */
  readonly mapView: GPUTextureView;
  /** The map's place on the floor (binding 33; lit/ground.wgsl `Ground`). */
  readonly placeBuf: GPUBuffer;
  private hits: GPUBuffer | null = null;
  private eye: readonly number[] | null = null;
  private radius = 0;
  private mapTex: GPUTexture;
  /** The gather's shade, before it is smoothed back into the map. */
  private roughTex: GPUTexture;
  private pipes: { gather: GPUComputePipeline; smooth: GPUComputePipeline; gatherGroup: GPUBindGroup; smoothGroup: GPUBindGroup } | null = null;
  /** Done when `bake` can run: its later passes are made off the caller's thread. */
  readonly whenReady: Promise<void>;

  constructor(private device: GPUDevice) {
    const tex = (label: string) =>
      device.createTexture({
        label,
        size: [GROUND_SIZE, GROUND_SIZE],
        format: 'rgba16float',
        usage: GPUTextureUsage.STORAGE_BINDING | GPUTextureUsage.TEXTURE_BINDING,
      });
    // (A new texture reads as zeros: no shade until the first map is made.)
    this.mapTex = tex('ground-map');
    this.roughTex = tex('ground-rough');
    this.mapView = this.mapTex.createView();
    const roughView = this.roughTex.createView();
    this.placeBuf = device.createBuffer({ label: 'ground-place', size: 32, usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
    // (A map of some size before the first is laid: the shade divides by it.)
    device.queue.writeBuffer(this.placeBuf, 0, new Float32Array([0, 0, 1, 0]));
    const module = device.createShaderModule({ label: 'ground-ao', code: groundAoWgsl });
    const make = (entryPoint: string) => device.createComputePipelineAsync({ label: entryPoint, layout: 'auto', compute: { module, entryPoint } });
    this.whenReady = Promise.all([make('ground_gather'), make('ground_smooth')])
      .then(([gather, smooth]) => {
        this.pipes = {
          gather,
          smooth,
          gatherGroup: device.createBindGroup({
            layout: gather.getBindGroupLayout(0),
            entries: [
              { binding: 1, resource: this.mapView },
              { binding: 2, resource: roughView },
            ],
          }),
          smoothGroup: device.createBindGroup({
            layout: smooth.getBindGroupLayout(0),
            entries: [
              { binding: 1, resource: roughView },
              { binding: 2, resource: this.mapView },
            ],
          }),
        };
      })
      .catch((e) => console.warn('[ground shade]', e));
  }

  /** A delta may add motion without rebuilding the pass. Bind one record until playback needs the map. */
  stationaryHits(playback: boolean): GPUBuffer {
    const size = (playback ? GROUND_SIZE * GROUND_SIZE : 1) * 12;
    if (!this.hits || this.hits.size < size) {
      this.hits?.destroy();
      this.hits = this.device.createBuffer({ label: 'ground-hits', size, usage: GPUBufferUsage.STORAGE });
    }
    return this.hits;
  }

  forgetHits(): void {
    this.eye = null;
  }

  /** Hide any previous scene's floor map until the new scene's `ground_cast` bakes. */
  clear(): void {
    this.device.queue.writeBuffer(this.placeBuf, 0, new Float32Array([1e9, 1e9, 1, 1e9]));
  }

  /**
   * The map laid over a model of bounds `lo`..`hi` (mm): the model's footprint and, each way
   * beyond it, as far as its shade reaches (about its height, held between a quarter of the
   * footprint and all of it).
   */
  place(lo: readonly number[], hi: readonly number[], eye: readonly number[], radius: number): void {
    const side = 0.5 * Math.max(hi[0] - lo[0], hi[1] - lo[1], 1e-3);
    const tall = Math.max(hi[2] - lo[2], 0);
    const half = 1.05 * side + Math.min(Math.max(tall, 0.25 * side), side);
    // The walk uses eye-relative arithmetic and starts a radius-dependent distance off the floor.
    const reuse = this.eye?.every((x, i) => x === eye[i]) && this.radius === radius;
    this.eye = eye;
    this.radius = radius;
    this.device.queue.writeBuffer(this.placeBuf, 0, new Float32Array([0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1]), half, lo[2], reuse ? 1 : 0]));
  }

  /** The map made again: `cast` is the scene's `ground_cast`, bound. */
  bake(enc: GPUCommandEncoder, cast: { pipeline: GPUComputePipeline; group: GPUBindGroup | null }): void {
    if (!this.pipes || !cast.group) return;
    const groups = Math.ceil(GROUND_SIZE / 8);
    const pass = (label: string, pipeline: GPUComputePipeline, group: GPUBindGroup) => {
      const p = enc.beginComputePass({ label });
      p.setPipeline(pipeline);
      p.setBindGroup(0, group);
      p.dispatchWorkgroups(groups, groups, 1);
      p.end();
    };
    pass('ground-cast', cast.pipeline, cast.group);
    pass('ground-gather', this.pipes.gather, this.pipes.gatherGroup);
    pass('ground-smooth', this.pipes.smooth, this.pipes.smoothGroup);
  }

  destroy(): void {
    this.hits?.destroy();
    this.mapTex.destroy();
    this.roughTex.destroy();
    this.placeBuf.destroy();
  }
}
