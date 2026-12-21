// GPU-generated prefiltered HDR Studio Softbox IBL cubemap (rgba16float + 6 roughness mips).

import studioEnvWgsl from '../../src/lit/studio_env.wgsl?raw';

export interface StudioPreset {
  id: number;
  name: string;
  dark: boolean;
  sunAz: number;
  sunEl: number;
  sunE: number;
  exposure: number;
  skyDiffuse: [number, number, number];
  floorBase: [number, number, number];
}

export const STUDIO_PRESETS: StudioPreset[] = [
  {
    id: 0,
    name: 'Lightbox',
    dark: false,
    sunAz: -48,
    sunEl: 50,
    sunE: 3.7,
    exposure: 0.68,
    skyDiffuse: [1.95, 2.02, 2.12],
    floorBase: [0.72, 0.73, 0.75],
  },
  {
    id: 1,
    name: 'Dark Studio',
    dark: true,
    sunAz: -45,
    sunEl: 46,
    sunE: 3.5,
    exposure: 0.74,
    skyDiffuse: [0.62, 0.68, 0.80],
    floorBase: [0.011, 0.013, 0.018],
  },
  {
    id: 2,
    name: 'Workshop',
    dark: false,
    sunAz: -40,
    sunEl: 54,
    sunE: 3.5,
    exposure: 0.68,
    skyDiffuse: [2.02, 1.96, 1.85],
    floorBase: [0.52, 0.50, 0.47],
  },
];

// A cube face's side at mip 0: mips 128, 64, 32, 16, 8, 4, 2 (shade.wgsl `mirrored`'s `r * 6`).
const ENV_SIZE = 128;
const ENV_MIPS = 7;

export class StudioEnv {
  readonly texture: GPUTexture;
  readonly view: GPUTextureView;
  readonly sampler: GPUSampler;
  private pipeline: GPUComputePipeline;
  private uniformBuf: GPUBuffer;
  private paramStride: number;

  private constructor(device: GPUDevice, pipeline: GPUComputePipeline) {
    this.pipeline = pipeline;
    const align = Math.max(device.limits?.minUniformBufferOffsetAlignment ?? 256, 16);
    this.paramStride = Math.ceil(16 / align) * align;
    this.texture = device.createTexture({
      label: 'studio-hdr-ibl',
      size: [ENV_SIZE, ENV_SIZE, 6],
      mipLevelCount: ENV_MIPS,
      format: 'rgba16float',
      usage: GPUTextureUsage.STORAGE_BINDING | GPUTextureUsage.TEXTURE_BINDING,
    });
    this.view = this.texture.createView({ dimension: 'cube', arrayLayerCount: 6 });
    this.sampler = device.createSampler({
      label: 'studio-ibl-sampler',
      magFilter: 'linear',
      minFilter: 'linear',
      mipmapFilter: 'linear',
      addressModeU: 'clamp-to-edge',
      addressModeV: 'clamp-to-edge',
      addressModeW: 'clamp-to-edge',
    });
    this.uniformBuf = device.createBuffer({
      label: 'studio-env-params',
      size: this.paramStride * ENV_MIPS,
      usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST,
    });
  }

  static async create(device: GPUDevice, presetIndex = 0): Promise<StudioEnv> {
    const mod = device.createShaderModule({ label: 'studio-env', code: studioEnvWgsl });
    const pipeline = await device.createComputePipelineAsync({
      label: 'build-studio-env',
      layout: 'auto',
      compute: { module: mod, entryPoint: 'build_env' },
    });
    const env = new StudioEnv(device, pipeline);
    env.rebuild(device, presetIndex);
    return env;
  }

  rebuild(device: GPUDevice, presetIndex: number): void {
    const tmpF = new Float32Array(1);
    const tmpU = new Uint32Array(tmpF.buffer);
    const enc = device.createCommandEncoder({ label: 'rebuild-studio-env' });

    for (let mip = 0; mip < ENV_MIPS; mip++) {
      const w = Math.max(1, ENV_SIZE >> mip);
      const rough = mip / (ENV_MIPS - 1);
      tmpF[0] = rough;

      // (One buffer for every rebuild: a buffer a mip each time leaked six per preset switch.)
      const offset = mip * this.paramStride;
      device.queue.writeBuffer(this.uniformBuf, offset, new Uint32Array([w, w, presetIndex, tmpU[0]]));

      const mipView = this.texture.createView({ dimension: '2d-array', baseMipLevel: mip, mipLevelCount: 1, arrayLayerCount: 6 });
      const bg = device.createBindGroup({
        layout: this.pipeline.getBindGroupLayout(0),
        entries: [
          { binding: 0, resource: { buffer: this.uniformBuf, offset, size: 16 } },
          { binding: 1, resource: mipView },
        ],
      });
      const pass = enc.beginComputePass();
      pass.setPipeline(this.pipeline);
      pass.setBindGroup(0, bg);
      pass.dispatchWorkgroups(Math.ceil(w / 8), Math.ceil(w / 8), 6);
      pass.end();
    }
    device.queue.submit([enc.finish()]);
  }
}
