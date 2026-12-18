//! The SpaceMouse (a 6-axis CAD mouse): one process-wide reader shared by every open view.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use ink_viewport::{Input, SpaceMouse};

const CAD_DEAD_BAND: f64 = 0.05;
const CAD_BUTTON_LOCK_ROTATION: u32 = 27;

fn cad_button_moves_camera(button: u32) -> bool {
    matches!(button, 2..=8 | 11 | 12)
}

fn cad_axes_move_camera(axes: [f64; 6], rotate: bool) -> bool {
    let active = [true, true, true, rotate, false, rotate];
    axes.iter().zip(active).any(|(&v, on)| on && v.abs() > CAD_DEAD_BAND)
}

/// One view's last-sent axes and rotation lock.
pub(super) struct CadState {
    axes: [f64; 6],
    rotate: bool,
}

impl CadState {
    pub(super) fn new() -> Self {
        Self { axes: [0.0; 6], rotate: true }
    }

    pub(super) fn reset(&mut self) {
        *self = Self::new();
    }

    // Lock rotation before axes so tilt in the same poll cannot cancel a glide; unlock after axes so recentering does not spuriously move.
    pub(super) fn apply(&mut self, axes: [f64; 6], buttons: &[u32], mut emit: impl FnMut(Input)) -> bool {
        let toggle_lock = buttons.iter().filter(|&&b| b == CAD_BUTTON_LOCK_ROTATION).count() % 2 == 1;
        let locking = toggle_lock && self.rotate;
        if locking {
            self.rotate = false;
            emit(Input::SpaceMouseButton(CAD_BUTTON_LOCK_ROTATION));
        }
        if axes != self.axes {
            emit(Input::SpaceMouse(axes));
            self.axes = axes;
        }
        if toggle_lock && !locking {
            self.rotate = true;
            emit(Input::SpaceMouseButton(CAD_BUTTON_LOCK_ROTATION));
        }
        let mut moved = false;
        for &b in buttons.iter().filter(|&&b| b != CAD_BUTTON_LOCK_ROTATION) {
            moved |= cad_button_moves_camera(b);
            emit(Input::SpaceMouseButton(b));
        }
        moved || cad_axes_move_camera(self.axes, self.rotate)
    }
}

// One process-wide SpaceMouse reader thread (cannot be stopped); owner prevents an unfocused view from stealing events.
struct CadHub {
    reader: SpaceMouse,
    axes: [f64; 6],
    owner: Option<u64>,
}

static CAD: OnceLock<Mutex<CadHub>> = OnceLock::new();
static NEXT_CAD_ID: AtomicU64 = AtomicU64::new(1);

/// A fresh id for a view to poll the shared reader with.
pub(super) fn next_id() -> u64 {
    NEXT_CAD_ID.fetch_add(1, Ordering::Relaxed)
}

/// The axes and buttons since the last poll, for the focused view; nothing for any other.
pub(super) fn poll(id: u64, focused: bool) -> ([f64; 6], Vec<u32>) {
    let hub = CAD.get_or_init(|| Mutex::new(CadHub { reader: SpaceMouse::spawn(|| {}), axes: [0.0; 6], owner: None }));
    hub.lock().map(|mut h| h.poll(id, focused)).unwrap_or(([0.0; 6], Vec::new()))
}

/// A closed view gives up the reader.
pub(super) fn release(id: u64) {
    if let Some(hub) = CAD.get()
        && let Ok(mut h) = hub.lock()
        && h.owner == Some(id)
    {
        h.owner = None;
    }
}

impl CadHub {
    fn poll(&mut self, id: u64, focused: bool) -> ([f64; 6], Vec<u32>) {
        if focused {
            self.owner = Some(id);
            let mut buttons = Vec::new();
            for input in self.reader.inputs(true) {
                match input {
                    Input::SpaceMouse(a) => self.axes = a,
                    Input::SpaceMouseButton(b) => buttons.push(b),
                    _ => {}
                }
            }
            (self.axes, buttons)
        } else {
            if self.owner.is_none() || self.owner == Some(id) {
                self.owner = None;
                let _ = self.reader.inputs(false);
                self.axes = [0.0; 6];
            }
            ([0.0; 6], Vec::new())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cad_hub_keeps_unfocused_second_view_from_stealing_active_owner() {
        let mut hub = CadHub { reader: SpaceMouse::spawn(|| {}), axes: [0.0, 0.0, 0.0, 0.0, 0.0, 0.5], owner: Some(1) };
        let (axes2, btns2) = hub.poll(2, false);
        assert_eq!(axes2, [0.0; 6]);
        assert!(btns2.is_empty());
        assert_eq!(hub.owner, Some(1));
        assert_eq!(hub.axes, [0.0, 0.0, 0.0, 0.0, 0.0, 0.5]);

        let (axes1, btns1) = hub.poll(1, false);
        assert_eq!(axes1, [0.0; 6]);
        assert!(btns1.is_empty());
        assert_eq!(hub.owner, None);
        assert_eq!(hub.axes, [0.0; 6]);
    }

    #[test]
    fn cad_movement_predicates_ignore_deadzone_roll_locked_rotation_and_unbound_buttons() {
        assert!(!cad_axes_move_camera([0.031, 0.0, 0.0, 0.0, 0.0, 0.0], true));
        assert!(!cad_axes_move_camera([0.05, -0.05, 0.05, 0.05, 1.0, -0.05], true));
        assert!(!cad_axes_move_camera([0.0, 0.0, 0.0, 0.0, 1.0, 0.0], true));
        assert!(cad_axes_move_camera([0.06, 0.0, 0.0, 0.0, 0.0, 0.0], false));
        assert!(cad_axes_move_camera([0.0, 0.0, -0.2, 0.0, 0.0, 0.0], false));
        assert!(cad_axes_move_camera([0.0, 0.0, 0.0, 0.2, 0.0, 0.0], true));
        assert!(cad_axes_move_camera([0.0, 0.0, 0.0, 0.0, 0.0, -0.2], true));
        assert!(!cad_axes_move_camera([0.0, 0.0, 0.0, 0.8, 0.0, -0.8], false));

        for b in [2, 3, 4, 5, 6, 7, 8, 11, 12] {
            assert!(cad_button_moves_camera(b), "button {b} moves camera");
        }
        for b in [0, 1, 9, 10, 13, 23, CAD_BUTTON_LOCK_ROTATION, 28] {
            assert!(!cad_button_moves_camera(b), "button {b} does not move camera");
        }
    }

    #[test]
    fn cad_state_orders_lock_rotation_around_axes_and_stops_cap_on_release_or_blur() {
        let mut cad = CadState::new();
        let mut sent = Vec::new();
        let tilt = [0.0, 0.0, 0.0, 0.8, 0.0, 0.0];
        let moved = cad.apply(tilt, &[CAD_BUTTON_LOCK_ROTATION], |ev| sent.push(ev));
        assert!(!moved, "locking rotation with tilt must not report camera movement");
        assert_eq!(sent.len(), 2);
        assert!(matches!(sent[0], Input::SpaceMouseButton(CAD_BUTTON_LOCK_ROTATION)));
        assert!(matches!(sent[1], Input::SpaceMouse(a) if a == tilt));

        let mut sent = Vec::new();
        let moved = cad.apply([0.0; 6], &[CAD_BUTTON_LOCK_ROTATION], |ev| sent.push(ev));
        assert!(!moved, "unlocking while recentering must not move camera");
        assert_eq!(sent.len(), 2);
        assert!(matches!(sent[0], Input::SpaceMouse(a) if a == [0.0; 6]));
        assert!(matches!(sent[1], Input::SpaceMouseButton(CAD_BUTTON_LOCK_ROTATION)));

        let mut cad = CadState::new();
        let held = [0.5, 0.0, 0.0, 0.0, 0.0, 0.0];
        assert!(cad.apply(held, &[], |_| {}));
        let mut sent = Vec::new();
        assert!(!cad.apply([0.0; 6], &[], |ev| sent.push(ev)));
        assert_eq!(sent.len(), 1);
        assert!(matches!(sent[0], Input::SpaceMouse(a) if a == [0.0; 6]));

        cad.reset();
        let mut sent = Vec::new();
        assert!(cad.apply(held, &[], |ev| sent.push(ev)));
        assert_eq!(sent.len(), 1);
        assert!(matches!(sent[0], Input::SpaceMouse(a) if a == held));
    }
}
