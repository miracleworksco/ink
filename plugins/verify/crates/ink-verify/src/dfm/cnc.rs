//! `cnc`: thin and tall walls, internal corner radii (largest endmill that fits), deep pockets,
//! and setup accessibility (undercuts and the number of setups needed).

use super::bore::{RoundHoleHit, breakouts};
use super::geom::{PartField, Sample, axpy, basis, cluster, cluster_radius, cross, dist, dot, normalize, scale};
use super::thread::Threads;
use super::{DfmDiagnostic, DfmSeverity, PartCtx, diag, fmt_pt, sort_take, thin_wall_diags};
use ink_core::V3;
use rayon::prelude::*;

/// The least a cut wall may be in this stock, and where that comes from.
pub(super) struct WallLimits {
    /// Under this a shop will ask about it.
    pub limit: f64,
    /// Under this it does not stand up to the cutter.
    fails: f64,
    pub rule: String,
    pub metal: bool,
    known: bool,
}

impl WallLimits {
    pub fn warns(&self) -> Option<(f64, &'static str)> {
        (self.fails < self.limit).then_some((self.fails, "It bends and chatters under the cutter: it takes light cuts, or something to hold it."))
    }
}

pub(super) fn wall_limits(ctx: &PartCtx) -> WallLimits {
    let mat = ctx.material().unwrap_or("unspecified");
    let record = ink::materials::lookup(mat);
    let (limit, fails, src, known) = match (ctx.opts.cnc.min_wall_mm, record.as_ref().and_then(|m| m["class"].as_str())) {
        (Some(w), _) => (w, w, "min_wall_mm option".to_string(), true),
        (None, Some("metal")) => (1.0, 0.5, format!("metal default ({mat})"), true),
        (None, Some("plastic")) => (1.5, 1.0, format!("plastic default ({mat})"), true),
        (None, Some(other)) => (1.5, 1.0, format!("{other} stock ({mat})"), false),
        (None, None) => (1.5, 1.0, format!("unknown stock class ({mat})"), false),
    };
    WallLimits { limit, fails, rule: format!("cnc min wall {limit} mm ({src})"), metal: record.is_some_and(|m| m["class"] == "metal"), known }
}

/// The tool directions the caller stated, or `None` when the shop is to choose.
pub(super) fn stated_setups(ctx: &PartCtx) -> Result<Option<Vec<V3>>, String> {
    let o = &ctx.opts.cnc;
    if !o.setups_explicit && o.setups == super::CncOptions::default().setups {
        return Ok(None);
    }
    let setups: Vec<V3> = o.setups.iter().map(|&d| normalize(d).ok_or_else(|| "cnc.setups must be non-zero vectors".to_string())).collect::<Result<_, _>>()?;
    if setups.is_empty() {
        return Err("cnc.setups must list at least one tool direction".into());
    }
    Ok(Some(setups))
}

/// The six faces of the part's own box, so a plate standing on edge in an assembly is still
/// milled flat.
pub(super) fn own_faces(ctx: &PartCtx) -> [V3; 6] {
    let pose = &ctx.scene.parts[ctx.idx].pose;
    [[0.0, 0.0, 1.0], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, -1.0, 0.0]].map(|d| pose.apply_vec(d))
}

pub(super) fn check(ctx: &PartCtx) -> Result<Vec<DfmDiagnostic>, String> {
    let part = &ctx.scene.parts[ctx.idx];
    let stated = stated_setups(ctx)?;
    let dirs = stated.clone().unwrap_or_else(|| own_faces(ctx).to_vec());
    let axes = lines(&dirs);
    let field = PartField::new(ctx.scene, ctx.idx);
    let samples = ctx.walls.part(ctx.idx, None)?.surface_samples();
    if samples.is_empty() {
        return Err(format!("part '{}': no surface samples converged", field.name));
    }
    let mut threads = Threads::new(ctx, &field, &samples, &axes);
    let samples = threads.others(&samples);
    let walls = wall_limits(ctx);
    let min_wall = walls.limit;
    let (mut out, placed) = thin_wall_diags(
        ctx,
        "cnc_thin_wall",
        min_wall,
        walls.warns(),
        &walls.rule,
        |s| threads.holds_both(s.point_a, s.point_b),
        |t| format!("Thicken this wall from {t:.2} mm to at least {min_wall:.2} mm; thin walls deflect and chatter under the cutter."),
        |_| None,
    )?;
    if !walls.known {
        out.push(diag(
            DfmSeverity::Warning,
            "cnc_unknown_stock",
            &part.name,
            "CNC wall minimum by stock class",
            placed.report.thinnest_measured_mm,
            min_wall,
            "mm",
            part.world_aabb.center(),
            format!("No CNC wall rule for this stock. Applied the stricter {}.", walls.rule),
            "Name a standard metal or plastic, or set --min-wall for this stock.",
        ));
    }

    let vis = visibility(&field, &samples, &dirs);
    let mut plan = Plan::new(&field, &samples, dirs.clone(), &vis, stated.is_some(), &mut threads);
    let (corner_diags, round_holes, arcs) = internal_corners(ctx, &field, &samples, &axes, &mut plan, &vis, &mut threads);
    // A setup that is used may be flipped at will: a through feature is cut from both its ends.
    let used = plan.with_flips();
    let axes = lines(&used);
    // A wall stands while it is milled from the face it stands on, not when the part is turned on its side.
    let standing = lines(&used[..plan.used.len().clamp(1, 2)]);
    out.extend(tall_walls(ctx, &field, &placed, &samples, &standing));
    out.extend(corner_diags);
    out.extend(drilled_holes(ctx, &field, &round_holes, &used));
    let open = breakouts(ctx, &field, &arcs, Vec::new(), min_wall, "cnc");
    out.extend(plan.diags(ctx, &field, &samples));
    out.extend(grip(&field, &samples));
    // Seen already, but for a single setup, whose lowest face is then the stock's.
    let vis = if used.len() == 1 && dirs.len() > 1 {
        visibility(&field, &samples, &used)
    } else {
        let at: Vec<usize> = used.iter().map(|u| dirs.iter().position(|d| d == u).expect("one of the directions tried")).collect();
        vis.iter().map(|row| at.iter().map(|&k| row[k]).collect()).collect()
    };
    // An open pilot leaves a thin crescent at its floor. It is not
    // another pocket requiring a long end mill.
    let pilot_floor = |d: &DfmDiagnostic| {
        d.code == "cnc_deep_pocket"
            && open.iter().any(|b| {
                arcs.iter().any(|h| {
                    let offset = super::geom::sub(d.location_mm, h.center);
                    let z = dot(h.axis, offset);
                    let direction = scale(h.axis, -z.signum());
                    dist(h.center, b.location_mm) < 1e-5
                        && (b.severity == DfmSeverity::Error && b.limit == 0. || super::bore::pilot(ctx, h))
                        && super::geom::norm(cross(offset, h.axis)) <= h.radius
                        && field.normal(d.location_mm).is_some_and(|n| dot(n, direction) > 0.999)
                        && field.march(d.location_mm, direction, super::geom::CROSSING_MM, z.abs(), false, &mut Vec::new()).is_none()
                })
            })
    };
    out.extend(pockets(ctx, &field, &samples, &axes, &used, &vis).into_iter().filter(|d| !pilot_floor(d)));
    out.extend(sort_take(open, ctx.opts.max_findings_per_check));
    out.extend(field.narrow_slot(&samples, SMALLEST_DRILL, |_, _, _| true));
    out.extend(threads.diags(&field));
    Ok(out)
}

/// A vice holds a part by two flats that face away from each other. A block being milled still has
/// its own; a part with none left is held for its last setup by jaws made to its shape.
fn grip(field: &PartField, samples: &[Sample]) -> Option<DfmDiagnostic> {
    let few: Vec<&Sample> = samples.iter().filter(|s| !s.crease).step_by((samples.len() / 1500).max(1)).collect();
    // Two samples a millimetre or more apart that face one way lie on a flat, or a straight round side.
    let flat = |n: V3| {
        let (u, v) = basis(n);
        // Outside the part, and not the floor of a pocket: a jaw comes in from some side.
        let sees = |p: V3, d: V3| field.ray_escapes(p, n, d, 0.06, &mut Vec::new());
        let open = |p: V3| sees(p, n) && [u, v, scale(u, -1.0), scale(v, -1.0)].iter().any(|&d| sees(p, d));
        let on: Vec<V3> = few.iter().filter(|s| dot(s.n, n) > 0.9999 && open(s.p)).map(|s| s.p).collect();
        on.iter().any(|&p| dist(p, on[0]) >= 1.0)
    };
    let held = few.iter().step_by((few.len() / 100).max(1)).any(|s| flat(s.n) && flat(scale(s.n, -1.0)));
    (!held && !few.is_empty()).then(|| {
        diag(
            DfmSeverity::Warning,
            "cnc_grip",
            &field.name,
            "two flats facing away from each other, for a vice",
            0.0,
            2.0,
            "count",
            field.aabb.center(),
            "It has no two flats facing away from each other: once its first side is cut, no vice holds it for the second.",
            "Nothing, if soft jaws cut to its shape are worth their cost; otherwise leave two parallel flats, or a tab to cut off.",
        )
    })
}

/// Distinct tool-axis lines (a +Z/-Z pair shares one line).
pub(super) fn lines(dirs: &[V3]) -> Vec<V3> {
    let mut axes: Vec<V3> = Vec::new();
    for &d in dirs {
        if axes.iter().all(|a| dot(*a, d).abs() < 0.999) {
            axes.push(d);
        }
    }
    axes
}

fn tall_walls(ctx: &PartCtx, field: &PartField, placed: &crate::wall::PlacedWall<'_>, samples: &[Sample], axes: &[V3]) -> Vec<DfmDiagnostic> {
    let o = &ctx.opts.cnc;
    // Reuse the wall X-ray's exact inward chords when every candidate wall (`<= wall_cap`) lies
    // within the X-ray's search horizon (`1.05 * diag`), avoiding redundant inward marches.
    let wall_cap = (field.diag / o.max_wall_aspect.max(1e-6)).max(0.5);
    let climb_wall = |p: V3, n: V3, t: f64, slots: &mut Vec<ink_core::interval::I>| -> Option<(f64, f64, f64, V3)> {
        let a = *axes.iter().min_by(|x, y| dot(**x, n).abs().total_cmp(&dot(**y, n).abs()))?;
        if dot(a, n).abs() > 0.5 || t <= 1e-3 {
            return None;
        }
        let u = scale(n, -1.0);
        let m = axpy(p, 0.5 * t, u);
        if !(field.f(m) < 0.0) {
            return None;
        }
        let w = normalize(axpy(a, -dot(a, u), u))?;
        let step = (0.5 * t).max(0.05);
        let mut stands = |k: i32| {
            let y = axpy(m, k as f64 * step, w);
            let out = |k: f64| field.f(axpy(y, k * t, u)) > 0.0;
            // No thicker than half as much again: out in the air that far off its middle, or measured.
            field.f(y) < 0.0
                && ((out(0.75) && out(-0.75))
                    || field.march(y, u, 0.0, 1.5 * t, true, slots).is_some_and(|fw| field.march(y, scale(u, -1.0), 0.0, 1.5 * t - fw, true, slots).is_some()))
        };
        // Gone half the height that matters both up and down, it is not tall.
        let half = (0.5 * o.max_wall_aspect * t / step).floor() as i32;
        if half > 0 && !stands(half) && !stands(-half) {
            return None;
        }
        let mut climb = |up: i32| (1..=400).take_while(|k| stands(up * k)).count();
        let height = (climb(1) + climb(-1) + 1) as f64 * step;
        let ratio = height / t;
        (ratio > o.max_wall_aspect).then_some((ratio, height, t, m))
    };
    let hits: Vec<(f64, f64, f64, V3)> = if wall_cap <= 1.04 * field.diag {
        let cand: Vec<crate::types::WallSpot> =
            placed.chords().take_while(|c| c.thickness_mm <= wall_cap).filter(|c| c.thickness_mm > 1e-3 && dot(c.normal_a, c.normal_b) <= -0.866).collect();
        cand.par_iter().map_init(Vec::new, |slots, c| climb_wall(c.point_a, c.normal_a, c.thickness_mm, slots)).flatten().collect()
    } else {
        samples
            .par_iter()
            .filter(|s| !s.crease)
            .map_init(Vec::new, |slots, s| {
                let a = *axes.iter().min_by(|x, y| dot(**x, s.n).abs().total_cmp(&dot(**y, s.n).abs()))?;
                if dot(a, s.n).abs() > 0.5 {
                    return None; // horizontal floor/ceiling, not a standing wall
                }
                let u = scale(s.n, -1.0);
                let m0 = axpy(s.p, 1e-4, u);
                let t_exit = field.march(m0, u, 0.0, wall_cap, true, slots)?;
                let t = t_exit + 1e-4;
                if t <= 1e-3 {
                    return None;
                }
                let nb = field.normal(axpy(m0, t_exit, u))?;
                if dot(s.n, nb) > -0.866 {
                    return None;
                }
                climb_wall(s.p, s.n, t, slots)
            })
            .flatten()
            .collect()
    };
    if hits.is_empty() {
        return Vec::new();
    }
    let pts: Vec<V3> = hits.iter().map(|h| h.3).collect();
    let mut out = Vec::new();
    for g in cluster(&pts, cluster_radius(field.diag, ctx.opts.n_samples).max(2.0)) {
        let &(ratio, height, t, m) = g.iter().map(|&i| &hits[i]).max_by(|a, b| a.0.total_cmp(&b.0)).expect("non-empty");
        out.push(diag(
            DfmSeverity::Warning,
            "cnc_tall_thin_wall",
            &field.name,
            format!("max wall height/thickness {}", o.max_wall_aspect),
            ratio,
            o.max_wall_aspect,
            "ratio",
            m,
            format!("Wall {t:.2} mm thick stands {height:.1} mm tall (height/thickness {ratio:.1}) at {}: it will chatter and deflect while machined.", fmt_pt(m)),
            format!("Thicken the wall to at least {:.2} mm, lower it, or tie it to a neighbouring wall with a rib.", height / o.max_wall_aspect),
        ));
    }
    sort_take(out, ctx.opts.max_findings_per_check)
}

/// How the flat end of an endmill cuts a corner.
struct FlatCut {
    /// The direction it comes from: one of the plan's, or an angle between them.
    from: Result<usize, V3>,
    /// The radius of the cutter that fits, when a facing wall leaves room for less than
    /// `min_internal_radius_mm`.
    narrow: Option<f64>,
}

/// A sharp corner an endmill's flat end cuts, and how.
struct SquareCut {
    from: Vec<Result<usize, V3>>,
    at: V3,
    along: V3,
    /// The radius of the widest cutter there is room for, infinite where nothing faces the wall.
    narrow: f64,
}

/// The flat-ended cuts that make the corner between faces `n1` (at `p`) and `n2` (at `hit`). Such
/// a cutter stands square on one of the two faces, so only their own normals need trying:
/// - the corner is not acute (`dot(n1, n2) >= -0.02`), so the other face does not overhang, and
/// - a disk seated against the wall just above the floor clears all surrounding material and
///   escapes unobstructed (rejecting 3-face internal cube corners within a radius of the third
///   wall, and overhangs).
///
/// The disk is `min_internal_radius_mm`'s, or what a facing wall leaves room for. A setup not yet
/// `in_use` is bought for this corner alone, so nothing else judges its reach: its cutter must also
/// be stout enough to stand as deep as the wall is high (`max_corner_reach_aspect`).
fn cut_by_flat_endmill(
    field: &PartField,
    o: &super::CncOptions,
    plan: &Plan,
    in_use: &[bool],
    (p, n1): (V3, V3),
    (hit, n2): (V3, V3),
    slots: &mut Vec<ink_core::interval::I>,
) -> Vec<FlatCut> {
    // The first face, at the corner itself: a curved one has turned since `p`.
    let over = axpy(hit, 0.02, n2);
    let (p, n1) = field
        .march(over, scale(n1, -1.0), 0.0, 0.3, false, slots)
        .map(|t| axpy(over, -t, n1))
        .and_then(|q| Some((q, field.normal(q)?)))
        .filter(|(_, n)| dot(*n, n2) < 0.99)
        .unwrap_or((p, n1));
    // Which way the corner runs here: a curved wall's turns with it.
    let Some(along) = normalize(cross(n1, n2)).filter(|_| dot(n1, n2) >= -0.02) else { return Vec::new() };
    let mut cut = |d: V3, wall: V3, n_wall: V3| -> Option<FlatCut> {
        let from = plan.dirs.iter().position(|&e| dot(d, e) > 0.99).ok_or(d);
        if from.is_err() && plan.stated {
            return None;
        }
        let w_perp = normalize(axpy(n_wall, -dot(n_wall, d), d))?;
        let lift = 0.05;
        let above = axpy(axpy(hit, lift, d), 0.01, n_wall);
        let clear = |q: V3, slots: &mut Vec<ink_core::interval::I>| field.f(q) > 0.0 && field.ray_escapes(q, d, d, 0.05, slots);
        if !clear(above, slots) {
            return None;
        }
        let mut r = o.min_internal_radius_mm;
        let mut narrow = None;
        if let Some(across) = field.march(above, w_perp, 0.0, 2.0 * r, false, slots) {
            r = 0.49 * across;
            narrow = Some(0.5 * across);
        }
        // Beside a rounded corner of the wall itself, the cutter is the one that fits that round:
        // whether it is too small is asked of the wall's corner, not of the floor's.
        if let Some(t) = field.march(above, scale(n_wall, -1.0), 0.0, 0.3, false, slots) {
            let w = axpy(above, -t, n_wall);
            for t in [along, scale(along, -1.0)] {
                if let Some(h) = field.concave_radius(w, n_wall, t, 0.02, 2.0 * r + 1.0, slots).filter(|h| !h.is_sharp) {
                    r = r.min(0.9 * h.radius);
                }
            }
        }
        if !from.is_ok_and(|k| in_use[k]) && o.max_corner_reach_aspect > 0.0 {
            let inside = axpy(axpy(wall, -0.02, n_wall), 0.02, d);
            let height = field.march(inside, d, 0.0, field.diag, true, slots).unwrap_or(field.diag);
            r = r.max(height / (2.0 * o.max_corner_reach_aspect));
        }
        let c = axpy(axpy(hit, r, w_perp), lift, d);
        let (u, v) = basis(d);
        let r_chk = 0.95 * r;
        (clear(c, slots)
            && (0..8).all(|k| {
                let ang = k as f64 * std::f64::consts::FRAC_PI_4;
                clear(axpy(axpy(c, r_chk * ang.cos(), u), r_chk * ang.sin(), v), slots)
            }))
        .then_some(FlatCut { from, narrow })
    };
    [cut(n1, hit, n2), cut(n2, p, n1)].into_iter().flatten().collect()
}

/// Measure the exact effective endmill reach depth (mm) of a vertical internal corner fillet of
/// radius `r` at `hit` (normal `n2`, adjacent sample `p` with normal `n1`) along setup axis `a`.
///
/// The corner exists only where BOTH adjacent walls persist along `±a` (`min` of the two top
/// rims, `max` of the two bottom rims). If the corner opens cleanly to BOTH `+a` and `-a` and
/// both setup directions are allowed, each side cuts half the wall height (`0.5 * depth`).
fn corner_reach_depth(field: &PartField, setups: &[V3], a: V3, p: V3, n1: V3, hit: V3, n2: V3, r: f64, slots: &mut Vec<ink_core::interval::I>) -> Option<f64> {
    let wall_span = |pt: V3, n: V3, slots: &mut Vec<ink_core::interval::I>| -> Option<(f64, f64)> {
        let w_in = [0.05, 0.01].iter().map(|&e| axpy(pt, -e, n)).find(|&q| field.f(q) < 0.0)?;
        let z0 = dot(w_in, a);
        let e_pos = field.march(w_in, a, 0.0, 2.0 * field.diag, true, slots).unwrap_or(0.0);
        let e_neg = field.march(w_in, scale(a, -1.0), 0.0, 2.0 * field.diag, true, slots).unwrap_or(0.0);
        Some((z0 - e_neg, z0 + e_pos))
    };
    let (bot1, top1) = wall_span(p, n1, slots)?;
    let (bot2, top2) = wall_span(hit, n2, slots)?;
    let rim_pos = top1.min(top2);
    let rim_neg = bot1.max(bot2);
    if !(rim_pos > rim_neg + 1e-3) {
        return None;
    }

    // Air point along the tangent endmill's axis inside the corner fillet.
    let c_air = [1.0, 0.5, 0.25].iter().map(|&f| axpy(hit, f * r, n2)).find(|&q| field.f(q) > 0.0)?;
    let z_air = dot(c_air, a);
    let hit_pos = field.march(c_air, a, 0.0, 2.0 * field.diag, false, slots);
    let hit_neg = field.march(c_air, scale(a, -1.0), 0.0, 2.0 * field.diag, false, slots);

    let can_pos = setups.iter().any(|&d| dot(d, a) > 0.999);
    let can_neg = setups.iter().any(|&d| dot(d, a) < -0.999);
    let open_pos = can_pos && hit_pos.is_none();
    let open_neg = can_neg && hit_neg.is_none();

    let eff_depth = match (open_pos, open_neg) {
        (true, true) => 0.5 * (rim_pos - rim_neg),
        (true, false) => {
            let z_bot = hit_neg.map_or(rim_neg, |t| (z_air - t).max(rim_neg));
            rim_pos - z_bot
        }
        (false, true) => {
            let z_top = hit_pos.map_or(rim_pos, |t| (z_air + t).min(rim_pos));
            z_top - rim_neg
        }
        (false, false) => return None,
    };
    (eff_depth.is_finite() && eff_depth > 0.0).then_some(eff_depth)
}

/// Internal corners along the tool axis: the smallest concave radius of near-vertical walls,
/// measured in the plane perpendicular to the axis, plus endmill reach-aspect checks on deep
/// filleted corners. Round holes are collected for `drilled_holes` instead of corner checks.
///
/// A corner only a setup not yet in use can cut puts that setup into `plan`.
pub(super) fn internal_corners(
    ctx: &PartCtx,
    field: &PartField,
    samples: &[Sample],
    axes: &[V3],
    plan: &mut Plan,
    vis: &[Vec<bool>],
    threads: &mut Threads,
) -> (Vec<DfmDiagnostic>, Vec<RoundHoleHit>, Vec<RoundHoleHit>) {
    let o = &ctx.opts.cnc;
    let dirs = plan.dirs.clone();
    let setups = &dirs[..];
    let in_use: Vec<bool> = (0..dirs.len()).map(|k| plan.stated || plan.used.iter().any(|u| u.0 == k)).collect();
    let before: &Plan = plan;
    let mut square: Vec<SquareCut> = Vec::new();
    let min_r = o.min_internal_radius_mm;
    let delta = (0.05 * min_r).clamp(0.02, 0.1);
    let l_max = 3.0 * min_r + 1.0;
    let ext = field.aabb.extents();
    let mut recs: Vec<(f64, bool, V3, V3)> = Vec::new();
    // Raw corner-reach candidates `(r, p, n1, hit, n2, axis)` — clustered BEFORE measuring
    // vertical reach depth so `corner_reach_depth` runs once per distinct corner, not per sample.
    let mut reach_cands: Vec<(f64, V3, V3, V3, V3, V3)> = Vec::new();
    let mut arcs = Vec::new();
    let mut round_holes: Vec<RoundHoleHit> = Vec::new();
    let mut cutters: Vec<(usize, &GrooveCutter)> = Vec::new();
    for &(_, d, cutter) in &before.grooved {
        if cutters.iter().all(|c| c.0 != d || c.1.name != cutter.name) {
            cutters.push((d, cutter));
        }
    }
    for &a in axes {
        let axis_span = ext[0] * a[0].abs() + ext[1] * a[1].abs() + ext[2] * a[2].abs();
        let max_reach_r = if o.max_corner_reach_aspect > 0.0 { axis_span / (2.0 * o.max_corner_reach_aspect) } else { 0.0 };
        let found: Vec<(Option<(f64, bool, V3, V3)>, Option<(f64, V3, V3, V3, V3, V3)>, Option<RoundHoleHit>, Option<RoundHoleHit>, Option<SquareCut>)> = samples
            .par_iter()
            .enumerate()
            .filter(|(_, s)| dot(s.n, a).abs() < 0.2)
            .map_init(Vec::new, |slots, (idx, s)| {
                let mut best: Option<(f64, bool, V3, V3)> = None;
                let mut best_reach: Option<(f64, V3, V3, V3, V3, V3)> = None;
                let mut arc = None;
                let mut hole: Option<RoundHoleHit> = None;
                let Some(t) = normalize(cross(a, s.n)) else { return (None, None, None, None, None) };
                let mut side_cut = None;
                for dir in [t, scale(t, -1.0)] {
                    let Some(h) = field.concave_radius(s.p, s.n, dir, delta, l_max, slots) else { continue };
                    // A tangent breakout can still pass the coarse full-round
                    // test. Keep both closed and partial arcs for the side check.
                    let center = axpy(h.hit, h.radius, h.hit_normal);
                    if !s.crease && arc.is_none() && !h.is_sharp && h.radius >= 0.5 && field.f(center) >= 0.5 * h.radius {
                        arc = Some(RoundHoleHit { axis: a, center, radius: h.radius, lean: [0.0; 3], rim: None });
                    }
                    if field.is_full_round(&h, s.n, dir) {
                        if hole.is_none() {
                            hole = Some(RoundHoleHit { axis: a, center, radius: h.radius, lean: [0.0; 3], rim: None });
                        }
                        continue;
                    }
                    // A tiny circle can turn as fast as a crease at the wall
                    // sampler's scale. Accept only verified circles there.
                    if s.crease {
                        continue;
                    }
                    // A round between a floor and a wall is a bull-nosed cutter's, from over the floor.
                    if !h.is_sharp && dirs.iter().enumerate().any(|(k, &d)| in_use[k] && vis[idx][k] && dot(d, a).abs() < 0.2 && dot(s.n, d).min(dot(h.hit_normal, d)) >= -0.01) {
                        continue;
                    }
                    if h.is_sharp {
                        let cut = cut_by_flat_endmill(field, o, before, &in_use, (s.p, s.n), (h.hit, h.hit_normal), slots);
                        if !cut.is_empty() {
                            let narrow = cut.iter().map(|c| c.narrow.unwrap_or(f64::INFINITY)).fold(0.0, f64::max);
                            side_cut = Some(SquareCut { from: cut.iter().map(|c| c.from).collect(), at: h.hit, along: a, narrow });
                            continue;
                        }
                    }
                    // The square edge of a groove cutter in use cuts both sides of it. (The other is asked just off the corner.)
                    let other = Sample { p: axpy(h.hit, 2.0 * EDGE_MM, s.n), n: h.hit_normal, crease: false };
                    if cutters.iter().any(|&(d, cutter)| [s, &other].into_iter().all(|s| cutter.cuts(field, s, dirs[d], slots))) {
                        continue;
                    }
                    if h.is_sharp || h.radius < min_r * (1.0 - 1e-3) {
                        let reported_r = if h.is_sharp { 0.0 } else { h.radius };
                        if best.is_none_or(|b| (h.is_sharp && !b.1) || (h.is_sharp == b.1 && reported_r < b.0)) {
                            best = Some((reported_r, h.is_sharp, h.hit, a));
                        }
                    }
                    if !h.is_sharp && h.radius >= 0.25 && h.radius < max_reach_r && best_reach.is_none_or(|b| h.radius < b.0) {
                        best_reach = Some((h.radius, s.p, s.n, h.hit, h.hit_normal, a));
                    }
                }
                (best, best_reach, hole, arc, side_cut)
            })
            .collect();
        for (c, rc, h, arc, side_cut) in found {
            arcs.extend(arc);
            square.extend(side_cut.filter(|c| !threads.holds(c.at)));
            if let Some(r) = c
                && !threads.take(r.2)
            {
                recs.push(r);
            }
            if let Some(rr) = rc
                && !threads.holds(rr.3)
            {
                reach_cands.push(rr);
            }
            if let Some(hh) = h {
                round_holes.push(hh);
            }
        }
    }
    let in_bore = |p: V3, a: V3| {
        round_holes.iter().any(|h| {
            let rel = super::geom::sub(p, h.center);
            let up = dot(rel, h.axis);
            dot(a, h.axis).abs() < 0.1 && dist(rel, scale(h.axis, up)) <= h.radius + 1e-3 && up.abs() <= 2.0 * h.radius
        })
    };
    square.retain(|c| !in_bore(c.at, c.along));
    for c in &square {
        plan.cut_from(&c.from, c.at);
    }
    // Where a curved face meets another sharply, some probes read a small round. The sharp ones
    // beside them have been cut square.
    recs.retain(|r| r.1 || square.iter().all(|c| dist(c.at, r.2) > min_r.max(1.0)));
    recs.extend(square.iter().filter(|c| c.narrow < min_r * (1.0 - 1e-3)).map(|c| (c.narrow, false, c.at, c.along)));
    recs.retain(|&(r, sharp, p, a)| {
        // Across a bore, inside it, by its wall: its drill's own point or floor.
        !in_bore(p, a)
            && !round_holes.iter().any(|h| {
                let rel = super::geom::sub(p, h.center);
                let up = dot(rel, h.axis);
                let out = dist(rel, scale(h.axis, up));
                // Near a bore rim the normal can turn onto the end face. Corroborate the
                // radius on another slice of the same cylinder. Never discard a sharp edge.
                !sharp && dot(a, h.axis).abs() >= 0.999 && (r - h.radius).abs() < 0.06 * r && (out - r).abs() < 0.06 * r
            })
    });
    let pts: Vec<V3> = recs.iter().map(|r| r.2).collect();
    let mut sharp_out = Vec::new();
    for g in cluster(&pts, min_r.max(1.0)) {
        let &(r, sharp, loc, a) = g.iter().map(|&i| &recs[i]).min_by(|x, y| y.1.cmp(&x.1).then_with(|| x.0.total_cmp(&y.0))).expect("non-empty");
        sharp_out.push(diag(
            if sharp { DfmSeverity::Error } else { DfmSeverity::Warning },
            "cnc_sharp_internal_corner",
            &field.name,
            format!("min internal corner radius {min_r} mm ({:.0} mm endmill)", 2.0 * min_r),
            r,
            min_r,
            "mm",
            loc,
            if sharp {
                format!("Sharp internal corner along the {} tool axis at {}: no rotating endmill can cut a zero-radius inside corner.", fmt_pt(a), fmt_pt(loc),)
            } else {
                format!(
                    "Internal corner along the {} tool axis at {} has radius {r:.2} mm (below the {min_r:.2} mm limit); the largest endmill that fits is {:.2} mm.",
                    fmt_pt(a),
                    fmt_pt(loc),
                    2.0 * r
                )
            },
            format!("Add an internal fillet of at least {min_r} mm on this vertical edge, or a dogbone/T-bone relief if a square mating part must seat in the corner."),
        ));
    }
    let mut out = sort_take(sharp_out, ctx.opts.max_findings_per_check);

    if !reach_cands.is_empty() {
        let rpts: Vec<V3> = reach_cands.iter().map(|r| r.3).collect();
        let groups = cluster(&rpts, cluster_radius(field.diag, ctx.opts.n_samples).max(2.0));
        let reach_out: Vec<DfmDiagnostic> = groups
            .par_iter()
            .map_init(Vec::new, |slots, g| {
                // Evaluate the smallest-radius sample in the cluster (plus one median-Z sample if
                // distinct) so each vertical corner edge runs `corner_reach_depth` at most twice.
                let min_idx = *g.iter().min_by(|&&x, &&y| reach_cands[x].0.total_cmp(&reach_cands[y].0)).expect("non-empty");
                let mut reps = vec![min_idx];
                let mid_idx = g[g.len() / 2];
                if mid_idx != min_idx {
                    reps.push(mid_idx);
                }
                let mut worst: Option<(f64, f64, f64, V3, V3)> = None;
                for idx in reps {
                    let (r, p, n1, hit, n2, a) = reach_cands[idx];
                    // Exclude full circular drilled bores (handled by `drilled_holes` at 10xD, not
                    // endmill corner reach at 5xD), even when `is_full_round` missed near a rim.
                    let c_air = axpy(hit, r, n2);
                    if field.f(c_air) > 0.0 {
                        let (u, v) = basis(a);
                        let cap = 1.2 * r + 0.1;
                        let tol = (0.08 * r).max(0.05);
                        let all_round = (0..8).all(|k| {
                            let ang = k as f64 * std::f64::consts::FRAC_PI_4;
                            let dir = axpy(scale(u, ang.cos()), ang.sin(), v);
                            field.march(c_air, dir, 0.0, cap, false, slots).is_some_and(|t| (t - r).abs() <= tol)
                        });
                        if all_round {
                            continue;
                        }
                    }
                    if let Some(depth) = corner_reach_depth(field, setups, a, p, n1, hit, n2, r, slots) {
                        let aspect = depth / (2.0 * r);
                        if aspect > o.max_corner_reach_aspect && worst.is_none_or(|w| aspect > w.0) {
                            worst = Some((aspect, depth, r, hit, a));
                        }
                    }
                }
                let (aspect, depth, r, loc, a) = worst?;
                let tool_d = 2.0 * r;
                let need_r = depth / (2.0 * o.max_corner_reach_aspect);
                Some(diag(
                    if aspect > 2.0 * o.max_corner_reach_aspect + 1e-6 { DfmSeverity::Error } else { DfmSeverity::Warning },
                    "cnc_deep_corner_fillet",
                    &field.name,
                    format!("max corner depth / endmill diameter {}", o.max_corner_reach_aspect),
                    aspect,
                    o.max_corner_reach_aspect,
                    "ratio",
                    loc,
                    format!(
                        "Internal corner along {} at {} has radius {r:.2} mm (max Ø{tool_d:.2} mm endmill) over {depth:.1} mm effective depth (reach {aspect:.1}xD > {:.1}xD): slender flute reach causes chatter and tool breakage.",
                        fmt_pt(a),
                        fmt_pt(loc),
                        o.max_corner_reach_aspect
                    ),
                    format!(
                        "Increase the internal corner fillet radius to at least {need_r:.2} mm (enabling a Ø{:.1} mm endmill), reduce pocket depth to <= {:.1} mm, or open the pocket from both sides.",
                        2.0 * need_r,
                        o.max_corner_reach_aspect * tool_d
                    ),
                ))
            })
            .flatten()
            .collect();
        out.extend(sort_take(reach_out, ctx.opts.max_findings_per_check));
    }

    (out, round_holes, arcs)
}

const SMALLEST_DRILL: f64 = 0.36;
pub(super) const DRILL_OPEN: &str = "cnc_drill_reach_unknown";

// Diameter and reach in mm, ordered by diameter then reach. Maker tables read 2026-12-25.
// Sandvik CoroDrill 861 and 862, column l4 (recommended depth), pp. 130, 132, 133 and 136.
// https://cdn.sandvik.coromant.com/files/de/documents/temp/c-2900-138.pdf#page=132
const CD861: &str = "Sandvik CoroDrill 861 with its pilot drill";
const CD862: &str = "Sandvik CoroDrill 862";
// Hoffmann 114150: L2 = flute length minus 1.5 diameters. Ø0.7 has a 9 mm flute.
// https://cdn.hoffmann-group.com/dsh/en-GB/dsh_en-gb_8966.pdf#page=1
// https://www.hoffmann-group.com/DE/de/hom/vlp/114150
// https://www.hoffmann-group.com/DE/de/hom/p/114150-0,7
const HSS: &str = "GARANT 114150 HSS";
// GARANT 123693: use the recommended maximum drilling depth
// (empfohlene maximale Bohrtiefe) for each size. 25×D is the series.
// https://www.hoffmann-group.com/GR/en/pangakis/p/123693-2
// https://www.hoffmann-group.com/DE/de/hom/p/123693-2,5
// https://www.hoffmann-group.com/DE/de/hom/p/123693-3,3
// https://www.hoffmann-group.com/DE/de/hom/p/123693-8,5
// https://www.hoffmann-group.com/DE/de/hom/p/123693-10
const HPC: &str = "GARANT 123693 25×D with a pilot hole";
const DRILLS: &[(f64, f64, &str)] = &[
    (0.40, 4.4, HSS),
    (0.70, 9. - 1.5 * 0.7, HSS),
    (1.85, 22., CD862),
    (1.90, 23., CD862),
    (1.98, 24., CD862),
    (2.00, 57., "GARANT 123693-2 with a pilot hole"),
    (2.05, 25., CD862),
    (2.08, 25., CD862),
    (2.10, 25., CD862),
    (2.15, 26., CD862),
    (2.18, 26., CD862),
    (2.20, 26., CD862),
    (2.25, 27., CD862),
    (2.26, 27., CD862),
    (2.30, 28., CD862),
    (2.38, 29., CD862),
    (2.40, 29., CD862),
    (2.44, 29., CD862),
    (2.50, 30., CD862),
    (2.50, 76.3, HPC),
    (2.58, 31., CD862),
    (2.60, 31., CD862),
    (2.64, 32., CD862),
    (2.70, 32., CD862),
    (2.71, 33., CD862),
    (2.80, 34., CD862),
    (2.82, 34., CD862),
    (2.87, 34., CD862),
    (2.90, 35., CD862),
    (2.95, 35., CD862),
    (3.00, 90., CD861),
    (3.18, 95., CD861),
    (3.30, 66., CD861),
    (3.30, 105.1, HPC),
    (3.50, 105., CD861),
    (3.57, 107., CD861),
    (3.97, 119., CD861),
    (4.00, 120., CD861),
    (4.20, 84., CD861),
    (4.37, 131., CD861),
    (4.50, 135., CD861),
    (4.76, 143., CD861),
    (5.00, 150., CD861),
    (5.16, 155., CD861),
    (5.50, 165., CD861),
    (5.56, 167., CD861),
    (6.00, 180., CD861),
    (6.35, 191., CD861),
    (6.50, 195., CD861),
    (6.75, 202., CD861),
    (6.80, 136., CD861),
    (7.00, 210., CD861),
    (7.14, 214., CD861),
    (7.50, 225., CD861),
    (7.94, 238., CD861),
    (8.00, 240., CD861),
    (8.50, 170., CD861),
    (8.50, 227.3, HPC),
    (9.00, 180., CD861),
    (9.50, 190., CD861),
    (9.53, 191., CD861),
    (10.00, 200., CD861),
    (10.00, 253., HPC),
    (10.20, 122., CD861),
    (10.50, 210., CD861),
    (11.00, 220., CD861),
    (11.11, 222., CD861),
    (11.50, 230., CD861),
    (12.00, 240., CD861),
];

#[derive(PartialEq, Debug)]
enum Reach {
    Within,
    Open,
    Beyond,
    Standard,
}

fn drill_reach(dia: f64, depth: f64) -> (Reach, String) {
    // Gühring 3899 individual listings say approximately 3D, the series says
    // 5D. Never use an approximate figure to reject a neighbouring diameter.
    // https://guhring.com/ProductsServices/SizeDetails?EDP=9038990003600
    // https://guhring.com/ProductsServices/SizeDetails?EDP=9038990004100
    let tol = 2. * super::geom::CROSSING_MM;
    if [SMALLEST_DRILL, 0.41].iter().any(|d| (dia - d).abs() <= tol) {
        let reach = if depth <= 3. * dia + tol { Reach::Within } else { Reach::Open };
        return (reach, "Gühring 3899 micro drill. The size page quotes about 3×D and the series lists 5×D.".into());
    }
    let first = DRILLS.partition_point(|&(d, _, _)| d < dia - tol);
    let end = DRILLS.partition_point(|&(d, _, _)| d <= dia + tol);
    let exact = &DRILLS[first..end];
    let fits = |reach| depth <= reach + tol;
    if let Some(&(d, reach, name)) = exact.iter().find(|&&(_, reach, _)| fits(reach)).or_else(|| exact.last()) {
        let result = if fits(reach) { Reach::Within } else { Reach::Beyond };
        return (result, format!("{name} at Ø{d} mm has {reach} mm listed reach."));
    }
    if dia < SMALLEST_DRILL - tol {
        return (Reach::Open, "Below the smallest listed drill (Ø0.36 mm).".into());
    }
    if dia < 0.5 - tol {
        return (Reach::Open, "No listed micro drill of this diameter.".into());
    }
    if dia < 1. - tol {
        return (Reach::Standard, "No exact listing. Check the micro drill against the diameter and depth limits.".into());
    }
    if fits(15. * dia) {
        return (Reach::Within, "No exact listing. The cut is within the 15×D review threshold.".into());
    }
    let (Some(&(lo, lower, _)), Some(&(hi, _, _))) = (DRILLS[..first].last(), DRILLS[end..].first()) else {
        return (Reach::Open, "No listed reach brackets this diameter.".into());
    };
    // A smaller diameter can have a longer drill. Neither adjacent size
    // alone can rule out a deeper cut.
    let upper = DRILLS[DRILLS.partition_point(|&(d, _, _)| d <= hi) - 1].1;
    let result = if fits(lower.max(upper)) { Reach::Open } else { Reach::Beyond };
    (result, format!("No exact listing. The adjacent drills reach {lower} mm at Ø{lo} mm and {upper} mm at Ø{hi} mm."))
}

#[test]
fn drill_table_uses_the_longest_reach_at_each_size() {
    assert!(DRILLS.is_sorted());
    assert!(drill_reach(2.5, 40.).1.contains("123693"));
    assert_eq!(drill_reach(2.49, 40.).0, Reach::Open);
    assert_eq!(drill_reach(2.51, 40.).0, Reach::Open);
    assert_eq!(drill_reach(2.02, 30.).0, Reach::Within);
    assert_eq!(drill_reach(2.02, 31.).0, Reach::Open);
    assert_eq!(drill_reach(2.02, 60.).0, Reach::Beyond);
    assert_eq!(drill_reach(0.45, 1.).0, Reach::Open);
    assert_eq!(drill_reach(12.1, 200.).0, Reach::Open);
}

/// Drilled round holes along tool axes: catches micro-drills (`< min_hole_diameter_mm`) and
/// excessive drill depth-to-diameter aspect ratios (`> max_hole_aspect`).
pub(super) fn drilled_holes(ctx: &PartCtx, field: &PartField, hits: &[RoundHoleHit], setups: &[V3]) -> Vec<DfmDiagnostic> {
    let o = &ctx.opts.cnc;
    if hits.is_empty() || (o.min_hole_diameter_mm <= 0.0 && o.max_hole_aspect <= 0.0) {
        return Vec::new();
    }
    // Group detections per unique axis, then cluster by 2D center in the plane perpendicular to axis.
    let mut axes: Vec<V3> = Vec::new();
    for h in hits {
        if axes.iter().all(|a| dot(*a, h.axis).abs() < 0.999) {
            axes.push(h.axis);
        }
    }
    let mut cands: Vec<(V3, V3, f64)> = Vec::new(); // (axis, center, approx_r)
    for &a in &axes {
        let (u, v) = basis(a);
        let group_hits: Vec<&RoundHoleHit> = hits.iter().filter(|h| dot(h.axis, a).abs() >= 0.999).collect();
        let proj_pts: Vec<V3> = group_hits.iter().map(|h| [dot(h.center, u), dot(h.center, v), 0.0]).collect();
        for g in cluster(&proj_pts, 0.4) {
            // Require >= 2 corroborating samples on larger holes to avoid single-sample noise;
            // tiny micro-holes (< 1.5 mm dia) may only receive 1-2 surface hits so allow >= 1.
            let mut rs: Vec<f64> = g.iter().map(|&i| group_hits[i].radius).collect();
            rs.sort_by(f64::total_cmp);
            let med_r = rs[rs.len() / 2];
            if g.len() < 2 && med_r >= 0.75 {
                continue;
            }
            let rep = g.iter().map(|&i| group_hits[i]).min_by(|x, y| (x.radius - med_r).abs().total_cmp(&(y.radius - med_r).abs())).expect("non-empty");
            cands.push((a, rep.center, med_r));
        }
    }

    let measured: Vec<(Option<DfmDiagnostic>, Option<DfmDiagnostic>)> = cands
        .par_iter()
        .map_init(Vec::new, |slots, &(a, c0, r0)| {
            if !(field.f(c0) > 0.0) {
                return (None, None);
            }
            let (u, v) = basis(a);
            let dirs: [V3; 8] = std::array::from_fn(|k| {
                let ang = k as f64 * std::f64::consts::FRAC_PI_4;
                axpy(scale(u, ang.cos()), ang.sin(), v)
            });
            // Refine center once using opposing cardinal rays.
            let mut c = c0;
            let cap = (2.0 * r0 + 1.0).min(field.diag);
            for d in [u, v] {
                if let (Some(tp), Some(tm)) = (field.march(c, d, 0.0, cap, false, slots), field.march(c, scale(d, -1.0), 0.0, cap, false, slots)) {
                    let tp = field.refine_crossing(c, d, tp);
                    let tm = field.refine_crossing(c, scale(d, -1.0), tm);
                    let shifted = axpy(c, 0.5 * (tp - tm), d);
                    if field.f(shifted) > 0.0 {
                        c = shifted;
                    }
                }
            }
            // Confirm circularity across 8 rays around refined center `c`.
            let mut radii = [0.0f64; 8];
            for (k, &d) in dirs.iter().enumerate() {
                let Some(t_hit) = field.march(c, d, 0.0, cap, false, slots) else {
                    return (None, None);
                };
                radii[k] = field.refine_crossing(c, d, t_hit);
            }
            let r_mean = radii.iter().sum::<f64>() / 8.0;
            if !(r_mean > super::geom::CROSSING_MM) {
                return (None, None);
            }
            let tol = (0.06 * r_mean).max(0.02);
            if radii.iter().any(|&r| (r - r_mean).abs() > tol) {
                return (None, None);
            }
            let dia = 2.0 * r_mean;

            // Measure bore wall axial extent along ±a at 4 rim points slightly inside the solid wall.
            // Use the 3rd largest (or max of valid) so a side cross-port breaking into one side
            // does not artificially shorten the bore's true drill depth.
            let wall_eps = (0.08 * r_mean).clamp(0.02, 0.25).min(0.5 * r_mean);
            let z_c = dot(c, a);
            let mut pos_ends = Vec::with_capacity(4);
            let mut neg_ends = Vec::with_capacity(4);
            for k in 0..4 {
                let d = dirs[2 * k];
                let rim_pt = axpy(c, r_mean + wall_eps, d);
                if !(field.f(rim_pt) < 0.0) {
                    continue;
                }
                let ep = field.march(rim_pt, a, 0.0, 2.0 * field.diag, true, slots).unwrap_or(0.0);
                let en = field.march(rim_pt, scale(a, -1.0), 0.0, 2.0 * field.diag, true, slots).unwrap_or(0.0);
                pos_ends.push(z_c + ep);
                neg_ends.push(z_c - en);
            }
            if pos_ends.is_empty() {
                return (None, None);
            }
            pos_ends.sort_by(f64::total_cmp);
            neg_ends.sort_by(f64::total_cmp);
            let mut z_hi = pos_ends[pos_ends.len() - 1];
            let mut z_lo = neg_ends[0];

            // Check center axis for blind floor vs through-hole exit along ±a.
            let air_pos = field.march(c, a, 0.0, 2.0 * field.diag, false, slots);
            let air_neg = field.march(c, scale(a, -1.0), 0.0, 2.0 * field.diag, false, slots);
            if let Some(tp) = air_pos {
                z_hi = z_hi.min(z_c + tp);
            }
            if let Some(tn) = air_neg {
                z_lo = z_lo.max(z_c - tn);
            }
            let bore_len = (z_hi - z_lo).max(0.0);
            if bore_len <= 0.25 {
                return (None, None);
            }

            let can_pos = setups.iter().any(|&d| dot(d, a) > 0.999);
            let can_neg = setups.iter().any(|&d| dot(d, a) < -0.999);
            // A centred pilot hole at the far end does not admit this drill.
            // Check just inside its wall all the way to the outside.
            let mut clear = |axis| {
                dirs.iter().all(|&dir| {
                    let p = axpy(c, radii.iter().copied().fold(r_mean, f64::min) - 2. * super::geom::CROSSING_MM, dir);
                    field.march(p, axis, 0., 2. * field.diag, false, slots).is_none()
                })
            };
            let open_pos = can_pos && air_pos.is_none() && clear(a);
            let open_neg = can_neg && air_neg.is_none() && clear(scale(a, -1.));
            if !open_pos && !open_neg {
                return (None, None);
            }
            let eff_depth = if open_pos && open_neg { 0.5 * bore_len } else { bore_len };

            let aspect = eff_depth / dia;
            let small = o.min_hole_diameter_mm > 0. && dia < o.min_hole_diameter_mm * (1. - 1e-3);
            let deep = o.max_hole_aspect > 0. && bore_len > 0.5 && aspect > o.max_hole_aspect;
            if !small && !deep {
                return (None, None);
            }
            let side = if open_pos && open_neg { "from each end" } else { "from one end" };
            let place = format!("Hole Ø{dia:.3} mm along {} at {} needs {eff_depth:.2} mm {side} ({aspect:.2}×D).", fmt_pt(a), fmt_pt(c));
            let (reach, rule) = drill_reach(dia, eff_depth);
            let (severity, advice) = match reach {
                Reach::Within => (DfmSeverity::Warning, "Check the drill, stock, coolant and alignment with the shop before cutting."),
                Reach::Open => (DfmSeverity::Warning, "Ask the shop, or name a drill rated for this depth and stock."),
                Reach::Beyond => (DfmSeverity::Error, "The listed reach is too short. Confirm a longer tool with the shop, shorten the hole or increase its diameter."),
                Reach::Standard => (DfmSeverity::Warning, "Check the drill with the shop or increase the diameter to reduce breakage risk."),
            };
            let message = format!("{place} {rule}");
            let open = (reach == Reach::Open).then(|| {
                diag(
                    DfmSeverity::Warning,
                    DRILL_OPEN,
                    &field.name,
                    "verified drill reach for this diameter",
                    eff_depth,
                    0.,
                    "mm",
                    c,
                    format!("Drill reach for Ø{dia:.3} mm is unknown at {eff_depth:.2} mm {side}. {rule}"),
                    advice,
                )
            });
            let diameter = |severity| {
                diag(
                    severity,
                    "cnc_small_hole",
                    &field.name,
                    format!("ordinary drill diameter {} mm", o.min_hole_diameter_mm),
                    dia,
                    o.min_hole_diameter_mm,
                    "mm",
                    c,
                    &message,
                    advice,
                )
            };
            let depth = |severity| {
                diag(severity, "cnc_deep_hole", &field.name, format!("ordinary drill depth {}×D", o.max_hole_aspect), aspect, o.max_hole_aspect, "ratio", c, &message, advice)
            };
            if reach == Reach::Standard {
                // Unlisted 0.5–1 mm drills keep both configurable CNC checks.
                let grade = |over| if over { DfmSeverity::Error } else { DfmSeverity::Warning };
                let tol = 2. * super::geom::CROSSING_MM;
                return (small.then(|| diameter(grade(dia + tol < 0.5 * o.min_hole_diameter_mm))), deep.then(|| depth(grade(eff_depth > 1.5 * o.max_hole_aspect * dia + tol))));
            }
            if small { (Some(diameter(severity)), open) } else { (open, Some(depth(severity))) }
        })
        .collect();

    let mut small_out = Vec::new();
    let mut deep_out = Vec::new();
    let mut open = Vec::new();
    for (s, d) in measured {
        for diag in [s, d].into_iter().flatten() {
            match diag.code.as_str() {
                DRILL_OPEN => open.push(diag),
                "cnc_small_hole" => small_out.push(diag),
                _ => deep_out.push(diag),
            }
        }
    }
    let mut out = sort_take(small_out, ctx.opts.max_findings_per_check);
    out.extend(sort_take(deep_out, ctx.opts.max_findings_per_check));
    out.extend(sort_take(open, ctx.opts.max_findings_per_check));
    out
}

/// `vis[i][s]`: sample `i` faces and sees the open air along setup direction `s`.
pub(super) fn visibility(field: &PartField, samples: &[Sample], setups: &[V3]) -> Vec<Vec<bool>> {
    let a0 = setups[0];
    let h_min = samples.iter().map(|s| dot(s.p, a0)).fold(f64::INFINITY, f64::min);
    samples
        .par_iter()
        .map_init(Vec::new, |slots, s| {
            // Creases have no single normal; the faces either side carry the verdict. With one
            // setup, the face lying on the fixture (lowest, facing away) is the stock face.
            let stock_face = setups.len() == 1 && dot(s.n, a0) < -0.95 && dot(s.p, a0) < h_min + 0.05;
            let all = s.crease || stock_face;
            let from = if all { None } else { field.stand_off(s.p, s.n, 0.06, slots) };
            setups.iter().map(|&d| all || (dot(s.n, d) >= -0.02 && from.is_some_and(|o| field.escapes(o, d, slots)))).collect()
        })
        .collect()
}

/// Which tool directions a part is cut from, and what no straight tool reaches.
pub(super) struct Plan {
    dirs: Vec<V3>,
    /// Stated by the caller, so a surface outside them is an error, not one more setup.
    stated: bool,
    /// Directions in use (indices of `dirs`), each with a surface it is needed for.
    used: Vec<(usize, V3)>,
    /// A direction between the faces that some surface is open to, and that surface.
    angled: Option<(V3, V3)>,
    /// Samples a groove cutter let in along one of `dirs` cuts sideways, with that direction and the cutter.
    grooved: Vec<(usize, usize, &'static GrooveCutter)>,
    /// Samples no direction reaches.
    hidden: Vec<usize>,
    /// Mouths of tapped holes no drill comes in at.
    shut: Vec<V3>,
}

impl Plan {
    /// The fewest of `dirs` that see every sample; a caller's stated ones in the order stated.
    /// Left to the shop, one axis is worked from both its ends and the rest is added greedily:
    /// the axis that leaves the fewest setups, then the first; a plate lies flat, though, if that
    /// costs no more than one setup more than standing it on edge. A surface no face sees may still be open at an angle, to an indexed table:
    /// its own normal and the directions between the faces are tried last.
    pub fn new(field: &PartField, samples: &[Sample], dirs: Vec<V3>, vis: &[Vec<bool>], stated: bool, threads: &mut Threads) -> Self {
        let axes = lines(&dirs);
        let mut tries = 32;
        let todo: Vec<usize> = (0..samples.len())
            .filter(|&i| {
                let s = &samples[i];
                let mut threaded = || {
                    tries -= usize::from(tries > 0);
                    threads.holds(s.p) || (tries > 0 && threads.adopt(field, s, &axes))
                };
                !s.crease && (vis[i].contains(&true) || !(threaded() && threads.take(s.p)))
            })
            .collect();
        // A tapped hole is one more thing to reach, square on, at either open end.
        let taps = threads.tapped(field);
        let tap_vis: Vec<Vec<bool>> = taps.iter().map(|(_, ends)| dirs.iter().map(|&d| ends.iter().any(|&e| dot(d, e) > 0.999)).collect()).collect();
        let todo: Vec<usize> = todo.into_iter().chain(samples.len()..samples.len() + taps.len()).collect();
        let row = |i: usize| vis.get(i).unwrap_or_else(|| &tap_vis[i - samples.len()]);
        let at_point = |i: usize| samples.get(i).map_or_else(|| taps[i - samples.len()].0, |s| s.p);
        let sees = |k: usize| move |i: &usize| row(*i)[k];
        // The directions of `order` that see something the ones before do not, and what is left.
        let cover = |order: &[usize]| {
            let mut left = todo.clone();
            let mut used: Vec<(usize, V3)> = Vec::new();
            for &k in order {
                if let Some(&i) = left.iter().find(|i| sees(k)(i)) {
                    used.push((k, at_point(i)));
                    left.retain(|&i| !row(i)[k]);
                }
            }
            (used, left)
        };
        let n = dirs.len();
        let (used, left) = if stated {
            cover(&(0..n).collect::<Vec<_>>())
        } else {
            let mut plans: Vec<(usize, usize, Vec<(usize, V3)>, Vec<usize>)> = Vec::new();
            for k in 0..n {
                let Some(flip) = (k + 1..n).find(|&j| dot(dirs[j], dirs[k]) < -0.999) else { continue };
                let mut order = vec![k, flip];
                let (mut used, mut left) = cover(&order);
                while let Some(best) = (0..n).rev().max_by_key(|&j| left.iter().filter(|i| sees(j)(i)).count()).filter(|&j| left.iter().any(sees(j))) {
                    order.push(best);
                    (used, left) = cover(&order);
                }
                let span = |d: V3| samples.iter().map(|s| dot(s.p, d)).fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), x| (a.min(x), b.max(x)));
                let thick = |k: usize| {
                    let (a, b) = span(dirs[k]);
                    b - a
                };
                let plate = (0..n).filter(|&j| dot(dirs[j], dirs[k]).abs() < 0.5).all(|j| thick(j) >= 3.0 * thick(k));
                plans.push((used.len() + usize::from(!plate), usize::from(!plate), used, left));
            }
            plans.into_iter().min_by_key(|p| (p.0, p.1)).map_or_else(|| cover(&(0..n).collect::<Vec<_>>()), |p| (p.2, p.3))
        };
        // Behind a lip: a groove in a bore, a T-slot. Let in from a direction in use where one will do, before an angle
        // is thought of: it is one more tool, not one more setup.
        let order: Vec<usize> = used.iter().map(|u| u.0).chain((0..n).filter(|&k| used.iter().all(|u| u.0 != k))).collect();
        let (left, tapped): (Vec<usize>, Vec<usize>) = left.into_iter().partition(|&i| i < samples.len());
        let cut: Vec<Option<(usize, &'static GrooveCutter)>> = left
            .par_iter()
            .map_init(Vec::new, |slots, &i| order.iter().find_map(|&k| Some((k, GROOVE_CUTTERS.iter().find(|c| c.cuts(field, &samples[i], dirs[k], slots))?))))
            .collect();
        let grooved: Vec<_> = left.iter().zip(&cut).filter_map(|(&i, c)| c.map(|(k, c)| (i, k, c))).collect();
        let left: Vec<usize> = left.iter().zip(&cut).filter(|(_, c)| c.is_none()).map(|(&i, _)| i).chain(tapped).collect();
        // Each sample still out of reach: the angle it is open at, if it is open at any.
        let at: Vec<Option<V3>> = left
            .par_iter()
            .map_init(Vec::new, |slots, &i| {
                let Some(s) = samples.get(i) else { return taps[i - samples.len()].1.first().copied().filter(|_| !stated) };
                (!stated).then(|| angles(&dirs, s.n).into_iter().find(|&d| field.ray_escapes(s.p, s.n, d, 0.06, slots) && room(field, s, d, slots))).flatten()
            })
            .collect();
        let angled = left.iter().zip(&at).find_map(|(&i, d)| Some(((*d)?, at_point(i))));
        let (hidden, shut): (Vec<usize>, Vec<usize>) = left.iter().zip(&at).filter(|(_, d)| d.is_none()).map(|(&i, _)| i).partition(|&i| i < samples.len());
        let shut = shut.into_iter().map(at_point).collect();
        let mut used = used;
        for &(i, k, _) in &grooved {
            if used.iter().all(|u| u.0 != k) {
                used.push((k, samples[i].p));
            }
        }
        Self { dirs, stated, used, angled, grooved, hidden, shut }
    }

    /// Put one of `cuts` to use for the corner at `p`, if none is from a direction in use.
    fn cut_from(&mut self, cuts: &[Result<usize, V3>], p: V3) {
        if cuts.iter().any(|c| c.is_ok_and(|k| self.used.iter().any(|u| u.0 == k))) {
            return;
        }
        match cuts.iter().find(|c| c.is_ok()).or(cuts.first()) {
            Some(&Ok(k)) => self.used.push((k, p)),
            Some(&Err(d)) => {
                self.angled.get_or_insert((d, p));
            }
            None => {}
        }
    }

    pub fn with_flips(&self) -> Vec<V3> {
        let mut out: Vec<V3> = self.used.iter().map(|&(k, _)| self.dirs[k]).collect();
        for (k, &d) in self.dirs.iter().enumerate() {
            if self.used.iter().all(|&(u, _)| u != k) && out.iter().any(|&u| dot(u, d) < -0.999) {
                out.push(d);
            }
        }
        if out.is_empty() { self.dirs.clone() } else { out }
    }

    /// One error for each place no straight tool reaches, `from` saying where they were tried from.
    pub fn out_of_reach(&self, ctx: &PartCtx, field: &PartField, samples: &[Sample], rule: &str, from: &str) -> Vec<DfmDiagnostic> {
        let error = |n: usize, p: V3, what: String| {
            diag(
                DfmSeverity::Error,
                "cnc_undercut",
                &field.name,
                rule,
                n as f64,
                0.0,
                "count",
                p,
                what,
                "Open this feature towards an allowed setup direction, add a 5-axis/indexed setup with line-of-sight, or redesign the undercut (split the part, or use a T-slot/lollipop cutter profile).",
            )
        };
        let pts: Vec<V3> = self.hidden.iter().map(|&i| samples[i].p).collect();
        let mut groups = cluster(&pts, cluster_radius(field.diag, ctx.opts.n_samples));
        groups.sort_by_key(|g| std::cmp::Reverse(g.len()));
        let shut = self.shut.iter().map(|&p| error(1, p, format!("The tapped hole at {} is hidden from {from}: no drill or tap comes in at either end.", fmt_pt(p))));
        let hidden = groups.iter().map(|g| {
            let c = scale(g.iter().fold([0.0; 3], |a, &k| axpy(a, 1.0, pts[k])), 1.0 / g.len() as f64);
            let &k = g.iter().min_by(|&&x, &&y| dist(pts[x], c).total_cmp(&dist(pts[y], c))).expect("non-empty");
            let s = &samples[self.hidden[k]];
            error(g.len(), s.p, format!("Surface at {} (normal {}) is hidden from {from} ({} samples): a straight cutter cannot reach it.", fmt_pt(s.p), fmt_pt(s.n), g.len()))
        });
        shut.chain(hidden).take(ctx.opts.max_findings_per_check).collect()
    }

    /// What is out of reach, and the count of setups. The first two (a face and its flip) are any
    /// milled part's; each one past them is one more fixture to pay for, not a part that cannot
    /// be made.
    pub fn diags(&self, ctx: &PartCtx, field: &PartField, samples: &[Sample]) -> Vec<DfmDiagnostic> {
        let names = |ks: &mut dyn Iterator<Item = usize>| ks.map(|k| dir_name(self.dirs[k])).collect::<Vec<_>>().join(", ");
        let allowed = names(&mut (0..self.dirs.len()));
        let from = if self.stated { format!("every allowed setup direction [{allowed}]") } else { "every direction".to_string() };
        let mut out = self.out_of_reach(ctx, field, samples, &format!("reachable from setups [{allowed}]"), &from);
        let main = names(&mut self.used.iter().take(2).map(|u| u.0));
        let n = self.used.len() + usize::from(self.angled.is_some());
        let mut extra = |what: String, p: V3| {
            out.push(diag(
                DfmSeverity::Warning,
                "cnc_extra_setup",
                &field.name,
                "two setups: one face and its flip",
                n as f64,
                2.0,
                "count",
                p,
                format!("The surface or corner at {} is cut from {what}: one more setup, past the two any milled part takes.", fmt_pt(p)),
                format!("Nothing, if the extra setup is worth its cost. To save it, open this feature towards {main}, or round a sharp corner to an endmill's radius."),
            ));
        };
        if !self.stated {
            for &(k, p) in self.used.iter().skip(2) {
                extra(dir_name(self.dirs[k]), p);
            }
        }
        if let Some((d, p)) = self.angled {
            extra(format!("an angle, such as {}, on an indexed table", dir_name(d)), p);
        }
        // One tool, however many grooves it cuts.
        let mut cutters: Vec<(usize, &'static GrooveCutter, usize, usize)> = Vec::new();
        for &(i, k, cutter) in &self.grooved {
            match cutters.iter_mut().find(|c| c.0 == k && std::ptr::eq(c.1, cutter)) {
                Some(c) => c.3 += 1,
                None => cutters.push((k, cutter, i, 1)),
            }
        }
        for (k, cutter, i, n) in cutters {
            out.push(diag(
                DfmSeverity::Info,
                "cnc_groove_cutter",
                &field.name,
                "a groove cutter let in from a setup direction, cutting sideways",
                n as f64,
                0.0,
                "count",
                samples[i].p,
                format!("What is behind a lip, as at {}, is cut sideways by {}, let in from {}.", fmt_pt(samples[i].p), cutter.said(), dir_name(self.dirs[k])),
                "None needed: it is one more tool, not one more setup.",
            ));
        }
        let last = self.used.last().map_or_else(|| field.aabb.center(), |u| u.1);
        let mut used = names(&mut self.used.iter().map(|u| u.0));
        if self.angled.is_some() {
            used.push_str(", indexed");
        }
        out.push(diag(
            DfmSeverity::Info,
            "cnc_setups",
            &field.name,
            if self.stated { format!("allowed setups [{allowed}]") } else { "fewest setups from the part's own faces".to_string() },
            n as f64,
            if self.stated { self.dirs.len() as f64 } else { 2.0 },
            "count",
            last,
            if self.hidden.is_empty() && self.shut.is_empty() {
                format!("Machinable in {n} setup(s): [{used}]; the last setup is first needed for the surface at {}.", fmt_pt(last))
            } else {
                format!(
                    "Reachable surfaces are covered by {n} setup(s): [{used}] ({} blocked sample(s) remain unreachable); the last setup is first needed at {}.",
                    self.hidden.len() + self.shut.len(),
                    fmt_pt(last)
                )
            },
            "None needed; fewer setups cost less: move features onto faces the first setup already reaches.",
        ));
        out
    }
}

/// A cutter let in through a bore or a slot that cuts a groove sideways, wider than the neck it is on, mm.
#[derive(Debug)]
struct GrooveCutter {
    diameter: f64,
    /// Along its axis: it cuts a groove at least this wide.
    width: f64,
    neck: f64,
    /// How far it cuts sideways.
    deep: f64,
    /// How far in it is let.
    reach: f64,
    name: &'static str,
}

/// Harvey Tool's retaining ring and square keyseat cutters, the ordinary first, as its product pages give them
/// (harveytool.com, read 2026-12-24), but the first one's neck, which its page leaves out. Those on a reduced shank have
/// no wider part to stop them: let in five shank diameters, as far as a tool is commonly stood out.
static GROOVE_CUTTERS: [GrooveCutter; 4] = [
    GrooveCutter { diameter: 12.7, width: 0.787, neck: 6.35, deep: 2.921, reach: 31.75, name: "Harvey 849305" },
    GrooveCutter { diameter: 12.7, width: 3.048, neck: 6.35, deep: 2.921, reach: 9.525, name: "Harvey 23536" },
    GrooveCutter { diameter: 9.525, width: 1.727, neck: 4.75, deep: 2.134, reach: 6.35, name: "Harvey 23524" },
    GrooveCutter { diameter: 4.7625, width: 0.737, neck: 3.175, deep: 0.533, reach: 3.175, name: "Harvey 23508" },
];

/// How near a cutter's edge is asked to come to what it cuts, mm: a sample is of a surface found to about this.
const EDGE_MM: f64 = 0.05;
/// How far a cutter's head may be into the part and still count as clear of it, mm: at the floor of a groove a wall's
/// samples stand this near it, and its ways in are tried a few degrees apart.
const GRAZE_MM: f64 = 0.02;

/// How far apart a cutter's round is looked at, mm: a post or a web thinner than this may be missed.
const BETWEEN_MM: f64 = 0.75;
/// And up its height, mm: a lip thinner than this may be missed.
const SLICE_MM: f64 = 0.4;

impl GrooveCutter {
    fn said(&self) -> String {
        format!("a {} mm groove cutter {} mm wide ({})", self.diameter, self.width, self.name)
    }

    /// Whether it cuts the surface at `s`, let in against `d`: its head clear of the part where it cuts, its neck
    /// clear all the way out, and the head clear all the way out once drawn back out of the groove.
    fn cuts(&self, field: &PartField, s: &Sample, d: V3, slots: &mut Vec<ink_core::interval::I>) -> bool {
        let along = dot(s.n, d);
        let face = along.abs() > 0.9;
        let (u, v) = basis(d);
        let ring = |n: u32, c: V3, r: f64| {
            let at = (0..n).map(move |k| (f64::from(k) * std::f64::consts::TAU / f64::from(n)).sin_cos());
            at.map(move |(b, a)| axpy(axpy(c, r * a, u), r * b, v))
        };
        // All of a round of it, no hole in what is looked at wide enough for a pin.
        let round = |c: V3, r: f64| {
            let rings = (r / BETWEEN_MM).ceil();
            (1..=rings as u32).map(move |k| r * f64::from(k) / rings).flat_map(move |r| ring((std::f64::consts::TAU * r / BETWEEN_MM).ceil().max(8.0) as u32, c, r)).chain([c])
        };
        // A wall square to `d` is cut by the head's flat, from whichever side the groove opens; another by its edge.
        let ways: Vec<V3> = match face {
            // (Near the floor of a round groove only one way in will do, to a few degrees.)
            true => ring(64, [0.0; 3], 1.0).collect(),
            false => normalize(axpy(s.n, -along, d)).into_iter().collect(),
        };
        let (radius, half) = (0.5 * self.diameter, 0.5 * self.width);
        // All of its height too: what sticks into it between two of these is a thin lip.
        let slices = (self.width / SLICE_MM).ceil();
        let levels = || (0..=slices as u32).map(|k| (f64::from(k) / slices - 0.5) * self.width);
        let heights: Vec<f64> = match face {
            true => vec![along.signum() * (half + EDGE_MM)],
            false => (-4..=4).map(|k| 0.25 * f64::from(k) * half).collect(),
        };
        ways.into_iter().any(|t| {
            heights.iter().any(|&h| {
                // The head's middle where it cuts at `s`, and drawn back out of the groove.
                let c = axpy(axpy(s.p, h, d), if face { radius } else { radius + EDGE_MM }, t);
                let out = axpy(c, self.deep, t);
                field.exit_distance(c, d) <= self.reach
                    && levels().flat_map(|z| round(axpy(c, z, d), radius)).all(|q| field.f(q) > -GRAZE_MM)
                    && round(c, 0.5 * self.neck).chain(round(out, radius)).all(|q| field.escapes(q, d, slots))
            })
        })
    }
}

/// Is there room for the thinnest endmill, 1 mm, to come in along `d` with its side on the surface at `s`?
fn room(field: &PartField, s: &Sample, d: V3, slots: &mut Vec<ink_core::interval::I>) -> bool {
    let Some(w) = normalize(axpy(s.n, -dot(s.n, d), d)) else { return true };
    let t = cross(d, w);
    [(0.5, 0.0), (0.95, 0.0), (0.5, 0.45), (0.5, -0.45)].into_iter().all(|(out, side)| {
        let q = axpy(axpy(axpy(s.p, 0.06, s.n), out, w), side, t);
        field.escapes(q, d, slots)
    })
}

/// Directions a surface with normal `n` might be reached from on an indexed table: straight on,
/// and midway between two or three of `faces`.
fn angles(faces: &[V3], n: V3) -> Vec<V3> {
    let mut out = vec![n];
    for (i, &a) in faces.iter().enumerate() {
        for &b in &faces[i + 1..] {
            out.extend(normalize(super::geom::add(a, b)));
            out.extend(normalize(axpy(a, 0.5, b)));
            out.extend(normalize(axpy(b, 0.5, a)));
        }
    }
    out.retain(|&d| dot(n, d) >= -0.02);
    out
}

/// Pockets open towards each setup (floor samples walled in on two opposite sides) AND
/// floorless through-slots / narrow channels between opposing vertical walls.
fn pockets(ctx: &PartCtx, field: &PartField, samples: &[Sample], axes: &[V3], setups: &[V3], vis: &[Vec<bool>]) -> Vec<DfmDiagnostic> {
    let o = &ctx.opts.cnc;
    let mut out: Vec<DfmDiagnostic> = Vec::new();

    // 1. Floor-bounded pockets open towards each setup (parallelized across floor clusters).
    for (si, &d) in setups.iter().enumerate() {
        let top = samples.iter().map(|s| dot(s.p, d)).fold(f64::NEG_INFINITY, f64::max);
        let floor: Vec<usize> = (0..samples.len())
            .filter(|&i| {
                let s = &samples[i];
                !s.crease && dot(s.n, d) > 0.95 && vis[i][si] && dot(s.p, d) < top - 0.05
            })
            .collect();
        if floor.is_empty() {
            continue;
        }
        let pts: Vec<V3> = floor.iter().map(|&i| samples[i].p).collect();
        let (u, v) = basis(d);
        let dirs: [V3; 8] = std::array::from_fn(|k| {
            let a = k as f64 * std::f64::consts::FRAC_PI_4;
            axpy(scale(u, a.cos()), a.sin(), v)
        });
        let groups = cluster(&pts, cluster_radius(field.diag, ctx.opts.n_samples));
        let setup_out: Vec<DfmDiagnostic> = groups
            .par_iter()
            .map_init(Vec::new, |slots, g| {
                let c = scale(g.iter().fold([0.0; 3], |a, &k| axpy(a, 1.0, pts[k])), 1.0 / g.len() as f64);
                let mut reps: Vec<usize> = vec![*g.iter().min_by(|&&x, &&y| dist(pts[x], c).total_cmp(&dist(pts[y], c))).expect("non-empty"), g[0], g[g.len() / 2]];
                reps.dedup();
                let mut worst: Option<(f64, f64, f64, V3)> = None;
                for k in reps {
                    let p = pts[k];
                    let q = axpy(p, 0.2, d);
                    if !(field.f(q) > 0.0) {
                        continue;
                    }
                    let r: [Option<f64>; 8] = std::array::from_fn(|i| field.march(q, dirs[i], 0.0, field.diag, false, slots));
                    if r.iter().all(Option::is_some) {
                        let cpts: Vec<[f64; 2]> = (0..8).map(|i| [r[i].unwrap_or(0.0) * dot(dirs[i], u), r[i].unwrap_or(0.0) * dot(dirs[i], v)]).collect();
                        if is_circle(&cpts) {
                            continue; // a round hole: drilled, not milled
                        }
                    }
                    let Some((line, width)) = (0..4).filter_map(|l| Some((l, r[l]? + r[l + 4]?))).min_by(|a, b| a.1.total_cmp(&b.1)) else {
                        continue;
                    };
                    let mut rim = f64::INFINITY;
                    for side in [line, line + 4] {
                        let h = axpy(q, r[side].expect("hit"), dirs[side]);
                        let y = [0.05, 0.01].iter().map(|&e| axpy(h, e, dirs[side])).find(|&y| field.f(y) < 0.0);
                        let Some(y) = y else { continue };
                        let e = field.march(y, d, 0.0, 2.0 * field.diag, true, slots).unwrap_or(0.0);
                        rim = rim.min(dot(y, d) + e);
                    }
                    let depth = rim - dot(p, d);
                    if !depth.is_finite() || depth <= 0.0 {
                        continue;
                    }
                    let aspect = depth / width;
                    if worst.is_none_or(|w| aspect > w.0) {
                        worst = Some((aspect, depth, width, p));
                    }
                }
                let (aspect, depth, width, p) = worst?;
                if aspect <= o.max_pocket_aspect {
                    return None;
                }
                Some(diag(
                    if aspect > 2.0 * o.max_pocket_aspect { DfmSeverity::Error } else { DfmSeverity::Warning },
                    "cnc_deep_pocket",
                    &field.name,
                    format!("max pocket depth/width {}", o.max_pocket_aspect),
                    aspect,
                    o.max_pocket_aspect,
                    "ratio",
                    p,
                    format!(
                        "Pocket opening towards {} is {depth:.1} mm deep but only {width:.1} mm wide (depth/width {aspect:.1}) at floor {}: needs a long, slender cutter that deflects and chatters.",
                        dir_name(d),
                        fmt_pt(p)
                    ),
                    format!(
                        "Widen the pocket to at least {:.1} mm, make it shallower than {:.1} mm, or open it from the other side.",
                        depth / o.max_pocket_aspect,
                        o.max_pocket_aspect * width
                    ),
                ))
            })
            .flatten()
            .collect();
        out.extend(setup_out);
    }

    // 2. Floorless through-slots / narrow channels between opposing vertical walls.
    // Along axis `a`, no through-slot can be deeper than the part AABB's projection onto `a`
    // (halved when both `+a` and `-a` setups are allowed), giving an exact upper bound on
    // candidate slot widths `slot_cap` that skips wide cutouts and large bores immediately.
    let ext = field.aabb.extents();
    for &a in axes {
        let can_pos = setups.iter().any(|&d| dot(d, a) > 0.999);
        let can_neg = setups.iter().any(|&d| dot(d, a) < -0.999);
        if !can_pos && !can_neg {
            continue;
        }
        let axis_span = ext[0] * a[0].abs() + ext[1] * a[1].abs() + ext[2] * a[2].abs();
        let max_eff_depth = if can_pos && can_neg { 0.5 * axis_span } else { axis_span };
        let slot_cap = max_eff_depth / o.max_pocket_aspect.max(1e-6);
        if slot_cap <= 0.05 {
            continue;
        }
        let (u, v) = basis(a);
        let dirs8: [V3; 8] = std::array::from_fn(|k| {
            let ang = k as f64 * std::f64::consts::FRAC_PI_4;
            axpy(scale(u, ang.cos()), ang.sin(), v)
        });
        let hits: Vec<(f64, f64, f64, V3)> = samples
            .par_iter()
            .filter(|s| !s.crease && dot(s.n, a).abs() < 0.1)
            .map_init(Vec::new, |slots, s| {
                let start = axpy(s.p, 1e-3, s.n);
                let ray_cap = slot_cap.min(field.exit_distance(start, s.n));
                if ray_cap <= 0.05 || !(field.f(start) > 0.0) {
                    return None;
                }
                let hit_t = field.march(start, s.n, 0.0, ray_cap, false, slots)?;
                let w = field.refine_crossing(start, s.n, hit_t) + 1e-3;
                if w <= 0.05 || w >= slot_cap {
                    return None;
                }
                let p_b = axpy(s.p, w, s.n);
                let nb = field.normal(p_b)?;
                if dot(s.n, nb) > -0.95 || dot(nb, a).abs() >= 0.1 {
                    return None; // walls are not parallel vertical opposing faces
                }
                // Confirm both walls run flat both axially along `a` (rejects horizontal bores
                // perpendicular to `a`) AND transversely along `cross(a, n)` (rejects round bores
                // parallel to `a`, even when cross-drilled ports break an 8-ray circle fit).
                let axial_step = (0.35 * w).clamp(0.1, 1.5);
                let trans_step = (0.25 * w).clamp(0.1, 1.5);
                let flat_wall = |pt: V3, n: V3| {
                    let axial_ok = [axial_step, -axial_step].iter().any(|&dz| {
                        let q = axpy(pt, dz, a);
                        let (fq, nq) = field.grad(q);
                        fq.abs() <= 0.02 * axial_step && nq.is_some_and(|nq| dot(nq, n) > 0.995)
                    });
                    if !axial_ok {
                        return false;
                    }
                    let Some(t_dir) = normalize(cross(a, n)) else { return false };
                    [trans_step, -trans_step].iter().any(|&dt| {
                        let q = axpy(pt, dt, t_dir);
                        let (fq, nq) = field.grad(q);
                        fq.abs() <= 0.02 * trans_step && nq.is_some_and(|nq| dot(nq, n) > 0.995)
                    })
                };
                if !flat_wall(s.p, s.n) || !flat_wall(p_b, nb) {
                    return None;
                }
                let m = axpy(s.p, 0.5 * w, s.n);
                if !(field.f(m) > 0.0) {
                    return None;
                }
                // Only floorless through-slots here (blind slots have a floor and are handled above).
                if field.march(m, a, 0.0, 2.0 * field.diag, false, slots).is_some() || field.march(m, scale(a, -1.0), 0.0, 2.0 * field.diag, false, slots).is_some() {
                    return None;
                }
                // Skip drilled round holes.
                let r: [Option<f64>; 8] = std::array::from_fn(|i| field.march(m, dirs8[i], 0.0, field.diag, false, slots));
                if r.iter().all(Option::is_some) {
                    let cpts: Vec<[f64; 2]> = (0..8).map(|i| [r[i].unwrap_or(0.0) * dot(dirs8[i], u), r[i].unwrap_or(0.0) * dot(dirs8[i], v)]).collect();
                    if is_circle(&cpts) {
                        return None;
                    }
                }
                // Measure exact shared vertical wall height along ±a on both opposing walls.
                let wall_span = |pt: V3, n: V3, slots: &mut Vec<ink_core::interval::I>| -> Option<(f64, f64)> {
                    let wi = [0.05, 0.01].iter().map(|&e| axpy(pt, -e, n)).find(|&q| field.f(q) < 0.0)?;
                    let z0 = dot(wi, a);
                    let ep = field.march(wi, a, 0.0, 2.0 * field.diag, true, slots).unwrap_or(0.0);
                    let en = field.march(wi, scale(a, -1.0), 0.0, 2.0 * field.diag, true, slots).unwrap_or(0.0);
                    Some((z0 - en, z0 + ep))
                };
                let (bot_a, top_a) = wall_span(s.p, s.n, slots)?;
                let (bot_b, top_b) = wall_span(p_b, nb, slots)?;
                let total_depth = top_a.min(top_b) - bot_a.max(bot_b);
                if !(total_depth > 0.0) {
                    return None;
                }
                // If an orthogonal allowed setup runs straight into an open-ended channel with
                // shallow reach along that setup, it does not need a slender cutter along `a`.
                for &d_orth in setups {
                    if dot(d_orth, a).abs() < 0.2 && dot(d_orth, s.n).abs() < 0.2 && field.march(m, d_orth, 0.0, 2.0 * field.diag, false, slots).is_none() {
                        let wi = [0.05, 0.01].iter().map(|&e| axpy(s.p, -e, s.n)).find(|&q| field.f(q) < 0.0)?;
                        let ep = field.march(wi, d_orth, 0.0, 2.0 * field.diag, true, slots).unwrap_or(0.0);
                        let en = field.march(wi, scale(d_orth, -1.0), 0.0, 2.0 * field.diag, true, slots).unwrap_or(0.0);
                        let orth_both = setups.iter().any(|&d2| dot(d2, d_orth) < -0.999) && field.march(m, scale(d_orth, -1.0), 0.0, 2.0 * field.diag, false, slots).is_none();
                        // Down to its floor, where it has one, from the rim it opens at.
                        let floor = field.march(m, scale(d_orth, -1.0), 0.0, 2.0 * field.diag, false, slots);
                        let orth_depth = floor.map_or(if orth_both { 0.5 * (ep + en) } else { ep + en }, |t| t + ep);
                        if orth_depth / w <= o.max_pocket_aspect {
                            return None;
                        }
                    }
                }
                let eff_depth = if can_pos && can_neg { 0.5 * total_depth } else { total_depth };
                let aspect = eff_depth / w;
                (aspect > o.max_pocket_aspect).then_some((aspect, eff_depth, w, m))
            })
            .flatten()
            .collect();
        if hits.is_empty() {
            continue;
        }
        let pts: Vec<V3> = hits.iter().map(|h| h.3).collect();
        for g in cluster(&pts, cluster_radius(field.diag, ctx.opts.n_samples).max(2.0)) {
            let &(aspect, depth, width, m) = g.iter().map(|&i| &hits[i]).max_by(|x, y| x.0.total_cmp(&y.0)).expect("non-empty");
            out.push(diag(
                if aspect > 2.0 * o.max_pocket_aspect { DfmSeverity::Error } else { DfmSeverity::Warning },
                "cnc_deep_pocket",
                &field.name,
                format!("max pocket depth/width {}", o.max_pocket_aspect),
                aspect,
                o.max_pocket_aspect,
                "ratio",
                m,
                format!(
                    "Through-slot along {} is {depth:.1} mm effective depth per side but only {width:.1} mm wide (depth/width {aspect:.1}) at {}: needs a long, slender cutter that deflects and chatters.",
                    dir_name(a),
                    fmt_pt(m)
                ),
                format!(
                    "Widen the slot to at least {:.1} mm, reduce part thickness to <= {:.1} mm, or allow setups from both sides.",
                    depth / o.max_pocket_aspect,
                    o.max_pocket_aspect * width * if can_pos && can_neg { 2.0 } else { 1.0 }
                ),
            ));
        }
    }
    sort_take(out, ctx.opts.max_findings_per_check)
}

pub(super) fn dir_name(d: V3) -> String {
    for (k, name) in ["X", "Y", "Z"].iter().enumerate() {
        if d[k].abs() > 0.999 {
            return format!("{}{name}", if d[k] > 0.0 { "+" } else { "-" });
        }
    }
    fmt_pt(d)
}

/// True if the points lie on one circle to 2% of its radius (least-squares Kasa fit).
fn is_circle(pts: &[[f64; 2]]) -> bool {
    // Fit x^2 + y^2 + a x + b y + c = 0 via the 3x3 normal equations.
    let mut m = [[0.0; 3]; 3];
    let mut rhs = [0.0; 3];
    for p in pts {
        let row = [p[0], p[1], 1.0];
        let z = -(p[0] * p[0] + p[1] * p[1]);
        for i in 0..3 {
            for j in 0..3 {
                m[i][j] += row[i] * row[j];
            }
            rhs[i] += row[i] * z;
        }
    }
    let det = |m: &[[f64; 3]; 3]| {
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0]) + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    };
    let d = det(&m);
    if d.abs() < 1e-12 {
        return false;
    }
    let sol: Vec<f64> = (0..3)
        .map(|k| {
            let mut mk = m;
            for i in 0..3 {
                mk[i][k] = rhs[i];
            }
            det(&mk) / d
        })
        .collect();
    let (cx, cy) = (-0.5 * sol[0], -0.5 * sol[1]);
    let r2 = cx * cx + cy * cy - sol[2];
    if !(r2 > 0.0) {
        return false;
    }
    let r = r2.sqrt();
    pts.iter().all(|p| ((p[0] - cx).hypot(p[1] - cy) - r).abs() < 0.02 * r)
}
