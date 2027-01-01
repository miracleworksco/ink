//! Straight axial fastener tool-insertion clearance proofs.
//!
//! Verifies that a straight cylindrical assembly tool (hex driver, screwdriver blade, or
//! nut-driver socket) extending directly along each fastener's head axis clears overhanging
//! obstructions all the way out of the assembly, by the zero-tunneling swept proofs of `super`.

use super::{ToolAccessRequest, engagement_point_on_part};
use crate::fastener::FastenerKind;
use crate::scene::{AssemblyScene, FastenerDrive, PlacedPart};
use crate::tool_access::tools::ToolSpec;
use ink_core::V3;

/// Default straight axial tool cylinder length (mm); withdrawal sweeps all the way past the assembly box.
pub const DEFAULT_INSERTION_LENGTH_MM: f64 = 60.0;

/// Build a straight axial tool-insertion [`ToolAccessRequest`] for `part_idx` along `axis`
/// (defaulting to the fastener's local `+Z` head axis). Returns `(request, tool_dia_mm)`.
pub fn insertion_request_for_part(
    scene: &AssemblyScene,
    part_idx: usize,
    axis: Option<V3>,
    custom_point: Option<V3>,
    tool_length_mm: f64,
) -> Result<(ToolAccessRequest, f64), String> {
    if !(tool_length_mm.is_finite() && tool_length_mm > 0.0) {
        return Err(format!("tool_length_mm must be finite and > 0, got {tool_length_mm}"));
    }
    let p = &scene.parts[part_idx];
    let r = p.pose.r;
    let local_z = [r[0][2], r[1][2], r[2][2]];
    let part_axis = axis.unwrap_or(local_z);
    let [dx, dy, dz] = p.pose.inv_apply_vec(part_axis);
    let aligned = axis.is_none() || (dz > 0.0 && dx.hypot(dy) <= 8.0 * f64::EPSILON * dz);

    let drive = p.tool_drive().or_else(|| infer_drive(p)).ok_or_else(|| format!("No recorded drive or recognizable tool size for '{}'. Supply --tool explicitly.", p.name))?;
    let (tip_label, dia_mm, cavity_dia_mm, floor_local) = match drive {
        FastenerDrive::HexSocket { mm, floor } => (format!("{mm} mm hex driver"), 2.0 * mm / 3.0_f64.sqrt(), 0.0, floor),
        FastenerDrive::ExternalHex { mm, base } => (format!("{mm} mm nut driver"), ToolSpec::socket_clearance_dia_mm(mm), mm, base),
        FastenerDrive::Phillips { size, floor } => (format!("PH{size} driver"), ToolSpec::phillips_blade_dia_mm(size), 0.0, floor),
        FastenerDrive::Pozidriv { size, floor } => (format!("PZ{size} driver"), ToolSpec::pozidriv_blade_dia_mm(size), 0.0, floor),
        FastenerDrive::Torx { size, floor } => (format!("T{size} driver"), ToolSpec::torx_blade_dia_mm(size), 0.0, floor),
        FastenerDrive::Unsupported => {
            return Err(format!("Unsupported drive type, units or size on '{}'. Supply --tool explicitly.", p.name));
        }
    };

    let (point, depth_mm) = match (aligned, custom_point, floor_local) {
        (true, None, Some([fx, fy, fz])) => {
            let mouth = engagement_point_on_part(scene, &p.name, part_axis)?;
            let top = p.pose.inv_apply_point(mouth)[2];
            let span = (top - fz).max(0.0);
            // Keep an external nut driver strictly above the bearing face/plate (0.6x nut height),
            // while a hex bar seats on the socket floor inside the excluded screw head. A cross or Torx
            // tip is narrower than its blade, which starts at the mouth (`ToolSpec::screwdriver_custom`).
            let depth = match drive {
                FastenerDrive::ExternalHex { .. } => 0.6 * span,
                FastenerDrive::HexSocket { .. } => span,
                _ => 0.0,
            };
            let depth = depth.min((tool_length_mm - 1.0).max(0.0));
            (p.pose.apply_point([fx, fy, top]), depth)
        }
        (_, Some(pt), _) => (pt, 0.0),
        _ => (engagement_point_on_part(scene, &p.name, part_axis)?, 0.0),
    };

    let tool = if cavity_dia_mm > 0.0 {
        ToolSpec::hollow_nut_driver_cylinder(&tip_label, dia_mm, cavity_dia_mm, tool_length_mm, depth_mm)?
    } else {
        ToolSpec::insertion_cylinder(&tip_label, dia_mm, tool_length_mm, depth_mm)?
    };
    Ok((ToolAccessRequest::new(p.name.clone(), tool, point, part_axis), dia_mm))
}

fn infer_drive(p: &PlacedPart) -> Option<FastenerDrive> {
    let spec = p.fastener.as_ref()?;
    let d = spec.thread_diameter_mm?;
    let cat = p.catalog_name.as_deref().unwrap_or("").to_ascii_lowercase();
    let leaf = p.name.rsplit('/').next().unwrap_or(&p.name).to_ascii_lowercase();
    let hay = format!("{cat} {leaf}");
    if let Some(drive) = FastenerDrive::external_hex(&hay, d) {
        return Some(drive);
    }
    if spec.kind == FastenerKind::Nut {
        return FastenerDrive::common_nut(d);
    }
    let af = if ["iso4026", "iso4027", "iso4028", "iso4029", "set-screw"].iter().any(|k| hay.contains(k)) {
        [(3.0, 1.5), (4.0, 2.0), (5.0, 2.5), (6.0, 3.0), (8.0, 4.0), (10.0, 5.0)].iter().find_map(|&(t, a)| ((t - d).abs() < 0.05).then_some(a))
    } else if ["din7984", "din7991", "iso7380", "iso10642", "bhcs", "fhcs"].iter().any(|k| hay.contains(k)) {
        [(3.0, 2.0), (4.0, 2.5), (5.0, 3.0), (6.0, 4.0), (8.0, 5.0), (10.0, 6.0), (12.0, 8.0)].iter().find_map(|&(t, a)| ((t - d).abs() < 0.05).then_some(a))
    } else {
        crate::tool_access::tools::CAP_SCREW_KEYS.iter().find_map(|&(t, a)| ((t - d).abs() < 0.05).then_some(a))
    }?;
    Some(FastenerDrive::HexSocket { mm: af, floor: None })
}
