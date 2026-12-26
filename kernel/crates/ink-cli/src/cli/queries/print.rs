mod bridge;

use super::mesh::{MeshHow, Meshed, mesh_items};
use super::mesh_output::{PrintFormat, mesh_warnings, three_digits};
use crate::cli::stage::readiness::{Evidence, Making, making};
use crate::{Arc, Args, CliView, HashMap, InkError, Item, J, Mesh, Session, Tape, V3, extend, json, n};
use ink::hash::MixHash;
use ink::mesh::find;
use ink::mesh::printability::{Bridge, FloatingRing, OverhangCluster, PrintCheckOpts, PrintReport, check, is_overhang_face};
use ink::v3::{cross, dot, norm, normal, scale, sub};
use std::borrow::Cow;

pub(crate) fn cmd_print_check(s: &mut Session, a: &Args) -> Result<J, InkError> {
    let opts = print_opts(a)?;
    let mut items = s.items(a)?;
    if let [it] = items.as_mut_slice() {
        let plan = ink::lang::print_plan::PrintPlan::read(&s.doc, it).map_err(InkError::msg)?;
        plan.place(s, it)?;
    }
    let (meshed, _) = mesh_items(s, a, &items, MeshHow::PRINT)?;
    let mut warnings = mesh_warnings(&meshed);
    let folds = meshed
        .iter()
        .map(|m| ink::mesh::folded_faces(&m.mesh, ink::mesh::Coordinates::Binary, ink::stop::reached).map_err(|_| InkError::time_limit("checking folded triangles")))
        .collect::<Result<Vec<_>, _>>()?;
    let made = made(s, &items, opts);
    let mut r = advice(s, &items, &meshed, opts, None, made.as_ref(), &mut warnings, &folds);
    if !warnings.is_empty() {
        r["warnings"] = json!(warnings);
    }
    Ok(r)
}

/// What `ink verify dfm --process 3d-print` finds with the printer `opts` describe, or why it could not say. None in an
/// `ink` without it.
pub(super) fn made(s: &mut Session, items: &[Item], opts: PrintCheckOpts) -> Option<Result<J, String>> {
    let how = Making {
        process: "3d-print",
        max_overhang: Some(opts.max_angle_deg),
        max_bridge: Some(opts.max_bridge),
        bead_width: Some(opts.nozzle_w),
        as_placed: true,
        ..Default::default()
    };
    Some(match making(s, items, how)? {
        Ok(Evidence::Passed(v) | Evidence::Failed(v) | Evidence::Incomplete(v)) => Ok(v),
        Ok(Evidence::NotApplicable(_)) => return None,
        Err(e) => Err(e),
    })
}

/// What is wrong with `part`, and what only warns. The process check decides where there is one: it measures walls and
/// holes, and a long bridge that may sag is a warning. What only the mesh shows stays an issue beside it: a fold, detached
/// material, a surface that could not be read.
fn found(part: &str, report: &PrintReport, fold: Option<[usize; 2]>, made: Option<&Result<J, String>>) -> (Vec<String>, Vec<String>) {
    let fold = fold.map(super::mesh_output::fold_warning);
    let said = |v: &J, fails: bool| -> Vec<String> {
        v["findings"].as_array().into_iter().flatten().filter(|f| f["part"] == part && f["fails"] == fails).filter_map(|f| f["detail"].as_str().map(str::to_owned)).collect()
    };
    let (mut issues, warnings) = match made {
        None => (report.summary_warnings(), Vec::new()),
        Some(made) => {
            let (mut issues, warnings) = match made {
                Ok(v) => (said(v, true), said(v, false)),
                Err(e) => (vec![format!("not checked: {e}")], Vec::new()),
            };
            issues.extend(report.unmeasured());
            (issues, warnings)
        }
    };
    issues.extend(fold);
    (issues, warnings)
}

/// Standalone print-check uses the unrounded mesh. Each print file supplies
/// its own triangles and precision, still checked against the placed field.
pub(super) fn advice(
    s: &mut Session,
    items: &[Item],
    meshed: &[Meshed],
    opts: PrintCheckOpts,
    format: Option<PrintFormat>,
    made: Option<&Result<J, String>>,
    warnings: &mut Vec<String>,
    folds: &[Option<[usize; 2]>],
) -> J {
    let mut bottoms = Vec::new();
    let o = counted(opts);
    let mut targets: Vec<J> = Vec::with_capacity(meshed.len());
    for (m, &fold) in meshed.iter().zip(folds) {
        let world = format.map_or_else(|| Cow::Owned(m.world()), |f| f.mesh(m));
        let mut report = check(&world, &o);
        if report.unread.is_none()
            && let Some(it) = items.iter().find(|it| it.label == m.label)
        {
            let w = Welded::of(&world);
            let bounds = w.bounds();
            if format.is_some() && bounds.is_none_or(|(lo, hi)| (0..3).any(|k| lo[k] == hi[k])) {
                report.unread = Some(if world.tris.is_empty() { "no exported triangles" } else { "no solid after export rounding" }.into());
            } else if let Some((lo, hi)) = bounds {
                let reach = (ONTO_SURFACE * m.quality.res).max(1.5 * m.quality.res);
                let pad = reach + m.off + o.nozzle_w + o.layer_h;
                let f = s.doc.placed_field(it);
                let f = s.doc.clip(f, lo.map(|x| x - pad), hi.map(|x| x + pad));
                let tape = Arc::new(Tape::new(&s.doc.g, f));
                let local = ink::octree::Local::new(&tape, &s.ctx, lo, 8.0 * m.quality.res);
                (report.overhang_area, report.overhang_clusters, report.bridges) = field_overhangs(&local, &w, m.quality.res, report.z_min, &o);
                if !report.floating_rings.is_empty() {
                    verify_floating_rings(&local, &w, m.quality.res, &o, &mut report.floating_rings);
                }
            }
        }
        if let Some(issue) = report.shells.and_then(|s| s.warning()) {
            warnings.push(format!("{}: {issue}", m.label));
        }
        let (mut issues, warned) = found(&m.label, &report, fold, made);
        if let Some(it) = items.iter().find(|it| it.label == m.label) {
            match ink::lang::print_plan::PrintPlan::read(&s.doc, it) {
                Err(reason) => issues.push(reason),
                Ok(plan) => {
                    if items.len() > 1 && plan.orient.is_some_and(|o| o != ink::lang::print_plan::Orientation::AsPlaced) {
                        issues.push(format!("The assembly stays together. Check the stated print rotation separately with --target {}.", m.label));
                    }
                    if plan.supports == Some(true) {
                        issues.push(format!("Support contact is unverified. Run ink print slice FILE --target {} --verify --json.", m.label));
                    }
                }
            }
        }
        let mut j = json!({"target": m.label, "res": n(m.quality.res)});
        if format.is_some() {
            if matches!(format, Some(PrintFormat::Stl)) && meshed.len() > 1 && report.unread.is_none() {
                bottoms.push((&m.label, report.z_min));
            }
            let u = &m.quality.unresolved;
            let review = u.cells > 0 || u.refused > 0.0;
            let detail = if u.cells > u.undecided + u.untried {
                "loss_detected"
            } else if review || report.unread.is_some() {
                "unverified"
            } else {
                "no_loss_detected"
            };
            let status = if report.unread.is_some() || report.shells.is_none() {
                "unchecked"
            } else if !issues.is_empty() {
                "issues"
            } else if review {
                "review"
            } else {
                "clear"
            };
            j["triangles"] = json!(world.tris.len());
            j["detail"] = json!(detail);
            j["status"] = json!(status);
        } else {
            j["printable"] = json!(issues.is_empty());
        }
        if let Some(pair) = fold {
            j["folded_faces"] = json!(pair);
        }
        j["issues"] = json!(issues);
        if made.is_some() {
            j["warnings"] = json!(warned);
        }
        extend(&mut j, serde_json::to_value(&report).unwrap_or_default());
        targets.push(j);
    }
    // Unlike 3MF build items, every part of an STL shares one bed in the slicer.
    let bed = bottoms.iter().map(|&(_, z)| z).fold(f64::INFINITY, f64::min);
    for (part, z) in bottoms {
        if z - bed > opts.layer_h {
            warnings.push(format!("A slicer reads this STL as one object. {part} starts {} mm above the bed. Check support or export it separately.", three_digits(z - bed)));
        }
    }
    let mut r = json!({});
    if format.is_none() {
        let all = targets.iter().all(|t| t["printable"] == true);
        r["printable"] = if all && !s.refused.is_empty() { J::Null } else { json!(all) };
    }
    if made.is_some() {
        r["judged_by"] = json!("ink verify dfm --process 3d-print");
    }
    r["layer_height"] = n(opts.layer_h);
    r["max_overhang"] = n(opts.max_angle_deg);
    r["bead_width"] = n(opts.nozzle_w);
    r["max_bridge"] = n(opts.max_bridge);
    r["targets"] = J::Array(targets);
    r
}

/// How far past the limit asked a face may lean and still count as at it. A face at exactly the limit
/// prints, but its facets' normals carry float rounding: an exact 45° chamfer meshed at the default
/// res read up to 45.000000000012° (planar faces, a cube turned 45°), and 45.000003° on 0.1 mm facets,
/// where `>` the limit flagged most of the face. A thousandth of a degree clears that by 300 times and
/// is far below any printer's angle: 45.5° and 46° still fail. It is not for a facet tilted by the mesh
/// itself (a tolerance's worth, 0.3° to 2° at --res 0.25; a sliver on a curved face, to 89°): print-check
/// reads each facet by the field's normal (`field_overhangs`).
pub(super) const OVERHANG_BOUNDARY_EPS_DEG: f64 = 1e-3;

/// `opts` as checked: its overhang limit with `OVERHANG_BOUNDARY_EPS_DEG` (kept below 90°).
pub(super) fn counted(opts: PrintCheckOpts) -> PrintCheckOpts {
    PrintCheckOpts { max_angle_deg: (opts.max_angle_deg + OVERHANG_BOUNDARY_EPS_DEG).min(90.0 - 1e-6), ..opts }
}

pub(super) fn print_opts(a: &Args) -> Result<PrintCheckOpts, InkError> {
    let d = PrintCheckOpts::default();
    let o = PrintCheckOpts {
        layer_h: a.f64("layer-height")?.unwrap_or(d.layer_h),
        max_angle_deg: a.f64("max-overhang")?.unwrap_or(d.max_angle_deg),
        nozzle_w: a.f64("bead-width")?.unwrap_or(d.nozzle_w),
        max_bridge: a.f64("max-bridge")?.unwrap_or(d.max_bridge),
    };
    match o.invalid() {
        Some(why) => Err(InkError::msg(why)),
        None => Ok(o),
    }
}

/// Newton steps taking a facet's centroid onto the surface it stands for. The mesh lies within its
/// tolerance (res / 30) of the surface, so the first step lands on a face to rounding; the second settles
/// a step taken off a crease.
const NEWTON_STEPS: usize = 2;

/// How far, in res, a centroid may move onto the surface. The mesh strays a thirtieth of that (the
/// chamfered cylinder's and the webcam cap's moved at most 0.035 res), and a step is the field's own
/// distance to its surface: a centroid crosses a wall to its far face only where the wall is thinner.
const ONTO_SURFACE: f64 = 0.5;

/// The overhang area and clusters of `world` (target `it`'s mesh, placed), as `check` counts them, but
/// each facet leaning as the surface it stands for: the field's f64 normal where its centroid lands on
/// the surface. A facet's own plane is a chord: on a curved face a sliver's three corners all lie on the
/// surface, yet its plane can lean far from it. An exact 45° cone's chamfer, meshed, read facets to 89°
/// (corners all at one height on the chamfer's rim) and failed as 117 mm² of overhang. A centroid that
/// lands within the first half layer rests on the bed, as a facet there does in `check`. The field's
/// normal is taken even facing against the facet's: such a facet is folded at a crease (two on the webcam
/// cap's rim faced down on a face that faces up). Where the field gives no normal (no surface in reach, a
/// gradient zero or not finite) the facet's own is read. None where the mesh has no facet to read.
/// A cluster that bridges from wall to wall (`bridge::span`) is given apart, and its area left out: it leans, and prints.
fn field_overhangs(local: &ink::octree::Local, w: &Welded, res: f64, z_min: f64, o: &PrintCheckOpts) -> (f64, Vec<OverhangCluster>, Vec<Bridge>) {
    let bed = z_min + 0.5 * o.layer_h;
    let facets: Vec<usize> = (0..w.tris.len()).filter(|&i| norm(w.normal(i)) > 0.0 && w.z_max(i) > bed).collect();
    if facets.is_empty() {
        return (0.0, Vec::new(), Vec::new());
    }
    let reach = ONTO_SURFACE * res;
    let start: Vec<V3> = facets.iter().map(|&i| w.centroid(i)).collect();
    let mut at = start.clone();
    let mut held = vec![true; at.len()];
    let mut g = local.grads(&at);
    for _ in 0..NEWTON_STEPS {
        for (k, gk) in g.iter().enumerate() {
            if !held[k] {
                continue;
            }
            let d = [gk[1], gk[2], gk[3]];
            let d2 = dot(d, d);
            held[k] = d2 > 0.0 && d2.is_finite() && gk[0].is_finite();
            if held[k] {
                let next = sub(at[k], scale(d, gk[0] / d2));
                if norm(sub(next, start[k])) <= reach {
                    at[k] = next;
                } else {
                    held[k] = false;
                }
            }
        }
        g = local.grads(&at);
    }
    let mut leaning = Vec::new();
    let mut lean = vec![[0.0; 3]; w.tris.len()];
    for (k, &i) in facets.iter().enumerate() {
        let own = w.normal(i);
        let d = [g[k][1], g[k][2], g[k][3]];
        let field = (held[k] && norm(d) > 0.0 && norm(d).is_finite()).then(|| scale(d, 1.0 / norm(d)));
        let (n, z) = match field {
            Some(n) => (n, at[k][2]),
            None => (scale(own, 1.0 / norm(own)), w.z_max(i)),
        };
        if is_overhang_face(n, z, z_min, o) {
            lean[i] = n;
            leaning.push(i);
        }
    }
    let mut needs = leaning.iter().fold(0.0, |a, &i| a + w.area(i));
    let (mut clusters, mut bridges, mut bridged) = (Vec::new(), Vec::new(), 0);
    for c in w.clusters(&leaning) {
        let area: f64 = c.iter().map(|&i| w.area(i)).sum();
        if area < o.nozzle_w * o.nozzle_w {
            continue;
        }
        let moment = c.iter().fold([0.0; 3], |acc, &i| std::array::from_fn(|k| acc[k] + w.area(i) * w.centroid(i)[k]));
        let centroid = moment.map(|x| x / area.max(f64::MIN_POSITIVE));
        match bridge::span(local, w, &c, &lean, res, z_min, o) {
            Some(span) => {
                needs -= area;
                bridged += c.len();
                bridges.push(Bridge { span, area, centroid });
            }
            None => clusters.push(OverhangCluster { area, centroid, steepest_deg: c.iter().map(|&i| (-lean[i][2]).clamp(-1.0, 1.0).asin().to_degrees()).fold(0.0, f64::max) }),
        }
    }
    clusters.sort_by(|a, b| b.area.total_cmp(&a.area));
    clusters.truncate(5);
    bridges.sort_by(|a, b| b.span.total_cmp(&a.span).then(b.area.total_cmp(&a.area)));
    bridges.truncate(5);
    // Nothing leaning is left where every cluster bridges, but for the rounding of the sums.
    (if bridged == leaning.len() { 0.0 } else { needs.max(0.0) }, clusters, bridges)
}

/// Same rim-unsupported threshold as `ink::mesh::printability::layers::RING_FREE`.
const RING_FREE: f64 = 0.75;
/// Tiny horizontal/field rounding tolerance (mm), analogous to `OVERHANG_BOUNDARY_EPS_DEG`,
/// so an exact 45° conical hole (`layer_h = 0.2`, `nozzle_w = 0.4`, radial step = `0.2000 mm`)
/// is never failed by floating-point noise while steeper cones (46°+) still fail.
const RING_SUPPORT_EPS_MM: f64 = 1e-4;

/// Verifies each coarse-mesh candidate `FloatingRing` directly against the exact placed SDF.
/// At default mesh cell size (`max_extent / 256`, e.g. `0.85 mm` on a 216 mm part), small
/// 45° conical counterbores span fewer than two mesh cells; sub-cell phase shifts can displace
/// one sliced mesh rim by > `0.5 * nozzle_w` between consecutive layers and trigger a false
/// floating ring even when the exact surface is 100% supported. Projecting the candidate hole
/// contour onto `f(x, y, z_curr) = 0` and checking exact support within `0.5 * nozzle_w` at
/// `z_prev` eliminates mesh-phase false positives while preserving real flat counterbores and
/// steep unsupported rings.
fn verify_floating_rings(local: &ink::octree::Local, w: &Welded, res: f64, o: &PrintCheckOpts, rings: &mut Vec<FloatingRing>) {
    let grow = 0.5 * o.nozzle_w + RING_SUPPORT_EPS_MM;
    let reach = (1.5 * res).max(o.nozzle_w);
    let step = 0.25 * o.nozzle_w.max(o.layer_h);
    let mut kept = Vec::with_capacity(rings.len());
    for mut ring in rings.drain(..) {
        let z_curr = ring.z + 0.5 * o.layer_h;
        let z_prev = ring.z - 0.5 * o.layer_h;
        let Some(loop_pts) = hole_contour_near(w, z_curr, ring.center, ring.diameter, res) else {
            kept.push(ring);
            continue;
        };
        let sampled = sample_closed_loop(&loop_pts, step);
        if sampled.len() < 8 {
            kept.push(ring);
            continue;
        }
        // Project each sampled contour point onto the exact 2D level set `f(x, y, z_curr) = 0`.
        let mut pts: Vec<V3> = sampled.iter().map(|&[x, y]| [x, y, z_curr]).collect();
        let mut alive = vec![true; pts.len()];
        let mut g = local.grads(&pts);
        for _ in 0..5 {
            for (k, gk) in g.iter().enumerate() {
                if !alive[k] {
                    continue;
                }
                let (f, gx, gy) = (gk[0], gk[1], gk[2]);
                let g2 = gx * gx + gy * gy;
                if !(f.is_finite() && g2.is_finite() && g2 > 1e-18) {
                    alive[k] = false;
                    continue;
                }
                let nx = pts[k][0] - f * gx / g2;
                let ny = pts[k][1] - f * gy / g2;
                if (nx - sampled[k][0]).hypot(ny - sampled[k][1]) <= reach {
                    pts[k][0] = nx;
                    pts[k][1] = ny;
                } else {
                    alive[k] = false;
                }
            }
            g = local.grads(&pts);
        }
        let surface_tol = (1e-3 * o.nozzle_w).max(1e-3);
        let mut rim_exact: Vec<([f64; 2], [f64; 2])> = Vec::with_capacity(pts.len());
        for (k, gk) in g.iter().enumerate() {
            if !alive[k] || !gk[0].is_finite() || gk[0].abs() > surface_tol {
                continue;
            }
            let gn = gk[1].hypot(gk[2]);
            if gn > 1e-9 && gn.is_finite() {
                rim_exact.push(([pts[k][0], pts[k][1]], [gk[1] / gn, gk[2] / gn]));
            }
        }
        if rim_exact.len() < 8 {
            kept.push(ring);
            continue;
        }
        // Check exact support at `z_prev` within horizontal distance `grow` of each exact rim point:
        // start at the rim point and step inward along `-∇_xy f` (clamped to disk of radius `grow`).
        let mut supported = vec![false; rim_exact.len()];
        let prev_pts: Vec<V3> = rim_exact.iter().map(|&(p, _)| [p[0], p[1], z_prev]).collect();
        let prev_inward: Vec<V3> = rim_exact.iter().map(|&(p, n)| [p[0] - grow * n[0], p[1] - grow * n[1], z_prev]).collect();
        let g_at = local.grads(&prev_pts);
        let g_in = local.grads(&prev_inward);
        let mut probe: Vec<(usize, V3)> = Vec::new();
        for k in 0..rim_exact.len() {
            if (g_at[k][0].is_finite() && g_at[k][0] <= RING_SUPPORT_EPS_MM) || (g_in[k][0].is_finite() && g_in[k][0] <= RING_SUPPORT_EPS_MM) {
                supported[k] = true;
            } else {
                probe.push((k, prev_pts[k]));
            }
        }
        // 3 steps of 2D projected gradient descent inside `|q - p| <= grow` at `z_prev`
        // handles non-coaxial/elliptical or slightly shifted holes where `∇_xy f(z_prev)` differs from `∇_xy f(z_curr)`.
        for _ in 0..3 {
            if probe.is_empty() {
                break;
            }
            let coords: Vec<V3> = probe.iter().map(|&(_, q)| q).collect();
            let gs = local.grads(&coords);
            let mut next_probe = Vec::new();
            for ((k, mut q), gk) in probe.into_iter().zip(gs) {
                if gk[0].is_finite() && gk[0] <= RING_SUPPORT_EPS_MM {
                    supported[k] = true;
                    continue;
                }
                let gn = gk[1].hypot(gk[2]);
                if !(gk[0].is_finite() && gn > 1e-9 && gn.is_finite()) {
                    continue;
                }
                let step_len = (gk[0] / gn).clamp(0.0, grow);
                q[0] -= step_len * gk[1] / gn;
                q[1] -= step_len * gk[2] / gn;
                let origin = rim_exact[k].0;
                let (dx, dy) = (q[0] - origin[0], q[1] - origin[1]);
                let dist = dx.hypot(dy);
                if dist > grow {
                    q[0] = origin[0] + dx * (grow / dist);
                    q[1] = origin[1] + dy * (grow / dist);
                }
                next_probe.push((k, q));
            }
            probe = next_probe;
        }
        if !probe.is_empty() {
            let coords: Vec<V3> = probe.iter().map(|&(_, q)| q).collect();
            for ((k, _), gk) in probe.into_iter().zip(local.grads(&coords)) {
                if gk[0].is_finite() && gk[0] <= RING_SUPPORT_EPS_MM {
                    supported[k] = true;
                }
            }
        }
        let unsupported = supported.iter().filter(|&&ok| !ok).count();
        let frac = unsupported as f64 / rim_exact.len() as f64;
        if frac > RING_FREE {
            ring.unsupported_pct = 100.0 * frac;
            kept.push(ring);
        }
    }
    *rings = kept;
}

/// Slices `w` at plane `z` and returns the closed 2D hole contour nearest to `center`.
fn hole_contour_near(w: &Welded, z: f64, center: [f64; 2], diameter: f64, res: f64) -> Option<Vec<[f64; 2]>> {
    type EdgeKey = (u32, u32);
    let edge_key = |a: u32, b: u32| if a < b { (a, b) } else { (b, a) };
    let interp = |a: u32, b: u32| -> [f64; 2] {
        let (pa, pb) = (w.pts[a as usize], w.pts[b as usize]);
        let dz = pb[2] - pa[2];
        let t = if dz.abs() > 0.0 { ((z - pa[2]) / dz).clamp(0.0, 1.0) } else { 0.5 };
        [pa[0] + t * (pb[0] - pa[0]), pa[1] + t * (pb[1] - pa[1])]
    };
    let mut adj: HashMap<EdgeKey, Vec<(EdgeKey, [f64; 2])>> = HashMap::new();
    let mut pos: HashMap<EdgeKey, [f64; 2]> = HashMap::new();
    for &[a, b, c] in &w.tris {
        let vs = if w.out < 0.0 { [a, c, b] } else { [a, b, c] };
        let above = vs.map(|v| w.pts[v as usize][2] > z);
        let n_above = above.iter().filter(|&&a| a).count();
        if n_above == 0 || n_above == 3 {
            continue;
        }
        let mut cross_edges = [(0u32, 0u32); 2];
        let mut count = 0;
        for i in 0..3 {
            let (u, v) = (vs[i], vs[(i + 1) % 3]);
            if above[i] != above[(i + 1) % 3] {
                cross_edges[count] = edge_key(u, v);
                count += 1;
            }
        }
        if count != 2 {
            continue;
        }
        let (e0, e1) = (cross_edges[0], cross_edges[1]);
        let p0 = *pos.entry(e0).or_insert_with(|| interp(e0.0, e0.1));
        let p1 = *pos.entry(e1).or_insert_with(|| interp(e1.0, e1.1));
        adj.entry(e0).or_default().push((e1, p1));
        adj.entry(e1).or_default().push((e0, p0));
    }
    let mut visited: std::collections::HashSet<EdgeKey> = std::collections::HashSet::new();
    let max_dist = (0.75 * diameter).max(2.0 * res).max(2.0);
    let mut best: Option<(f64, Vec<[f64; 2]>)> = None;
    for &start in adj.keys() {
        if !visited.insert(start) {
            continue;
        }
        let mut pts = vec![pos[&start]];
        let mut cur = start;
        let mut prev: Option<EdgeKey> = None;
        loop {
            let next = adj.get(&cur).and_then(|ns| ns.iter().find(|&&(k, _)| Some(k) != prev && (k == start || !visited.contains(&k))).copied());
            let Some((nk, np)) = next else { break };
            if nk == start {
                break;
            }
            visited.insert(nk);
            pts.push(np);
            prev = Some(cur);
            cur = nk;
        }
        if pts.len() < 3 {
            continue;
        }
        // Compute polygon centroid (or vertex average if degenerate) and check proximity to `center`.
        let mut area2 = 0.0;
        let mut cx = 0.0;
        let mut cy = 0.0;
        for i in 0..pts.len() {
            let (p, q) = (pts[i], pts[(i + 1) % pts.len()]);
            let cr = p[0] * q[1] - q[0] * p[1];
            area2 += cr;
            cx += (p[0] + q[0]) * cr;
            cy += (p[1] + q[1]) * cr;
        }
        let c = if area2.abs() > 1e-12 {
            [cx / (3.0 * area2), cy / (3.0 * area2)]
        } else {
            let n = pts.len() as f64;
            [pts.iter().map(|p| p[0]).sum::<f64>() / n, pts.iter().map(|p| p[1]).sum::<f64>() / n]
        };
        let d = (c[0] - center[0]).hypot(c[1] - center[1]);
        if d <= max_dist && best.as_ref().is_none_or(|(bd, _)| d < *bd) {
            best = Some((d, pts));
        }
    }
    best.map(|(_, pts)| pts)
}

fn sample_closed_loop(pts: &[[f64; 2]], step: f64) -> Vec<[f64; 2]> {
    let m = pts.len();
    if m < 3 {
        return Vec::new();
    }
    let len: f64 = (0..m).map(|i| (pts[(i + 1) % m][0] - pts[i][0]).hypot(pts[(i + 1) % m][1] - pts[i][1])).sum();
    if !(len > 0.0 && len.is_finite()) {
        return Vec::new();
    }
    let n = ((len / step).ceil() as usize).clamp(32, 256);
    let mut out = Vec::with_capacity(n);
    let (mut idx, mut walked) = (0usize, 0.0);
    for i in 0..n {
        let want = len * i as f64 / n as f64;
        loop {
            let p = pts[idx % m];
            let q = pts[(idx + 1) % m];
            let l = (q[0] - p[0]).hypot(q[1] - p[1]);
            if want <= walked + l || idx + 1 >= m {
                let t = if l > 0.0 { ((want - walked) / l).clamp(0.0, 1.0) } else { 0.0 };
                out.push([p[0] + t * (q[0] - p[0]), p[1] + t * (q[1] - p[1])]);
                break;
            }
            walked += l;
            idx += 1;
        }
    }
    out
}

/// A mesh's corners welded where they are the same point, as `check` reads it: its facets meet where
/// they share a corner, and face out (all turned where the mesh encloses negative volume).
struct Welded {
    pts: Vec<V3>,
    tris: Vec<[u32; 3]>,
    out: f64,
}

impl Welded {
    fn of(m: &Mesh) -> Welded {
        let Mesh { verts: pts, tris } = weld(m);
        let mut w = Welded { pts, tris, out: 1.0 };
        if let Some(&o) = w.pts.first() {
            let volume: f64 = w.tris.iter().map(|t| t.map(|v| sub(w.pts[v as usize], o))).map(|[a, b, c]| dot(a, cross(b, c))).sum();
            w.out = if volume < 0.0 { -1.0 } else { 1.0 };
        }
        w
    }
    fn corners(&self, i: usize) -> [V3; 3] {
        self.tris[i].map(|v| self.pts[v as usize])
    }
    /// Twice the area, facing out.
    fn normal(&self, i: usize) -> V3 {
        scale(normal(self.corners(i)), self.out)
    }
    fn area(&self, i: usize) -> f64 {
        0.5 * norm(self.normal(i))
    }
    fn centroid(&self, i: usize) -> V3 {
        let [a, b, c] = self.corners(i);
        std::array::from_fn(|k| (a[k] + b[k] + c[k]) / 3.0)
    }
    fn z_max(&self, i: usize) -> f64 {
        self.corners(i).iter().map(|p| p[2]).fold(f64::NEG_INFINITY, f64::max)
    }
    fn bounds(&self) -> Option<(V3, V3)> {
        let (lo, hi) = self
            .tris
            .iter()
            .flatten()
            .map(|&v| self.pts[v as usize])
            .fold(([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]), |(lo, hi), p| (std::array::from_fn(|k| lo[k].min(p[k])), std::array::from_fn(|k| hi[k].max(p[k]))));
        (0..3).all(|k| (hi[k] - lo[k]).is_finite()).then_some((lo, hi))
    }
    /// `ts` in groups that share corners.
    fn clusters(&self, ts: &[usize]) -> Vec<Vec<usize>> {
        let mut parent: Vec<u32> = (0..self.pts.len() as u32).collect();
        for &i in ts {
            let [a, b, c] = self.tris[i];
            let r = find(&mut parent, a);
            for v in [b, c] {
                let q = find(&mut parent, v);
                parent[q as usize] = r;
            }
        }
        let mut groups: HashMap<u32, Vec<usize>> = HashMap::new();
        for &i in ts {
            groups.entry(find(&mut parent, self.tris[i][0])).or_default().push(i);
        }
        groups.into_values().collect()
    }
}

pub(super) fn weld(m: &Mesh) -> Mesh {
    let mut ids: HashMap<[u64; 3], u32, MixHash> = HashMap::with_capacity_and_hasher(m.verts.len(), MixHash::default());
    let mut mesh = Mesh { verts: Vec::with_capacity(m.verts.len()), tris: Vec::with_capacity(m.tris.len()) };
    for t in &m.tris {
        let [Some(&a), Some(&b), Some(&c)] = t.map(|i| m.verts.get(i as usize)) else { continue };
        if a == b || b == c || c == a || ![a, b, c].iter().flatten().all(|v| v.is_finite()) {
            continue;
        }
        // Only corners of surviving triangles exist in the file. Signed zeros coincide.
        mesh.tris.push([a, b, c].map(|p| {
            *ids.entry(p.map(|v| (v + 0.0).to_bits())).or_insert_with(|| {
                mesh.verts.push(p);
                mesh.verts.len() as u32 - 1
            })
        }));
    }
    mesh
}
