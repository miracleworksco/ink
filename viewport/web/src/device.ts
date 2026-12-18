// The WebGPU device a player draws with (`openDevice`), and what it can do (`probeFma`).

/** A high-performance adapter's device, within the W3C baseline of 8 storage buffers a stage, and `canvas`'s context on it. */
export async function openDevice(canvas: HTMLCanvasElement): Promise<{ device: GPUDevice; context: GPUCanvasContext; format: GPUTextureFormat }> {
  if (!navigator.gpu) {
    throw new Error('WebGPU is not available in this browser.');
  }
  const adapter = await navigator.gpu.requestAdapter({ powerPreference: 'high-performance' });
  if (!adapter) {
    throw new Error('No WebGPU adapter found.');
  }
  const maxBuf = Math.min(adapter.limits.maxBufferSize, 2 * 1024 * 1024 * 1024);
  const maxBind = Math.min(adapter.limits.maxStorageBufferBindingSize, 1024 * 1024 * 1024);
  const hasTimestamp = Boolean(adapter.features?.has('timestamp-query'));
  const requiredFeatures: GPUFeatureName[] = hasTimestamp ? ['timestamp-query'] : [];
  const device = await adapter.requestDevice({
    requiredFeatures,
    requiredLimits: {
      maxBufferSize: maxBuf,
      maxStorageBufferBindingSize: maxBind,
      maxStorageBuffersPerShaderStage: 8,
      maxComputeWorkgroupStorageSize: 16384,
    },
  });
  const context = canvas.getContext('webgpu');
  if (!context) {
    throw new Error('Failed to create WebGPU canvas context.');
  }
  const format = navigator.gpu.getPreferredCanvasFormat();
  context.configure({ device, format, alphaMode: 'opaque' });
  return { device, context, format };
}

/** Whether `fma` on `device` is truly fused (one rounding): the shaders take its `//F:` lines where it is, else `//D:`. */
export async function probeFma(device: GPUDevice): Promise<boolean> {
  const pairs = new Float32Array([
    1.0000001, 1.0000001,
    3.2517391, 2.6130875,
    16777215.0, 1.0000001,
    1e-3, 12345.678,
    -7.123456, 9.876543,
    4097.0, 4097.0,
    0.1, 0.1,
    123456.79, -0.0012345679,
  ]);
  const inBuf = device.createBuffer({ size: 64, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST });
  device.queue.writeBuffer(inBuf, 0, pairs);
  const outBuf = device.createBuffer({ size: 32, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC });
  const readBuf = device.createBuffer({ size: 32, usage: GPUBufferUsage.COPY_DST | GPUBufferUsage.MAP_READ });
  const code = `
    @group(0) @binding(0) var<storage, read> pairs: array<vec2f, 8>;
    @group(0) @binding(1) var<storage, read_write> lost: array<f32, 8>;
    @compute @workgroup_size(1) fn main() {
      for (var i = 0u; i < 8u; i++) {
        let a = pairs[i].x; let b = pairs[i].y;
        let p = bitcast<f32>(bitcast<u32>(a * b) ^ bitcast<u32>(lost[i]));
        lost[i] = fma(a, b, -p);
      }
    }
  `;
  const mod = device.createShaderModule({ label: 'fma-probe', code });
  const pipe = await device.createComputePipelineAsync({ layout: 'auto', compute: { module: mod, entryPoint: 'main' } });
  const bg = device.createBindGroup({
    layout: pipe.getBindGroupLayout(0),
    entries: [
      { binding: 0, resource: { buffer: inBuf } },
      { binding: 1, resource: { buffer: outBuf } },
    ],
  });
  const enc = device.createCommandEncoder();
  const pass = enc.beginComputePass();
  pass.setPipeline(pipe);
  pass.setBindGroup(0, bg);
  pass.dispatchWorkgroups(1, 1, 1);
  pass.end();
  enc.copyBufferToBuffer(outBuf, 0, readBuf, 0, 32);
  device.queue.submit([enc.finish()]);
  await readBuf.mapAsync(GPUMapMode.READ);
  const res = new Float32Array(readBuf.getMappedRange().slice(0));
  readBuf.unmap();
  inBuf.destroy();
  outBuf.destroy();
  readBuf.destroy();
  for (let i = 0; i < 8; i++) {
    const a = pairs[2 * i];
    const b = pairs[2 * i + 1];
    const exact = Math.fround(a * b - Math.fround(a * b));
    if (res[i] !== exact) return false;
  }
  return true;
}
