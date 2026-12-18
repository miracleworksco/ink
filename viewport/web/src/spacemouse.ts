// 3Dconnexion SpaceMouse support for both Linux and macOS browsers.
// - WebHID (navigator.hid): works on macOS and Linux (125-250 Hz, 6 axes + buttons).
// - Gamepad API (navigator.getGamepads): automatic zero-click fallback on Linux.
// Mirrors viewport/src/viewer/{spacemouse.rs, nav.rs, view.rs}.

export type SpaceMouseAction =
  | { kind: 'fit' }
  | { kind: 'view'; yaw: number; pitch: number }
  | { kind: 'lockRotation' };

export const VIEW_PRESETS = {
  iso: [-55, 30],
  front: [-90, 0],
  back: [90, 0],
  left: [180, 0],
  right: [0, 0],
  top: [-90, 88.8],
  bottom: [-90, -88.8],
} as const satisfies Record<string, readonly [number, number]>;

export type ViewPresetName = keyof typeof VIEW_PRESETS;

// 1-based 3Dconnexion button codes matching viewport/src/viewer/view.rs `button()`.
export function mapSpaceMouseButton(code: number): SpaceMouseAction | null {
  switch (code) {
    case 2: return { kind: 'fit' };
    case 3: return { kind: 'view', yaw: VIEW_PRESETS.top[0], pitch: VIEW_PRESETS.top[1] };
    case 4: return { kind: 'view', yaw: VIEW_PRESETS.left[0], pitch: VIEW_PRESETS.left[1] };
    case 5: return { kind: 'view', yaw: VIEW_PRESETS.right[0], pitch: VIEW_PRESETS.right[1] };
    case 6: return { kind: 'view', yaw: VIEW_PRESETS.front[0], pitch: VIEW_PRESETS.front[1] };
    case 7: return { kind: 'view', yaw: VIEW_PRESETS.bottom[0], pitch: VIEW_PRESETS.bottom[1] };
    case 8: return { kind: 'view', yaw: VIEW_PRESETS.back[0], pitch: VIEW_PRESETS.back[1] };
    case 11:
    case 12: return { kind: 'view', yaw: VIEW_PRESETS.iso[0], pitch: VIEW_PRESETS.iso[1] };
    case 27: return { kind: 'lockRotation' };
    default: return null;
  }
}

// Exact response curve from viewport/src/viewer/nav.rs `CAP`.
export const CAP = {
  slide: 5.0,
  zoom: 4.0,
  turn: 7.0,
  power: 1.5,
  dead: 0.05,
  maxDt: 0.05,
} as const;

export function capSpeeds(axes: readonly number[], rotate: boolean): [number, number, number, number, number, number] {
  const on = [true, true, true, rotate, false, rotate];
  const out: [number, number, number, number, number, number] = [0, 0, 0, 0, 0, 0];
  for (let k = 0; k < 6; k++) {
    if (!on[k]) continue;
    const v = axes[k] ?? 0;
    const mag = Math.min(1, Math.max(0, (Math.abs(v) - CAP.dead) / (1 - CAP.dead)));
    out[k] = mag > 0 ? Math.pow(mag, CAP.power) * Math.sign(v) : 0;
  }
  return out;
}

const HID_FILTERS = [
  { vendorId: 0x256f }, // 3Dconnexion (Compact, Wireless, Pro, Pro Wireless, Enterprise, Universal Receiver)
  { vendorId: 0x046d }, // Logitech / older 3Dconnexion (SpaceNavigator, SpaceExplorer, SpacePilot Pro)
];

const GAMEPAD_RE = /3dconnexion|spacemouse|spacenavigator|spacepilot|spaceexplorer/i;

// Minimal WebHID types (avoids adding an extra @types package).
interface HidInputReportEvent extends Event {
  readonly reportId: number;
  readonly data: DataView;
}
interface HidDeviceLike {
  readonly opened: boolean;
  readonly vendorId: number;
  readonly productName: string;
  open(): Promise<void>;
  close(): Promise<void>;
  addEventListener(type: 'inputreport', fn: (ev: HidInputReportEvent) => void): void;
  removeEventListener(type: 'inputreport', fn: (ev: HidInputReportEvent) => void): void;
}
interface HidNavigatorLike {
  getDevices(): Promise<HidDeviceLike[]>;
  requestDevice(opts: { filters: { vendorId: number }[] }): Promise<HidDeviceLike[]>;
  addEventListener?(type: 'disconnect', fn: (ev: { device: HidDeviceLike }) => void): void;
  removeEventListener?(type: 'disconnect', fn: (ev: { device: HidDeviceLike }) => void): void;
}

function getHid(): HidNavigatorLike | null {
  const nav = typeof navigator !== 'undefined' ? (navigator as unknown as { hid?: HidNavigatorLike }) : null;
  return nav?.hid ?? null;
}

export class SpaceMouse {
  private hidDevices = new Map<HidDeviceLike, (ev: HidInputReportEvent) => void>();
  private hidAxes: [number, number, number, number, number, number] = [0, 0, 0, 0, 0, 0];
  private hidButtonsPrev = 0;
  private gpButtonsPrev: boolean[] = [];
  private queuedActions: SpaceMouseAction[] = [];
  private onDisconnect: ((ev: { device: HidDeviceLike }) => void) | null = null;
  private onWake: (() => void) | null;

  constructor(onWake?: () => void) {
    this.onWake = onWake ?? null;
    this.autoReconnectHid();
  }

  /** Whether WebHID is available in this browser (Chrome/Edge/Arc/Brave on Linux & macOS). */
  static get hidSupported(): boolean {
    return getHid() !== null;
  }

  /** Whether a WebHID SpaceMouse is currently open. */
  get connected(): boolean {
    return this.hidDevices.size > 0;
  }

  /** Prompt the user (one-time browser picker) to pair a 3Dconnexion SpaceMouse via WebHID. */
  async connect(): Promise<boolean> {
    const hid = getHid();
    if (!hid) return false;
    try {
      const picked = await hid.requestDevice({ filters: HID_FILTERS });
      let ok = false;
      for (const dev of picked) {
        if (await this.attachHid(dev)) ok = true;
      }
      return ok;
    } catch {
      return false;
    }
  }

  private async autoReconnectHid(): Promise<void> {
    const hid = getHid();
    if (!hid) return;
    try {
      const existing = await hid.getDevices();
      for (const dev of existing) {
        if (dev.vendorId === 0x256f || dev.vendorId === 0x046d) {
          await this.attachHid(dev);
        }
      }
      this.onDisconnect = (ev) => {
        const handler = this.hidDevices.get(ev.device);
        if (handler) {
          ev.device.removeEventListener('inputreport', handler);
          this.hidDevices.delete(ev.device);
          this.hidAxes = [0, 0, 0, 0, 0, 0];
          this.hidButtonsPrev = 0;
        }
      };
      hid.addEventListener?.('disconnect', this.onDisconnect);
    } catch {
      // Ignore if HID access is restricted by iframe policy
    }
  }

  private async attachHid(dev: HidDeviceLike): Promise<boolean> {
    if (this.hidDevices.has(dev)) return true;
    try {
      if (!dev.opened) await dev.open();
    } catch {
      return false;
    }
    const handler = (ev: HidInputReportEvent) => this.handleHidReport(ev.reportId, ev.data);
    dev.addEventListener('inputreport', handler);
    this.hidDevices.set(dev, handler);
    return true;
  }

  private handleHidReport(reportId: number, data: DataView): void {
    const scale = 1 / 350;
    const clamp = (v: number) => Math.max(-1, Math.min(1, v));

    if (reportId === 1) {
      if (data.byteLength >= 12) {
        // Combined 6-DOF report (Wireless / Pro Wireless / Universal Receiver)
        this.hidAxes[0] = clamp(data.getInt16(0, true) * scale);
        this.hidAxes[1] = clamp(data.getInt16(2, true) * scale);
        this.hidAxes[2] = clamp(data.getInt16(4, true) * scale);
        this.hidAxes[3] = clamp(data.getInt16(6, true) * scale);
        this.hidAxes[4] = clamp(data.getInt16(8, true) * scale);
        this.hidAxes[5] = clamp(data.getInt16(10, true) * scale);
      } else if (data.byteLength >= 6) {
        // Split translation report (Wired SpaceNavigator / Compact / Pro)
        this.hidAxes[0] = clamp(data.getInt16(0, true) * scale);
        this.hidAxes[1] = clamp(data.getInt16(2, true) * scale);
        this.hidAxes[2] = clamp(data.getInt16(4, true) * scale);
      }
      this.onWake?.();
    } else if (reportId === 2 && data.byteLength >= 6) {
      // Split rotation report (Wired SpaceNavigator / Compact / Pro)
      this.hidAxes[3] = clamp(data.getInt16(0, true) * scale);
      this.hidAxes[4] = clamp(data.getInt16(2, true) * scale);
      this.hidAxes[5] = clamp(data.getInt16(4, true) * scale);
      this.onWake?.();
    } else if (reportId === 3 && data.byteLength >= 1) {
      // Button bitmask (little-endian)
      let mask = 0;
      const bytes = Math.min(data.byteLength, 4);
      for (let i = 0; i < bytes; i++) {
        mask |= data.getUint8(i) << (i * 8);
      }
      const rising = mask & ~this.hidButtonsPrev;
      this.hidButtonsPrev = mask;
      if (rising !== 0) {
        for (let bit = 0; bit < 32; bit++) {
          if ((rising & (1 << bit)) !== 0) {
            const act = mapSpaceMouseButton(bit + 1);
            if (act) this.queuedActions.push(act);
          }
        }
        this.onWake?.();
      }
    }
  }

  /** Poll current 6-DOF axes and drain any button actions pressed since last frame. */
  poll(): { axes: [number, number, number, number, number, number]; actions: SpaceMouseAction[] } {
    const actions = this.queuedActions.length > 0 ? this.queuedActions.splice(0) : [];

    // Prefer WebHID when a SpaceMouse is connected via HID (works on both macOS and Linux)
    if (this.hidDevices.size > 0) {
      return { axes: [...this.hidAxes] as [number, number, number, number, number, number], actions };
    }

    // Automatic zero-click Gamepad API fallback (works out of the box on Linux Chrome/Firefox)
    const gps = typeof navigator !== 'undefined' && navigator.getGamepads ? navigator.getGamepads() : [];
    for (const gp of gps) {
      if (!gp || !gp.connected || gp.axes.length < 6 || !GAMEPAD_RE.test(gp.id)) continue;
      const axes: [number, number, number, number, number, number] = [
        gp.axes[0] ?? 0,
        gp.axes[1] ?? 0,
        gp.axes[2] ?? 0,
        gp.axes[3] ?? 0,
        gp.axes[4] ?? 0,
        gp.axes[5] ?? 0,
      ];
      for (let i = 0; i < gp.buttons.length; i++) {
        const down = gp.buttons[i]?.pressed ?? false;
        const was = this.gpButtonsPrev[i] ?? false;
        this.gpButtonsPrev[i] = down;
        if (down && !was) {
          // Common button 0/1 on SpaceMouse Compact/Wireless = Menu/Fit; larger models follow HID codes
          const act = mapSpaceMouseButton(i + 1);
          if (act) actions.push(act);
        }
      }
      return { axes, actions };
    }

    return { axes: [0, 0, 0, 0, 0, 0], actions };
  }

  destroy(): void {
    const hid = getHid();
    if (hid && this.onDisconnect) {
      hid.removeEventListener?.('disconnect', this.onDisconnect);
      this.onDisconnect = null;
    }
    for (const [dev, handler] of this.hidDevices) {
      dev.removeEventListener('inputreport', handler);
      dev.close().catch(() => {});
    }
    this.hidDevices.clear();
  }
}
