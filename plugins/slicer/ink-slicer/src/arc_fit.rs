use crate::contour::{ContourLoop, SliceField2D, hypot2, signed_turn_rad, turn_angle_rad};
use crate::sdf::SdfField;
use ink_core::eval::eval_grads;
use ink_core::tape::Tape;
use std::f64::consts::{PI, TAU};

/// A geometric primitive on a contour loop after exact circular arc fitting.
#[derive(Clone, Debug, PartialEq)]
pub enum ContourPrimitive {
    Line {
        start: [f64; 2],
        end: [f64; 2],
    },
    Arc {
        start: [f64; 2],
        end: [f64; 2],
        center: [f64; 2],
        radius: f64,
        ccw: bool,
    },
}

/// Fitted circle `(cx, cy, radius)`.
#[derive(Clone, Copy, Debug)]
struct CircleFit {
    cx: f64,
    cy: f64,
    r: f64,
}

/// Fit true `G2`/`G3` circular arcs to a closed `ContourLoop` extracted from `SliceField2D`,
/// verifying every candidate arc directly against the exact 2D slice SDF within `max_sdf_err_mm`.
pub fn fit_loop_primitives_2d(
    contour: &ContourLoop,
    field2d: &SliceField2D,
    enable_arcs: bool,
    max_sdf_err_mm: f64,
) -> Vec<ContourPrimitive> {
    let level = contour.iso_level;
    let is_hole = contour.is_hole();
    if level < -max_sdf_err_mm {
        let lo_d = (-level - max_sdf_err_mm).max(0.0);
        let hi_d = -level + max_sdf_err_mm;
        fit_loop_primitives_with(
            contour,
            |p| {
                if !field2d.is_inside(p) {
                    return false;
                }
                let d_opt = if is_hole {
                    field2d.hole_distance_within(p, hi_d)
                } else {
                    field2d.boundary_distance_within(p, hi_d)
                };
                d_opt.is_some_and(|d| d >= lo_d && d <= hi_d)
            },
            enable_arcs,
            max_sdf_err_mm,
        )
    } else if is_hole {
        fit_loop_primitives_with(
            contour,
            |p| (field2d.eval_holes_only(p) - level).abs() <= max_sdf_err_mm,
            enable_arcs,
            max_sdf_err_mm,
        )
    } else {
        fit_loop_primitives_with(
            contour,
            |p| (field2d.eval(p) - level).abs() <= max_sdf_err_mm,
            enable_arcs,
            max_sdf_err_mm,
        )
    }
}

/// Fit true `G2`/`G3` circular arcs to a closed `ContourLoop`, verifying every candidate
/// arc directly against the exact Ink SDF within `max_sdf_err_mm` (typically <= 0.008 mm).
///
/// The input loop is assumed to already be rotated to its chosen seam start vertex.
pub fn fit_loop_primitives(
    contour: &ContourLoop,
    sdf: &SdfField,
    slice_tape: &Tape,
    z_bed: f64,
    enable_arcs: bool,
    max_sdf_err_mm: f64,
) -> Vec<ContourPrimitive> {
    let z_model = z_bed - sdf.bed_offset()[2];
    let off = sdf.bed_offset();
    let ctx = sdf.ctx();
    let level = contour.iso_level;
    fit_loop_primitives_with(
        contour,
        |p| {
            let g = eval_grads(slice_tape, ctx, &[[p[0] - off[0], p[1] - off[1], z_model]])[0];
            let slope = g[1].hypot(g[2]).max(0.1);
            (g[0] - level).abs() <= max_sdf_err_mm * slope
        },
        enable_arcs,
        max_sdf_err_mm,
    )
}

fn fit_loop_primitives_with<F: Fn([f64; 2]) -> bool>(
    contour: &ContourLoop,
    on_level: F,
    enable_arcs: bool,
    max_sdf_err_mm: f64,
) -> Vec<ContourPrimitive> {
    let pts = &contour.pts;
    let n = pts.len();
    if n < 2 {
        return Vec::new();
    }
    if !enable_arcs || n < 6 {
        return emit_lines_closed(pts);
    }

    // Fast path: check if the entire closed loop is a single exact circle
    // (common for circular holes, bosses, cylinders, spacers, bushings!).
    let has_sharp_corner = contour.corners.iter().any(|&c| c);
    // On a small bore, adjacent normals turn enough for dual contouring
    // to flag corners all around a true circle. Check the field between
    // vertices too, so an inscribed polygon cannot pass on its vertices.
    if (!has_sharp_corner || contour.is_hole())
        && let Some(circle) = fit_circle_kasa_gn(pts)
        && circle.r >= 0.15
        && circle.r <= 5000.0
        && (!has_sharp_corner
            || pts.iter().enumerate().all(|(i, a)| {
                let b = pts[(i + 1) % n];
                let mid = snap_point_to_circle([(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5], circle);
                on_level(mid)
            }))
    {
        let ccw = !contour.is_hole();
        if verify_full_circle(pts, circle, &on_level, max_sdf_err_mm) {
            // Emit two exact 180-degree G2/G3 arcs starting from pts[0] (the seam!).
            let p0 = snap_point_to_circle(pts[0], circle);
            let p_opp = [2.0 * circle.cx - p0[0], 2.0 * circle.cy - p0[1]];
            return vec![
                ContourPrimitive::Arc {
                    start: p0,
                    end: p_opp,
                    center: [circle.cx, circle.cy],
                    radius: circle.r,
                    ccw,
                },
                ContourPrimitive::Arc {
                    start: p_opp,
                    end: p0,
                    center: [circle.cx, circle.cy],
                    radius: circle.r,
                    ccw,
                },
            ];
        }
    }

    let mut chain: Vec<[f64; 2]> = Vec::with_capacity(n + 1);
    chain.extend_from_slice(pts);
    chain.push(pts[0]);

    let mut is_break = vec![false; n + 1];
    is_break[0] = true;
    is_break[n] = true;
    for i in 1..n {
        if contour.corners[i]
            || turn_angle_rad(chain[i - 1], chain[i], chain[i + 1]) > 15.0_f64.to_radians()
        {
            is_break[i] = true;
        }
    }

    let mut out = Vec::new();
    let mut seg_start = 0usize;
    while seg_start < n {
        let mut seg_end = seg_start + 1;
        while seg_end < n && !is_break[seg_end] {
            seg_end += 1;
        }
        fit_open_run(
            &chain[seg_start..=seg_end],
            &on_level,
            max_sdf_err_mm,
            &mut out,
        );
        seg_start = seg_end;
    }

    out
}

const MIN_ARC_TURN: f64 = 12.0_f64.to_radians();

fn fit_open_run<F: Fn([f64; 2]) -> bool>(
    run: &[[f64; 2]],
    on_level: &F,
    max_sdf_err_mm: f64,
    out: &mut Vec<ContourPrimitive>,
) {
    let m = run.len();
    if m < 2 {
        return;
    }
    if m < 5 {
        for w in run.windows(2) {
            out.push(ContourPrimitive::Line {
                start: w[0],
                end: w[1],
            });
        }
        return;
    }

    let mut i = 0usize;
    while i + 1 < m {
        if i + 4 < m {
            let mut best: Option<(usize, CircleFit, bool)> = None;
            let mut j = i + 4;
            let mut turn_sign = 0i8;
            let mut cum_turn = 0.0f64;
            let mut span_len = 0.0f64;
            let mut straight_run = 0usize;
            for k in (i + 1)..=(i + 3) {
                span_len += hypot2(run[k - 1], run[k]);
                let t = signed_turn_rad(run[k - 1], run[k], run[k + 1]);
                cum_turn += t;
                if t > 1e-4 {
                    if turn_sign < 0 {
                        turn_sign = 2;
                    } else if turn_sign == 0 {
                        turn_sign = 1;
                    }
                } else if t < -1e-4 {
                    if turn_sign > 0 {
                        turn_sign = 2;
                    } else if turn_sign == 0 {
                        turn_sign = -1;
                    }
                }
            }
            while j < m {
                span_len += hypot2(run[j - 1], run[j]);
                if j > i + 4 {
                    let t = signed_turn_rad(run[j - 2], run[j - 1], run[j]);
                    cum_turn += t;
                    if t > 1e-4 {
                        straight_run = 0;
                        if turn_sign < 0 {
                            turn_sign = 2;
                        } else if turn_sign == 0 {
                            turn_sign = 1;
                        }
                    } else if t < -1e-4 {
                        straight_run = 0;
                        if turn_sign > 0 {
                            turn_sign = 2;
                        } else if turn_sign == 0 {
                            turn_sign = -1;
                        }
                    } else {
                        straight_run += 1;
                    }
                }
                if turn_sign == 2 || cum_turn.abs() > PI + 0.1 {
                    break;
                }
                let sub = &run[i..=j];
                // The turn already includes every interior vertex of this prefix.
                // Until it qualifies, fitting would only sum those turns again.
                if cum_turn.abs() >= MIN_ARC_TURN
                    && let Some((circle, ccw, sweep)) =
                        try_fit_verified_arc(sub, on_level, max_sdf_err_mm)
                    && sweep <= PI + 0.05
                {
                    best = Some((j, circle, ccw));
                    // Gallop + binary search for the maximal valid arc end in O(log L) fits.
                    let mut hi_limit = j;
                    let mut k = j + 1;
                    while k < m {
                        let t = signed_turn_rad(run[k - 2], run[k - 1], run[k]);
                        cum_turn += t;
                        if t > 1e-4 {
                            if turn_sign < 0 {
                                turn_sign = 2;
                            } else if turn_sign == 0 {
                                turn_sign = 1;
                            }
                        } else if t < -1e-4 {
                            if turn_sign > 0 {
                                turn_sign = 2;
                            } else if turn_sign == 0 {
                                turn_sign = -1;
                            }
                        }
                        if turn_sign == 2 || cum_turn.abs() > PI + 0.1 {
                            break;
                        }
                        hi_limit = k;
                        k += 1;
                    }
                    let mut lo = j;
                    let mut step = 1usize;
                    let mut hi = hi_limit + 1;
                    while lo < hi_limit {
                        let cand = (lo + step).min(hi_limit);
                        if let Some((c2, ccw2, sw2)) =
                            try_fit_verified_arc(&run[i..=cand], on_level, max_sdf_err_mm)
                            && sw2 <= PI + 0.05
                        {
                            best = Some((cand, c2, ccw2));
                            lo = cand;
                            step *= 2;
                        } else {
                            hi = cand;
                            break;
                        }
                    }
                    while lo + 1 < hi {
                        let mid = lo + (hi - lo) / 2;
                        if let Some((c2, ccw2, sw2)) =
                            try_fit_verified_arc(&run[i..=mid], on_level, max_sdf_err_mm)
                            && sw2 <= PI + 0.05
                        {
                            best = Some((mid, c2, ccw2));
                            lo = mid;
                        } else {
                            hi = mid;
                        }
                    }
                    break;
                }
                // Stop searching without a fit once we have spanned enough geometric turn/length
                // to qualify as an arc, or hit a flat straight run with zero curvature.
                if (cum_turn.abs() >= 18.0_f64.to_radians() && span_len >= 0.75)
                    || (turn_sign == 0 && straight_run >= 2)
                    || straight_run >= 4
                {
                    break;
                }
                j += 1;
            }

            if let Some((end_j, circle, ccw)) = best {
                out.push(ContourPrimitive::Arc {
                    start: run[i],
                    end: run[end_j],
                    center: [circle.cx, circle.cy],
                    radius: circle.r,
                    ccw,
                });
                i = end_j;
                continue;
            }
        }

        out.push(ContourPrimitive::Line {
            start: run[i],
            end: run[i + 1],
        });
        i += 1;
    }
}

fn try_fit_verified_arc<F: Fn([f64; 2]) -> bool>(
    pts: &[[f64; 2]],
    on_level: &F,
    max_sdf_err_mm: f64,
) -> Option<(CircleFit, bool, f64)> {
    if pts.len() < 5 {
        return None;
    }
    let mut pos_turns = 0usize;
    let mut neg_turns = 0usize;
    let mut total_turn = 0.0;
    for k in 1..pts.len() - 1 {
        let t = signed_turn_rad(pts[k - 1], pts[k], pts[k + 1]);
        total_turn += t;
        if t > 1e-4 {
            pos_turns += 1;
        } else if t < -1e-4 {
            neg_turns += 1;
        }
    }
    if pos_turns > 0 && neg_turns > 0 {
        return None;
    }
    if total_turn.abs() < MIN_ARC_TURN {
        return None;
    }

    let raw_circle = fit_circle_kasa_gn(pts)?;
    // Constrain circle center onto the exact perpendicular bisector of start and end points
    // so r_start == r_end identically before and after G-code 4-decimal rounding.
    let p0 = pts[0];
    let p1 = pts[pts.len() - 1];
    let chord = [p1[0] - p0[0], p1[1] - p0[1]];
    let clen = chord[0].hypot(chord[1]);
    if clen < 1e-4 {
        return None;
    }
    let mid = [0.5 * (p0[0] + p1[0]), 0.5 * (p0[1] + p1[1])];
    let perp = [-chord[1] / clen, chord[0] / clen];
    let proj = (raw_circle.cx - mid[0]) * perp[0] + (raw_circle.cy - mid[1]) * perp[1];
    let cx = mid[0] + proj * perp[0];
    let cy = mid[1] + proj * perp[1];
    let r = (p0[0] - cx).hypot(p0[1] - cy);
    let circle = CircleFit { cx, cy, r };

    if !circle.r.is_finite() || circle.r < 0.15 || circle.r > 2000.0 {
        return None;
    }

    // Verify rounded 4-decimal G-code coordinates describe a valid circle (|r0 - r1| <= 0.001 mm).
    let round4 = |v: f64| (v * 10_000.0).round() / 10_000.0;
    let sx = round4(p0[0]);
    let sy = round4(p0[1]);
    let ex = round4(p1[0]);
    let ey = round4(p1[1]);
    let io = round4(circle.cx - sx);
    let jo = round4(circle.cy - sy);
    let r0 = io.hypot(jo);
    let r1 = (ex - (sx + io)).hypot(ey - (sy + jo));
    if (r0 - r1).abs() > 0.001 || r0 < 0.15 {
        return None;
    }

    let vtol = (0.75 * max_sdf_err_mm).max(0.003);
    for &p in pts {
        let dr = ((p[0] - circle.cx).hypot(p[1] - circle.cy) - circle.r).abs();
        if dr > vtol {
            return None;
        }
    }

    let ccw = total_turn > 0.0;
    let a0 = (p0[1] - circle.cy).atan2(p0[0] - circle.cx);
    let a1 = (p1[1] - circle.cy).atan2(p1[0] - circle.cx);
    let sweep = arc_sweep_angle(a0, a1, ccw);
    if sweep < 10.0_f64.to_radians() || sweep > PI + 0.1 {
        return None;
    }
    let arc_len = circle.r * sweep;
    if arc_len < 0.5 {
        return None;
    }

    let samples = ((arc_len / 0.35).ceil() as usize).clamp(5, 64);
    for s in 0..=samples {
        let frac = s as f64 / samples as f64;
        let theta = if ccw {
            a0 + frac * sweep
        } else {
            a0 - frac * sweep
        };
        let p = [
            circle.cx + circle.r * theta.cos(),
            circle.cy + circle.r * theta.sin(),
        ];
        if !on_level(p) {
            return None;
        }
    }

    Some((circle, ccw, sweep))
}

fn verify_full_circle<F: Fn([f64; 2]) -> bool>(
    pts: &[[f64; 2]],
    circle: CircleFit,
    on_level: &F,
    max_sdf_err_mm: f64,
) -> bool {
    let vtol = (0.8 * max_sdf_err_mm).max(0.003);
    for &p in pts {
        let dr = ((p[0] - circle.cx).hypot(p[1] - circle.cy) - circle.r).abs();
        if dr > vtol {
            return false;
        }
    }
    let samples = ((TAU * circle.r / 0.35).ceil() as usize).clamp(24, 128);
    for s in 0..samples {
        let theta = TAU * (s as f64) / (samples as f64);
        let p = [
            circle.cx + circle.r * theta.cos(),
            circle.cy + circle.r * theta.sin(),
        ];
        if !on_level(p) {
            return false;
        }
    }
    true
}

/// Algebraic Kasa circle fit refined by Gauss-Newton geometric least-squares.
fn fit_circle_kasa_gn(pts: &[[f64; 2]]) -> Option<CircleFit> {
    let n = pts.len();
    if n < 3 {
        return None;
    }
    let mut mx = 0.0;
    let mut my = 0.0;
    for &p in pts {
        mx += p[0];
        my += p[1];
    }
    mx /= n as f64;
    my /= n as f64;

    // Solve 3x3 normal equations in centered coordinates:
    // 2 u cx + 2 v cy + c = u^2 + v^2
    let mut suu = 0.0;
    let mut suv = 0.0;
    let mut svv = 0.0;
    let mut suuu = 0.0;
    let mut svvv = 0.0;
    let mut suvv = 0.0;
    let mut svuu = 0.0;
    for &p in pts {
        let u = p[0] - mx;
        let v = p[1] - my;
        let uu = u * u;
        let vv = v * v;
        suu += uu;
        suv += u * v;
        svv += vv;
        suuu += uu * u;
        svvv += vv * v;
        suvv += u * vv;
        svuu += v * uu;
    }
    let det = suu * svv - suv * suv;
    if det.abs() < 1e-14 {
        return None;
    }
    let rhs1 = 0.5 * (suuu + suvv);
    let rhs2 = 0.5 * (svvv + svuu);
    let mut cx = mx + (svv * rhs1 - suv * rhs2) / det;
    let mut cy = my + (-suv * rhs1 + suu * rhs2) / det;
    let mut r = pts
        .iter()
        .map(|&p| (p[0] - cx).hypot(p[1] - cy))
        .sum::<f64>()
        / n as f64;

    if !cx.is_finite() || !cy.is_finite() || !r.is_finite() || r <= 1e-6 {
        return None;
    }

    // 5 iterations of geometric Gauss-Newton refinement minimizing sum (dist_i - r)^2.
    for _ in 0..5 {
        let mut h = [[0.0f64; 3]; 3];
        let mut g = [0.0f64; 3];
        for &p in pts {
            let dx = cx - p[0];
            let dy = cy - p[1];
            let d = dx.hypot(dy);
            if d < 1e-12 {
                continue;
            }
            let res = d - r;
            let j = [dx / d, dy / d, -1.0];
            for row in 0..3 {
                g[row] += j[row] * res;
                for col in 0..3 {
                    h[row][col] += j[row] * j[col];
                }
            }
        }
        // Small Levenberg damping for numerical safety on short arcs.
        h[0][0] += 1e-9;
        h[1][1] += 1e-9;
        h[2][2] += 1e-9;
        let Some(delta) = solve_3x3(h, [-g[0], -g[1], -g[2]]) else {
            break;
        };
        cx += delta[0];
        cy += delta[1];
        r += delta[2];
        if delta[0].abs() + delta[1].abs() + delta[2].abs() < 1e-10 {
            break;
        }
    }

    if cx.is_finite() && cy.is_finite() && r.is_finite() && r > 1e-4 {
        Some(CircleFit { cx, cy, r })
    } else {
        None
    }
}

fn solve_3x3(a: [[f64; 3]; 3], b: [f64; 3]) -> Option<[f64; 3]> {
    let mut m = [
        [a[0][0], a[0][1], a[0][2], b[0]],
        [a[1][0], a[1][1], a[1][2], b[1]],
        [a[2][0], a[2][1], a[2][2], b[2]],
    ];
    for col in 0..3 {
        let mut pivot = col;
        for row in col + 1..3 {
            if m[row][col].abs() > m[pivot][col].abs() {
                pivot = row;
            }
        }
        if m[pivot][col].abs() < 1e-15 {
            return None;
        }
        m.swap(col, pivot);
        let div = m[col][col];
        for k in col..4 {
            m[col][k] /= div;
        }
        for row in 0..3 {
            if row != col {
                let f = m[row][col];
                for k in col..4 {
                    m[row][k] -= f * m[col][k];
                }
            }
        }
    }
    Some([m[0][3], m[1][3], m[2][3]])
}

#[inline]
fn snap_point_to_circle(p: [f64; 2], c: CircleFit) -> [f64; 2] {
    let dx = p[0] - c.cx;
    let dy = p[1] - c.cy;
    let d = dx.hypot(dy);
    if d < 1e-12 {
        [c.cx + c.r, c.cy]
    } else {
        [c.cx + dx * (c.r / d), c.cy + dy * (c.r / d)]
    }
}

/// Positive angular sweep in `(0, 2*pi]` from `a0` to `a1` in the specified winding direction.
pub fn arc_sweep_angle(a0: f64, a1: f64, ccw: bool) -> f64 {
    let mut d = if ccw { a1 - a0 } else { a0 - a1 };
    while d <= 1e-9 {
        d += TAU;
    }
    while d > TAU + 1e-9 {
        d -= TAU;
    }
    d
}

/// Cardinal extrema (`0, pi/2, pi, 3*pi/2`) swept by a directed circular arc.
pub(crate) fn arc_cardinal_extrema(
    from: [f64; 2],
    to: [f64; 2],
    center: [f64; 2],
    r: f64,
    ccw: bool,
) -> impl Iterator<Item = [f64; 2]> {
    let a0 = (from[1] - center[1]).atan2(from[0] - center[0]);
    let a1 = (to[1] - center[1]).atan2(to[0] - center[0]);
    let sweep = arc_sweep_angle(a0, a1, ccw);
    (0..4).filter_map(move |k| {
        let th = k as f64 * std::f64::consts::FRAC_PI_2;
        let delta = if ccw {
            (th - a0).rem_euclid(TAU)
        } else {
            (a0 - th).rem_euclid(TAU)
        };
        (delta <= sweep + 1e-9).then(|| [center[0] + r * th.cos(), center[1] + r * th.sin()])
    })
}

fn emit_lines_closed(pts: &[[f64; 2]]) -> Vec<ContourPrimitive> {
    let n = pts.len();
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        if hypot2(a, b) > 1e-6 {
            out.push(ContourPrimitive::Line { start: a, end: b });
        }
    }
    out
}

#[test]
fn a_hex_socket_is_not_a_bore_through_its_six_vertices() {
    let pts: Vec<_> = (0..6)
        .map(|k| {
            let theta = -(k as f64) * PI / 3.0;
            [theta.cos(), theta.sin()]
        })
        .collect();
    let socket = ContourLoop {
        signed_area: crate::contour::shoelace_area(&pts),
        perimeter: 6.,
        pts,
        corners: vec![true; 6],
        iso_level: 0.,
    };
    let distance = |p: [f64; 2]| {
        (0..6)
            .map(|i| {
                crate::contour::point_to_segment_distance(p, socket.pts[i], socket.pts[(i + 1) % 6])
            })
            .fold(f64::INFINITY, f64::min)
    };
    let prims = fit_loop_primitives_with(
        &socket,
        |p| (distance(p) - socket.iso_level).abs() <= 0.008,
        true,
        0.008,
    );
    assert_eq!(prims.len(), 6);
    assert!(
        prims
            .iter()
            .all(|p| matches!(p, ContourPrimitive::Line { .. }))
    );
}
