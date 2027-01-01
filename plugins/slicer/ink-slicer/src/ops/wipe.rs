use crate::nonplanar::footprint::dist3;
use crate::program::{MachineProgram, round4};

/// Retract the configured fraction in place, then spread the remainder along the wipe by
/// length. Limit each move by retraction and Z speed and conserve the rounded total E.
pub(super) fn retract_wiping(
    s: &mut MachineProgram,
    at: [f64; 3],
    wipe: &[[f64; 3]],
    ret_mm: f64,
    retract_before_wipe_pct: Option<f64>,
    [ret_feed, wipe_feed]: [f64; 2],
) {
    let total = round4(ret_mm);
    let mut moves: Vec<([f64; 3], f64)> = Vec::with_capacity(wipe.len());
    let mut from = at;
    for p in wipe {
        let q = p.map(round4);
        let len = dist3(from, q);
        if len >= 1e-4 {
            moves.push((q, len));
            from = q;
        }
    }
    let wipe_len: f64 = moves.iter().map(|m| m.1).sum();
    if moves.is_empty() || wipe_len < 1e-4 {
        s.retract(-total, ret_feed);
        return;
    }
    let pct = retract_before_wipe_pct.unwrap_or(0.0).clamp(0.0, 100.0);
    let pre = round4(total * pct / 100.0);
    let wiped = round4(total - pre);
    if pre > 1e-6 {
        s.retract(-pre, ret_feed);
    }
    s.firmware("; WIPE_RETRACT");
    let mut left = wiped;
    let n = moves.len();
    for (k, (q, len)) in moves.into_iter().enumerate() {
        let de = if k + 1 == n {
            left
        } else {
            round4((wiped * len / wipe_len).min(left))
        };
        left = round4(left - de);
        s.wipe([q[0], q[1]], Some(q[2]), None, -de, wipe_feed);
    }
    s.firmware("; WIPE_RETRACT_END");
}
