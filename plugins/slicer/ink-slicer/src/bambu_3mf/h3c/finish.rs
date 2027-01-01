//! The final wipe and lift belong between the last model path and the
//! shutdown template. Studio's template contains a *second* retraction.
//! See GCode::retract, Wipe::wipe and GCodeWriter::eager_lift in 02.09.02.65.
use super::{ResolvedOrcaBundle, Result, SlicerError, raw_first_f64};
use crate::multimaterial::{MmGcode, MmPlan};
use std::fmt::Write;

fn center_offset(xy: [f64; 2], lo: [f64; 2], size: [f64; 3], hop: f64) -> Option<[f64; 2]> {
    // Test the serialized circle, including the far side of the arc.
    let r = (hop / (std::f64::consts::TAU * 3f64.to_radians().atan()) * 1000.).round() / 1000.;
    [[r, 0.], [-r, 0.], [0., r], [0., -r]]
        .into_iter()
        .find(|offset| {
            r > 0.
                && (0..2).all(|k| {
                    let c = xy[k] + offset[k];
                    c - r >= lo[k] && c + r <= lo[k] + size[k]
                })
        })
}

pub(in crate::bambu_3mf) fn emit(
    out: &mut String,
    mm: &MmPlan,
    core: &MmGcode,
    bundle: &ResolvedOrcaBundle,
) -> Result<()> {
    let plan = &mm.zones[0].stage1.plan;
    let m = &plan.machine;
    let invalid = || {
        SlicerError::VerificationFailed(
            "H3C final retract needs a known last planar stroke and stock wipe and lift settings"
                .into(),
        )
    };
    // The generic program has a separate park after this delimiter. The
    // Bambu renderer replaces that entire tail with the machine template.
    let (body, _) = core
        .gcode
        .split_once("\n; END GCODE\n")
        .ok_or_else(invalid)?;
    let read = crate::program::reader::parse_multimaterial(body, mm);
    let last = read.moves.last().ok_or_else(invalid)?;
    let [x, y, z] = last.to;
    let dx = last.from[0] - x;
    let dy = last.from[1] - y;
    let len = dx.hypot(dy);
    let hop = bundle.process.retraction.z_hop_mm;
    let min = raw_first_f64(bundle.raw_machine(), "retract_lift_above", f64::NAN);
    let max = raw_first_f64(bundle.raw_machine(), "retract_lift_below", f64::NAN);
    let default_accel = raw_first_f64(&bundle.raw_process, "default_acceleration", f64::NAN);
    let travel_accel = raw_first_f64(&bundle.raw_process, "travel_acceleration", f64::NAN);
    let travel = m.max_travel_speed_mm_s * 60.;
    let top = mm.layers.last().ok_or_else(invalid)?.z_gcode_mm;
    if !read.rejected.is_empty()
        || last.e <= 0.
        || last.arc.is_some()
        || last.from[2] != z
        || (top - z).abs() > 0.0001
        || !(min..=max).contains(&z)
        || z + hop > m.bed_size_mm[2]
        || m.retract_before_wipe_pct.unwrap_or_default() != 0.
        || raw_first_f64(&bundle.raw_process, "role_base_wipe_speed", 1.) != 1.
        || [
            len,
            last.feed_mm_min,
            default_accel,
            travel_accel,
            travel,
            m.wipe_distance_mm,
            m.retraction_mm,
            m.retraction_speed_mm_s,
            hop,
        ]
        .iter()
        .any(|n| !n.is_finite() || *n <= 0.)
    {
        return Err(SlicerError::VerificationFailed(format!(
            "unsupported H3C final move {last:?}, last layer {top}, lift {hop} in [{min},{max}], default/travel acceleration {default_accel}/{travel_accel}, wipe {} mm at {:?}% retracted, rejected {:?}",
            m.wipe_distance_mm,
            m.retract_before_wipe_pct,
            read.rejected.first()
        )));
    }
    // Retrace only the last continuous bead. A shorter stroke ends at
    // its start. Never extend a wipe over a gap to obtain the full length.
    let t = (m.wipe_distance_mm / len).min(1.);
    let xy = [x + t * dx, y + t * dy].map(|v| (v * 10000.).round() / 10000.);
    if (0..2).any(|k| xy[k] < m.bed_origin_mm[k] || xy[k] > m.bed_origin_mm[k] + m.bed_size_mm[k]) {
        return Err(invalid());
    }
    let ret = m.retraction_mm;
    // Studio reserves the final 5% for the stationary retract.
    let wiped = (ret * 0.95 * 100000.).round() / 100000.;
    let feed = last.feed_mm_min;
    writeln!(out, "; WIPE_START\nG1 F{feed}\nM204 S{default_accel:.0}").unwrap();
    writeln!(
        out,
        "G1 X{:.4} Y{:.4} E-{wiped:.5}\n; WIPE_END",
        xy[0], xy[1]
    )
    .unwrap();
    writeln!(
        out,
        "G1 E-{:.5} F{:.0}\nM204 S{travel_accel:.0}",
        ret - wiped,
        m.retraction_speed_mm_s * 60.
    )
    .unwrap();
    let z1 = z + hop;
    if let Some([i, j]) = center_offset(xy, m.bed_origin_mm, m.bed_size_mm, hop) {
        writeln!(out, "G17\nG3 Z{z1:.4} I{i:.3} J{j:.3} P1 F{travel:.0}").unwrap();
    } else {
        writeln!(out, "G1 Z{z1:.4} F{:.0}", m.max_z_speed_mm_s * 60.).unwrap();
    }
    Ok(())
}

#[test]
fn lift_sweeps_the_whole_circle_inside_the_actual_bed() {
    let arc = |x, y| center_offset([x, y], [1., 2.], [330., 320., 340.], 0.4);
    assert_eq!(arc(165., 160.), Some([1.217, 0.]));
    assert_eq!(arc(331., 160.), Some([-1.217, 0.]));
    assert_eq!(arc(150., 2.), Some([0., 1.217]));
    assert_eq!(arc(150., 322.), Some([0., -1.217]));
    assert_eq!(arc(1., 2.), None);
}
