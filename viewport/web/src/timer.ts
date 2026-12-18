// GPU time from `timestamp-query`: each moving frame's (a 2-slot ring read back without a stall,
// what `adaptMovingScale` fits the moving scale by) and, when profiling, each pass's.

/** A timestamp pair's milliseconds, or null where the GPU gave none worth taking. */
function pairMs(raw: BigUint64Array): number | null {
  if (raw.length < 2 || raw[1] <= raw[0]) return null;
  const ms = Number(raw[1] - raw[0]) / 1e6;
  return Number.isFinite(ms) && ms >= 0.05 && ms < 5000 ? ms : null;
}

export class GpuTimer {
  frameQuerySet: GPUQuerySet | null = null;
  frameResolveBuf: GPUBuffer | null = null;
  frameReadBufs: [GPUBuffer, GPUBuffer] | null = null;
  private frameBusy: [boolean, boolean] = [false, false];
  private frameSlot = 0;
  /** Profiling (`profilePasses`): each pass its own, timed (none fused), its label in `slots`. */
  profiling = false;
  private profileBusy = false;
  private slots: string[] = [];
  private querySet: GPUQuerySet | null = null;
  private resolveBuf: GPUBuffer | null = null;
  private readBuf: GPUBuffer | null = null;

  constructor(private device: GPUDevice) {
    if (device.features?.has('timestamp-query') === true) {
      this.frameQuerySet = device.createQuerySet({ label: 'frame-ts', type: 'timestamp', count: 4 });
      this.frameResolveBuf = device.createBuffer({
        label: 'frame-ts-resolve',
        size: 512,
        usage: GPUBufferUsage.QUERY_RESOLVE | GPUBufferUsage.COPY_SRC,
      });
      this.frameReadBufs = [
        device.createBuffer({ label: 'frame-ts-read-0', size: 16, usage: GPUBufferUsage.MAP_READ | GPUBufferUsage.COPY_DST }),
        device.createBuffer({ label: 'frame-ts-read-1', size: 16, usage: GPUBufferUsage.MAP_READ | GPUBufferUsage.COPY_DST }),
      ];
    }
  }

  /** The ring's slot a frame is timed in, the ring moved on; -1 where the frames cannot be timed or the slot is still read. */
  takeFrameSlot(): number {
    if (!this.frameQuerySet || !this.frameReadBufs) return -1;
    const slot = this.frameSlot;
    if (this.frameBusy[slot]) return -1;
    this.frameSlot = 1 - slot;
    return slot;
  }

  /** A frame's span in `slot`: from the start of its compute pass to the end of its blit. */
  frameBegin(slot: number): GPUComputePassTimestampWrites {
    return { querySet: this.frameQuerySet!, beginningOfPassWriteIndex: slot * 2 };
  }

  frameEnd(slot: number): GPURenderPassTimestampWrites {
    return { querySet: this.frameQuerySet!, endOfPassWriteIndex: slot * 2 + 1 };
  }

  /** `slot`'s pair copied for reading (`readFrameMs`). */
  resolveFrame(enc: GPUCommandEncoder, slot: number): void {
    const resolveOff = slot * 256;
    enc.resolveQuerySet(this.frameQuerySet!, slot * 2, 2, this.frameResolveBuf!, resolveOff);
    enc.copyBufferToBuffer(this.frameResolveBuf!, resolveOff, this.frameReadBufs![slot], 0, 16);
  }

  /** `slot`'s frame's GPU milliseconds once the GPU is done, without blocking a submit. */
  readFrameMs(slot: number): Promise<number | null> {
    const bufs = this.frameReadBufs;
    if (!bufs) return Promise.resolve(null);
    const buf = bufs[slot];
    this.frameBusy[slot] = true;
    return Promise.resolve(buf.mapAsync(GPUMapMode.READ, 0, 16))
      .then(() => {
        const raw = new BigUint64Array(buf.getMappedRange(0, 16).slice(0));
        buf.unmap();
        return pairMs(raw);
      })
      .catch(() => null)
      .finally(() => {
        this.frameBusy[slot] = false;
      });
  }

  /** A compute pass of its own (`label`), timed while profiling (up to 32 passes). */
  passDesc(label: string): GPUComputePassDescriptor {
    if (!this.profiling || !this.querySet || this.slots.length >= 32) {
      return { label };
    }
    const idx = this.slots.length;
    this.slots.push(label);
    return {
      label,
      timestampWrites: {
        querySet: this.querySet,
        beginningOfPassWriteIndex: idx * 2,
        endOfPassWriteIndex: idx * 2 + 1,
      },
    };
  }

  /**
   * Each pass `draw` encodes timed, after `settle` (the frames already on the GPU done, none of
   * them timed): its GPU milliseconds by label, and their total (none without `timestamp-query`).
   */
  async profile(settle: () => Promise<void>, draw: () => Promise<void>): Promise<Record<string, number>> {
    if (this.profileBusy || !this.device.features?.has('timestamp-query')) return {};
    // Keep exclusive use of the query slots and readback through mapAsync.
    this.profileBusy = true;
    try {
      return await this.measure(settle, draw);
    } finally {
      this.profileBusy = false;
    }
  }

  private async measure(settle: () => Promise<void>, draw: () => Promise<void>): Promise<Record<string, number>> {
    if (!this.querySet) {
      this.querySet = this.device.createQuerySet({ type: 'timestamp', count: 64 });
      this.resolveBuf = this.device.createBuffer({
        label: 'ts-resolve',
        size: 64 * 8,
        usage: GPUBufferUsage.QUERY_RESOLVE | GPUBufferUsage.COPY_SRC,
      });
      this.readBuf = this.device.createBuffer({
        label: 'ts-read',
        size: 64 * 8,
        usage: GPUBufferUsage.MAP_READ | GPUBufferUsage.COPY_DST,
      });
    }
    await settle();
    this.slots = [];
    this.profiling = true;
    try {
      await draw();
    } finally {
      this.profiling = false;
    }
    const n = this.slots.length;
    if (n === 0) return {};
    const enc = this.device.createCommandEncoder({ label: 'ts-resolve' });
    enc.resolveQuerySet(this.querySet, 0, n * 2, this.resolveBuf!, 0);
    enc.copyBufferToBuffer(this.resolveBuf!, 0, this.readBuf!, 0, n * 16);
    this.device.queue.submit([enc.finish()]);
    await this.readBuf!.mapAsync(GPUMapMode.READ, 0, n * 16);
    const raw = new BigUint64Array(this.readBuf!.getMappedRange(0, n * 16).slice(0));
    this.readBuf!.unmap();
    const out: Record<string, number> = {};
    let total = 0;
    for (let i = 0; i < n; i++) {
      const ns = Number(raw[i * 2 + 1] - raw[i * 2]);
      const ms = Math.max(0, ns / 1e6);
      const name = this.slots[i];
      out[name] = +((out[name] ?? 0) + ms).toFixed(3);
      total += ms;
    }
    out.totalGpuMs = +total.toFixed(3);
    return out;
  }

  destroy(): void {
    this.querySet?.destroy();
    this.resolveBuf?.destroy();
    this.readBuf?.destroy();
    this.frameQuerySet?.destroy();
    this.frameResolveBuf?.destroy();
    this.frameReadBufs?.[0].destroy();
    this.frameReadBufs?.[1].destroy();
  }
}
