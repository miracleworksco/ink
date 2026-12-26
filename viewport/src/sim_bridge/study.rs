//! A solved `(study ...)` (finite-cell FEA: thermal or elastic) as a `SimOverlay`.

use super::{bounds_diag, norm3, peak_witness, volume_overlay};
use crate::overlay::{Colormap, ScalarVolume, SimOverlay, VectorOverlay, WitnessSeverity};

/// Convert a solved `ink_sim::SolvedStudy` directly into a `SimOverlay`.
pub fn solved_study_to_overlay(study_name: &str, solved: &ink::sim::SolvedStudy) -> Result<SimOverlay, String> {
    if let Some(why) = &solved.unloaded {
        return Err(why.clone());
    }
    let sol = &solved.sol;
    let gf = sol.grid_fields();
    let h = gf.h as f32;
    let model_diag = bounds_diag(sol.bounds);
    match solved.physics {
        ink::sim::StudyPhysics::Heat { .. } => {
            // Nodal temperature field (°C) on the (nx+1)×(ny+1)×(nz+1) grid.
            let dims = gf.dims.map(|d| (d + 1) as u32);
            // Offset origin by -0.5 * h so voxel centers land exactly on grid nodes.
            let origin_mm = gf.origin.map(|o| (o as f32) - 0.5 * h);
            let vol = ScalarVolume { origin_mm, step_mm: [h, h, h], dims, values: gf.node_values };
            let (min_t, max_t) = vol.finite_range().ok_or_else(|| format!("thermal study '{study_name}' produced no finite temperatures"))?;

            // Locate peak temperature node for hotspot witness + camera focus.
            let mut peak_val = f32::NEG_INFINITY;
            let mut peak_pos = [0.0f32; 3];
            let (nx, ny, nz) = (dims[0] as usize, dims[1] as usize, dims[2] as usize);
            for iz in 0..nz {
                for iy in 0..ny {
                    for ix in 0..nx {
                        let v = vol.values[ix + nx * (iy + ny * iz)];
                        if v.is_finite() && v > peak_val {
                            peak_val = v;
                            peak_pos = [(gf.origin[0] as f32) + ix as f32 * h, (gf.origin[1] as f32) + iy as f32 * h, (gf.origin[2] as f32) + iz as f32 * h];
                        }
                    }
                }
            }
            let wit_r = (0.06 * model_diag).clamp(1.5, 12.0);
            let witnesses = Vec::from_iter(peak_val.is_finite().then(|| {
                peak_witness(
                    format!("{study_name}:peak-temp"),
                    format!("Peak {peak_val:.1} °C"),
                    format!("Maximum solved temperature in study '{study_name}'"),
                    WitnessSeverity::Warning,
                    peak_pos,
                    wit_r,
                    2.5,
                )
            }));
            let id = format!("sim:{study_name}:temperature");
            Ok(SimOverlay { witnesses, ..volume_overlay(id, "Temperature", "°C", (min_t, max_t, None), Colormap::Inferno, vol, false) })
        }
        ink::sim::StudyPhysics::Elastic { .. } => {
            if let Some((hz, _)) = sol.report.modes.first() {
                // The solver scales the first mode to unit peak for display. It has no physical amplitude.
                let dims = gf.dims.map(|d| (d + 1) as u32);
                let origin_mm = gf.origin.map(|o| o as f32 - 0.5 * h);
                let values = gf.node_values.chunks_exact(3).map(|v| v[0].hypot(v[1]).hypot(v[2])).collect();
                let vol = ScalarVolume { origin_mm, step_mm: [h, h, h], dims, values };
                let title = format!("Mode 1 · {hz:.2} Hz · relative motion only");
                return Ok(volume_overlay(format!("sim:{study_name}:mode"), &title, "", (0., 1., None), Colormap::Viridis, vol, false));
            }
            // Cell-centered von Mises stress field (MPa).
            let dims = gf.dims.map(|d| d as u32);
            let origin_mm = gf.origin.map(|o| o as f32);
            let vol = ScalarVolume { origin_mm, step_mm: [h, h, h], dims, values: gf.cell_scalar };
            let (raw_min, raw_max) = vol.finite_range().ok_or_else(|| format!("elastic study '{study_name}' produced no finite stresses"))?;
            let min_s = raw_min.min(0.0);
            let max_s = sol.max_cell_scalar().ok().map(|e| e.value as f32).filter(|v| v.is_finite() && *v > min_s).unwrap_or(raw_max);

            // Applied load & support reaction vectors positioned cleanly on the outer solid surface.
            let vectors = build_fem_force_vectors(&sol.report, &vol, model_diag);

            // Peak stress witness (+ safety factor warning/error if yield strength is known).
            let mut witnesses = Vec::new();
            if let Ok(peak) = sol.max_cell_scalar()
                && peak.value.is_finite()
                && peak.at.iter().all(|v| v.is_finite())
            {
                let (sev, detail) = match solved.yield_strength {
                    Some(ys) if ys > 0.0 => {
                        let sf = ys / peak.value.max(1e-9);
                        let sev = if sf < 1.0 {
                            WitnessSeverity::Error
                        } else if sf < 1.5 {
                            WitnessSeverity::Warning
                        } else {
                            WitnessSeverity::Info
                        };
                        (sev, format!("Peak von Mises {:.1} MPa (yield {:.0} MPa, SF {:.2})", peak.value, ys, sf))
                    }
                    _ => (WitnessSeverity::Warning, format!("Peak von Mises {:.1} MPa in study '{study_name}'", peak.value)),
                };
                let wit_r = (0.045 * model_diag).clamp(1.2, 10.0);
                let label = format!("Peak {:.1} MPa", peak.value);
                witnesses.push(peak_witness(format!("{study_name}:peak-stress"), label, detail, sev, peak.at.map(|v| v as f32), wit_r, 2.5));
            }
            let id = format!("sim:{study_name}:von-mises");
            Ok(SimOverlay { vectors, witnesses, ..volume_overlay(id, "von Mises", "MPa", (min_s, max_s, None), Colormap::Viridis, vol, false) })
        }
    }
}

fn is_inside_scalar_volume(vol: &ScalarVolume, p: [f64; 3]) -> bool {
    let mut idx = [0usize; 3];
    for k in 0..3 {
        let rel = (p[k] - f64::from(vol.origin_mm[k])) / f64::from(vol.step_mm[k]);
        if rel < 0.0 || rel >= vol.dims[k] as f64 {
            return false;
        }
        idx[k] = (rel.floor() as usize).min(vol.dims[k].saturating_sub(1) as usize);
    }
    let (nx, ny) = (vol.dims[0] as usize, vol.dims[1] as usize);
    vol.values.get(idx[0] + nx * (idx[1] + ny * idx[2])).is_some_and(|v| v.is_finite())
}

fn build_fem_force_vectors(report: &ink::sim::Report, vol: &ScalarVolume, model_diag: f32) -> Vec<VectorOverlay> {
    // Neutral studio-calibrated arrow hues so color belongs exclusively to the scalar data.
    let applied_color = [0.93, 0.94, 0.96];
    let reaction_color = [0.70, 0.76, 0.82];
    let drawable = |f: &[f64; 3]| {
        let mag = norm3(*f);
        mag > 1e-6 && mag.is_finite()
    };
    let body_offset = report.applied.len().saturating_sub(report.load_footprints.len());
    let load_at = |i: usize| i.checked_sub(body_offset).and_then(|k| report.load_footprints.get(k)).and_then(Option::as_ref).map_or(report.centroid, |fp| fp.at);
    let fix_at = |i: usize| report.fix_footprints.get(i).and_then(Option::as_ref).map_or(report.centroid, |fp| fp.at);
    let applied = report.applied.iter().enumerate().filter(|(_, (_, f))| drawable(f)).map(|(i, (_, f))| (load_at(i), *f, applied_color));
    let reactions = report.reactions.iter().enumerate().filter(|(_, (_, f))| drawable(f)).map(|(i, (_, f))| (fix_at(i), *f, reaction_color));
    let entries: Vec<([f64; 3], [f64; 3], [f32; 3])> = applied.chain(reactions).collect();
    let max_mag = entries.iter().map(|(_, f, _)| norm3(*f)).fold(0.0f64, f64::max);
    if max_mag <= 0.0 {
        return Vec::new();
    }
    let max_len = (0.16 * model_diag).max(8.0) as f64;
    let step = f64::from(vol.step_mm[0].min(vol.step_mm[1]).min(vol.step_mm[2])).max(0.25) * 0.5;
    let max_march = (0.5 * f64::from(model_diag)).max(20.0);
    entries
        .into_iter()
        .map(|(centroid, f, color)| {
            let mag = norm3(f);
            let dir = [f[0] / mag, f[1] / mag, f[2] / mag];
            let back = |s: f64| [centroid[0] - dir[0] * s, centroid[1] - dir[1] * s, centroid[2] - dir[2] * s];
            // Walk backward along `-dir` from the footprint centroid until exiting the solid,
            // then add a tiny clearance so the cone tip kisses the exact outer surface (never buried/translucent).
            let mut s = 0.0;
            while s < max_march && is_inside_scalar_volume(vol, back(s)) {
                s += step;
            }
            let tip = back(s + step.max(0.4));
            let len = max_len * (mag / max_mag).max(0.40);
            let vec = [dir[0] * len, dir[1] * len, dir[2] * len];
            VectorOverlay { origin_mm: [(tip[0] - vec[0]) as f32, (tip[1] - vec[1]) as f32, (tip[2] - vec[2]) as f32], vector_mm: vec.map(|v| v as f32), color }
        })
        .collect()
}

#[test]
fn an_unloaded_bar_has_no_safety_factor_overlay() {
    let src = r#"(import "std")
        (study press (shape (box 12 4 4)) (elastic (material aluminum-7075))
          (fix wall (+ x 5)) (res 1))"#;
    let mut doc = ink::load_str(src, "bar.ink", std::path::Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
    let ctx = doc.ctx(&[], 0.).unwrap();
    let solved = ink::sim::SolvedStudy::run(&mut doc, &ctx, "press", &Default::default()).unwrap();
    assert_eq!(solved_study_to_overlay("press", &solved).err().as_deref(), Some("study press has no load"));
}

#[test]
fn a_mode_shape_needs_no_load_and_gives_no_safety_factor() {
    for load in ["", "(load tip (force 0 0 -1N) (region (- 5 x)))"] {
        let src = format!(
            r#"(import "std")
        (body bar (shape (box 12 4 4)) (attr material "aluminum-7075"))
        (study press (shape (shape-of bar)) (elastic (material aluminum-7075))
          (fix wall (+ x 5)) {load} (modes 2) (res 1))
        (require safe (min-frequency press > 1Hz))"#
        );
        let mut doc = ink::load_str(&src, "bar.ink", std::path::Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        let ctx = doc.ctx(&[], 0.).unwrap();
        let solved = ink::sim::SolvedStudy::run(&mut doc, &ctx, "press", &Default::default()).unwrap();
        let overlay = solved_study_to_overlay("press", &solved).unwrap();
        assert!(overlay.scalar.is_some());
        assert!(overlay.title.contains("Hz") && overlay.title.contains("relative motion"));
        assert!(overlay.scalar.unwrap().units.is_empty() && overlay.vectors.is_empty());
        assert!(overlay.witnesses.iter().all(|w| !w.detail.contains("SF ")));
    }
}
