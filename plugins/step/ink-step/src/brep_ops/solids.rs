//! 3D SolidCore primitives, extrusions, revolves, halfspaces, and 3D boolean edge blends.

use std::f64::consts::{FRAC_PI_2, PI, TAU};

use cad_values::{Plane, Region2, Seg2, Vec2, Vec3};
use solidcore_ops::affine;
use solidcore_ops::blend::{self, Blend, BlendOptions, Corners, Turn};
use solidcore_ops::boolean::{self, BooleanOp};
use solidcore_ops::prism;
use solidcore_ops::sweep;
use solidcore_ops::{Body, Order, make_box, make_cone, make_cylinder, make_sphere, make_torus};

use crate::math::{cross3, norm3};

use super::{Mat4, mat_mul, mat_translate};

pub fn prim_box(sx: f64, sy: f64, sz: f64) -> Result<Body, String> {
    make_box([-sx * 0.5, -sy * 0.5, -sz * 0.5], [sx, sy, sz]).map_err(|e| format!("make_box: {e}"))
}

pub fn prim_rounded_box(sx: f64, sy: f64, sz: f64, r: f64) -> Result<Body, String> {
    if !(sx.is_finite() && sy.is_finite() && sz.is_finite() && r.is_finite()) {
        return Err(format!("rounded-box requires finite arguments, got ({sx}, {sy}, {sz}, {r})"));
    }
    if r <= 1e-9 {
        return prim_box(sx, sy, sz);
    }
    let s = [sx, sy, sz];
    let h = [0.5 * sx - r, 0.5 * sy - r, 0.5 * sz - r];
    // Ink's `(rounded-box sx sy sz r)` is `(- (box (sx - 2r) (sy - 2r) (sz - 2r)) r)`.
    // On any axis where `h[i] < 0`, `|p_i| - h[i] = |p_i| + d[i] > 0` everywhere, so the
    // level set is non-empty iff `d_x^2 + d_y^2 + d_z^2 < r^2`.
    let d = [(-h[0]).max(0.0), (-h[1]).max(0.0), (-h[2]).max(0.0)];
    if d[0] * d[0] + d[1] * d[1] + d[2] * d[2] >= r * r - 1e-12 {
        return Err(format!("rounded-box ({sx}, {sy}, {sz}, r={r}) has no interior"));
    }
    let blend_box = |bx: f64, by: f64, bz: f64| -> Result<Body, String> {
        let b = prim_box(bx, by, bz)?;
        let (_, order) = b.to_record().map_err(|e| format!("to_record: {e}"))?;
        let edges: Vec<usize> = (0..order.edges.len()).collect();
        let sizes = vec![r; edges.len()];
        let opts = BlendOptions { turn: Turn::Auto, ..Default::default() };
        blend::blend_ordered(&b, &order, Blend::Round, &edges, &sizes, &[], Corners::Filled, opts).map_err(|e| format!("rounded-box blend: {}", blend_error(&e)))?;
        Ok(b)
    };
    if h.iter().all(|&hi| hi > 0.02 * r)
        && let Ok(b) = blend_box(sx, sy, sz)
    {
        return Ok(b);
    }
    // Exact analytic construction when one or more axes have `r >= 0.5 * s[i]` (or sit within
    // SolidCore's edge-blend margin of half-thickness):
    // Expand every tight/collapsed axis `i` (`h[i] < 0.25 * r`) to `s_safe[i] = 4 * r`
    // (`h_safe[i] = r`), blend that well-conditioned box, then fold each expanded axis back to
    // exact `h[i]` using `shift = r - h[i]`:
    //   - `h[i] < -1e-5`: `B(-shift) ∩ B(+shift)` (strictly transverse ridge at `p_i = 0`,
    //     matching `max(|p_i + shift| - r, |p_i - shift| - r) = |p_i| - h[i]` everywhere).
    //   - `-1e-5 <= h[i] < 0.25 * r`: `(B(-shift) ∩ {p_i >= 0}) ∪ mirror_i(...)` (exact planar
    //     join at `p_i = 0`, avoiding tangent overlap).
    let mut s_safe = s;
    let mut fold_axes = Vec::new();
    for i in 0..3 {
        if h[i] < 0.25 * r {
            s_safe[i] = 4.0 * r;
            fold_axes.push((i, r - h[i], h[i]));
        }
    }
    let mut body = blend_box(s_safe[0], s_safe[1], s_safe[2])?;
    for (ax, shift, hi) in fold_axes {
        let mut neg_t = [0.0; 3];
        neg_t[ax] = -shift;
        if hi < -1e-5 {
            let b_neg = body.copy().map_err(|e| format!("rounded-box copy: {e}"))?;
            b_neg.transform(&mat_translate(neg_t[0], neg_t[1], neg_t[2])).map_err(|e| format!("rounded-box shift: {e}"))?;
            let b_pos = body;
            b_pos.transform(&mat_translate(-neg_t[0], -neg_t[1], -neg_t[2])).map_err(|e| format!("rounded-box shift: {e}"))?;
            body = boolean::boolean(b_neg, b_pos, BooleanOp::Intersect)
                .map_err(|e| format!("rounded-box intersect: {e}"))?
                .ok_or_else(|| "rounded-box intersect produced empty body".to_string())?;
        } else {
            body.transform(&mat_translate(neg_t[0], neg_t[1], neg_t[2])).map_err(|e| format!("rounded-box shift: {e}"))?;
            let mut n = [0.0; 3];
            n[ax] = -1.0;
            let reach = s_safe[0].max(s_safe[1]).max(s_safe[2]) + shift + r + 10.0;
            let hs = make_halfspace_box_with_reach(n, 0.0, reach)?;
            let half = boolean::boolean(body, hs, BooleanOp::Intersect)
                .map_err(|e| format!("rounded-box half clip: {e}"))?
                .ok_or_else(|| "rounded-box half clip produced empty body".to_string())?;
            let mirrored = half.copy().map_err(|e| format!("rounded-box mirror copy: {e}"))?;
            let mm = super::mat_mirror_axis(ax)?;
            mirrored.transform(&mm).map_err(|e| format!("rounded-box mirror: {e}"))?;
            body = boolean::union_all(vec![half, mirrored]).map_err(|e| format!("rounded-box mirror union: {e}"))?;
        }
    }
    Ok(body)
}

pub fn prim_sphere(r: f64) -> Result<Body, String> {
    make_sphere([0.0; 3], r).map_err(|e| format!("make_sphere: {e}"))
}

pub fn prim_cylinder(axis: char, r: f64, h: f64) -> Result<Body, String> {
    let b = make_cylinder([0.0, 0.0, -h * 0.5], r, h).map_err(|e| format!("make_cylinder: {e}"))?;
    match axis {
        'z' | 'Z' => Ok(b),
        'x' | 'X' => {
            let m = affine::rotation([0.0; 3], [0.0, 1.0, 0.0], FRAC_PI_2).map_err(|e| format!("rot: {e}"))?;
            b.transform(&m).map_err(|e| format!("trsf: {e}"))?;
            Ok(b)
        }
        'y' | 'Y' => {
            let m = affine::rotation([0.0; 3], [1.0, 0.0, 0.0], -FRAC_PI_2).map_err(|e| format!("rot: {e}"))?;
            b.transform(&m).map_err(|e| format!("trsf: {e}"))?;
            Ok(b)
        }
        _ => Err(format!("unknown cylinder axis {axis}")),
    }
}

pub fn prim_cone_z(r0: f64, r1: f64, z0: f64, z1: f64) -> Result<Body, String> {
    let h = z1 - z0;
    if h <= 0.0 {
        return Err(format!("cone-z requires z1 > z0, got ({z0}, {z1})"));
    }
    if (r0 - r1).abs() < 1e-9 {
        make_cylinder([0.0, 0.0, z0], r0, h).map_err(|e| format!("cone-z equal cyl: {e}"))
    } else if r0 < 1e-9 && r1 > 0.0 {
        // Flip inverted tip-at-bottom cone
        let b = make_cone([0.0, 0.0, 0.0], r1, 0.0, h).map_err(|e| format!("cone-z inv: {e}"))?;
        let rot = affine::rotation([0.0; 3], [1.0, 0.0, 0.0], PI).map_err(|e| format!("rot: {e}"))?;
        let m = mat_mul(&rot, &mat_translate(0.0, 0.0, z1));
        b.transform(&m).map_err(|e| format!("trsf: {e}"))?;
        Ok(b)
    } else {
        make_cone([0.0, 0.0, z0], r0, r1, h).map_err(|e| format!("make_cone: {e}"))
    }
}

pub fn prim_torus_z(major: f64, minor: f64) -> Result<Body, String> {
    make_torus([0.0; 3], major, minor).map_err(|e| format!("make_torus: {e}"))
}

/// Exact sector of `torus-z(major, minor)` spanning azimuth `[a0, a1]` (radians about +Z,
/// `0 < a1 - a0 < 2*pi`). Revolved directly from the exact meridian circle split into four
/// 90° arcs, avoiding 3D torus-plane SSI conic NURBS precision issues.
pub fn prim_torus_z_sector(major: f64, minor: f64, a0: f64, a1: f64) -> Result<Body, String> {
    let span = a1 - a0;
    if !(major > minor + 1e-9 && minor > 1e-9 && span > 1e-6 && span < TAU - 1e-6) {
        return Err(format!("torus-z sector invalid parameters (major={major}, minor={minor}, span={span})"));
    }
    let (ca, sa) = (a0.cos(), a0.sin());
    let rad_ref = [ca, sa, 0.0];
    let ax = [sa, -ca, 0.0];
    let center = [major * ca, major * sa, 0.0];
    let curves: Vec<sweep::Curve> = (0..4)
        .map(|k| {
            let s0 = (k as f64) * FRAC_PI_2;
            sweep::Curve::Arc { center, axis: ax, reference: rad_ref, radius: minor, start: s0, end: s0 + FRAC_PI_2 }
        })
        .collect();
    sweep::revolve(&curves, [0.0; 3], [0.0, 0.0, 1.0], span, true).map_err(|e| format!("torus-z sector revolve: {e}"))
}

/// Exact rounded-top (or rounded-bottom when `z_dir < 0`) cylinder:
/// `{ hypot(max(0, rho - r_flat), max(0, z_dir * (z - z_shoulder))) <= fillet }` clipped to
/// `z in [z_lo, z_hi]`. Revolved directly in two 180° half-turns at `center_xy`.
pub fn prim_capped_cyl_z(center_xy: [f64; 2], r_flat: f64, z_shoulder: f64, fillet: f64, z_dir: f64, z_lo: f64, z_hi: f64) -> Result<Body, String> {
    if !(r_flat >= -1e-9 && fillet > 1e-9 && z_hi > z_lo + 1e-9) {
        return Err("invalid capped cylinder parameters".into());
    }
    let r_flat = r_flat.max(0.0);
    let r_outer = r_flat + fillet;
    let [cx, cy] = center_xy;
    let (z_cap_lo, z_cap_hi) = if z_dir > 0.0 { (z_lo, z_hi.min(z_shoulder + fillet)) } else { (z_lo.max(z_shoulder - fillet), z_hi) };
    if z_cap_hi <= z_cap_lo + 1e-9 {
        return Err("capped cylinder z clip is empty".into());
    }
    // Pure cylinder when the clipped range never enters the filleted cap zone.
    if (z_dir > 0.0 && z_cap_hi <= z_shoulder + 1e-9) || (z_dir < 0.0 && z_cap_lo >= z_shoulder - 1e-9) {
        return make_cylinder([cx, cy, z_cap_lo], r_outer, z_cap_hi - z_cap_lo).map_err(|e| format!("capped-cyl cylinder: {e}"));
    }
    let half = |side: f64| -> Result<Body, String> {
        let ax = if side > 0.0 { [0.0, -1.0, 0.0] } else { [0.0, 1.0, 0.0] };
        let r_ref = [side, 0.0, 0.0];
        let mut curves = Vec::with_capacity(6);
        if z_dir > 0.0 {
            let a0 = ((z_cap_lo - z_shoulder) / fillet).clamp(0.0, 1.0).asin();
            let a1 = ((z_cap_hi - z_shoulder) / fillet).clamp(0.0, 1.0).asin();
            let r_bot = if z_cap_lo <= z_shoulder + 1e-9 { r_outer } else { r_flat + fillet * a0.cos() };
            let r_top = r_flat + fillet * a1.cos();
            if r_bot > 1e-9 {
                curves.push(sweep::Curve::Line { start: [cx, cy, z_cap_lo], end: [cx + side * r_bot, cy, z_cap_lo] });
            }
            if z_cap_lo < z_shoulder - 1e-9 {
                curves.push(sweep::Curve::Line { start: [cx + side * r_outer, cy, z_cap_lo], end: [cx + side * r_outer, cy, z_shoulder] });
            }
            if a1 - a0 > 1e-9 {
                curves.push(sweep::Curve::Arc { center: [cx + side * r_flat, cy, z_shoulder], axis: ax, reference: r_ref, radius: fillet, start: a0, end: a1 });
            }
            if r_top > 1e-9 {
                curves.push(sweep::Curve::Line { start: [cx + side * r_top, cy, z_cap_hi], end: [cx, cy, z_cap_hi] });
            }
            curves.push(sweep::Curve::Line { start: [cx, cy, z_cap_hi], end: [cx, cy, z_cap_lo] });
        } else {
            let a0 = ((z_cap_lo - z_shoulder) / fillet).clamp(-1.0, 0.0).asin();
            let a1 = ((z_cap_hi - z_shoulder) / fillet).clamp(-1.0, 0.0).asin();
            let r_bot = r_flat + fillet * a0.cos();
            let r_top = if z_cap_hi >= z_shoulder - 1e-9 { r_outer } else { r_flat + fillet * a1.cos() };
            if r_bot > 1e-9 {
                curves.push(sweep::Curve::Line { start: [cx, cy, z_cap_lo], end: [cx + side * r_bot, cy, z_cap_lo] });
            }
            if a1 - a0 > 1e-9 {
                curves.push(sweep::Curve::Arc { center: [cx + side * r_flat, cy, z_shoulder], axis: ax, reference: r_ref, radius: fillet, start: a0, end: a1 });
            }
            if z_cap_hi > z_shoulder + 1e-9 {
                curves.push(sweep::Curve::Line { start: [cx + side * r_outer, cy, z_shoulder], end: [cx + side * r_outer, cy, z_cap_hi] });
            }
            if r_top > 1e-9 {
                curves.push(sweep::Curve::Line { start: [cx + side * r_top, cy, z_cap_hi], end: [cx, cy, z_cap_hi] });
            }
            curves.push(sweep::Curve::Line { start: [cx, cy, z_cap_hi], end: [cx, cy, z_cap_lo] });
        }
        sweep::revolve(&curves, [cx, cy, z_shoulder], [0.0, 0.0, 1.0], PI, true).map_err(|e| format!("capped-cyl revolve: {e}"))
    };
    boolean::union_all(vec![half(1.0)?, half(-1.0)?]).map_err(|e| format!("capped-cyl union: {e}"))
}

/// Exact filled rounded disc `{ hypot(max(0, rho - major), z - cz) <= minor }` centered at
/// `center = [cx, cy, cz]` and optionally clipped to `z in [z_lo, z_hi]`: flat top/bottom discs
/// joined by a toroidal rim of radius `minor`. Built directly from the exact clipped 2D meridian
/// revolved in two 180° half-turns (matching `bevelled_disc`) so every horizontal cut is an
/// exact revolved circle with zero NURBS-plane SSI or post-build translation drift.
pub fn prim_rounded_disc_z_clipped(center: [f64; 3], major: f64, minor: f64, z_lo: f64, z_hi: f64) -> Result<Body, String> {
    if !(major.is_finite() && minor.is_finite() && minor > 1e-9) {
        return Err(format!("rounded-disc requires positive minor radius, got ({major}, {minor})"));
    }
    let [cx, cy, cz] = center;
    let dz0 = (z_lo - cz).clamp(-minor, minor);
    let dz1 = (z_hi - cz).clamp(-minor, minor);
    if dz1 <= dz0 + 1e-9 {
        return Err("rounded-disc z clip resulted in empty solid".into());
    }
    if major <= 1e-9 && dz0 <= -minor + 1e-9 && dz1 >= minor - 1e-9 {
        let s = prim_sphere(minor)?;
        if center != [0.0; 3] {
            s.transform(&mat_translate(cx, cy, cz)).map_err(|e| format!("rounded-disc sphere move: {e}"))?;
        }
        return Ok(s);
    }
    let a0 = (dz0 / minor).clamp(-1.0, 1.0).asin();
    let a1 = (dz1 / minor).clamp(-1.0, 1.0).asin();
    let r0 = major + minor * a0.cos();
    let r1 = major + minor * a1.cos();
    let z0_pt = cz + dz0;
    let z1_pt = cz + dz1;
    let half = |side: f64| -> Result<Body, String> {
        let ax = if side > 0.0 { [0.0, -1.0, 0.0] } else { [0.0, 1.0, 0.0] };
        let r_ref = [side, 0.0, 0.0];
        let mut curves = Vec::with_capacity(5);
        if r0 > 1e-9 {
            curves.push(sweep::Curve::Line { start: [cx, cy, z0_pt], end: [cx + side * r0, cy, z0_pt] });
        }
        if a1 - a0 > FRAC_PI_2 + 1e-6 {
            let am = 0.5 * (a0 + a1);
            curves.push(sweep::Curve::Arc { center: [cx + side * major, cy, cz], axis: ax, reference: r_ref, radius: minor, start: a0, end: am });
            curves.push(sweep::Curve::Arc { center: [cx + side * major, cy, cz], axis: ax, reference: r_ref, radius: minor, start: am, end: a1 });
        } else {
            curves.push(sweep::Curve::Arc { center: [cx + side * major, cy, cz], axis: ax, reference: r_ref, radius: minor, start: a0, end: a1 });
        }
        if r1 > 1e-9 {
            curves.push(sweep::Curve::Line { start: [cx + side * r1, cy, z1_pt], end: [cx, cy, z1_pt] });
        }
        curves.push(sweep::Curve::Line { start: [cx, cy, z1_pt], end: [cx, cy, z0_pt] });
        sweep::revolve(&curves, center, [0.0, 0.0, 1.0], PI, true).map_err(|e| format!("rounded-disc revolve: {e}"))
    };
    boolean::union_all(vec![half(1.0)?, half(-1.0)?]).map_err(|e| format!("rounded-disc union: {e}"))
}

pub fn prim_rounded_disc_z(center: [f64; 3], major: f64, minor: f64) -> Result<Body, String> {
    prim_rounded_disc_z_clipped(center, major, minor, center[2] - minor, center[2] + minor)
}

pub fn prim_capsule_z(h: f64, r: f64) -> Result<Body, String> {
    let cyl = make_cylinder([0.0, 0.0, -h * 0.5], r, h).map_err(|e| format!("capsule cyl: {e}"))?;
    let s1 = make_sphere([0.0, 0.0, h * 0.5], r).map_err(|e| format!("capsule s1: {e}"))?;
    let s2 = make_sphere([0.0, 0.0, -h * 0.5], r).map_err(|e| format!("capsule s2: {e}"))?;
    boolean::union_all(vec![cyl, s1, s2]).map_err(|e| format!("capsule union: {e}"))
}

fn axis_plane(axis: char) -> Result<Plane, String> {
    match axis {
        'z' | 'Z' => Ok(Plane::XY),
        'x' | 'X' => Ok(Plane { origin: Vec3::ZERO, x: Vec3::Y, y: Vec3::Z }),
        'y' | 'Y' => Ok(Plane { origin: Vec3::ZERO, x: Vec3::Z, y: Vec3::X }),
        _ => Err(format!("unknown extrude axis {axis}")),
    }
}

pub fn extrude_regions(regs: &[Region2], axis: char, a0: f64, a1: f64) -> Result<Body, String> {
    extrude_on(&axis_plane(axis)?, regs, a0, a1).map_err(|e| format!("extrude-{axis}: {e}"))
}

pub fn extrude_on(plane: &Plane, regs: &[Region2], a0: f64, a1: f64) -> solidcore_ops::Result<Body> {
    prism::extrude_planar_regions(plane, regs, a0, a1).or_else(|err| {
        // Very shallow arcs can fail the prism builder's parameter round trip. Sweep the
        // original curves directly only when the planar union would leave them unchanged.
        let loops = || regs.iter().flat_map(|region| std::iter::once(&region.outer).chain(&region.holes));
        let tol = prism::EXTRUDE_TOLERANCE;
        if err.not_solid_test() != Some(solidcore_ops::SolidTest::Invalid)
            || !loops().any(|l| l.segs.iter().any(|s| matches!(s, Seg2::Arc { .. })))
            || loops().any(|l| prism::loop_crosses_itself(l, tol) != Some(false))
        {
            return Err(err);
        }
        let apart = |a, b| prism::loop_placement(a, b, tol) == Some(prism::LoopPlacement::Outside) && prism::loop_placement(b, a, tol) == Some(prism::LoopPlacement::Outside);
        for (i, region) in regs.iter().enumerate() {
            if regs[..i].iter().any(|r| !apart(&region.outer, &r.outer)) {
                return Err(err);
            }
            for (j, hole) in region.holes.iter().enumerate() {
                if prism::loop_placement(hole, &region.outer, tol) != Some(prism::LoopPlacement::Inside) || region.holes[..j].iter().any(|h| !apart(hole, h)) {
                    return Err(err);
                }
            }
        }
        let dir = cross3(plane.x.into(), plane.y.into());
        let base = Plane { origin: plane.origin + Vec3::from(dir) * a0, ..*plane };
        let curves = loops().flat_map(|l| &l.segs).map(|s| sweep::Curve::from_seg2(s, &base)).collect::<Option<Vec<_>>>().ok_or(err)?;
        sweep::extrude(&curves, dir, a1 - a0, 0.0, sweep::DraftCorner::Round, true)
    })
}

fn find_z_rim_edges(body: &Body, order: &Order, target_z: f64) -> Vec<usize> {
    let mut out = Vec::new();
    for ei in 0..order.edges.len() {
        if let Ok(pts) = body.edge_points(order, ei, 3) {
            if !pts.is_empty() && pts.iter().all(|p| (p[2] - target_z).abs() < 1e-3) {
                out.push(ei);
            }
        }
    }
    out
}

fn blend_z_rim(b: &Body, target_z: f64, size: f64, kind: Blend, opts: BlendOptions, err_ctx: &str) -> Result<(), String> {
    if size <= 1e-9 {
        return Ok(());
    }
    let (_, order) = b.to_record().map_err(|e| format!("to_record: {e}"))?;
    let edges = find_z_rim_edges(b, &order, target_z);
    if !edges.is_empty() {
        let sizes = vec![size; edges.len()];
        blend::blend_ordered(b, &order, kind, &edges, &sizes, &[], Corners::Filled, opts).map_err(|e| format!("{err_ctx}: {}", blend_error(&e)))?;
    }
    Ok(())
}

pub fn extrude_z_bevel(regs: &[Region2], z0: f64, z1: f64, c0: f64, c1: f64) -> Result<Body, String> {
    if !(z0.is_finite() && z1.is_finite() && c0.is_finite() && c1.is_finite()) {
        return Err("extrude-z-bevel requires finite z0, z1, c0, c1".into());
    }
    let h = z1 - z0;
    if !(h.is_finite() && h > 1e-6) {
        return Err(format!("extrude-z-bevel requires positive height (got {h} mm)"));
    }
    let c0 = if c0 > 1e-9 { c0 } else { 0.0 };
    let c1 = if c1 > 1e-9 { c1 } else { 0.0 };
    if c0 + c1 >= h - 1e-6 {
        return Err(format!("End chamfers ({c0} + {c1} mm) meet or overlap across height {h} mm"));
    }
    if let Some(b) = bevelled_disc(regs, z0, z1, c0, c1) {
        return Ok(b);
    }
    if let Some(b) = bevelled_round_rect(regs, z0, z1, c0, c1) {
        return b;
    }
    let b = extrude_regions(regs, 'z', z0, z1)?;
    if c0 > 1e-9 {
        blend_z_rim(&b, z0, c0, Blend::Chamfer, BlendOptions::default(), "extrude-z-chamfer bottom failed")?;
    }
    if c1 > 1e-9 {
        blend_z_rim(&b, z1, c1, Blend::Chamfer, BlendOptions::default(), "extrude-z-chamfer top failed")?;
    }
    Ok(b)
}

/// Insetting a rounded rectangle by d consumes its corner radius first.
/// At d = r each conical corner ends at its apex. Farther in, the two
/// adjacent bevel planes meet along a straight edge, which an edge blend
/// (requiring a surviving arc at the rim) cannot construct.
fn bevelled_round_rect(regs: &[Region2], z0: f64, z1: f64, c0: f64, c1: f64) -> Option<Result<Body, String>> {
    let [reg] = regs else { return None };
    let Seg2::Arc { center, radius: r, .. } = *reg.outer.segs.get(1)? else { return None };
    let (x, y) = (center.x, -center.y);
    if !(x > 0. && y > 0. && r > 0. && c0.max(c1) >= r && c0.max(c1) < x.min(y) + r) || regs != super::rounded_rect_2d(2. * (x + r), 2. * (y + r), r).ok()? {
        return None;
    }
    Some(round_rect_shell(x, y, r, z0, z1, c0, c1).map_err(|e| format!("rounded rectangle bevel: {e}")))
}

fn round_rect_shell(x: f64, y: f64, r: f64, z0: f64, z1: f64, c0: f64, c1: f64) -> Result<Body, String> {
    use sweep::Curve::{Arc, Line};
    let mut faces = vec![];
    let mut rims = [vec![], vec![]];
    let (lo, hi) = (z0 + c0, z1 - c1);
    let up = [0., 0., 1.];
    for (nx, ny, half, depth) in [(0., -1., x, y), (1., 0., y, x), (0., 1., x, y), (-1., 0., y, x)] {
        // Local coordinates along a side and out from its corner centres.
        let point = |s: f64, d: f64, z| [nx * (depth + d) - ny * s, ny * (depth + d) + nx * s, z];
        let side = |d: f64, z| {
            let h = half + d.min(0.);
            [point(-h, d, z), point(h, d, z)]
        };
        let mut profile = vec![];
        let mut edge = |start, end| profile.push(Line { start, end });
        if c0 > 0. {
            edge(point(half, (r - c0).max(0.), lo - c0.min(r)), point(half, r, lo));
        }
        edge(point(half, r, lo), point(half, r, hi));
        if c1 > 0. {
            edge(point(half, r, hi), point(half, (r - c1).max(0.), hi + c1.min(r)));
        }
        faces.push(sweep::revolve(&profile, point(half, 0., 0.), up, FRAC_PI_2, false).map_err(|e| format!("corner: {e}"))?);
        let mut plane = |points: &[[f64; 3]]| {
            let edges = points.iter().zip(points.iter().cycle().skip(1)).map(|(&start, &end)| Line { start, end }).collect::<Vec<_>>();
            faces.push(sweep::planar_faces(&edges).map_err(|e| format!("flat: {e}"))?);
            Ok::<_, String>(())
        };
        let [a, b] = side(r, lo);
        let [d, c] = side(r, hi);
        plane(&[a, b, c, d])?;
        for (i, (z, shoulder, cut, sign)) in [(z0, lo, c0, -1.), (z1, hi, c1, 1.)].into_iter().enumerate() {
            let [start, end] = side(r - cut, z);
            rims[i].push(Line { start, end });
            if cut < r {
                rims[i].push(Arc { center: point(half, 0., z), axis: up, reference: [nx, ny, 0.], radius: r - cut, start: 0., end: FRAC_PI_2 });
            }
            if cut > 0. {
                let [a, b] = side(r, shoulder);
                if cut > r {
                    let [p, q] = side(0., shoulder + sign * r);
                    plane(&[a, b, q, end, start, p])?;
                } else {
                    plane(&[a, b, end, start])?;
                }
            }
        }
    }
    for rim in rims {
        faces.push(sweep::planar_faces(&rim).map_err(|e| format!("rim: {e}"))?);
    }
    let sewn = solidcore_ops::stitch::sew(&faces.iter().collect::<Vec<_>>(), 1e-6).map_err(|e| e.to_string())?;
    if !sewn.closed || !sewn.open_edges.is_empty() {
        return Err("corner and bevel faces did not close".into());
    }
    Ok(sewn.body)
}

/// One disc's prism (`regs` a single whole circle) between `z0` and `z1`, its rims chamfered by
/// legs `c0` (bottom) and `c1` (top), each less than the radius: the revolve of its half-section,
/// a rectangle with its outer corners cut at 45 degrees. The faces the rim chamfers make (a
/// cylinder, 45-degree cones and discs), with no blend to solve; `None` for any other profile,
/// or where the revolve fails.
fn bevelled_disc(regs: &[Region2], z0: f64, z1: f64, c0: f64, c1: f64) -> Option<Body> {
    if !(z0.is_finite() && z1.is_finite() && c0.is_finite() && c1.is_finite()) {
        return None;
    }
    let h = z1 - z0;
    let c0 = if c0 > 1e-9 { c0 } else { 0.0 };
    let c1 = if c1 > 1e-9 { c1 } else { 0.0 };
    if !(h.is_finite() && h > 1e-6) || c0 + c1 >= h - 1e-6 {
        return None;
    }
    let [reg] = regs else { return None };
    let first = reg.outer.segs.first()?;
    let Seg2::Arc { center, radius, .. } = *first else { return None };
    if !(center.x.is_finite() && center.y.is_finite() && radius.is_finite() && radius > 1e-6) {
        return None;
    }
    let sweep: f64 = reg
        .outer
        .segs
        .iter()
        .map(|s| match *s {
            Seg2::Arc { center: c, radius: r, sweep, .. } if c == center && r == radius => sweep.abs(),
            _ => f64::NAN,
        })
        .sum();
    if !(reg.holes.is_empty() && (sweep - TAU).abs() < 1e-9 && c0 < radius - 1e-6 && c1 < radius - 1e-6) {
        return None;
    }
    let (x, y) = (center.x, center.y);
    let mut section = vec![Vec2::new(0.0, z0)];
    // Bottom rim: (r - c0, z0) then (r, z0 + c0); top rim: (r, z1 - c1) then (r - c1, z1).
    if c0 > 1e-9 {
        section.push(Vec2::new(radius - c0, z0));
        section.push(Vec2::new(radius, z0 + c0));
    } else {
        section.push(Vec2::new(radius, z0));
    }
    if c1 > 1e-9 {
        section.push(Vec2::new(radius, z1 - c1));
        section.push(Vec2::new(radius - c1, z1));
    } else {
        section.push(Vec2::new(radius, z1));
    }
    section.push(Vec2::new(0.0, z1));
    // Each half turn swept on its own and the two joined, so each face is split in two halves
    // along the plane x = 0, as the extruded circle's and its chamfers' faces are.
    let half = |side: f64| -> Option<Body> {
        let pts: Vec<[f64; 3]> = section.iter().map(|p| [side * p.x, 0.0, p.y]).collect();
        let curves: Vec<sweep::Curve> = (0..pts.len()).map(|i| sweep::Curve::Line { start: pts[i], end: pts[(i + 1) % pts.len()] }).collect();
        sweep::revolve(&curves, [0.0; 3], [0.0, 0.0, 1.0], PI, true).ok()
    };
    let body = boolean::union_all(vec![half(1.0)?, half(-1.0)?]).ok()?;
    if x != 0.0 || y != 0.0 {
        body.transform(&mat_translate(x, y, 0.0)).ok()?;
    }
    Some(body)
}

pub fn extrude_z_round(regs: &[Region2], z0: f64, z1: f64, r: f64) -> Result<Body, String> {
    if r >= (z1 - z0) - 1e-6 {
        return Err(format!("Top edge round radius {r} mm >= extrusion height {} mm", z1 - z0));
    }
    let b = extrude_regions(regs, 'z', z0, z1)?;
    apply_top_round(&b, z1, r)?;
    Ok(b)
}

pub fn apply_top_round(b: &Body, z1: f64, r: f64) -> Result<(), String> {
    blend_z_rim(b, z1, r, Blend::Round, BlendOptions { turn: Turn::Auto, ..Default::default() }, "extrude-z-round failed")
}

pub fn revolve_z_regions(regs: &[Region2]) -> Result<Body, String> {
    revolve_z_regions_angle(regs, TAU)
}

pub fn revolve_z_regions_angle(regs: &[Region2], angle: f64) -> Result<Body, String> {
    if !(angle.is_finite() && angle > 1e-9 && angle <= TAU + 1e-9) {
        return Err(format!("revolve-z angle must be in (0, 2*pi], got {angle}"));
    }
    let angle = angle.min(TAU);
    let turn = |outline: &cad_values::Loop2| -> Result<Body, String> {
        let mut curves = Vec::new();
        for seg in &outline.segs {
            match *seg {
                Seg2::Line { a, b } => {
                    curves.push(sweep::Curve::Line { start: [a.x, 0.0, a.y], end: [b.x, 0.0, b.y] });
                }
                Seg2::Arc { center, radius, start, sweep } => {
                    // When a meridian arc's center is within 1 um of the revolution axis (e.g.
                    // spherical crowns quantized to 1 um in manufacturer CAD), snap to the exact
                    // coaxial sphere through the identical endpoints if the entire arc deviates by
                    // <= 0.1 um. This keeps loop closure bit-for-bit exact while emitting an exact
                    // analytic SPHERICAL_SURFACE instead of a spindle-torus B-spline.
                    let (c_eff, r_eff, start_eff, sweep_eff) = if center.x.abs() > 0.0 && center.x.abs() <= 1e-3 {
                        let p1 = [center.x + radius * start.cos(), center.y + radius * start.sin()];
                        let e = start + sweep;
                        let p2 = [center.x + radius * e.cos(), center.y + radius * e.sin()];
                        let dy = p1[1] - p2[1];
                        if dy.abs() > 1e-9 {
                            let cz = (p1[0] * p1[0] + p1[1] * p1[1] - p2[0] * p2[0] - p2[1] * p2[1]) / (2.0 * dy);
                            let rs = p1[0].hypot(p1[1] - cz);
                            let max_dev = (0..=16)
                                .map(|i| {
                                    let a = start + sweep * (i as f64) / 16.0;
                                    let px = center.x + radius * a.cos();
                                    let py = center.y + radius * a.sin();
                                    (px.hypot(py - cz) - rs).abs()
                                })
                                .fold(0.0_f64, f64::max);
                            if rs.is_finite() && rs > 1e-6 && max_dev <= 1e-4 {
                                let ns = (p1[1] - cz).atan2(p1[0]);
                                let ne = (p2[1] - cz).atan2(p2[0]);
                                let mut nsw = ne - ns;
                                if sweep > 0.0 {
                                    while nsw <= 0.0 {
                                        nsw += TAU;
                                    }
                                } else {
                                    while nsw >= 0.0 {
                                        nsw -= TAU;
                                    }
                                }
                                (Vec2::new(0.0, cz), rs, ns, nsw)
                            } else {
                                (center, radius, start, sweep)
                            }
                        } else {
                            (center, radius, start, sweep)
                        }
                    } else {
                        (center, radius, start, sweep)
                    };
                    let (ax, s_ang, e_ang) =
                        if sweep_eff >= 0.0 { ([0.0, -1.0, 0.0], start_eff, start_eff + sweep_eff) } else { ([0.0, 1.0, 0.0], -start_eff, -(start_eff + sweep_eff)) };
                    curves.push(sweep::Curve::Arc { center: [c_eff.x, 0.0, c_eff.y], axis: ax, reference: [1.0, 0.0, 0.0], radius: r_eff, start: s_ang, end: e_ang });
                }
                _ => return Err("revolve-z only supports line and circular arc profiles".into()),
            }
        }
        sweep::revolve(&curves, [0.0; 3], [0.0, 0.0, 1.0], angle, true).map_err(|e| format!("revolve-z: {e}"))
    };
    let mut bodies = Vec::new();
    for reg in regs {
        let mut b = turn(&reg.outer)?;
        // Each inner loop sweeps an enclosed void. Reverse it to build
        // a positive tool, then remove that tool from this region alone.
        for hole in &reg.holes {
            let tool = turn(&super::reverse_loop2(hole))?;
            b = boolean::boolean(b, tool, BooleanOp::Subtract)
                .map_err(|e| format!("revolve-z cavity: {e}"))?
                .ok_or_else(|| "revolve-z cavity removed the entire body".to_string())?;
        }
        bodies.push(b);
    }
    if bodies.len() == 1 { Ok(bodies.into_iter().next().unwrap()) } else { boolean::union_all(bodies).map_err(|e| format!("revolve-z union: {e}")) }
}

pub fn make_slab_box(axis: usize, lo: f64, hi: f64, big: f64) -> Result<Body, String> {
    match axis {
        0 => make_box([lo, -big, -big], [hi - lo, 2.0 * big, 2.0 * big]),
        1 => make_box([-big, lo, -big], [2.0 * big, hi - lo, 2.0 * big]),
        _ => make_box([-big, -big, lo], [2.0 * big, 2.0 * big, hi - lo]),
    }
    .map_err(|e| format!("slab box: {e}"))
}

pub fn make_halfspace_box(normal: [f64; 3], offset: f64) -> Result<Body, String> {
    make_halfspace_box_with_reach(normal, offset, 0.0)
}

pub fn make_halfspace_box_with_reach(normal: [f64; 3], offset: f64, radius: f64) -> Result<Body, String> {
    let (nz, o) = crate::math::unit_plane(normal, offset)?;
    let big = (radius + o.abs()).max(2000.0);
    let up = if nz[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
    let raw_nx = cross3(up, nz);
    let nxl = norm3(raw_nx);
    let nx = [raw_nx[0] / nxl, raw_nx[1] / nxl, raw_nx[2] / nxl];
    let ny = cross3(nz, nx);
    let b = make_box([-big, -big, -big], [2.0 * big, 2.0 * big, big]).map_err(|e| format!("halfspace box: {e}"))?;
    let m: Mat4 = [[nx[0], nx[1], nx[2], 0.0], [ny[0], ny[1], ny[2], 0.0], [nz[0], nz[1], nz[2], 0.0], [nz[0] * o, nz[1] * o, nz[2] * o, 1.0]];
    b.transform(&m).map_err(|e| format!("halfspace transform: {e}"))?;
    Ok(b)
}

/// 3D boolean + edge blend (fillet-union, chamfer-union, fillet-intersect, chamfer-intersect),
/// with optional cap predicate `cap_keep(pt) -> bool` and vertical-only flag for 2D blends.
pub fn blend_3d_bodies(a: Body, b: Body, bop: BooleanOp, kind: Blend, radius: f64, cap_keep: Option<&dyn Fn([f64; 3]) -> bool>, vertical_only: bool) -> Result<Body, String> {
    let a_ref = a.copy().map_err(|e| format!("copy a: {e}"))?;
    let b_ref = b.copy().map_err(|e| format!("copy b: {e}"))?;
    let (_, order_a) = a_ref.to_record().map_err(|e| format!("rec a: {e}"))?;
    let (_, order_b) = b_ref.to_record().map_err(|e| format!("rec b: {e}"))?;

    let combined = boolean::boolean(a, b, bop).map_err(|e| format!("blend boolean: {e}"))?.ok_or_else(|| "blend boolean produced empty body".to_string())?;
    if radius <= 1e-9 {
        return Ok(combined);
    }

    let (_, order) = combined.to_record().map_err(|e| format!("rec combined: {e}"))?;
    let faces_a: Vec<usize> = (0..order_a.faces.len()).collect();
    let faces_b: Vec<usize> = (0..order_b.faces.len()).collect();
    let tol = 1e-3;
    let overlap_bounds = match (a_ref.bounds().ok(), b_ref.bounds().ok()) {
        (Some((amin, amax)), Some((bmin, bmax))) => Some((
            [amin[0].max(bmin[0]) - tol * 2.0, amin[1].max(bmin[1]) - tol * 2.0, amin[2].max(bmin[2]) - tol * 2.0],
            [amax[0].min(bmax[0]) + tol * 2.0, amax[1].min(bmax[1]) + tol * 2.0, amax[2].min(bmax[2]) + tol * 2.0],
        )),
        _ => None,
    };
    let mut seam_edges = Vec::new();
    let mut partial_cap = false;

    for ei in 0..order.edges.len() {
        let Ok(pts) = combined.edge_points(&order, ei, 5) else {
            continue;
        };
        if pts.is_empty() {
            continue;
        }
        if vertical_only {
            let p0 = pts[0];
            let p1 = *pts.last().unwrap();
            if (p1[2] - p0[2]).abs() < 1e-4 || (p1[0] - p0[0]).abs() > 1e-3 || (p1[1] - p0[1]).abs() > 1e-3 {
                continue;
            }
        }
        let sample_idxs: &[usize] = if pts.len() >= 3 { &[1, pts.len() / 2, pts.len() - 2] } else { &[0] };
        let mut on_both = true;
        for &si in sample_idxs {
            let p = pts[si];
            if let Some((omin, omax)) = overlap_bounds {
                if (0..3).any(|k| p[k] < omin[k] || p[k] > omax[k]) {
                    on_both = false;
                    break;
                }
            }
            let da = a_ref.closest_to_point(&order_a, &faces_a, &[], p).ok().flatten().map(|m| m.distance).unwrap_or(f64::INFINITY);
            if da > tol {
                on_both = false;
                break;
            }
            let db = b_ref.closest_to_point(&order_b, &faces_b, &[], p).ok().flatten().map(|m| m.distance).unwrap_or(f64::INFINITY);
            if db > tol {
                on_both = false;
                break;
            }
        }
        if !on_both {
            continue;
        }
        if let Some(cap) = cap_keep {
            let kept = pts.iter().filter(|&&p| cap(p)).count();
            if kept == 0 {
                continue;
            }
            if kept < pts.len() {
                partial_cap = true;
            }
        }
        seam_edges.push(ei);
    }

    if partial_cap {
        return Err("class-2-partial-cap-blend: cap plane cuts across a seam edge".into());
    }
    if seam_edges.is_empty() {
        return Err("blend found 0 seam edges".into());
    }
    let sizes = vec![radius; seam_edges.len()];
    let opts = BlendOptions { turn: Turn::Auto, ..Default::default() };
    blend::blend_ordered(&combined, &order, kind, &seam_edges, &sizes, &[], Corners::Filled, opts)
        .map_err(|e| format!("SolidCore blend failed ({} seam edges, r={}): {}", seam_edges.len(), mm(radius), blend_error(&e)))?;
    Ok(combined)
}

/// A length as an author writes it: to the nanometre, without trailing zeros (`1.19`, not
/// the `1.189999999999993` a bisection lands on).
pub fn mm(v: f64) -> String {
    let s = format!("{v:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

/// A SolidCore blend refusal in words, with its sizes in millimetres (see [`mm`]).
pub fn blend_error(e: &solidcore_ops::Error) -> String {
    use solidcore_ops::FitKind::*;
    let solidcore_ops::Error::TooLarge { size, kind, at, builds, .. } = e else {
        return e.to_string();
    };
    let (what, unit) = match kind {
        Radius => ("radius", " mm"),
        Distance => ("chamfer distance", " mm"),
        Scale => ("factor on the chamfer's distances", ""),
        Chord => ("chord width", " mm"),
        Leg => ("leg", " mm"),
        Sagitta | SagittaFirstHalf | SagittaSecondHalf => (kind.word(), " mm"),
    };
    let mut why = if *builds {
        format!("too large: it builds at a {what} of {}{unit}", mm(*size))
    } else if *size > 0.0 {
        format!("too large: the largest {what} that fits is {}{unit}", mm(*size))
    } else {
        "too large".to_string()
    };
    if let Some(p) = at {
        let p = p.map(|c| mm((c * 1e3).round() / 1e3));
        why.push_str(&format!(" (the edge through ({}, {}, {}))", p[0], p[1], p[2]));
    }
    why
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blend_sizes_read_as_lengths() {
        let refusal = |size: f64, builds: bool| solidcore_ops::Error::TooLarge {
            size,
            kind: solidcore_ops::FitKind::Radius,
            at: Some([6.749999999999999, -1.0000000000000002, 6.0004]),
            face: None,
            why: None,
            builds,
            below: None,
        };
        assert_eq!(blend_error(&refusal(1.189999999999993, true)), "too large: it builds at a radius of 1.19 mm (the edge through (6.75, -1, 6))");
        assert_eq!(blend_error(&refusal(0.0000004, false)), "too large: the largest radius that fits is 0 mm (the edge through (6.75, -1, 6))");
        assert_eq!(blend_error(&refusal(1.2345678, false)), "too large: the largest radius that fits is 1.234568 mm (the edge through (6.75, -1, 6))");
        assert_eq!(mm(-0.0000001), "0");
    }

    /// The bevelled prism as the edge chamfers make it.
    fn blended(regs: &[Region2], z0: f64, z1: f64, c0: f64, c1: f64) -> Body {
        let b = extrude_regions(regs, 'z', z0, z1).unwrap();
        for (z, c) in [(z0, c0), (z1, c1)] {
            blend_z_rim(&b, z, c, Blend::Chamfer, BlendOptions::default(), "rim").unwrap();
        }
        b
    }

    /// The farthest a vertex of `b`'s fine mesh lies off the boundary of the half-section
    /// `sec` (radius, z) revolved about the vertical line through `c`.
    fn off_section(b: &Body, c: [f64; 2], sec: &[[f64; 2]]) -> f64 {
        let (rec, _) = b.to_record().unwrap();
        let (plan, _) = solidcore_tess::plan(&rec, &solidcore_tess::MeshTolerance::chord(1e-3), 50.0).unwrap();
        let (mesh, refused) = plan.evaluate();
        assert!(refused.is_empty() && !mesh.positions.is_empty());
        let seg = |p: [f64; 2], a: [f64; 2], b: [f64; 2]| {
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
            (p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dy)
        };
        mesh.positions
            .iter()
            .map(|v| {
                let p = [(v.x - c[0]).hypot(v.y - c[1]), v.z];
                sec.windows(2).map(|w| seg(p, w[0], w[1])).fold(f64::INFINITY, f64::min)
            })
            .fold(0.0, f64::max)
    }

    #[test]
    fn bevelled_discs_revolve_to_the_chamfered_prism() {
        // A screw head, a motor pilot off the origin, a shaft chamfered at one end only: the
        // revolve and the edge chamfers bound one solid (the chamfers' faces are blend and
        // spline surfaces the STEP writer recognizes as these cones and cylinder).
        let moved = |r: f64, x: f64, y: f64| {
            let c = super::super::circle_2d(r).unwrap();
            super::super::transform_regions(&c, move |p: Vec2| Vec2::new(p.x + x, p.y + y), 0.0, false)
        };
        for (regs, at, r, z0, z1, c0, c1) in [
            (super::super::circle_2d(2.75).unwrap(), [0.0, 0.0], 2.75, 0.25, 3.0, 0.25, 0.25),
            (moved(19.05, 3.5, -2.0), [3.5, -2.0], 19.05, -1.0, 1.6, 0.3, 0.3),
            (super::super::circle_2d(3.175).unwrap(), [0.0, 0.0], 3.175, -3.0, 21.0, 0.0, 0.4),
        ] {
            let fast = bevelled_disc(&regs, z0, z1, c0, c1).expect("a disc revolves");
            let slow = blended(&regs, z0, z1, c0, c1);
            let (vf, vs) = (fast.volume(1e-9).unwrap(), slow.volume(1e-9).unwrap());
            assert!((vf - vs).abs() < 1e-9 * vs, "volume {vf} vs {vs}");
            let ((a0, a1), (b0, b1)) = (fast.bounds().unwrap(), slow.bounds().unwrap());
            for k in 0..3 {
                assert!((a0[k] - b0[k]).abs() < 1e-9 && (a1[k] - b1[k]).abs() < 1e-9, "bounds {a0:?} {a1:?} vs {b0:?} {b1:?}");
            }
            let sec = [[0.0, z0], [r - c0, z0], [r, z0 + c0], [r, z1 - c1], [r - c1, z1], [0.0, z1]];
            // The revolve's faces are the section's exactly; the chamfers' approximate it (1 nm).
            for (b, tol) in [(&fast, 1e-12), (&slow, 1e-5)] {
                let off = off_section(b, at, &sec);
                assert!(off < tol, "a surface point {off} mm off the chamfered section");
            }
            assert!(fast.is_manifold_solid().unwrap());
            assert_eq!(fast.counts().unwrap(), slow.counts().unwrap(), "faces, edges, vertices");
        }
        // A ring, a polygon, or a chamfer reaching the axis: not a disc's revolve.
        assert!(bevelled_disc(&super::super::ring_2d(1.0, 2.0).unwrap(), 0.0, 3.0, 0.2, 0.2).is_none());
        assert!(bevelled_disc(&super::super::rect_2d(4.0, 4.0).unwrap(), 0.0, 3.0, 0.2, 0.2).is_none());
        assert!(bevelled_disc(&super::super::circle_2d(0.3).unwrap(), 0.0, 3.0, 0.3, 0.0).is_none());

        // Negative widths normalize to 0 before overlap checking, non-finite inputs and
        // non-positive heights are rejected on both ends (never producing inverted half-discs).
        let disc = super::super::circle_2d(5.0).unwrap();
        for (z0, z1, c0, c1) in
            [(0.0, 1.0, -2.0, 1.1), (0.0, 1.0, 1.1, -2.0), (1.0, 0.0, 0.1, 0.1), (0.0, 0.0, 0.0, 0.0), (0.0, 1.0, f64::NAN, 0.1), (0.0, 1.0, 0.1, f64::INFINITY)]
        {
            assert!(bevelled_disc(&disc, z0, z1, c0, c1).is_none(), "bevelled_disc accepted ({z0}, {z1}, {c0}, {c1})");
            assert!(extrude_z_bevel(&disc, z0, z1, c0, c1).is_err(), "extrude_z_bevel accepted ({z0}, {z1}, {c0}, {c1})");
        }
    }

    #[test]
    fn rounded_box_over_radius_and_empty() {
        // 1 collapsed axis (WAGO-249-116 lever tip: r=0.45 > sx/2=0.35), 2 collapsed axes,
        // and exact half-width boundary r == sx/2.
        for (sx, sy, sz, r) in [(0.7, 21.0, 5.5, 0.45), (0.6, 0.6, 10.0, 0.45), (1.0, 4.0, 6.0, 0.5), (0.9, 4.0, 6.0, 0.44)] {
            let body = prim_rounded_box(sx, sy, sz, r).unwrap_or_else(|e| panic!("rounded_box({sx}, {sy}, {sz}, {r}) failed: {e}"));
            assert!(body.is_manifold_solid().unwrap(), "({sx},{sy},{sz},{r}) not manifold");
            assert!(body.check(solidcore_ops::CheckLevel::Geometry).unwrap().is_valid(), "({sx},{sy},{sz},{r}) invalid");
            let (lo, hi) = body.bounds().unwrap();
            let dx = (0.5 * sx - r).min(0.0);
            let dy = (0.5 * sy - r).min(0.0);
            let dz = (0.5 * sz - r).min(0.0);
            let expected =
                [(r * r - dy * dy - dz * dz).sqrt() + (0.5 * sx - r), (r * r - dx * dx - dz * dz).sqrt() + (0.5 * sy - r), (r * r - dx * dx - dy * dy).sqrt() + (0.5 * sz - r)];
            for k in 0..3 {
                assert!(
                    (hi[k] - expected[k]).abs() < 1e-4 && (lo[k] + expected[k]).abs() < 1e-4,
                    "({sx},{sy},{sz},{r}) axis {k} bounds [{}, {}] vs ±{}",
                    lo[k],
                    hi[k],
                    expected[k]
                );
            }
            assert!(body.volume(1e-5).unwrap() > 0.0);
        }
        // Empty rounded-box where sum(max(0, r - s_i/2)^2) >= r^2 must be rejected.
        assert!(prim_rounded_box(0.2, 0.2, 0.2, 0.5).is_err());
    }
}
