//! Quadtree discovery, edge crossings, dual vertices and exact projection for the 3D-SDF
//! contour extractor.

use super::geom::hypot2;
use super::iso::HermiteCrossing;
use ink_core::V3;
use ink_core::eval::{Ctx, eval_grads, eval_interval, eval_point, eval_points};
use ink_core::interval::I;
use ink_core::tape::{BOTH, Tape};
use std::collections::HashMap;
use std::sync::Arc;

/// Tile size (in grid cells) for caching narrowed tapes during 3D-SDF quadtree discovery.
pub(super) const TILE_CELLS: i64 = 32;

#[allow(clippy::too_many_arguments)]
pub(super) fn quad_discover(
    tape: &Arc<Tape>,
    slice_len: usize,
    ctx: &Ctx,
    origin: [f64; 2],
    off: V3,
    z_model: f64,
    level: f64,
    h: f64,
    ix: i64,
    iy: i64,
    span: i64,
    ch: &mut Vec<u8>,
    tiles: &mut HashMap<(i64, i64), Arc<Tape>>,
    out: &mut Vec<(i64, i64)>,
) {
    let x0 = origin[0] + ix as f64 * h - off[0];
    let x1 = origin[0] + (ix + span) as f64 * h - off[0];
    let y0 = origin[1] + iy as f64 * h - off[1];
    let y1 = origin[1] + (iy + span) as f64 * h - off[1];
    // A tile's tape serves the cells and a two-cell halo. Every ancestor's
    // narrowing must include that halo too, even if it leaves a tape so
    // small that we stop narrowing before reaching the tile.
    let pad = if span >= TILE_CELLS { 2.0 * h } else { 0.0 };
    let b = [
        I::new(x0 - pad, x1 + pad),
        I::new(y0 - pad, y1 + pad),
        I::point(z_model),
    ];

    let do_narrow = span >= 8 && tape.len() > 32;
    let iv = if do_narrow {
        ch.clear();
        ch.resize(tape.len(), BOTH);
        eval_interval(tape, ctx, b, Some(ch))
    } else {
        eval_interval(tape, ctx, b, None)
    };

    const EPS: f64 = 1e-9;
    if iv.lo > level + EPS || iv.hi < level - EPS {
        return;
    }

    if span == 1 {
        out.push((ix, iy));
        return;
    }

    let child_tape = if do_narrow {
        tape.narrowed(ch)
    } else {
        tape.clone()
    };
    // Keep small inherited tapes too. Missing tiles fall back to evaluating
    // the full slice for every edge, vertex and hidden-feature probe.
    if span == TILE_CELLS && child_tape.len() < slice_len {
        tiles.insert((ix / TILE_CELLS, iy / TILE_CELLS), child_tape.clone());
    }
    let half = span / 2;
    for dy in [0, half] {
        for dx in [0, half] {
            quad_discover(
                &child_tape,
                slice_len,
                ctx,
                origin,
                off,
                z_model,
                level,
                h,
                ix + dx,
                iy + dy,
                half,
                ch,
                tiles,
                out,
            );
        }
    }
}

/// SIMD-batched exact edge-crossing solver matching [`solve_edge_crossing`] bit for bit.
#[allow(clippy::too_many_arguments)]
pub(super) fn solve_edge_crossings_batch(
    tape: &Tape,
    ctx: &Ctx,
    off: V3,
    z_model: f64,
    level: f64,
    edges: &[([f64; 2], f64, [f64; 2], f64)],
) -> Vec<[f64; 2]> {
    let n = edges.len();
    if n == 0 {
        return Vec::new();
    }
    struct State {
        a: [f64; 2],
        b: [f64; 2],
        fa: f64,
        fb: f64,
        on_plateau: bool,
        flat: [bool; 2],
        iter: usize,
        done: bool,
        res: [f64; 2],
    }
    let mut states: Vec<State> = edges
        .iter()
        .map(|&(pa, va, pb, vb)| {
            let fa = va - level;
            let fb = vb - level;
            let on_plateau = fa.abs() < 1e-10 || fb.abs() < 1e-10;
            State {
                a: pa,
                b: pb,
                fa,
                fb,
                on_plateau,
                flat: [false; 2],
                iter: 0,
                done: false,
                res: [0.0; 2],
            }
        })
        .collect();

    let mut active: Vec<usize> = (0..n).collect();
    let mut next_active: Vec<usize> = Vec::with_capacity(n);
    let mut mids: Vec<[f64; 2]> = Vec::with_capacity(n);
    let mut pts: Vec<V3> = Vec::with_capacity(n);
    let mut vals: Vec<f64> = Vec::with_capacity(n);

    while !active.is_empty() {
        mids.clear();
        pts.clear();
        next_active.clear();
        for &idx in &active {
            let st = &mut states[idx];
            let max_iter = if st.on_plateau || st.fa.abs() < 1e-10 || st.fb.abs() < 1e-10 {
                34
            } else {
                16
            };
            let stuck = !st.on_plateau && stuck_on_flat(st.flat, st.fa, st.fb);
            if st.iter >= max_iter && !stuck {
                st.done = true;
                st.res = if st.on_plateau || st.fa.abs() < 1e-10 || st.fb.abs() < 1e-10 {
                    [0.5 * (st.a[0] + st.b[0]), 0.5 * (st.a[1] + st.b[1])]
                } else {
                    let t = if (st.fb - st.fa).abs() > 1e-15 {
                        (-st.fa / (st.fb - st.fa)).clamp(0.0, 1.0)
                    } else {
                        0.5
                    };
                    [
                        st.a[0] + t * (st.b[0] - st.a[0]),
                        st.a[1] + t * (st.b[1] - st.a[1]),
                    ]
                };
                continue;
            }
            if hypot2(st.a, st.b) < 1e-9 {
                st.done = true;
                st.res = [0.5 * (st.a[0] + st.b[0]), 0.5 * (st.a[1] + st.b[1])];
                continue;
            }
            let aim = !st.on_plateau && st.iter < max_iter && st.iter % 3 != 2;
            let t = if aim && (st.fb - st.fa).abs() > 1e-15 {
                (-st.fa / (st.fb - st.fa)).clamp(0.1, 0.9)
            } else {
                0.5
            };
            let m = [
                st.a[0] + t * (st.b[0] - st.a[0]),
                st.a[1] + t * (st.b[1] - st.a[1]),
            ];
            // A bisection can exhaust the representable points before reaching the target span.
            if !aim && (m == st.a || m == st.b) {
                st.done = true;
                st.res = m;
                continue;
            }
            next_active.push(idx);
            mids.push(m);
            pts.push([m[0] - off[0], m[1] - off[1], z_model]);
        }
        if next_active.is_empty() {
            break;
        }
        vals.clear();
        eval_points(tape, ctx, &pts, &mut vals);
        for (k, &idx) in next_active.iter().enumerate() {
            let st = &mut states[idx];
            let m = mids[k];
            let fm = vals[k] - level;
            if fm.abs() < 1e-10 && (st.fa.abs() < 1e-10 || st.fb.abs() < 1e-10) {
                st.on_plateau = true;
            }
            if (st.fa <= 0.0) == (fm <= 0.0) {
                st.flat[0] = fm == st.fa;
                st.a = m;
                st.fa = fm;
            } else {
                st.flat[1] = fm == st.fb;
                st.b = m;
                st.fb = fm;
            }
            st.iter += 1;
        }
        std::mem::swap(&mut active, &mut next_active);
    }

    states.into_iter().map(|s| s.res).collect()
}

/// Whether a bracket out of steps is still unresolved, given which ends the last step to move them
/// left at the same value. A slice just under a flat face has that face's depth for its field all
/// the way out to the wall: aimed steps crawl over it, and its value says nothing of how far the
/// wall is. That does no harm once the other end has closed in on the wall. Until then, halve on.
/// On a part drawn turned, rounding keeps the flat from being level, so two far ends are enough.
fn stuck_on_flat(flat: [bool; 2], fa: f64, fb: f64) -> bool {
    (flat[0] && fb.abs() > 1e-8)
        || (flat[1] && fa.abs() > 1e-8)
        || (fa.abs() > 1e-8 && fb.abs() > 1e-8)
}

pub(in crate::contour) fn solve_edge_crossing_fn<F: Fn([f64; 2]) -> f64>(
    eval: &F,
    level: f64,
    pa: [f64; 2],
    va: f64,
    pb: [f64; 2],
    vb: f64,
) -> [f64; 2] {
    let mut a = pa;
    let mut b = pb;
    let mut fa = va - level;
    let mut fb = vb - level;
    let edge_len = hypot2(pa, pb);
    let edge_dir = if edge_len > 1e-15 {
        [(pb[0] - pa[0]) / edge_len, (pb[1] - pa[1]) / edge_len]
    } else {
        [1.0, 0.0]
    };
    let a_in = fa <= 0.0;
    // Never short-circuit on `|f| < eps` alone (could sit on a zero plateau): only return early
    // when a `1e-9 mm` probe across `m` certifies an actual `{f <= level} / {f > level}` sign
    // flip within `1e-9 mm`. Zero plateaus fail the probe and stay in exact bisection (up to 34).
    let mut on_plateau = fa.abs() < 1e-10 || fb.abs() < 1e-10;
    let mut flat = [false; 2];
    let mut iter = 0usize;
    loop {
        let steps = if on_plateau || fa.abs() < 1e-10 || fb.abs() < 1e-10 {
            34
        } else {
            16
        };
        if iter >= steps && (on_plateau || !stuck_on_flat(flat, fa, fb)) {
            break;
        }
        let span = hypot2(a, b);
        if span < 1e-9 {
            return [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
        }
        let aim = !on_plateau && iter < steps && iter % 3 != 2;
        let t = if aim && (fb - fa).abs() > 1e-15 {
            (-fa / (fb - fa)).clamp(0.1, 0.9)
        } else {
            0.5
        };
        let m = [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
        if !aim && (m == a || m == b) {
            return m;
        }
        let fm = eval(m) - level;
        if fm.abs() < 1e-10 && (fa.abs() < 1e-10 || fb.abs() < 1e-10) {
            on_plateau = true;
        }
        // Fast exact bracket certification: when `|fm| < 1e-8`, probe `1e-9 mm` toward the
        // opposite-sign endpoint. If the sign flips across that `1e-9 mm` step, we have a
        // certified `1e-9 mm` bracket (zero plateaus will NOT flip and fall through cleanly).
        if !on_plateau && fm.abs() < 1e-8 && span > 2e-9 {
            let step = if (fm <= 0.0) == a_in { 1e-9 } else { -1e-9 };
            let q = [m[0] + step * edge_dir[0], m[1] + step * edge_dir[1]];
            let fq = eval(q) - level;
            if (fq <= 0.0) != (fm <= 0.0) {
                return [0.5 * (m[0] + q[0]), 0.5 * (m[1] + q[1])];
            }
        }
        if (fa <= 0.0) == (fm <= 0.0) {
            flat[0] = fm == fa;
            a = m;
            fa = fm;
        } else {
            flat[1] = fm == fb;
            b = m;
            fb = fm;
        }
        iter += 1;
    }
    if on_plateau || fa.abs() < 1e-10 || fb.abs() < 1e-10 {
        return [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
    }
    let t = if (fb - fa).abs() > 1e-15 {
        (-fa / (fb - fa)).clamp(0.0, 1.0)
    } else {
        0.5
    };
    [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn solve_edge_crossing(
    tape: &Tape,
    ctx: &Ctx,
    off: V3,
    z_model: f64,
    level: f64,
    pa: [f64; 2],
    va: f64,
    pb: [f64; 2],
    vb: f64,
) -> [f64; 2] {
    let eval = |m: [f64; 2]| eval_point(tape, ctx, [m[0] - off[0], m[1] - off[1], z_model]);
    solve_edge_crossing_fn(&eval, level, pa, va, pb, vb)
}

pub(super) fn unit_grad_2d(
    tape: &Tape,
    ctx: &Ctx,
    off: V3,
    z_model: f64,
    p_bed: [f64; 2],
    ad_grad: [f64; 2],
) -> [f64; 2] {
    let len = ad_grad[0].hypot(ad_grad[1]);
    if ad_grad[0].is_finite() && ad_grad[1].is_finite() && len > 1e-8 {
        return [ad_grad[0] / len, ad_grad[1] / len];
    }
    let eps = 1e-5;
    let mx = p_bed[0] - off[0];
    let my = p_bed[1] - off[1];
    let gx = eval_point(tape, ctx, [mx + eps, my, z_model])
        - eval_point(tape, ctx, [mx - eps, my, z_model]);
    let gy = eval_point(tape, ctx, [mx, my + eps, z_model])
        - eval_point(tape, ctx, [mx, my - eps, z_model]);
    let fd_len = gx.hypot(gy);
    if fd_len > 1e-12 {
        [gx / fd_len, gy / fd_len]
    } else {
        [1.0, 0.0]
    }
}

/// Shared 2D QEF dual-vertex solver: intersects Hermite tangents in the cell, keeping sharp
/// corners on the iso-level and falling back to `project` otherwise.
pub(in crate::contour) fn solve_qef_dual_vertex<
    F: Fn([f64; 2]) -> f64,
    P: Fn([f64; 2]) -> [f64; 2],
>(
    hs: &[HermiteCrossing],
    cell_lo: [f64; 2],
    cell_hi: [f64; 2],
    h: f64,
    level: f64,
    eval: &F,
    project: P,
) -> ([f64; 2], bool) {
    let mut mass = [0.0, 0.0];
    for c in hs {
        mass[0] += c.pos[0];
        mass[1] += c.pos[1];
    }
    let inv_n = 1.0 / hs.len() as f64;
    mass[0] *= inv_n;
    mass[1] *= inv_n;

    let (mut a00, mut a01, mut a11, mut b0, mut b1) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for c in hs {
        let (nx, ny) = (c.normal[0], c.normal[1]);
        let rhs = nx * (c.pos[0] - mass[0]) + ny * (c.pos[1] - mass[1]);
        a00 += nx * nx;
        a01 += nx * ny;
        a11 += ny * ny;
        b0 += nx * rhs;
        b1 += ny * rhs;
    }

    let trace = a00 + a11;
    let det = a00 * a11 - a01 * a01;
    let margin = 0.15 * h;
    if trace > 1e-12 && det > 0.005 * trace * trace {
        let dx = (a11 * b0 - a01 * b1) / det;
        let dy = (-a01 * b0 + a00 * b1) / det;
        let q = [mass[0] + dx, mass[1] + dy];
        if q[0] >= cell_lo[0] - margin
            && q[0] <= cell_hi[0] + margin
            && q[1] >= cell_lo[1] - margin
            && q[1] <= cell_hi[1] + margin
        {
            let f_q = eval(q);
            if (f_q - level).abs() <= 5e-4 {
                return (q, true);
            }
            let clamped = [
                q[0].clamp(cell_lo[0], cell_hi[0]),
                q[1].clamp(cell_lo[1], cell_hi[1]),
            ];
            return (project(clamped), false);
        }
    }

    (project(mass), false)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn solve_dual_vertex(
    tape: &Tape,
    ctx: &Ctx,
    off: V3,
    z_model: f64,
    level: f64,
    cell_lo: [f64; 2],
    cell_hi: [f64; 2],
    h: f64,
    hs: &[HermiteCrossing],
) -> ([f64; 2], bool) {
    let mut avg_n = [0.0, 0.0];
    for c in hs {
        avg_n[0] += c.normal[0];
        avg_n[1] += c.normal[1];
    }
    let avg_len = avg_n[0].hypot(avg_n[1]);
    let fallback_n = if avg_len > 1e-9 {
        [avg_n[0] / avg_len, avg_n[1] / avg_len]
    } else {
        [1.0, 0.0]
    };
    let eval = |q: [f64; 2]| eval_point(tape, ctx, [q[0] - off[0], q[1] - off[1], z_model]);
    solve_qef_dual_vertex(hs, cell_lo, cell_hi, h, level, &eval, |start| {
        newton_project_2d(
            tape, ctx, off, z_model, level, start, fallback_n, cell_lo, cell_hi,
        )
    })
}

fn newton_project_2d(
    tape: &Tape,
    ctx: &Ctx,
    off: V3,
    z_model: f64,
    level: f64,
    start: [f64; 2],
    fallback_n: [f64; 2],
    cell_lo: [f64; 2],
    cell_hi: [f64; 2],
) -> [f64; 2] {
    let mut q = start;
    let h = cell_hi[0] - cell_lo[0];
    for _ in 0..6 {
        let pm = [q[0] - off[0], q[1] - off[1], z_model];
        let g = eval_grads(tape, ctx, &[pm])[0];
        let err = g[0] - level;
        let g_xy = g[1].hypot(g[2]);
        if err.abs() < 1e-8 {
            if g_xy < 1e-6 {
                let probe = [q[0] + 1e-5 * fallback_n[0], q[1] + 1e-5 * fallback_n[1]];
                let fp =
                    eval_point(tape, ctx, [probe[0] - off[0], probe[1] - off[1], z_model]) - level;
                if fp <= 0.0 {
                    let mut lo = 0.0;
                    let mut hi = h;
                    let mut found_air = false;
                    let mut s = 0.1 * h;
                    while s <= h * 1.5 {
                        let cand = [
                            (q[0] + s * fallback_n[0]).clamp(cell_lo[0], cell_hi[0]),
                            (q[1] + s * fallback_n[1]).clamp(cell_lo[1], cell_hi[1]),
                        ];
                        let fc =
                            eval_point(tape, ctx, [cand[0] - off[0], cand[1] - off[1], z_model])
                                - level;
                        if fc > 0.0 {
                            hi = s;
                            found_air = true;
                            break;
                        }
                        lo = s;
                        s *= 2.0;
                    }
                    if found_air {
                        for _ in 0..24 {
                            let mid = 0.5 * (lo + hi);
                            let cand = [
                                (q[0] + mid * fallback_n[0]).clamp(cell_lo[0], cell_hi[0]),
                                (q[1] + mid * fallback_n[1]).clamp(cell_lo[1], cell_hi[1]),
                            ];
                            let fc = eval_point(
                                tape,
                                ctx,
                                [cand[0] - off[0], cand[1] - off[1], z_model],
                            ) - level;
                            if fc <= 0.0 {
                                lo = mid;
                            } else {
                                hi = mid;
                            }
                        }
                        let t = 0.5 * (lo + hi);
                        q = [
                            (q[0] + t * fallback_n[0]).clamp(cell_lo[0], cell_hi[0]),
                            (q[1] + t * fallback_n[1]).clamp(cell_lo[1], cell_hi[1]),
                        ];
                    }
                }
            }
            break;
        }
        let mut gx = g[1];
        let mut gy = g[2];
        let mut g2 = gx * gx + gy * gy;
        if !gx.is_finite() || !gy.is_finite() || g2 < 1e-10 {
            let n = unit_grad_2d(tape, ctx, off, z_model, q, [gx, gy]);
            gx = n[0];
            gy = n[1];
            g2 = gx * gx + gy * gy;
        }
        if g2 < 1e-12 {
            break;
        }
        let step = (err / g2).clamp(-h, h);
        let next = [
            (q[0] - step * gx).clamp(cell_lo[0], cell_hi[0]),
            (q[1] - step * gy).clamp(cell_lo[1], cell_hi[1]),
        ];
        let f_next = eval_point(tape, ctx, [next[0] - off[0], next[1] - off[1], z_model]);
        if (f_next - level).abs() < err.abs() {
            q = next;
        } else {
            let half = [
                (q[0] - 0.5 * step * gx).clamp(cell_lo[0], cell_hi[0]),
                (q[1] - 0.5 * step * gy).clamp(cell_lo[1], cell_hi[1]),
            ];
            let f_half = eval_point(tape, ctx, [half[0] - off[0], half[1] - off[1], z_model]);
            if (f_half - level).abs() < err.abs() {
                q = half;
            } else {
                break;
            }
        }
    }
    q
}

#[cfg(test)]
mod tests {
    use super::*;
    use ink_core::graph::Graph;

    #[test]
    fn inherited_tile_keeps_the_surface_just_across_its_parent_edge() {
        // The first face wins throughout [0, 64], the second at x = 65.
        // Distant faces make the parent worth narrowing, leaving a small tape.
        let mut g = Graph::new();
        let x = g.var(ink_core::graph::Var::X);
        let a = g.constant(63.);
        let b = g.constant(66.);
        let left = g.sub(x, a);
        let right = g.sub(b, x);
        let mut root = g.min(left, right);
        for i in 100..120 {
            let c = g.constant(i as f64);
            let far = g.sub(c, x);
            root = g.min(root, far);
        }
        let tape = Arc::new(Tape::new(&g, root));
        let ctx = Ctx::new(0., vec![]);
        let mut tiles = HashMap::new();
        quad_discover(
            &tape, tape.len(), &ctx, [0.; 2], [0.; 3], 0., 0., 1., 0, 0, 64,
            &mut Vec::new(), &mut tiles, &mut Vec::new(),
        );
        let tile = &tiles[&(1, 0)];
        assert!(tile.len() < tape.len());
        for x in [62., 63., 64., 65., 66.] {
            let p = [x, 16., 0.];
            assert_eq!(eval_point(tile, &ctx, p), eval_point(&tape, &ctx, p));
        }
    }

    #[test]
    fn late_plateau_detection_converges_within_1e8_mm() {
        // f(x) = min(x - 0.01, max(0, x - 0.09)) has f(0) = -0.01, f(0.1) = +0.01,
        // and a flat zero plateau on [0.01, 0.09], so the true {f <= 0} boundary is x = 0.09.
        let mut g = Graph::new();
        let x = g.var(ink_core::graph::Var::X);
        let c01 = g.constant(0.01);
        let c09 = g.constant(0.09);
        let zero = g.constant(0.0);
        let left = g.sub(x, c01);
        let right = g.sub(x, c09);
        let clamped = g.max(zero, right);
        let root = g.min(left, clamped);
        let tape = Tape::new(&g, root);
        let ctx = Ctx::new(0.0, vec![]);
        let p = solve_edge_crossing(
            &tape,
            &ctx,
            [0.0; 3],
            0.0,
            0.0,
            [0.0, 0.0],
            -0.01,
            [0.1, 0.0],
            0.01,
        );
        assert!(
            (p[0] - 0.09).abs() < 1e-8,
            "expected boundary at x=0.09 within 1e-8 mm, got {:.12}",
            p[0]
        );

        // Secant lands just inside the start of a zero plateau (`min(0.2*(x-0.0499995), max(0, x-0.09))`),
        // where a step toward `a` exits the plateau: must still converge to the solid/air boundary x = 0.09.
        let mut g2 = Graph::new();
        let x2 = g2.var(ink_core::graph::Var::X);
        let k02 = g2.constant(0.2);
        let c_start = g2.constant(0.0499995);
        let c_end = g2.constant(0.09);
        let z2 = g2.constant(0.0);
        let d_left = g2.sub(x2, c_start);
        let left2 = g2.mul(k02, d_left);
        let right2 = g2.sub(x2, c_end);
        let clamped2 = g2.max(z2, right2);
        let root2 = g2.min(left2, clamped2);
        let tape2 = Tape::new(&g2, root2);
        let va2 = eval_point(&tape2, &ctx, [0.0, 0.0, 0.0]);
        let vb2 = eval_point(&tape2, &ctx, [0.1, 0.0, 0.0]);
        let p2 = solve_edge_crossing(
            &tape2,
            &ctx,
            [0.0; 3],
            0.0,
            0.0,
            [0.0, 0.0],
            va2,
            [0.1, 0.0],
            vb2,
        );
        assert!(
            (p2[0] - 0.09).abs() < 1e-8,
            "expected boundary at x=0.09 when secant lands at plateau start, got {:.12}",
            p2[0]
        );
    }

    /// Sliced 13 nm under a flat face, the field is flat at -1.3e-5 from inside the part right up
    /// to its wall. Aimed steps crawl over it and stopped 3 um short of a wall near the far end,
    /// where the gradient is the face's, not the wall's. A gimbal's cable arm was refused for a
    /// corner 0.021 mm off.
    #[test]
    fn crossing_just_under_a_flat_face_reaches_the_wall() {
        // Rounding on a rotated part can give a level face a small slope.
        for slope in [0.0, 1e-12] {
            let mut g = Graph::new();
            let x = g.var(ink_core::graph::Var::X);
            let wall_x = g.constant(0.3999);
            let (lean, depth) = (g.constant(slope), g.constant(-1.3e-5));
            let leaning = g.mul(x, lean);
            let face = g.add(leaning, depth);
            let wall = g.sub(x, wall_x);
            let root = g.max(wall, face);
            let tape = Tape::new(&g, root);
            let ctx = Ctx::new(0.0, vec![]);
            let (pa, pb) = ([0.0, 0.0], [0.4, 0.0]);
            let one = solve_edge_crossing(&tape, &ctx, [0.0; 3], 0.0, 0.0, pa, -1.3e-5, pb, 1e-4);
            let edges = [(pa, -1.3e-5, pb, 1e-4)];
            let batch = solve_edge_crossings_batch(&tape, &ctx, [0.0; 3], 0.0, 0.0, &edges)[0];
            assert!((one[0] - 0.3999).abs() < 1e-8, "{one:?}");
            assert!((batch[0] - 0.3999).abs() < 1e-8, "{batch:?}");
        }
    }
}
