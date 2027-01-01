//! Exact-SDF verification of plastic bosses and pilot holes hosting catalog heat-set inserts.
//!
//! Checks every catalog `family = "heat-set"` insert hosted in a `3d-print` or `molded-plastic`
//! part against its vendor installation limits (`hole-diameter`, `blind-hole-depth-min` /
//! `hole-bottom`, `wall-min`, and `boss-od-min` / `boss-od`), reporting exact world witness
//! coordinates and actionable repair hints:
//! - `heat_set_missing_pilot_hole`: host solid fills the insert's core (no pilot cavity cut).
//! - `heat_set_undersized_pilot_hole`: pilot bore is too small for the insert's pilot lead-in.
//! - `heat_set_oversized_pilot_hole`: pilot bore exceeds the insert's outer knurl diameter.
//! - `heat_set_thin_boss_wall`: surrounding radial boss wall (or boss OD) is below vendor minimum,
//!   or the boss stops short of the insert's embedded length.
//! - `heat_set_shallow_pilot_hole`: blind hole floor is shallower than `blind-hole-depth-min`
//!   (missing bottom melt pocket for displaced plastic).
//! - `heat_set_thin_plate`: a through hole in less material than the maker asks for
//!   (`through-hole-depth-min` or `material-thickness-min`).

use super::geom::PartField;
use super::{DfmDiagnostic, DfmSeverity, PartCtx, diag, fmt_pt};
use crate::scene::{HeatSetMount, PlacedPart};

use ink_core::V3;

pub(super) const UNRESOLVED: &str = "heat_set_unmeasured";

pub(super) fn check(ctx: &PartCtx, field: &PartField) -> Vec<DfmDiagnostic> {
    let mut out = Vec::new();
    for ins in &ctx.scene.parts {
        if ins.id == ctx.idx {
            continue;
        }
        let Some(mount) = ins.heat_set.as_deref() else {
            continue;
        };
        check_one(field, &ctx.scene.parts[ctx.idx], ins, mount, &mut out);
    }
    out
}

fn check_one(field: &PartField, host: &PlacedPart, ins: &PlacedPart, mount: &HeatSetMount, out: &mut Vec<DfmDiagnostic>) {
    let l = mount.installed_length_mm;
    let hole = mount.hole_dia_mm;
    let pilot = hole.map_or_else(|| "a pilot hole".into(), |d| format!("a {d:.2} mm pilot hole"));
    let r_outer = 0.5 * mount.outer_dia_mm;
    let world = |x: f64, y: f64, z: f64| ins.pose.apply_point([x, y, z]);
    let center = world(0., 0., l / 2.);
    if ins.world_aabb.intersect(&field.aabb).is_none() {
        return;
    }
    let cat_name = ins.catalog_name.as_deref().unwrap_or("heat-set insert");
    // 1. Check whether the host part fills the insert's core (missing pilot hole).
    let core_r = hole.map_or(0., |d| 0.125 * d);
    let core_pts: [[f64; 2]; 5] = [[0.0, 0.0], [core_r, 0.0], [-core_r, 0.0], [0.0, core_r], [0.0, -core_r]];
    let mut core_hit: Option<V3> = None;
    for frac in [0.15, 0.325, 0.50, 0.675, 0.85] {
        let z = frac * l;
        for [cx, cy] in core_pts {
            let p = world(cx, cy, z);
            if field.f(p) < -1e-4 {
                core_hit = Some(p);
                break;
            }
        }
        if core_hit.is_some() {
            break;
        }
    }
    if let Some(witness) = core_hit {
        let depth_note = mount.blind_depth_min_mm.map_or_else(String::new, |d| format!(" and at least {d:.2} mm deep"));
        out.push(diag(
            DfmSeverity::Error,
            "heat_set_missing_pilot_hole",
            &field.name,
            format!("{} requires {pilot}{depth_note}", ins.name),
            0.0,
            hole.unwrap_or_default(),
            "mm",
            witness,
            format!("No pilot hole cut in '{}' for heat-set insert '{}' ({cat_name}): solid material fills the insert core at {}.", field.name, ins.name, fmt_pt(witness)),
            format!("Cut {pilot}{depth_note} aligned with '{}'.", ins.name),
        ));
        return;
    }

    // A lid beyond the seat is not a host. A part around only one
    // end can still leave a knurl unsupported.
    let here = |p| field.f(ins.pose.apply_point(p));
    let Some(seat) = mount.measure(&here, center) else {
        let surrounds = |z| {
            (0..24)
                .filter(|&j| {
                    let (x, y) = (std::f64::consts::TAU * j as f64 / 24.).sin_cos();
                    here([x * r_outer, y * r_outer, z]) < 0.
                })
                .count()
                >= 12
        };
        let held = [0.2, 0.5, 0.8].map(|h| surrounds(h * l));
        if held.contains(&true) {
            let (severity, code) = if held.contains(&false) { (DfmSeverity::Error, "heat_set_thin_boss_wall") } else { (DfmSeverity::Warning, UNRESOLVED) };
            out.push(diag(
                severity,
                code,
                &field.name,
                "a continuous wall around the insert",
                0.,
                mount.wall_min_mm.unwrap_or_default(),
                "mm",
                center,
                format!("Could not follow the wall around '{}' over its full {l:.2} mm length.", ins.name),
                "Check the hole and the support around the entire insert.",
            ));
        }
        return;
    };
    check_seat(host, ins, mount, &seat, out);
}

pub(crate) fn check_seat(host: &PlacedPart, ins: &PlacedPart, mount: &HeatSetMount, seat: &ink::lang::heat_set::Seat, out: &mut Vec<DfmDiagnostic>) {
    let center = ins.pose.apply_point([0., 0., mount.installed_length_mm / 2.]);
    let hole = mount.hole_dia_mm;
    let pilot = hole.map_or_else(|| "a pilot hole".into(), |d| format!("a {d:.2} mm pilot hole"));
    let cat_name = ins.catalog_name.as_deref().unwrap_or("heat-set insert");
    let material = host.material.as_deref().or(host.record_material.as_deref());
    let class = material.and_then(ink::lang::heat_set::host_class);
    if class != Some("plastic") {
        let (severity, code) = if class == Some("metal") { (DfmSeverity::Error, "heat_set_metal") } else { (DfmSeverity::Warning, UNRESOLVED) };
        out.push(diag(
            severity,
            code,
            &host.name,
            "thermoplastic host",
            0.,
            0.,
            "",
            center,
            format!("'{}' needs a thermoplastic host. The material of '{}' is {}.", ins.name, host.name, material.unwrap_or("unstated")),
            "Use a thermoplastic and state it with (attr material ...).",
        ));
    }
    use crate::scene::PilotFit;
    let err = mount.roundoff(center);
    if seat.offset > err {
        out.push(diag(
            DfmSeverity::Warning,
            UNRESOLVED,
            &host.name,
            "align the insert",
            seat.offset,
            0.,
            "mm",
            center,
            format!("'{}' sits {:.6} mm off the hole axis.", ins.name, seat.offset),
            "Align the insert with the hole.",
        ));
    }
    let min_d = seat.diameter;
    let min_bore_pt = ins.pose.apply_point(seat.rim);
    let fit = if seat.round { mount.pilot_fit(min_d, center) } else { PilotFit::Unknown };
    let bore_oversized = matches!(fit, PilotFit::TooWide(_));
    if let PilotFit::TooWide(limit) = fit {
        let rule = if limit == mount.outer_dia_mm { "narrower than the knurl" } else { "at most the recorded maximum" };
        out.push(diag(
            DfmSeverity::Error,
            "heat_set_oversized_pilot_hole",
            &host.name,
            format!("{} pilot hole {rule} ({limit:.2} mm)", ins.name),
            min_d,
            limit,
            "mm",
            min_bore_pt,
            format!("The pilot hole for '{}' ({cat_name}) in '{}' is {min_d:.3} mm. It must be {rule} ({limit:.3} mm).", ins.name, host.name),
            format!("Cut {pilot} to the maker's limits."),
        ));
    } else if let PilotFit::TooNarrow(min) = fit {
        out.push(diag(
            DfmSeverity::Error,
            "heat_set_undersized_pilot_hole",
            &host.name,
            format!("{} pilot hole must admit the pilot", ins.name),
            min_d,
            min,
            "mm",
            min_bore_pt,
            format!("The pilot hole for '{}' ({cat_name}) in '{}' narrows to {min_d:.3} mm, below {min:.3} mm.", ins.name, host.name),
            format!("Cut {pilot} to the maker's limits."),
        ));
    } else if matches!(fit, PilotFit::Nominal) {
        out.push(diag(
            DfmSeverity::Info,
            "heat_set_nominal",
            &host.name,
            "nominal pilot hole",
            min_d,
            min_d,
            "mm",
            min_bore_pt,
            format!("The {min_d:.3} mm hole for '{}' is the maker's size. It states no tolerance.", ins.name),
            "Use the maker's size.",
        ));
    } else if matches!(fit, PilotFit::Unknown) {
        let advice = hole.map_or_else(|| "The maker gives no hole diameter.".into(), |d| format!("The maker recommends {d:.3} mm and gives no tolerance covering this size."));
        let varies = if seat.round { "" } else { " The bore varies around the insert." };
        out.push(diag(
            DfmSeverity::Warning,
            UNRESOLVED,
            &host.name,
            format!("{} pilot hole limits", ins.name),
            min_d,
            hole.unwrap_or_default(),
            "mm",
            min_bore_pt,
            format!("The pilot hole for '{}' is {min_d:.3} mm. {advice}{varies}{}", ins.name, mount.guidance(host.process.as_deref() == Some("fdm"))),
            "Give the maker's hole limits in the installation record.",
        ));
    }

    if host.is_catalog && host.process.is_none() || matches!(host.process.as_deref(), Some("buy" | "bought" | "cots" | "purchased")) {
        return;
    }
    if seat.interrupted && !bore_oversized {
        out.push(diag(
            DfmSeverity::Warning,
            UNRESOLVED,
            &host.name,
            "support up to the top",
            0.,
            0.,
            "",
            center,
            format!("The bore does not support '{}' up to its top.", ins.name),
            "Check the entrance and any grooves.",
        ));
    }
    if !bore_oversized
        && let Some(wall) = mount.wall_limit(min_d)
        && seat.wall < wall - err
    {
        let od = min_d + 2. * wall;
        out.push(diag(
            DfmSeverity::Error,
            "heat_set_thin_boss_wall",
            &host.name,
            "maker's wall recommendation",
            seat.wall,
            wall,
            "mm",
            ins.pose.apply_point(seat.edge),
            format!("The wall around '{}' is {:.3} mm. The maker advises {wall:.3} mm.", ins.name, seat.wall),
            format!("Increase the boss diameter to at least {od:.2} mm or move the hole away from the edge."),
        ));
    }
    if let Some(t) = seat.through
        && t < mount.installed_length_mm - err
    {
        out.push(diag(
            DfmSeverity::Error,
            "heat_set_blocked",
            &host.name,
            "material thickness",
            t,
            mount.installed_length_mm,
            "mm",
            center,
            format!("The through hole in '{}' has {t:.6} mm of material for a {:.3} mm insert.", host.name, mount.installed_length_mm),
            "Use a shorter insert or a thicker boss.",
        ));
    } else if let (Some(t), Some(min)) = (seat.through, mount.through_min_mm)
        && t < min - err
    {
        // A shortened bore does not show that the plate itself is thin.
        let (severity, code, why) = if seat.eased {
            (DfmSeverity::Warning, UNRESOLVED, " An opening below shortens the bore. Check the plate thickness.")
        } else {
            (DfmSeverity::Error, "heat_set_thin_plate", " The plate is too thin.")
        };
        out.push(diag(
            severity,
            code,
            &host.name,
            "maker's minimum thickness for a through hole",
            t,
            min,
            "mm",
            center,
            format!("The through hole for '{}' has {t:.6} mm of material. The maker asks for at least {min:.3} mm.{why}", ins.name),
            "Use a shorter insert or a thicker boss.",
        ));
    }
    if let (Some(depth), Some(min)) = (seat.depth, mount.blind_depth_min_mm.or(seat.blocked.then_some(mount.installed_length_mm)))
        && depth < min - err
    {
        let more = if seat.continues {
            " A narrower hole continues below."
        } else if seat.opens {
            " The wall opens there."
        } else {
            ""
        };
        out.push(diag(
            DfmSeverity::Error,
            if seat.blocked { "heat_set_blocked" } else { "heat_set_shallow_pilot_hole" },
            &host.name,
            "maker's pilot depth",
            depth,
            min,
            "mm",
            ins.pose.apply_point(seat.floor),
            format!("The hole for '{}' stays at full diameter for {depth:.6} mm. The maker advises {min:.3} mm.{more}", ins.name),
            "Deepen the full-diameter hole or check the clearance below it.",
        ));
    }
}
