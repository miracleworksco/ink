//! A tape of several (`Tape::many`) reads each of them bit for bit as its own tape does, whole or narrowed to a
//! box, and holds what they share once.

use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval, eval_points, eval_points_many, eval_points_many_par, eval_times_many};
use ink_core::graph::{BinOp, Graph, NodeId, UnOp, Var};
use ink_core::interval::I;
use ink_core::tape::{BOTH, Tape};
use std::sync::Arc;

/// Channels of a paint over lettering wrapped round z: a ring of discs in (angle, z), read through atan2 (a jump)
/// and floor (another), choosing each channel's two values by the lettering's sign; one channel undefined for
/// x < 0 and one constant.
fn paint() -> (Graph, Vec<NodeId>) {
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let a = g.bin(BinOp::Atan2, y, x);
    let r = g.constant(10.0);
    let u = g.mul(a, r);
    let mut letters = None;
    for k in 0..24 {
        let (cu, cz, rad) = (g.constant(-30.0 + 2.6 * k as f64), g.constant(0.4 * (k % 5) as f64), g.constant(0.7 + 0.05 * (k % 3) as f64));
        let du = g.sub(u, cu);
        let dz = g.sub(z, cz);
        let (du2, dz2) = (g.un(UnOp::Square, du), g.un(UnOp::Square, dz));
        let d2 = g.add(du2, dz2);
        let d = g.un(UnOp::Sqrt, d2);
        let disc = g.sub(d, rad);
        let ring = g.un(UnOp::Abs, disc);
        let w = g.constant(0.15);
        let stroke = g.sub(ring, w);
        letters = Some(letters.map_or(stroke, |m| g.min(m, stroke)));
    }
    let letters = letters.unwrap();
    let pick = |g: &mut Graph, inside: f64, outside: f64| {
        let (i, o) = (g.constant(inside), g.constant(outside));
        g.select(letters, i, o)
    };
    let red = pick(&mut g, 0.9, 0.1);
    let green = pick(&mut g, 0.8, 0.2);
    let half = g.constant(0.5);
    let fz = g.mul(z, half);
    let band = g.un(UnOp::Floor, fz);
    let blue = g.add(green, band);
    let k = g.constant(0.25);
    let soft = g.mul(letters, k);
    let lo = g.constant(0.0);
    let one = g.constant(1.0);
    let metallic = g.max(soft, lo);
    let metallic = g.min(metallic, one);
    let ln = g.un(UnOp::Ln, x);
    let roughness = g.select(letters, ln, half);
    let clear = g.constant(0.3);
    (g, vec![red, green, blue, metallic, roughness, clear, red])
}

/// A grid over lo..hi.
fn points(lo: V3, hi: V3, n: usize) -> Vec<V3> {
    let mut out = Vec::new();
    for i in 0..n {
        for j in 0..n {
            for k in 0..n {
                let s = [i, j, k].map(|q| q as f64 / (n - 1) as f64);
                out.push(std::array::from_fn(|a| lo[a] + s[a] * (hi[a] - lo[a])));
            }
        }
    }
    out
}

/// On the atan2 cut, at the origin, and where ln is undefined.
const ODD: [V3; 4] = [[-3.0, 0.0, 0.5], [-3.0, -0.0, 0.5], [0.0, 0.0, 0.0], [-2.0, 0.0, 1.0]];

fn singles(g: &Graph, roots: &[NodeId]) -> Vec<Tape> {
    roots.iter().map(|&r| Tape::new(g, r)).collect()
}

fn each(tapes: &[Tape], ctx: &Ctx, pts: &[V3]) -> Vec<u64> {
    let vals: Vec<Vec<f64>> = tapes
        .iter()
        .map(|t| {
            let mut v = Vec::new();
            eval_points(t, ctx, pts, &mut v);
            v
        })
        .collect();
    (0..pts.len()).flat_map(|p| vals.iter().map(move |v| v[p].to_bits())).collect()
}

fn bits(v: &[f64]) -> Vec<u64> {
    v.iter().map(|v| v.to_bits()).collect()
}

#[test]
fn a_tape_of_several_reads_each_as_its_own_tape_does() {
    let (g, roots) = paint();
    let tapes = singles(&g, &roots);
    let many = Tape::many(&tapes.iter().collect::<Vec<_>>());
    let ctx = Ctx::new(0.0, vec![]);
    let pts = [points([-12.0, -12.0, -2.0], [12.0, 12.0, 2.0], 9), ODD.to_vec()].concat();
    assert_eq!(many.outputs().len(), roots.len());
    let mut v = Vec::new();
    eval_points_many(&many, &ctx, &pts, &mut v);
    let want = each(&tapes, &ctx, &pts);
    assert_eq!(bits(&v), want, "whole");
    for n in [1, 5, 8, 9, 64, 65] {
        eval_points_many(&many, &ctx, &pts[..n], &mut v);
        assert_eq!(bits(&v), want[..n * roots.len()], "{n} points");
    }
    let wide: Vec<V3> = points([-12.0, -12.0, -2.0], [12.0, 12.0, 2.0], 31);
    assert_eq!(bits(&eval_points_many_par(&many, &ctx, &wide)), each(&tapes, &ctx, &wide), "across threads");
}

#[test]
fn what_several_tapes_share_is_held_once() {
    let (g, roots) = paint();
    let tapes = singles(&g, &roots);
    let many = Tape::many(&tapes.iter().collect::<Vec<_>>());
    let (sum, most) = (tapes.iter().map(Tape::len).sum::<usize>(), tapes.iter().map(Tape::len).max().unwrap());
    assert!(most > 200 && sum > 5 * most, "{sum} {most}");
    // The lettering once, each channel's own few, and the root's sums.
    assert!(many.len() < most + 20 + roots.len(), "{} of {sum} ({most} the longest)", many.len());
    let one = Tape::many(&[&tapes[0]]);
    assert!(one.len() == tapes[0].len() && one.outputs() == vec![tapes[0].out_slot()]);
}

#[test]
fn a_tape_of_several_narrowed_to_a_box_reads_each_as_its_own_tape_does_there() {
    let (g, roots) = paint();
    let tapes = singles(&g, &roots);
    let many = Arc::new(Tape::many(&tapes.iter().collect::<Vec<_>>()));
    let ctx = Ctx::new(0.0, vec![]);
    let mut narrower = 0;
    for (lo, hi) in [
        ([9.0, -1.0, -0.5], [10.5, 1.0, 0.5]),
        ([-10.5, -0.5, 0.2], [-9.0, 0.5, 0.6]),
        ([-0.5, 9.5, -2.0], [0.5, 10.5, 2.0]),
        ([6.0, 6.0, 0.0], [8.0, 8.0, 1.6]),
        ([-12.0, -12.0, -2.0], [12.0, 12.0, 2.0]),
        ([7.1, -7.3, 0.05], [7.15, -7.25, 0.1]),
    ] {
        let b: [I; 3] = std::array::from_fn(|a| I::new(lo[a], hi[a]));
        let mut ch = vec![BOTH; many.len()];
        eval_interval(&many, &ctx, b, Some(&mut ch));
        let sub = many.narrowed(&ch);
        narrower += (sub.len() < many.len()) as usize;
        assert_eq!(sub.outputs().len(), roots.len());
        let pts = points(lo, hi, 7);
        let mut v = Vec::new();
        eval_points_many(&sub, &ctx, &pts, &mut v);
        assert_eq!(bits(&v), each(&tapes, &ctx, &pts), "narrowed to {lo:?}..{hi:?}");
        let each_narrowed: Vec<Tape> = tapes
            .iter()
            .map(|t| {
                let t = Arc::new(t.clone());
                let mut ch = vec![BOTH; t.len()];
                eval_interval(&t, &ctx, b, Some(&mut ch));
                (*t.narrowed(&ch)).clone()
            })
            .collect();
        assert_eq!(bits(&v), each(&each_narrowed, &ctx, &pts), "each narrowed alone to {lo:?}..{hi:?}");
    }
    assert!(narrower >= 4, "boxes near and away from the lettering narrow it: {narrower}");
}

#[test]
fn simplify_keeps_outputs_live_when_synthetic_root_is_replaced_with_const() {
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let y = g.var(Var::Y);
    let tx = Tape::new(&g, x);
    let ty = Tape::new(&g, y);
    let merged = Tape::many(&[&tx, &ty]);
    let replaced = merged.with_consts(&[(merged.len() - 1, 0.0)]);
    let simplified = replaced.simplify(&vec![BOTH; replaced.len()]);
    let ctx = Ctx::new(0.0, vec![]);
    let pts = [[2.0, 3.0, 4.0], [-1.5, 5.25, 0.0]];
    let mut out = Vec::new();
    eval_points_many(&simplified, &ctx, &pts, &mut out);
    assert_eq!(out, vec![2.0, 3.0, -1.5, 5.25]);
}

#[test]
fn dedup_does_not_coalesce_nan_constants_into_apart_pruning() {
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let y = g.var(Var::Y);
    let z = g.var(Var::Z);
    let q = g.constant(0.25);
    let yp = g.add(y, q);
    let m = g.min(x, yp);
    let t_m = Tape::new(&g, m).with_consts(&[(0, f64::NAN), (1, f64::NAN)]);
    let t_z = Tape::new(&g, z);
    let merged = Arc::new(Tape::many(&[&t_m, &t_z]));
    let ctx = Ctx::new(0.0, vec![]);
    let b = [I::new(0.0, 1.0), I::new(0.0, 1.0), I::new(0.0, 1.0)];
    let mut ch = vec![BOTH; merged.len()];
    eval_interval(&merged, &ctx, b, Some(&mut ch));
    let sub = merged.narrowed(&ch);
    let pts = [[0.5, 0.5, 0.75]];
    let mut got = Vec::new();
    eval_points_many(&sub, &ctx, &pts, &mut got);
    let want = each(&[t_m, t_z], &ctx, &pts);
    assert_eq!(bits(&got), want);
}

#[test]
fn many_flattens_already_merged_tapes() {
    let mut g = Graph::new();
    let a = g.constant(0.25);
    let b = g.constant(0.5);
    let c = g.constant(0.125);
    let ta = Tape::new(&g, a);
    let tb = Tape::new(&g, b);
    let tc = Tape::new(&g, c);
    let ab = Tape::many(&[&ta, &tb]);
    let abc = Tape::many(&[&ab, &tc]);
    assert_eq!(abc.outputs().len(), 3);
    let ctx = Ctx::new(0.0, vec![]);
    let mut out = Vec::new();
    eval_points_many(&abc, &ctx, &[[0.0, 0.0, 0.0]], &mut out);
    assert_eq!(out, vec![0.25, 0.5, 0.125]);
}

#[test]
fn narrowing_does_not_apply_apart_to_nonfinite_nan_branch() {
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let y = g.var(Var::Y);
    let z = g.var(Var::Z);
    let t = g.var(Var::T);
    let nt = g.neg(t);
    let sel = g.select(x, t, y);
    let nsel = g.neg(sel);
    let q = g.constant(0.25);
    let rhs = g.add(nsel, q);
    let m = g.min(nt, rhs);
    // Pad the second channel with 16 spatial min ops (`order.is_none()` via distinct slopes)
    // so the merged tape is jump-free and affine-eligible (len >= 32, spatial_minmax >= 12),
    // exercising affine.rs's `apart` guard.
    let mut env = z;
    for k in 1..=16 {
        let c = g.constant(1.0 + k as f64 * 0.01);
        let scaled = g.mul(z, c);
        env = g.min(env, scaled);
    }
    let t_m = Arc::new(Tape::new(&g, m));
    let t_z = Tape::new(&g, env);
    let ctx = Ctx::new(f64::NAN, vec![]);
    let b = [I::new(-2.0, -1.0), I::new(0.0, 1.0), I::new(0.0, 1.0)];
    let mut ch = vec![BOTH; t_m.len()];
    eval_interval(&t_m, &ctx, b, Some(&mut ch));
    let sub_m = t_m.narrowed(&ch);
    let merged = Arc::new(Tape::many(&[&sub_m, &t_z]));
    assert!(merged.len() >= 32, "merged tape must reach affine eligibility threshold: len={}", merged.len());
    let mut ch2 = vec![BOTH; merged.len()];
    eval_interval(&merged, &ctx, b, Some(&mut ch2));
    let narrowed = merged.narrowed(&ch2);
    let pts = [[-1.5, 0.5, 0.75]];
    let mut got = Vec::new();
    eval_points_many(&narrowed, &ctx, &pts, &mut got);
    let want = each(&[(*t_m).clone(), t_z.clone()], &ctx, &pts);
    assert_eq!(bits(&got), want, "interval narrowing must not turn 0.0 into NaN via apart");

    // Same check on a point box (takes the plain interval path in range.rs rather than affine).
    let b_pt = [I::point(-1.5), I::point(0.5), I::point(0.75)];
    let mut ch_pt = vec![BOTH; merged.len()];
    eval_interval(&merged, &ctx, b_pt, Some(&mut ch_pt));
    let narrowed_pt = merged.narrowed(&ch_pt);
    let mut got_pt = Vec::new();
    eval_points_many(&narrowed_pt, &ctx, &pts, &mut got_pt);
    assert_eq!(bits(&got_pt), want, "plain interval narrowing must not turn 0.0 into NaN via apart");
}

#[test]
fn eval_times_many_matches_scalar_per_moment() {
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let x = g.var(Var::X);
    let p = g.var(Var::Param(0));
    let two = g.constant(2.0);
    let t2 = g.mul(t, two);
    let ang = g.add(t2, p);
    let c = g.un(ink_core::graph::UnOp::Cos, ang);
    let s = g.un(ink_core::graph::UnOp::Sin, ang);
    let r0 = g.add(c, x);
    let ct = g.mul(c, t);
    let r1 = g.sub(s, ct);
    let r2 = g.select(s, r0, r1);
    let tapes = [Tape::new(&g, r0), Tape::new(&g, r1), Tape::new(&g, r2)];
    let refs: Vec<&Tape> = tapes.iter().collect();
    let many = Tape::many(&refs);
    let ctx0 = Ctx::new(0.0, vec![0.37]);
    let pt = [0.25, -0.5, 1.0];
    let ts: Vec<f64> = (0..137).map(|i| -2.5 + i as f64 * 0.043).collect();
    for &n in &[1usize, 5, 8, 16, 32, 64, 137] {
        let mut got = Vec::new();
        eval_times_many(&many, &ctx0, pt, &ts[..n], &mut got);
        let mut want = Vec::new();
        let mut row = Vec::new();
        for &tm in &ts[..n] {
            let mut ctx = ctx0.clone();
            ctx.t = tm;
            eval_points_many(&many, &ctx, &[pt], &mut row);
            want.extend_from_slice(&row);
        }
        assert_eq!(bits(&got), bits(&want), "eval_times_many mismatch for n={n}");
    }
}
