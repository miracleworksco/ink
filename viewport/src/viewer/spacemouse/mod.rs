use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

/// 3Dconnexion USB vendor ID (SpaceMouse Compact, Wireless, Pro, Pro Wireless, Enterprise, Universal Receiver).
pub const VENDOR_3DCONNEXION: u16 = 0x256f;
/// Legacy Logitech USB vendor ID used by older 3Dconnexion devices (SpaceNavigator, SpaceExplorer, SpacePilot Pro).
pub const VENDOR_LOGITECH: u16 = 0x046d;

/// 3Dconnexion 2D CadMouse product IDs that share `VENDOR_3DCONNEXION` and must NEVER be seized as a 6-DOF SpaceMouse.
const CADMOUSE_PRODUCTS: &[u16] = &[
    0xc650, // CadMouse
    0xc651, // CadMouse Wireless
    0xc654, // CadMouse Pro Wireless
    0xc656, // CadMouse Pro Wireless Left
    0xc657, // CadMouse Compact
    0xc65a, // CadMouse Compact Wireless
    0xc664, // CadMouse Pro
    0xc665, // CadMouse Pro Wireless (BT)
    0xc669, // CadMouse Compact Wireless (BT)
];

/// Logitech-branded 3Dconnexion SpaceMouse product IDs (excludes regular Logitech 2D mice and keyboards).
const LOGITECH_3DCONNEXION_PRODUCTS: &[u16] = &[
    0xc603, // SpaceMouse Plus XT
    0xc605, // CADman
    0xc606, // SpaceMouse Classic
    0xc621, // SpaceBall 5000
    0xc623, // SpaceTraveler
    0xc625, // SpacePilot
    0xc626, // SpaceNavigator
    0xc627, // SpaceExplorer
    0xc628, // SpaceNavigator for Notebooks
    0xc629, // SpacePilot Pro
    0xc62b, // SpaceMouse Pro
    0xc640, // SpaceMouse (legacy)
];

/// Whether a USB HID device is a 3Dconnexion 6-DOF SpaceMouse (never a 2D CadMouse or regular Logitech mouse).
pub fn is_spacemouse_ids(vendor: u16, product: u16, name: Option<&str>) -> bool {
    if let Some(n) = name
        && n.to_ascii_lowercase().contains("cadmouse")
    {
        return false;
    }
    match vendor {
        VENDOR_3DCONNEXION => !CADMOUSE_PRODUCTS.contains(&product),
        VENDOR_LOGITECH => {
            LOGITECH_3DCONNEXION_PRODUCTS.contains(&product)
                || name.is_some_and(|n| {
                    let lower = n.to_ascii_lowercase();
                    lower.contains("3dconnexion")
                        || lower.contains("spacemouse")
                        || lower.contains("spacenavigator")
                        || lower.contains("spacepilot")
                        || lower.contains("spaceexplorer")
                        || lower.contains("spacetraveler")
                })
        }
        _ => false,
    }
}

/// Live connection state of the native SpaceMouse reader.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// A 3Dconnexion SpaceMouse device is currently open by the native reader.
    pub connected: bool,
    /// The device is exclusively grabbed/seized so OS pointer movement is suppressed.
    pub grabbed: bool,
}

#[derive(Default)]
pub struct Shared {
    pub axes: [f64; 6],
    pub pressed: Vec<u32>,
    pub status: Status,
    focus: Arc<FocusState>,
}

impl Shared {
    pub fn set_focused(&self, focused: bool) {
        self.focus.set(focused);
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        self.focus.set(false);
        self.focus.notify();
    }
}

#[derive(Default)]
pub(crate) struct FocusState {
    focused: AtomicBool,
    on_change: Mutex<Option<Box<dyn Fn() + Send>>>,
}

impl FocusState {
    #[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
    pub(crate) fn get(&self) -> bool {
        self.focused.load(Ordering::Acquire)
    }

    pub(crate) fn set(&self, focused: bool) {
        let prev = self.focused.swap(focused, Ordering::AcqRel);
        if prev != focused {
            self.notify();
        }
    }

    pub(crate) fn notify(&self) {
        if let Ok(guard) = self.on_change.lock()
            && let Some(cb) = guard.as_ref()
        {
            cb();
        }
    }

    #[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
    pub(crate) fn set_waker(&self, waker: impl Fn() + Send + 'static) {
        if let Ok(mut guard) = self.on_change.lock() {
            *guard = Some(Box::new(waker));
        }
    }

    #[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
    pub(crate) fn clear_waker(&self) {
        if let Ok(mut guard) = self.on_change.lock() {
            *guard = None;
        }
    }
}

/// Whether this platform has a native focus-gated SpaceMouse reader (Linux evdev+EVIOCGRAB or macOS IOKit seize).
pub const fn native_supported() -> bool {
    cfg!(any(target_os = "linux", target_os = "macos"))
}

#[cfg(target_os = "linux")]
pub fn spawn(wake: impl Fn() + Send + 'static) -> Arc<Mutex<Shared>> {
    linux::spawn(wake)
}

#[cfg(target_os = "macos")]
pub fn spawn(wake: impl Fn() + Send + 'static) -> Arc<Mutex<Shared>> {
    macos::spawn(wake)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn spawn(_wake: impl Fn() + Send + 'static) -> Arc<Mutex<Shared>> {
    Arc::default()
}

/// Stateful parser for raw 3Dconnexion USB/Bluetooth HID input reports (shared by macOS IOKit & unit tests).
#[derive(Default)]
pub(crate) struct HidReportState {
    pub axes: [f64; 6],
    pub buttons_prev: u32,
}

impl HidReportState {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Full-scale raw 16-bit signed count for 3Dconnexion HID 6-DOF reports (±350).
pub(crate) const HID_AXIS_SCALE: f64 = 1.0 / 350.0;

/// Strips the leading report-ID byte that macOS IOKit prepends when `report_id != 0`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn strip_leading_report_id(report_id: u32, report: &[u8]) -> &[u8] {
    if report_id == 0 || report.is_empty() || u32::from(report[0]) != report_id {
        return report;
    }
    let rest = &report[1..];
    match report_id {
        // Wired trans/rot payloads are 6 bytes (7 with id); combined wireless payloads are 12 bytes (13 with id).
        1 if rest.len() == 6 || rest.len() == 12 || (report.len() != 6 && report.len() != 12 && rest.len() >= 6) => rest,
        2 if rest.len() == 6 || (report.len() != 6 && rest.len() >= 6) => rest,
        3 if !rest.is_empty() => rest,
        _ => report,
    }
}

/// Decodes one raw 3Dconnexion HID input report payload (without leading report-ID byte) into `state` & `pressed`.
/// Returns `true` if any axis or button press changed.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn parse_hid_report(report_id: u32, payload: &[u8], state: &mut HidReportState, pressed_out: &mut Vec<u32>) -> bool {
    let i16_axis = |off: usize| -> f64 {
        let v = i16::from_le_bytes([payload[off], payload[off + 1]]);
        (f64::from(v) * HID_AXIS_SCALE).clamp(-1.0, 1.0)
    };

    match report_id {
        1 if payload.len() >= 12 => {
            let next = [i16_axis(0), i16_axis(2), i16_axis(4), i16_axis(6), i16_axis(8), i16_axis(10)];
            let changed = next != state.axes;
            state.axes = next;
            changed
        }
        1 if payload.len() >= 6 => {
            let next = [i16_axis(0), i16_axis(2), i16_axis(4)];
            let changed = next != state.axes[0..3];
            state.axes[0..3].copy_from_slice(&next);
            changed
        }
        2 if payload.len() >= 6 => {
            let next = [i16_axis(0), i16_axis(2), i16_axis(4)];
            let changed = next != state.axes[3..6];
            state.axes[3..6].copy_from_slice(&next);
            changed
        }
        3 if !payload.is_empty() => {
            let mut mask = 0u32;
            for (i, &byte) in payload.iter().take(4).enumerate() {
                mask |= u32::from(byte) << (i * 8);
            }
            let rising = mask & !state.buttons_prev;
            state.buttons_prev = mask;
            if rising != 0 {
                for bit in 0..32u32 {
                    if (rising & (1u32 << bit)) != 0 {
                        pressed_out.push(bit + 1);
                    }
                }
                true
            } else {
                false
            }
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_id_filter_accepts_spacemouse_and_rejects_2d_mice() {
        // 3Dconnexion SpaceMouse models (wired, wireless, Pro, Enterprise, Universal Receiver)
        for pid in [0xc62e, 0xc62f, 0xc631, 0xc632, 0xc633, 0xc635, 0xc638, 0xc652, 0xc658] {
            assert!(is_spacemouse_ids(VENDOR_3DCONNEXION, pid, Some("3Dconnexion SpaceMouse Pro Wireless")), "pid {pid:#x}");
        }
        // 3Dconnexion 2D CadMouse must NEVER be treated as a 6-DOF SpaceMouse
        for pid in CADMOUSE_PRODUCTS {
            assert!(!is_spacemouse_ids(VENDOR_3DCONNEXION, *pid, Some("3Dconnexion CadMouse Wireless")), "cadmouse pid {pid:#x}");
        }
        assert!(!is_spacemouse_ids(VENDOR_3DCONNEXION, 0xc699, Some("3Dconnexion CadMouse Pro")));

        // Legacy Logitech 3Dconnexion SpaceNavigator / SpacePilot
        assert!(is_spacemouse_ids(VENDOR_LOGITECH, 0xc626, Some("3Dconnexion SpaceNavigator")));
        assert!(is_spacemouse_ids(VENDOR_LOGITECH, 0xc62b, None));

        // Regular Logitech 2D mouse (e.g., MX Master 3 / G Pro) must NEVER match
        assert!(!is_spacemouse_ids(VENDOR_LOGITECH, 0xc52b, Some("Logitech USB Receiver")));
        assert!(!is_spacemouse_ids(VENDOR_LOGITECH, 0xb023, Some("MX Master 3")));
        assert!(!is_spacemouse_ids(0x046d, 0xc092, Some("Logitech G203 LIGHTSYNC Gaming Mouse")));
    }

    #[test]
    fn hid_report_parses_combined_split_and_buttons() {
        let mut st = HidReportState::default();
        let mut pressed = Vec::new();

        // Combined 12-byte report (Wireless / Pro Wireless / Universal Receiver) with leading report ID byte
        let mut raw_combined = vec![1u8];
        for v in [350i16, -175, 0, 175, 0, -350] {
            raw_combined.extend_from_slice(&v.to_le_bytes());
        }
        let payload = strip_leading_report_id(1, &raw_combined);
        assert_eq!(payload.len(), 12);
        assert!(parse_hid_report(1, payload, &mut st, &mut pressed));
        assert!((st.axes[0] - 1.0).abs() < 1e-6);
        assert!((st.axes[1] + 0.5).abs() < 1e-6);
        assert_eq!(st.axes[2], 0.0);
        assert!((st.axes[3] - 0.5).abs() < 1e-6);
        assert!((st.axes[5] + 1.0).abs() < 1e-6);

        // Identical repeat returns false (no spurious wake)
        assert!(!parse_hid_report(1, payload, &mut st, &mut pressed));

        // Split translation report (Wired SpaceNavigator / Compact)
        let mut raw_trans = vec![1u8];
        for v in [-350i16, 0, 350] {
            raw_trans.extend_from_slice(&v.to_le_bytes());
        }
        let p_trans = strip_leading_report_id(1, &raw_trans);
        assert_eq!(p_trans.len(), 6);
        assert!(parse_hid_report(1, p_trans, &mut st, &mut pressed));
        assert_eq!(st.axes[0], -1.0);
        assert_eq!(st.axes[2], 1.0);
        // Rotation preserved across split translation report
        assert!((st.axes[3] - 0.5).abs() < 1e-6);

        // Split rotation report
        let mut raw_rot = vec![2u8];
        for v in [0i16, 0, 0] {
            raw_rot.extend_from_slice(&v.to_le_bytes());
        }
        let p_rot = strip_leading_report_id(2, &raw_rot);
        assert!(parse_hid_report(2, p_rot, &mut st, &mut pressed));
        assert_eq!(&st.axes[3..6], &[0.0, 0.0, 0.0]);

        // Button bitmask rising edge only (bit 1 = button 2 = Fit; bit 26 = button 27 = LockRotation)
        let mask: u32 = (1 << 1) | (1 << 26);
        let mut raw_btn = vec![3u8];
        raw_btn.extend_from_slice(&mask.to_le_bytes());
        let p_btn = strip_leading_report_id(3, &raw_btn);
        assert!(parse_hid_report(3, p_btn, &mut st, &mut pressed));
        assert_eq!(pressed, vec![2, 27]);
        // Holding same buttons does not re-emit
        pressed.clear();
        assert!(!parse_hid_report(3, p_btn, &mut st, &mut pressed));
        assert!(pressed.is_empty());
        // Releasing does not emit
        assert!(!parse_hid_report(3, &[0, 0, 0, 0], &mut st, &mut pressed));
        // Pressing again emits
        assert!(parse_hid_report(3, p_btn, &mut st, &mut pressed));
        assert_eq!(pressed, vec![2, 27]);
    }
}
