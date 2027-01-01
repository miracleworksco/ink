//! Export `ink-verify` check results into Ink's unified `SimOverlay` visualization contract
//! so clashes, parts too close, keep-out violations, and thin
//! walls appear in the viewer with highlights and camera focus at the reported locations.

use super::mid as mid3;
use crate::interfere;
use crate::manifest::VerifyReport;
use crate::scene::AssemblyScene;
use crate::types::Aabb;
use ink_core::V3;
use ink_core::v3::{norm, sub};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// Maximum thin-wall spots exported per part.
const MAX_WALL_SPOTS_PER_PART: usize = 12;

fn f32_v3(p: V3) -> [f32; 3] {
    [p[0] as f32, p[1] as f32, p[2] as f32]
}

fn dist3(a: V3, b: V3) -> f64 {
    norm(sub(b, a))
}

fn scene_diag(scene: &AssemblyScene) -> f64 {
    let bb = scene.parts.iter().filter(|p| p.world_aabb.is_valid()).fold(Aabb::empty(), |acc, p| acc.union(&p.world_aabb));
    let d = if bb.is_valid() { bb.diag() } else { 0.0 };
    if d.is_finite() && d > 1e-3 { d } else { 100.0 }
}

fn witness_geometry(a: V3, b: V3) -> Value {
    if dist3(a, b) > 1e-4 { json!({ "kind": "segment", "a_mm": f32_v3(a), "b_mm": f32_v3(b) }) } else { json!({ "kind": "point", "at_mm": f32_v3(a) }) }
}

/// Render a `VerifyReport` into a `SimOverlay` JSON document for the viewer.
pub fn render_sim_overlay_json(scene: &AssemblyScene, report: &VerifyReport) -> String {
    let diag = scene_diag(scene);
    let base_radius = (0.04 * diag).clamp(1.2, 12.0) as f32;
    let mut witnesses: Vec<Value> = Vec::new();

    // 1. What `ink interfere` did not pass.
    for (idx, f) in report.interfere.iter().flat_map(interfere::findings).enumerate() {
        let Some([a, b]) = f.place(scene) else { continue };
        let radius = (0.6 * dist3(a, b) as f32).max(base_radius);
        witnesses.push(json!({
            "id": format!("{}:{idx}:{}", f.kind, f.parts.join(":")),
            "label": format!("{} ({}: {})", f.subject(), f.kind, f.measure),
            "detail": f.detail,
            "severity": if f.fails() { "error" } else { "warning" },
            "geometry": witness_geometry(a, b),
            "radius_mm": radius,
            "parts": f.parts.iter().filter(|p| scene.name_to_index.contains_key(*p)).collect::<Vec<_>>(),
            "camera_focus": {
                "target_mm": f32_v3(mid3(a, b)),
                "radius_mm": (radius * 2.4).max(3.0),
            }
        }));
    }

    // 2. Thin-wall spots (witness segments) + per-part minimum wall thickness scalar map
    // (avoids voxel aliasing on thin walls per SIM_OVERLAY.md).
    let mut part_wall_mm: BTreeMap<String, f32> = BTreeMap::new();
    for (wi, w) in report.wall_results.iter().enumerate() {
        if w.thinnest_measured_mm.is_finite() {
            part_wall_mm.insert(w.part.clone(), w.thinnest_measured_mm as f32);
        }
        let sev = if w.passed == Some(false) { "error" } else { "warning" };
        let mut spots: Vec<_> = w.thin_spots.iter().collect();
        spots.sort_by(|a, b| a.thickness_mm.total_cmp(&b.thickness_mm));
        for (si, s) in spots.into_iter().take(MAX_WALL_SPOTS_PER_PART).enumerate() {
            if !s.point_a.iter().chain(&s.point_b).all(|c| c.is_finite()) {
                continue;
            }
            let center = mid3(s.point_a, s.point_b);
            let radius = (s.thickness_mm as f32 * 1.5).max(base_radius * 0.75);
            witnesses.push(json!({
                "id": format!("wall:{wi}:{si}:{}", w.part),
                "label": format!("{} wall {:.3} mm", w.part, s.thickness_mm),
                "detail": format!("Measured opposing-surface wall thickness {:.3} mm", s.thickness_mm),
                "severity": sev,
                "geometry": witness_geometry(s.point_a, s.point_b),
                "radius_mm": radius,
                "parts": [w.part],
                "camera_focus": {
                    "target_mm": f32_v3(center),
                    "radius_mm": (radius * 2.6).max(3.0),
                }
            }));
        }
        if w.thin_spots.is_empty()
            && w.passed == Some(false)
            && let (Some(a), Some(b)) = (w.worst_point_a, w.worst_point_b)
            && a.iter().chain(&b).all(|c| c.is_finite())
        {
            let center = mid3(a, b);
            let radius = (w.thinnest_measured_mm as f32 * 1.5).max(base_radius * 0.75);
            witnesses.push(json!({
                "id": format!("wall:{wi}:worst:{}", w.part),
                "label": format!("{} wall {:.3} mm", w.part, w.thinnest_measured_mm),
                "detail": format!("Thinnest measured wall {:.3} mm", w.thinnest_measured_mm),
                "severity": "error",
                "geometry": witness_geometry(a, b),
                "radius_mm": radius,
                "parts": [w.part],
                "camera_focus": {
                    "target_mm": f32_v3(center),
                    "radius_mm": (radius * 2.6).max(3.0),
                }
            }));
        }
    }

    // Optional per-part scalar overlay when wall checks ran across parts.
    let scalar = if !part_wall_mm.is_empty() {
        let lo = part_wall_mm.values().copied().fold(f32::INFINITY, f32::min);
        let hi = part_wall_mm.values().copied().fold(f32::NEG_INFINITY, f32::max);
        let mut map = Map::new();
        for (k, v) in part_wall_mm {
            map.insert(k, json!(v));
        }
        Some(json!({
            "units": "mm",
            "min": lo,
            "max": if hi > lo { hi } else { lo + 1.0 },
            "colormap": "viridis",
            "opacity": 0.9,
            "part_values": map,
        }))
    } else {
        None
    };

    let title = if report.interfere.is_some() && !report.wall_results.is_empty() {
        "Verification"
    } else if !report.wall_results.is_empty() {
        "Wall Thickness"
    } else {
        "Clearance"
    };

    let doc = json!({
        "id": "verify:report",
        "title": title,
        "visible": true,
        "scalar": scalar,
        "vectors": [],
        "polylines": [],
        "witnesses": witnesses,
    });
    serde_json::to_string_pretty(&doc).unwrap_or_else(|_| "{}".into())
}
