//! Mean-value bounds on swept cells, including support bounds for revolved cones.

use super::{SdfAccel, radius_at_upper};
use crate::sdf::SdfField;
use crate::toolhead::body::{Body, Prim};
use crate::toolhead::sweep::{SURFACE_BAND_MM, TipPlane};
use ink_core::eval::{eval_interval, eval_interval_grad};
use ink_core::interval::{I, add_o, add_up, div_o, mag, mul_o, mul_up, sub_o};
use ink_core::tape::Tape;

impl SdfAccel {
    /// First-order Mean Value Theorem (Clarke subdifferential) interval lower bound for a swept
    /// body cell `[lo, hi]` over `[t0, t1]` along `from + t * d`.
    ///
    /// Returns `(design_lb, combined_with_tip_band_lb)`:
    /// - `design_lb <= inf_{t in [t0, t1], q in body ∩ [lo, hi]} sdf(p(t) + q)`.
    /// - `combined_with_tip_band_lb <= inf_{t, q} max(sdf(p(t) + q), sf(t, q))` when `plane` is
    ///   `Some(TipPlane::Riding(n))`, cancelling the opposing gradients of `sdf` and `-n · q` so
    ///   the entire wetted tip certifies in a single evaluation on sloped surfaces; otherwise
    ///   equals `design_lb`.
    ///
    /// Every arithmetic step uses outward-rounded IEEE-754 interval operations (`add_o`, `sub_o`,
    /// `mul_o`, `div_o`, `add_up`, `mul_up`, `next_up`/`next_down`) and returns `None` if any
    /// partial derivative interval is non-finite (e.g., across a discontinuity).
    #[allow(clippy::too_many_arguments)]
    pub(in crate::toolhead) fn mvt_cell_bounds(
        &self,
        sdf: &SdfField,
        body: &Body,
        lo: [f64; 3],
        hi: [f64; 3],
        lo_bed: [f64; 3],
        hi_bed: [f64; 3],
        from: [f64; 3],
        d: [f64; 3],
        t0: f64,
        t1: f64,
        plane: Option<TipPlane>,
    ) -> Option<(f64, f64)> {
        if body.follows != [true, true, true] {
            return None;
        }
        let off = sdf.bed_offset();
        // Outward-rounded model-space box covering every exact `to_model(p)` for `p in [lo_bed, hi_bed]`
        // (including up to several ULPs of rounding in `lo_bed`/`hi_bed` itself).
        let mut mlo = [0.0f64; 3];
        let mut mhi = [0.0f64; 3];
        let mut scale_axis = [0.0f64; 3];
        for a in 0..3 {
            let scale = lo_bed[a].abs().max(hi_bed[a].abs()).max(from[a].abs())
                + d[a].abs()
                + off[a].abs()
                + 1.0;
            scale_axis[a] = scale;
            let pad = mul_up(8.0 * f64::EPSILON, scale);
            mlo[a] = sub_o(I::point(lo_bed[a] - off[a]), I::point(pad)).lo;
            mhi[a] = add_o(I::point(hi_bed[a] - off[a]), I::point(pad)).hi;
        }
        let b_model = [
            I::new(mlo[0], mhi[0]),
            I::new(mlo[1], mhi[1]),
            I::new(mlo[2], mhi[2]),
        ];
        // Verify that the widened model box still lies inside any focused tile before using it.
        let tape: &Tape = self
            .tiles
            .as_ref()
            .and_then(|t| {
                let lo_w = [
                    sub_o(
                        I::point(lo_bed[0]),
                        I::point(mul_up(8.0 * f64::EPSILON, scale_axis[0])),
                    )
                    .lo,
                    sub_o(
                        I::point(lo_bed[1]),
                        I::point(mul_up(8.0 * f64::EPSILON, scale_axis[1])),
                    )
                    .lo,
                    sub_o(
                        I::point(lo_bed[2]),
                        I::point(mul_up(8.0 * f64::EPSILON, scale_axis[2])),
                    )
                    .lo,
                ];
                let hi_w = [
                    add_o(
                        I::point(hi_bed[0]),
                        I::point(mul_up(8.0 * f64::EPSILON, scale_axis[0])),
                    )
                    .hi,
                    add_o(
                        I::point(hi_bed[1]),
                        I::point(mul_up(8.0 * f64::EPSILON, scale_axis[1])),
                    )
                    .hi,
                    add_o(
                        I::point(hi_bed[2]),
                        I::point(mul_up(8.0 * f64::EPSILON, scale_axis[2])),
                    )
                    .hi,
                ];
                t.tile_for_box(lo_w, hi_w)
            })
            .map_or(sdf.tape().as_ref(), |t| t.as_ref());
        let ctx = sdf.ctx();
        let g = eval_interval_grad(tape, ctx, b_model);
        let gd = g.d;
        if !gd.iter().all(|iv| iv.is_finite()) {
            return None;
        }

        let tm = 0.5 * (t0 + t1);
        let ht = ((t1 - tm).max(tm - t0)).next_up();
        // Sweep term along segment: `min_{t in [t0, t1]} (t - tm) * (g · d) >= -ht * mag(G · d)`.
        let dot_d = add_o(
            add_o(mul_o(gd[0], I::point(d[0])), mul_o(gd[1], I::point(d[1]))),
            mul_o(gd[2], I::point(d[2])),
        );
        let sweep_slack = mul_up(ht, mag(dot_d));
        if !sweep_slack.is_finite() {
            return None;
        }

        // Conservative bound on floating-point displacement error between bed and model frames.
        let mut ulp_err = 0.0f64;
        for a in 0..3 {
            let err_a = mul_up(16.0 * f64::EPSILON, scale_axis[a]);
            ulp_err = add_up(ulp_err, mul_up(mag(gd[a]), err_a));
        }
        let base_slack = add_up(sweep_slack, ulp_err);

        let eval_anchor = |q: [f64; 3]| {
            let p =
                std::array::from_fn(|a| (from[a] + tm * d[a] + q[a]).clamp(lo_bed[a], hi_bed[a]));
            let m = sdf.to_model(p);
            eval_interval(tape, ctx, m.map(I::point), None)
        };

        // Exact outward-rounded minimum of `grad · (u - [cx, cy, za])` over the revolved
        // frustum slice `z in [za, zb]`, radius bounded above by `ra_up` at `za` and `rb_up` at `zb`.
        let cone_min_dot = |grad: [I; 3], za: f64, zb: f64, ra_up: f64, rb_up: f64| -> f64 {
            let gx = mag(grad[0]);
            let gy = mag(grad[1]);
            let gxy = add_up(mul_up(gx, gx), mul_up(gy, gy)).sqrt().next_up();
            let at_a = -mul_up(ra_up, gxy);
            let dz_lo = sub_o(I::point(zb), I::point(za)).lo.max(0.0);
            let dz_hi = sub_o(I::point(zb), I::point(za)).hi.max(0.0);
            let z_term = mul_o(grad[2], I::new(dz_lo, dz_hi)).lo;
            let at_b = sub_o(I::point(z_term), I::point(mul_up(rb_up, gxy))).lo;
            at_a.min(at_b)
        };

        // Case 1: unrotated revolved cone/cylinder whose axis `(cx, cy)` lies inside `[lo, hi]`.
        if body.rot.is_none()
            && let Prim::Round {
                cx,
                cy,
                z0,
                z1,
                r0,
                r1,
            } = body.prim
            && cx >= lo[0]
            && cx <= hi[0]
            && cy >= lo[1]
            && cy <= hi[1]
        {
            let za = lo[2].max(z0);
            let zb = hi[2].min(z1);
            if za > zb {
                return Some((f64::INFINITY, f64::INFINITY));
            }
            let ra_up = radius_at_upper(z0, z1, r0, r1, za);
            let rb_up = radius_at_upper(z0, z1, r0, r1, zb);
            let q0 = body.in_nozzle([cx, cy, za]);
            let f0 = eval_anchor(q0);
            if !f0.lo.is_finite() {
                return None;
            }
            let c0 = sub_o(I::point(f0.lo), I::point(base_slack)).lo;
            let mut design_lb = add_o(
                I::point(c0),
                I::point(cone_min_dot(gd, za, zb, ra_up, rb_up)),
            )
            .lo;

            // Rim-anchored second-order-tight cone bound (for rigid cones on sloped surfaces):
            // Anchor MVT at the uphill rim `q_rim = (cx - r0' * ux, cy - r0' * uy, za)` along the
            // midpoint XY gradient direction `u = (ux, uy)`. Writing `p = g · u` and `w = g · u_perp`,
            // Lagrange's identity `p^2 + w^2 = s * ||g_xy||^2` gives
            //   `r0' * p - r * ||g_xy|| >= (r0' - r/sqrt(s)) * p - (r/sqrt(s)) * w^2 / (2 * p_lo)`
            // whenever `p_lo > 0`. Magnitude variation of `||g_xy||` cancels at the bottom rim,
            // leaving only a tiny O(w^2 / p) curvature term (~0.3 um on a 60 mm dome).
            if plane.is_none() && ra_up > 1e-9 {
                let gmx = gd[0].mid();
                let gmy = gd[1].mid();
                let gm_xy = gmx.hypot(gmy);
                if gm_xy > 1e-4 {
                    let ux = gmx / gm_xy;
                    let uy = gmy / gm_xy;
                    let s_iv = add_o(
                        mul_o(I::point(ux), I::point(ux)),
                        mul_o(I::point(uy), I::point(uy)),
                    );
                    let sqrt_s_lo = s_iv.lo.max(0.0).sqrt().next_down();
                    let sqrt_s_hi = s_iv.hi.max(0.0).sqrt().next_up();
                    if sqrt_s_lo > 0.5 && sqrt_s_hi.is_finite() {
                        let p_iv = add_o(mul_o(gd[0], I::point(ux)), mul_o(gd[1], I::point(uy)));
                        let w_iv = sub_o(mul_o(gd[1], I::point(ux)), mul_o(gd[0], I::point(uy)));
                        if p_iv.lo > 1e-4 && p_iv.hi.is_finite() && w_iv.is_finite() {
                            let r0_prime = (ra_up / sqrt_s_hi).next_down().max(0.0);
                            let q_rim_u = [cx - r0_prime * ux, cy - r0_prime * uy, za];
                            if q_rim_u[0] >= lo[0]
                                && q_rim_u[0] <= hi[0]
                                && q_rim_u[1] >= lo[1]
                                && q_rim_u[1] <= hi[1]
                            {
                                let q_rim = body.in_nozzle(q_rim_u);
                                let fr = eval_anchor(q_rim);
                                if fr.lo.is_finite() {
                                    let inv_s = div_o(I::point(1.0), I::point(sqrt_s_lo)).hi;
                                    let ra_over_s = mul_up(ra_up, inv_s);
                                    let rb_over_s = mul_up(rb_up, inv_s);
                                    let w_max = mag(w_iv);
                                    let quad_num = mul_up(w_max, w_max);
                                    let quad_den = mul_o(I::point(2.0), I::point(p_iv.lo)).lo;
                                    if quad_den > 0.0 {
                                        let quad_err =
                                            div_o(I::point(quad_num), I::point(quad_den)).hi;
                                        let diff_a = sub_o(I::point(r0_prime), I::point(ra_over_s));
                                        let lin_a = mul_o(diff_a, p_iv).lo;
                                        let at_a = sub_o(
                                            I::point(lin_a),
                                            I::point(mul_up(ra_over_s, quad_err)),
                                        )
                                        .lo;
                                        let diff_b = sub_o(I::point(r0_prime), I::point(rb_over_s));
                                        let lin_b = mul_o(diff_b, p_iv).lo;
                                        let dz_lo = sub_o(I::point(zb), I::point(za)).lo.max(0.0);
                                        let dz_hi = sub_o(I::point(zb), I::point(za)).hi.max(0.0);
                                        let z_term = mul_o(gd[2], I::new(dz_lo, dz_hi)).lo;
                                        let at_b = sub_o(
                                            add_o(I::point(lin_b), I::point(z_term)),
                                            I::point(mul_up(rb_over_s, quad_err)),
                                        )
                                        .lo;
                                        let c_rim = sub_o(I::point(fr.lo), I::point(base_slack)).lo;
                                        let rim_lb =
                                            add_o(I::point(c_rim), I::point(at_a.min(at_b))).lo;
                                        if rim_lb.is_finite() {
                                            design_lb = design_lb.max(rim_lb);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Wetted tip with riding surface band: combine `f(p(t)+q) >= c0 + m_delta + alpha * u`
            // with `sf(q) = B - u` (where `u = n · (q - q0)`), giving exact global minimum
            // `(c0 + m_delta + alpha * B) / (1 + alpha)` for any `alpha > 0`.
            let mut combined_lb = design_lb;
            if let Some(TipPlane::Riding(n)) = plane {
                let alpha = gd[0].mid() * n[0] + gd[1].mid() * n[1] + gd[2].mid() * n[2];
                if alpha.is_finite() && alpha > 0.05 {
                    let delta = [
                        sub_o(gd[0], mul_o(I::point(alpha), I::point(n[0]))),
                        sub_o(gd[1], mul_o(I::point(alpha), I::point(n[1]))),
                        sub_o(gd[2], mul_o(I::point(alpha), I::point(n[2]))),
                    ];
                    let m_delta = cone_min_dot(delta, za, zb, ra_up, rb_up);
                    let a_val = add_o(I::point(c0), I::point(m_delta)).lo;
                    let cand = riding_band_bound(a_val, alpha, n, q0);
                    if cand.is_finite() {
                        combined_lb = combined_lb.max(cand);
                    }
                }
            }
            return Some((design_lb, combined_lb));
        }

        // Case 2: general box / oriented box / off-axis sub-cell centred MVT enclosure.
        let (c_noz, h_noz) = body.enclose(lo, hi);
        let f0 = eval_anchor(c_noz);
        if !f0.lo.is_finite() {
            return None;
        }
        let mut box_slack = base_slack;
        for a in 0..3 {
            box_slack = add_up(box_slack, mul_up(mag(gd[a]), h_noz[a].max(0.0).next_up()));
        }
        let design_lb = sub_o(I::point(f0.lo), I::point(box_slack)).lo;
        let mut combined_lb = design_lb;
        if let Some(TipPlane::Riding(n)) = plane {
            let alpha = gd[0].mid() * n[0] + gd[1].mid() * n[1] + gd[2].mid() * n[2];
            if alpha.is_finite() && alpha > 0.05 {
                let mut delta_slack = base_slack;
                for a in 0..3 {
                    let da = sub_o(gd[a], mul_o(I::point(alpha), I::point(n[a])));
                    delta_slack = add_up(delta_slack, mul_up(mag(da), h_noz[a].max(0.0).next_up()));
                }
                let a_val = sub_o(I::point(f0.lo), I::point(delta_slack)).lo;
                let cand = riding_band_bound(a_val, alpha, n, c_noz);
                if cand.is_finite() {
                    combined_lb = combined_lb.max(cand);
                }
            }
        }
        Some((design_lb, combined_lb))
    }
}

fn riding_band_bound(a: f64, alpha: f64, n: [f64; 3], q: [f64; 3]) -> f64 {
    let n_dot_q = add_o(
        add_o(
            mul_o(I::point(n[0]), I::point(q[0])),
            mul_o(I::point(n[1]), I::point(q[1])),
        ),
        mul_o(I::point(n[2]), I::point(q[2])),
    );
    let b_guard = mul_up(
        8.0 * f64::EPSILON,
        SURFACE_BAND_MM + q[0].abs() + q[1].abs() + q[2].abs() + 1.0,
    );
    let b = sub_o(sub_o(I::point(SURFACE_BAND_MM), n_dot_q), I::point(b_guard)).lo;
    let num = add_o(I::point(a), mul_o(I::point(alpha), I::point(b)));
    let den = add_o(I::point(1.0), I::point(alpha));
    div_o(num, den).lo
}
