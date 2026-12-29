// 3Dconnexion SpaceMouse support for desktop (native bridge), WebHID, and Gamepad fallback.
// - Native desktop bridge (Electron -> ink-engine --spacemouse-bridge): focus-gated EVIOCGRAB on
//   Linux and IOKit device seize on macOS, suppressing OS cursor movement and muting browser inputs.
// - WebHID (navigator.hid): zero-click in Electron via session HID handlers, or manual Shift+M in browsers.
// - Gamepad API (navigator.getGamepads): automatic fallback in browsers when neither native nor WebHID is active.
// Mirrors viewport/src/viewer/{spacemouse/, nav.rs, view.rs}.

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

export const VENDOR_3DCONNEXION = 0x256f;
export const VENDOR_LOGITECH = 0x046d;

// 3Dconnexion 2D CadMouse product IDs that must never be treated as a 6-DOF SpaceMouse.
const CADMOUSE_PRODUCT_IDS = new Set([
  0xc650, 0xc651, 0xc654, 0xc656, 0xc657, 0xc65a, 0xc664, 0xc665, 0xc669,
]);

// Legacy Logitech-branded 3Dconnexion SpaceMouse product IDs (excludes regular Logitech 2D mice).
const LOGITECH_3DCONNEXION_PRODUCT_IDS = new Set([
  0xc603, 0xc605, 0xc606, 0xc621, 0xc623, 0xc625, 0xc626, 0xc627, 0xc628, 0xc629, 0xc62b, 0xc640,
]);

const SPACEMOUSE_NAME_RE = /3dconnexion|spacemouse|spacenavigator|spacepilot|spaceexplorer|spacetraveler/i;
const CADMOUSE_NAME_RE = /cadmouse/i;

export interface HidDeviceDescriptor {
  readonly vendorId: number;
  readonly productId?: number;
  readonly productName?: string;
  /** Electron's label for the device (WebHID calls it `productName`); wins when both are set. */
  readonly name?: string;
  readonly collections?: readonly { readonly usagePage?: number; readonly usage?: number }[];
}

/**
 * Whether a HID device is a 3Dconnexion 6-DOF SpaceMouse (never a 2D CadMouse or regular Logitech
 * mouse). The one table for the browser and the desktop app's zero-click WebHID grant; the native
 * reader's copy is `viewport/src/viewer/spacemouse/mod.rs`, held equal by `test/spacemouse.test.ts`.
 */
export function isSpaceMouseHidDevice(device: HidDeviceDescriptor): boolean {
  const label = device.name ?? device.productName;
  if (label && CADMOUSE_NAME_RE.test(label)) return false;
  const vendorOk =
    device.vendorId === VENDOR_3DCONNEXION
      ? device.productId === undefined || !CADMOUSE_PRODUCT_IDS.has(device.productId)
      : device.vendorId === VENDOR_LOGITECH &&
        ((device.productId !== undefined && LOGITECH_3DCONNEXION_PRODUCT_IDS.has(device.productId)) ||
          Boolean(label && SPACEMOUSE_NAME_RE.test(label)));
  if (!vendorOk) return false;
  // When HID collections are exposed (WebHID / Chromium), verify Multi-Axis Controller (0x01 / 0x08).
  if (device.collections && device.collections.length > 0) {
    return device.collections.some((c) => c.usagePage === 0x01 && c.usage === 0x08);
  }
  return true;
}

const HID_FILTERS = [
  { vendorId: VENDOR_3DCONNEXION, usagePage: 0x01, usage: 0x08 },
  { vendorId: VENDOR_LOGITECH, usagePage: 0x01, usage: 0x08 },
];

// Minimal WebHID types (avoids adding an extra @types package).
interface HidInputReportEvent extends Event {
  readonly reportId: number;
  readonly data: DataView;
}
interface HidDeviceLike extends HidDeviceDescriptor {
  readonly opened: boolean;
  readonly vendorId: number;
  readonly productId?: number;
  readonly productName: string;
  open(): Promise<void>;
  close(): Promise<void>;
  addEventListener(type: 'inputreport', fn: (ev: HidInputReportEvent) => void): void;
  removeEventListener(type: 'inputreport', fn: (ev: HidInputReportEvent) => void): void;
}
interface HidNavigatorLike {
  getDevices(): Promise<HidDeviceLike[]>;
  requestDevice(opts: { filters: { vendorId: number; usagePage?: number; usage?: number }[] }): Promise<HidDeviceLike[]>;
  addEventListener?(type: 'connect' | 'disconnect', fn: (ev: { device: HidDeviceLike }) => void): void;
  removeEventListener?(type: 'connect' | 'disconnect', fn: (ev: { device: HidDeviceLike }) => void): void;
}

function getHid(): HidNavigatorLike | null {
  const nav = typeof navigator !== 'undefined' ? (navigator as unknown as { hid?: HidNavigatorLike }) : null;
  return nav?.hid ?? null;
}

function clampAxis(v: number): number {
  if (!Number.isFinite(v)) return 0;
  return Math.max(-1, Math.min(1, v));
}

export class SpaceMouse {
  private hidDevices = new Map<HidDeviceLike, (ev: HidInputReportEvent) => void>();
  private hidAxes: [number, number, number, number, number, number] = [0, 0, 0, 0, 0, 0];
  private hidButtonsPrev = 0;
  private externalActive = false;
  private externalAxes: [number, number, number, number, number, number] = [0, 0, 0, 0, 0, 0];
  private gpButtonsPrev: boolean[] = [];
  private queuedActions: SpaceMouseAction[] = [];
  private onConnect: ((ev: { device: HidDeviceLike }) => void) | null = null;
  private onDisconnect: ((ev: { device: HidDeviceLike }) => void) | null = null;
  private onWake: (() => void) | null;
  /** Destroyed: a device or listener an await brings back after it is let go, not taken. */
  private destroyed = false;
  // Blur zeroes only browser-sourced axes. Native focus gating belongs to the desktop main process,
  // which counts the app's pop-out windows as focused (this realm's window blurs when one takes
  // focus) and sends neutral axes itself on real app blur. Native ownership is never dropped here.
  private readonly handleWindowBlur = () => {
    this.hidAxes = [0, 0, 0, 0, 0, 0];
  };
  private readonly handleVisibilityChange = () => {
    if (typeof document !== 'undefined' && document.hidden) {
      this.zeroAllAxes();
    }
  };

  constructor(onWake?: () => void) {
    this.onWake = onWake ?? null;
    if (typeof window !== 'undefined') {
      window.addEventListener('blur', this.handleWindowBlur);
    }
    if (typeof document !== 'undefined') {
      document.addEventListener('visibilitychange', this.handleVisibilityChange);
    }
    void this.autoReconnectHid();
  }

  /** Whether WebHID is available in this browser (Chrome/Edge/Arc/Brave/Electron). */
  static get hidSupported(): boolean {
    return getHid() !== null;
  }

  /** Whether a SpaceMouse is currently connected via either the native desktop bridge or WebHID. */
  get connected(): boolean {
    return this.externalActive || this.hidDevices.size > 0;
  }

  /** Whether the native desktop bridge is currently active (muting WebHID & Gamepad polling). */
  get nativeActive(): boolean {
    return this.externalActive;
  }

  /**
   * Enable or disable the authoritative native desktop bridge source.
   * When active, WebHID and Gamepad API inputs are ignored so motion is never double-applied.
   * The desktop host keeps this on across window blur while its native helper lives, so a
   * backgrounded window never falls back to browser HID input.
   */
  setExternalActive(active: boolean): void {
    if (this.externalActive === active) return;
    this.externalActive = active;
    if (active) {
      this.hidAxes = [0, 0, 0, 0, 0, 0];
      this.hidButtonsPrev = 0;
      this.gpButtonsPrev.length = 0;
    } else {
      this.externalAxes = [0, 0, 0, 0, 0, 0];
    }
    this.onWake?.();
  }

  /** Inject a 6-DOF frame and 1-based button presses from the native desktop SpaceMouse bridge. */
  pushExternalInput(axes: readonly number[], buttonCodes: readonly number[] = []): void {
    this.externalActive = true;
    for (let i = 0; i < 6; i++) {
      this.externalAxes[i] = clampAxis(axes[i] ?? 0);
    }
    for (const code of buttonCodes) {
      const act = mapSpaceMouseButton(code);
      if (act) this.queuedActions.push(act);
    }
    this.onWake?.();
  }

  /** Zero held axes immediately (e.g. on window blur or tab hide so a held cap never drifts). */
  zeroAllAxes(): void {
    this.hidAxes = [0, 0, 0, 0, 0, 0];
    this.externalAxes = [0, 0, 0, 0, 0, 0];
  }

  /** Prompt the user (one-time browser picker) to pair a 3Dconnexion SpaceMouse via WebHID. */
  async connect(): Promise<boolean> {
    if (this.externalActive) return true;
    const hid = getHid();
    if (!hid) return false;
    try {
      const picked = await hid.requestDevice({ filters: HID_FILTERS });
      let ok = false;
      for (const dev of picked) {
        if (isSpaceMouseHidDevice(dev) && (await this.attachHid(dev))) ok = true;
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
      if (this.destroyed) return;
      for (const dev of existing) {
        if (isSpaceMouseHidDevice(dev)) {
          await this.attachHid(dev);
        }
      }
      this.onConnect = (ev) => {
        if (isSpaceMouseHidDevice(ev.device)) {
          void this.attachHid(ev.device);
        }
      };
      this.onDisconnect = (ev) => {
        const handler = this.hidDevices.get(ev.device);
        if (handler) {
          ev.device.removeEventListener('inputreport', handler);
          this.hidDevices.delete(ev.device);
          if (this.hidDevices.size === 0) {
            this.hidAxes = [0, 0, 0, 0, 0, 0];
            this.hidButtonsPrev = 0;
            this.onWake?.();
          }
        }
      };
      if (this.destroyed) return;
      hid.addEventListener?.('connect', this.onConnect);
      hid.addEventListener?.('disconnect', this.onDisconnect);
    } catch {
      // Ignore if HID access is restricted by iframe policy
    }
  }

  private async attachHid(dev: HidDeviceLike): Promise<boolean> {
    if (this.hidDevices.has(dev)) return true;
    if (this.destroyed) return false;
    try {
      if (!dev.opened) await dev.open();
    } catch {
      return false;
    }
    if (this.destroyed) {
      dev.close().catch(() => {});
      return false;
    }
    if (this.hidDevices.has(dev)) return true;
    const handler = (ev: HidInputReportEvent) => this.handleHidReport(ev.reportId, ev.data);
    dev.addEventListener('inputreport', handler);
    this.hidDevices.set(dev, handler);
    return true;
  }

  private handleHidReport(reportId: number, data: DataView): void {
    // When native desktop bridge is active, ignore browser WebHID reports to prevent double-input.
    if (this.externalActive) return;
    const scale = 1 / 350;

    if (reportId === 1) {
      if (data.byteLength >= 12) {
        // Combined 6-DOF report (Wireless / Pro Wireless / Universal Receiver)
        this.hidAxes[0] = clampAxis(data.getInt16(0, true) * scale);
        this.hidAxes[1] = clampAxis(data.getInt16(2, true) * scale);
        this.hidAxes[2] = clampAxis(data.getInt16(4, true) * scale);
        this.hidAxes[3] = clampAxis(data.getInt16(6, true) * scale);
        this.hidAxes[4] = clampAxis(data.getInt16(8, true) * scale);
        this.hidAxes[5] = clampAxis(data.getInt16(10, true) * scale);
      } else if (data.byteLength >= 6) {
        // Split translation report (Wired SpaceNavigator / Compact / Pro)
        this.hidAxes[0] = clampAxis(data.getInt16(0, true) * scale);
        this.hidAxes[1] = clampAxis(data.getInt16(2, true) * scale);
        this.hidAxes[2] = clampAxis(data.getInt16(4, true) * scale);
      }
      this.onWake?.();
    } else if (reportId === 2 && data.byteLength >= 6) {
      // Split rotation report (Wired SpaceNavigator / Compact / Pro)
      this.hidAxes[3] = clampAxis(data.getInt16(0, true) * scale);
      this.hidAxes[4] = clampAxis(data.getInt16(2, true) * scale);
      this.hidAxes[5] = clampAxis(data.getInt16(4, true) * scale);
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
  poll(): { axes: [number, number, number, number, number, number]; actions: SpaceMouseAction[]; gamepad?: true } {
    const actions = this.queuedActions.length > 0 ? this.queuedActions.splice(0) : [];

    // Prefer the authoritative native desktop bridge whenever active (zero double-application).
    if (this.externalActive) {
      return { axes: [...this.externalAxes] as [number, number, number, number, number, number], actions };
    }

    // Prefer WebHID when a SpaceMouse is connected via HID (works on macOS, Linux, and Windows).
    if (this.hidDevices.size > 0) {
      return { axes: [...this.hidAxes] as [number, number, number, number, number, number], actions };
    }

    // Automatic zero-click Gamepad API fallback (Linux browsers without WebHID permission).
    const gps = typeof navigator !== 'undefined' && navigator.getGamepads ? navigator.getGamepads() : [];
    for (const gp of gps) {
      if (!gp || !gp.connected || gp.axes.length < 6 || !SPACEMOUSE_NAME_RE.test(gp.id) || CADMOUSE_NAME_RE.test(gp.id)) continue;
      const axes: [number, number, number, number, number, number] = [
        clampAxis(gp.axes[0] ?? 0),
        clampAxis(gp.axes[1] ?? 0),
        clampAxis(gp.axes[2] ?? 0),
        clampAxis(gp.axes[3] ?? 0),
        clampAxis(gp.axes[4] ?? 0),
        clampAxis(gp.axes[5] ?? 0),
      ];
      for (let i = 0; i < gp.buttons.length; i++) {
        const down = gp.buttons[i]?.pressed ?? false;
        const was = this.gpButtonsPrev[i] ?? false;
        this.gpButtonsPrev[i] = down;
        if (down && !was) {
          const act = mapSpaceMouseButton(i + 1);
          if (act) actions.push(act);
        }
      }
      return { axes, actions, gamepad: true };
    }
    if (this.gpButtonsPrev.length > 0) {
      this.gpButtonsPrev.length = 0;
    }

    return { axes: [0, 0, 0, 0, 0, 0], actions };
  }

  destroy(): void {
    this.destroyed = true;
    if (typeof window !== 'undefined') {
      window.removeEventListener('blur', this.handleWindowBlur);
    }
    if (typeof document !== 'undefined') {
      document.removeEventListener('visibilitychange', this.handleVisibilityChange);
    }
    const hid = getHid();
    if (hid) {
      if (this.onConnect) {
        hid.removeEventListener?.('connect', this.onConnect);
        this.onConnect = null;
      }
      if (this.onDisconnect) {
        hid.removeEventListener?.('disconnect', this.onDisconnect);
        this.onDisconnect = null;
      }
    }
    for (const [dev, handler] of this.hidDevices) {
      dev.removeEventListener('inputreport', handler);
      dev.close().catch(() => {});
    }
    this.hidDevices.clear();
    this.externalActive = false;
    this.zeroAllAxes();
  }
}
