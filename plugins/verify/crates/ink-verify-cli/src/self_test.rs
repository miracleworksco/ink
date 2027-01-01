//! The arithmetic on shapes whose answer is known: a gap, a slight clash and a rigid turn.

use crate::output::{Out, verdict, with};
use ink_verify::narrowphase::{NarrowphaseOptions, pair_query};
use ink_verify::types::PrecisionPreset;
use ink_verify::{RigidTransform, SceneBuilder};
use serde_json::{Value, json};
use std::time::Instant;

/// Whether each came out right, a line on them, and what was measured. `ink doctor` runs it.
pub fn self_test() -> (bool, String, Value) {
    let t0 = Instant::now();
    let mut b = SceneBuilder::new("doctor-self-test");
    let (s, aabb) = b.sphere(10.0);
    let sid = b.add_shape("sphere_r10", s, aabb);
    b.add_part("origin", sid, RigidTransform::IDENTITY);
    b.add_part("gap_0.5mm", sid, RigidTransform::from_translation([20.5, 0.0, 0.0]));
    b.add_part("clash_25um", sid, RigidTransform::from_translation([0.0, 19.975, 0.0]));
    let scene = b.build();
    let opts = NarrowphaseOptions { max_dist_mm: 5.0, precision: PrecisionPreset::PressFit };
    let q = |j: usize| pair_query(&scene.shapes[0], &scene.parts[0].pose, &scene.shapes[0], &scene.parts[j].pose, &scene.ctx, &opts);
    let gap = q(1);
    let gap_err = (gap.signed_clearance_mm - 0.5).abs();
    let gap_ok = !gap.is_penetrating && gap_err < 1e-3;
    let clash = q(2);
    let clash_ok = clash.is_penetrating && clash.signed_clearance_mm < 0.0;
    let rot = RigidTransform::from_axis_angle_about([1.0, 2.0, 3.0], 0.7, [5.0, -2.0, 1.0]);
    let orth_err = rot.orthogonality_error();
    let p = [3.0, 4.0, 5.0];
    let back = rot.inv_apply_point(rot.apply_point(p));
    let roundtrip_err = (0..3).map(|i| (back[i] - p[i]).abs()).fold(0.0, f64::max);
    let rigid_ok = orth_err < 1e-12 && roundtrip_err < 1e-12;
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    let line = format!(
        "0.5 mm gap → {:.6} mm (err {gap_err:.1e}) · 25 µm clash {} · rigid orthogonality {orth_err:.1e}",
        gap.signed_clearance_mm,
        if clash_ok { "caught" } else { "MISSED" }
    );
    let measured = json!({
        "gap_0p5mm": { "passed": gap_ok, "expected_mm": 0.5, "measured_mm": gap.signed_clearance_mm, "abs_err_mm": gap_err, "decided_by": gap.decided_by },
        "clash_25um": { "passed": clash_ok, "is_penetrating": clash.is_penetrating, "signed_clearance_mm": clash.signed_clearance_mm },
        "rigid_transform": { "passed": rigid_ok, "orthogonality_err": orth_err, "roundtrip_err_mm": roundtrip_err },
        "wall_ms": ms,
    });
    (gap_ok && clash_ok && rigid_ok, line, measured)
}

/// `ink verify doctor`: the arithmetic `ink doctor` tests, on its own.
pub(crate) fn cmd_doctor(args: &crate::args::Args, out: &Out) -> Result<ink_verify_cli::CheckVerdict, String> {
    args.positionals(&[])?;
    let (passed, line, measured) = self_test();
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let (version, target) = (env!("CARGO_PKG_VERSION"), format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS));
    let body = json!({
        "version": version,
        "cpu_threads": threads,
        "rust_msrv": env!("CARGO_PKG_RUST_VERSION"),
        "target": target,
    });
    let ms = measured["wall_ms"].as_f64().unwrap_or(0.0);
    out.emit("doctor", passed, with(body, json!({ "self_test": measured })), || {
        format!("ink-verify {version}  ({threads} threads, {target})\nSelf-test: {}  {line} · {ms:.1} ms", verdict(passed))
    })
}
