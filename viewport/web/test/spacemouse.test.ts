import { expect, test } from 'bun:test';
import { readFileSync } from 'fs';
import {
  SpaceMouse,
  VENDOR_3DCONNEXION,
  VENDOR_LOGITECH,
  capSpeeds,
  isSpaceMouseHidDevice,
  mapSpaceMouseButton,
} from '../src/spacemouse';
import { recordingPlayer } from './recording_gpu';

test('isSpaceMouseHidDevice matches 3Dconnexion 6-DOF devices and rejects 2D mice', () => {
  expect(
    isSpaceMouseHidDevice({
      vendorId: VENDOR_3DCONNEXION,
      productId: 0xc632,
      productName: 'SpaceMouse Pro Wireless',
      collections: [{ usagePage: 0x01, usage: 0x08 }],
    }),
  ).toBe(true);

  expect(
    isSpaceMouseHidDevice({
      vendorId: VENDOR_LOGITECH,
      productId: 0xc626,
      productName: 'SpaceNavigator',
      collections: [{ usagePage: 0x01, usage: 0x08 }],
    }),
  ).toBe(true);

  // 3Dconnexion 2D CadMouse must never be matched
  expect(
    isSpaceMouseHidDevice({
      vendorId: VENDOR_3DCONNEXION,
      productId: 0xc651,
      productName: 'CadMouse Wireless',
      collections: [{ usagePage: 0x01, usage: 0x02 }],
    }),
  ).toBe(false);

  // Regular Logitech 2D mouse must never be matched
  expect(
    isSpaceMouseHidDevice({
      vendorId: VENDOR_LOGITECH,
      productId: 0xc52b,
      productName: 'Logitech USB Receiver',
      collections: [{ usagePage: 0x01, usage: 0x02 }],
    }),
  ).toBe(false);

  // 3Dconnexion device exposing only non-Multi-Axis collection (e.g. consumer keys) is skipped
  expect(
    isSpaceMouseHidDevice({
      vendorId: VENDOR_3DCONNEXION,
      productId: 0xc652,
      productName: '3Dconnexion Universal Receiver',
      collections: [{ usagePage: 0x0c, usage: 0x01 }],
    }),
  ).toBe(false);
});

test('isSpaceMouseHidDevice agrees with the native reader on every product ID and name', () => {
  const rust = readFileSync(new URL('../../src/viewer/spacemouse/mod.rs', import.meta.url), 'utf8');
  const ids = (name: string) => {
    const body = new RegExp(`const ${name}: &\\[u16\\] = &\\[([^\\]]*)\\]`).exec(rust)?.[1] ?? '';
    return new Set([...body.matchAll(/0x([0-9a-f]{4})/gi)].map((m) => parseInt(m[1]!, 16)));
  };
  const cadmice = ids('CADMOUSE_PRODUCTS');
  const logitech = ids('LOGITECH_3DCONNEXION_PRODUCTS');
  const names = [...rust.matchAll(/lower\.contains\("([a-z0-9]+)"\)/g)].map((m) => m[1]!);
  expect(cadmice.size).toBeGreaterThan(0);
  expect(logitech.size).toBeGreaterThan(0);
  expect(names).toContain('spacemouse');
  // Every product ID a 3Dconnexion or legacy Logitech device could report, without a name to go on.
  for (let productId = 0; productId <= 0xffff; productId += 1) {
    expect(isSpaceMouseHidDevice({ vendorId: VENDOR_3DCONNEXION, productId })).toBe(!cadmice.has(productId));
    expect(isSpaceMouseHidDevice({ vendorId: VENDOR_LOGITECH, productId })).toBe(logitech.has(productId));
  }
  // An unlisted Logitech product with a SpaceMouse name passes; a CadMouse name never does.
  for (const name of names) {
    expect(isSpaceMouseHidDevice({ vendorId: VENDOR_LOGITECH, productId: 0xc52b, name: `X ${name.toUpperCase()}` })).toBe(true);
  }
  expect(isSpaceMouseHidDevice({ vendorId: VENDOR_3DCONNEXION, productId: 0xc632, name: 'CadMouse' })).toBe(false);
  // Electron's `name` wins over WebHID's `productName`.
  expect(
    isSpaceMouseHidDevice({ vendorId: VENDOR_LOGITECH, productId: 0xc52b, name: 'SpaceMouse', productName: 'Receiver' }),
  ).toBe(true);
});

test('native desktop SpaceMouse mutes WebHID and Gamepad API (zero double-application)', () => {
  const prevNav = globalThis.navigator;
  try {
    Object.defineProperty(globalThis, 'navigator', {
      configurable: true,
      value: {
        getGamepads: () => [
          {
            connected: true,
            id: '3Dconnexion SpaceMouse Pro Wireless',
            axes: [0.9, 0, 0, 0, 0, 0.8],
            buttons: [{ pressed: true }, { pressed: true }],
          },
        ],
      },
    });

    const sm = new SpaceMouse();
    // Without native bridge active, Gamepad API fallback works
    const fallback = sm.poll();
    expect(fallback.axes[0]).toBeCloseTo(0.9, 5);
    expect(fallback.axes[5]).toBeCloseTo(0.8, 5);
    expect(fallback.actions).toEqual([{ kind: 'fit' }]);

    // Once native desktop bridge is active, Gamepad API is completely muted
    sm.setExternalActive(true);
    expect(sm.connected).toBe(true);
    expect(sm.nativeActive).toBe(true);
    const muted = sm.poll();
    expect(muted.axes).toEqual([0, 0, 0, 0, 0, 0]);
    expect(muted.actions).toEqual([]);

    // Native frames flow cleanly with button actions
    sm.pushExternalInput([0.25, -0.5, 0, 0, 0, 0.75], [2, 27]);
    const nativeFrame = sm.poll();
    expect(nativeFrame.axes).toEqual([0.25, -0.5, 0, 0, 0, 0.75]);
    expect(nativeFrame.actions).toEqual([{ kind: 'fit' }, { kind: 'lockRotation' }]);

    // Zeroing axes (e.g. on blur) clears native axes immediately
    sm.zeroAllAxes();
    expect(sm.poll().axes).toEqual([0, 0, 0, 0, 0, 0]);

    // Disabling native stream re-enables fallback cleanly
    sm.setExternalActive(false);
    expect(sm.nativeActive).toBe(false);
    expect(sm.poll().axes[0]).toBeCloseTo(0.9, 5);

    sm.destroy();
  } finally {
    Object.defineProperty(globalThis, 'navigator', { configurable: true, value: prevNav });
  }
});

test('window blur never hands a native-owned SpaceMouse to WebHID or Gamepad', () => {
  const prevNav = globalThis.navigator;
  const prevWindow = (globalThis as { window?: unknown }).window;
  const fakeWindow = new EventTarget();
  try {
    Object.defineProperty(globalThis, 'navigator', {
      configurable: true,
      value: {
        // A puck Chromium still reports while another app is in front.
        getGamepads: () => [
          { connected: true, id: '3Dconnexion SpaceMouse Compact', axes: [0.9, 0, 0, 0, 0, 0.8], buttons: [{ pressed: true }] },
        ],
      },
    });
    Object.defineProperty(globalThis, 'window', { configurable: true, value: fakeWindow });

    const sm = new SpaceMouse();
    sm.setExternalActive(true);
    sm.pushExternalInput([0, 0, 0, 0, 0, 0.5]);

    // The renderer's window also blurs when a chat pop-out takes focus, which the desktop host still
    // counts as focused, so blur must not cut native input or drop native ownership.
    fakeWindow.dispatchEvent(new Event('blur'));
    expect(sm.nativeActive).toBe(true);
    expect(sm.poll().axes).toEqual([0, 0, 0, 0, 0, 0.5]);

    // Real app blur: the host sends neutral axes but keeps ownership while its helper lives.
    sm.pushExternalInput([0, 0, 0, 0, 0, 0]);
    expect(sm.nativeActive).toBe(true);
    const background = sm.poll();
    expect(background.axes).toEqual([0, 0, 0, 0, 0, 0]);
    expect(background.actions).toEqual([]);

    // Browser HID reports arriving in the background are dropped too.
    sm['handleHidReport'](1, new DataView(new Int16Array([300, 0, 0, 0, 0, 300]).buffer));
    expect(sm.poll().axes).toEqual([0, 0, 0, 0, 0, 0]);

    sm.destroy();
  } finally {
    Object.defineProperty(globalThis, 'navigator', { configurable: true, value: prevNav });
    Object.defineProperty(globalThis, 'window', { configurable: true, writable: true, value: prevWindow });
  }
});

test('applySpaceMouse uses interactive drag mode and calls endDrag immediately on neutral release', () => {
  const { p } = recordingPlayer();
  p.setCameraPose([0, -200, 50], [0, 0, 0], false);
  const startYaw = p.pose.yaw;
  const nonDragBefore = p.lastNonDragAt;

  // Deflecting cap marks 'drag' (does NOT advance lastNonDragAt!)
  expect(p.applySpaceMouse([0, 0, 0, 0, 0, 0.6], [], 1 / 60)).toBe(true);
  expect(p.isSpaceMouseMoving).toBe(true);
  expect(p.pose.yaw).toBeGreaterThan(startYaw);
  expect(p.lastNonDragAt).toBe(nonDragBefore);
  expect(p.lastMoveAt).toBeGreaterThan(nonDragBefore);

  // Returning cap to neutral calls endDrag() immediately so settle starts without 110ms lag
  expect(p.applySpaceMouse([0, 0, 0, 0, 0, 0], [], 1 / 60)).toBe(false);
  expect(p.isSpaceMouseMoving).toBe(false);
  expect(p.lastMoveAt).toBeLessThanOrEqual(nonDragBefore);

  // Deadzone and roll axis (4) stay inert
  expect(capSpeeds([0.04, -0.04, 0, 0, 1.0, 0.04], true)).toEqual([0, 0, 0, 0, 0, 0]);
  expect(mapSpaceMouseButton(2)).toEqual({ kind: 'fit' });
  expect(mapSpaceMouseButton(27)).toEqual({ kind: 'lockRotation' });
});

test('a SpaceMouse destroyed while WebHID still answers takes no device or listener after', async () => {
  const prevNav = globalThis.navigator;
  let answer!: (devices: unknown[]) => void;
  const listening = new Set<string>();
  const opened: string[] = [];
  const closed: string[] = [];
  const device = {
    vendorId: VENDOR_3DCONNEXION,
    productId: 0xc632,
    productName: 'SpaceMouse Pro Wireless',
    collections: [{ usagePage: 0x01, usage: 0x08 }],
    opened: false,
    open: async () => void opened.push('puck'),
    close: async () => void closed.push('puck'),
    addEventListener: () => listening.add('inputreport'),
    removeEventListener: () => listening.delete('inputreport'),
  };
  try {
    Object.defineProperty(globalThis, 'navigator', {
      configurable: true,
      value: {
        hid: {
          getDevices: () => new Promise((resolve) => (answer = resolve)),
          addEventListener: (type: string) => listening.add(type),
          removeEventListener: (type: string) => listening.delete(type),
        },
      },
    });
    // (A host that mounts and unmounts at once, as React's strict mode does.)
    const sm = new SpaceMouse();
    sm.destroy();
    answer([device]);
    await new Promise((r) => setTimeout(r, 0));
    expect(sm.connected).toBe(false);
    expect([...listening]).toEqual([]);
    expect(opened.length).toBe(closed.length);
  } finally {
    Object.defineProperty(globalThis, 'navigator', { configurable: true, value: prevNav });
  }
});
