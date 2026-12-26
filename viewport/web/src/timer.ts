// GPU time from `timestamp-query`: each moving frame's (a 2-slot ring read back without a stall,
// what `adaptMovingScale` fits the moving scale by, and its clear walls' part of it) and, when profiling, each pass's.

/** A timestamp pair's milliseconds, or null where the GPU gave none worth taking. */
function pairMs(raw: BigUint64Array, at = 0): number | null {
  if (raw.length < at + 2 || raw[at + 1] <= raw[at]) return null;
  const ms = Number(raw[at + 1] - raw[at]) / 1e6;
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
      this.frameQuerySet = device.createQuerySet({ label: 'frame-ts', type: 'timestamp', count: 8 });
      this.frameResolveBuf = device.createBuffer({
        label: 'frame-ts-resolve',
        size: 512,
        usage: GPUBufferUsage.QUERY_RESOLVE | GPUBufferUsage.COPY_SRC,
      });
      this.frameReadBufs = [
        device.createBuffer({ label: 'frame-ts-read-0', size: 32, usage: GPUBufferUsage.MAP_READ | GPUBufferUsage.COPY_DST }),
        device.createBuffer({ label: 'frame-ts-read-1', size: 32, usage: GPUBufferUsage.MAP_READ | GPUBufferUsage.COPY_DST }),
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
    return { querySet: this.frameQuerySet!, beginningOfPassWriteIndex: slot * 4 };
  }

  /** Its clear walls' pass, within that (`FrameEncoder.timeSheets`). */
  sheetsSpan(slot: number): GPUComputePassTimestampWrites {
    return { querySet: this.frameQuerySet!, beginningOfPassWriteIndex: slot * 4 + 2, endOfPassWriteIndex: slot * 4 + 3 };
  }

  frameEnd(slot: number): GPURenderPassTimestampWrites {
    return { querySet: this.frameQuerySet!, endOfPassWriteIndex: slot * 4 + 1 };
  }

  /** `slot`'s spans copied for reading (`readFrameMs`): the frame's, and where `sheets` its clear walls'. */
  resolveFrame(enc: GPUCommandEncoder, slot: number, sheets: boolean): void {
    const resolveOff = slot * 256;
    enc.resolveQuerySet(this.frameQuerySet!, slot * 4, sheets ? 4 : 2, this.frameResolveBuf!, resolveOff);
    enc.copyBufferToBuffer(this.frameResolveBuf!, resolveOff, this.frameReadBufs![slot], 0, sheets ? 32 : 16);
  }

  /** `slot`'s frame's GPU milliseconds once the GPU is done, and its clear walls' of them (`sheets`), without blocking a submit. */
  readFrameMs(slot: number, sheets: boolean): Promise<[number | null, number | null]> {
    const bufs = this.frameReadBufs;
    const none: [null, null] = [null, null];
    if (!bufs) return Promise.resolve(none);
    const bytes = sheets ? 32 : 16;
    const buf = bufs[slot];
    this.frameBusy[slot] = true;
    return Promise.resolve(buf.mapAsync(GPUMapMode.READ, 0, bytes))
      .then(() => {
        const raw = new BigUint64Array(buf.getMappedRange(0, bytes).slice(0));
        buf.unmap();
        return [pairMs(raw), pairMs(raw, 2)] as [number | null, number | null];
      })
      .catch(() => none)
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
