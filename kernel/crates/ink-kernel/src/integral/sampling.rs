use super::clipping::uniform_sum_below;
use ink_core::V3;
use ink_core::eval::{Ctx, eval_grads_at_live_in, eval_points};
use ink_core::graph::BinOp;
use ink_core::interval::I;
use ink_core::tape::{Op, Tape};
use std::sync::Arc;

/// 2x2x2 Gauss points: exact for an integrand of degree 3.
pub(super) fn gauss_points(b: [I; 3]) -> [V3; 8] {
    let c = b.map(|x| x.mid());
    let g = 0.5 / 3f64.sqrt();
    std::array::from_fn(|k| std::array::from_fn(|a| c[a] + if (k >> a) & 1 == 1 { g } else { -g } * (b[a].hi - b[a].lo)))
}

pub(super) fn eval_integrand(g: Option<&Tape>, ctx: &Ctx, pts: &[V3], out: &mut Vec<f64>) {
    out.clear();
    match g {
        Some(t) => eval_points(t, ctx, pts, out),
        None => out.resize(pts.len(), 1.0),
    }
}

/// The centres of the box's eight half-size cells, x fastest.
#[inline]
pub(super) fn box_samples_2(bx: [I; 3]) -> [V3; 8] {
    std::array::from_fn(|i| std::array::from_fn(|j| bx[j].lo + (bx[j].hi - bx[j].lo) * 0.5 * ((i >> j & 1) as f64 + 0.5)))
}

/// The ten moments about `o` (1; x, y, z; xx, yy, zz; xy, yz, zx) of values `v` at `pts` weighted `w`, each square widened by its point's spread `var` where given.
pub(super) fn moment_sums(pts: &[V3], v: &[f64], w: &[f64], var: &[V3], o: V3) -> [f64; 10] {
    let mut s = [0.0f64; 10];
    for p in 0..pts.len() {
        let (a, b) = (v[p], w[p]);
        let (x, y, z) = (pts[p][0] - o[0], pts[p][1] - o[1], pts[p][2] - o[2]);
        // A square is never -0, so adding 0 leaves it as it was.
        let vr = var.get(p).copied().unwrap_or([0.0; 3]);
        s[0] += a * 1.0 * b;
        s[1] += a * x * b;
        s[2] += a * y * b;
        s[3] += a * z * b;
        s[4] += a * (x * x + vr[0]) * b;
        s[5] += a * (y * y + vr[1]) * b;
        s[6] += a * (z * z + vr[2]) * b;
        s[7] += a * (x * y) * b;
        s[8] += a * (y * z) * b;
        s[9] += a * (z * x) * b;
    }
    s
}

pub(super) fn box_shares_8(
    t: &Arc<Tape>,
    ctx: &Ctx,
    pts: &[V3; 8],
    sides: V3,
    wv: f64,
    picked: Option<(&[u8], &[bool])>,
    grads_buf: &mut Vec<[f64; 4]>,
) -> ([f64; 8], [V3; 8], [V3; 8]) {
    let (mut w, mut at, mut var) = ([0.0; 8], [[0.0; 3]; 8], [[0.0; 3]; 8]);
    let choices = picked.map(|(ch, _)| ch);
    let live = |roots: &[usize], buf: &mut Vec<[f64; 4]>| eval_grads_at_live_in(t, ctx, pts, roots, picked, buf);
    shares_flat(t, 8, sides, 3, choices, grads_buf, live, |p, (f, d, v)| {
        w[p] = f * wv;
        at[p] = [pts[p][0] + d[0], pts[p][1] + d[1], pts[p][2] + d[2]];
        var[p] = v;
    });
    (w, at, var)
}

pub(super) fn box_shares(
    t: &Arc<Tape>,
    ctx: &Ctx,
    pts: &[V3],
    sides: V3,
    wv: f64,
    picked: Option<(&[u8], &[bool])>,
    grads_buf: &mut Vec<[f64; 4]>,
) -> (Vec<f64>, Vec<V3>, Vec<V3>) {
    let (mut w, mut at, mut var) = (Vec::with_capacity(pts.len()), Vec::with_capacity(pts.len()), Vec::with_capacity(pts.len()));
    let choices = picked.map(|(ch, _)| ch);
    let live = |roots: &[usize], buf: &mut Vec<[f64; 4]>| eval_grads_at_live_in(t, ctx, pts, roots, picked, buf);
    shares_flat(t, pts.len(), sides, 3, choices, grads_buf, live, |p, (f, d, v)| {
        w.push(f * wv);
        at.push(std::array::from_fn(|k| pts[p][k] + d[k]));
        var.push(v);
    });
    (w, at, var)
}

#[derive(Clone, Copy)]
struct Branch {
    gradient: usize,
    children: Option<(usize, usize, bool)>,
}

fn collect_branches(t: &Tape, depth: u32, choices: Option<&[u8]>, branches: &mut [Branch; 15], len: &mut usize) -> usize {
    fn visit(t: &Tape, mut i: usize, depth: u32, choices: Option<&[u8]>, branches: &mut [Branch; 15], len: &mut usize) -> usize {
        if let Some(ch) = choices {
            i = t.picked(ch, i);
        }
        let gradient = i;
        while matches!(t.ssa[i].op, Op::Tag(_) | Op::Lipschitz) {
            i = t.ssa[i].a as usize;
            if let Some(ch) = choices {
                i = t.picked(ch, i);
            }
        }
        let ins = t.ssa[i];
        let children = match ins.op {
            Op::Bin(op @ (BinOp::Min | BinOp::Max | BinOp::Emax)) if depth > 0 => {
                Some((visit(t, ins.a as usize, depth - 1, choices, branches, len), visit(t, ins.b as usize, depth - 1, choices, branches, len), op != BinOp::Min))
            }
            _ => None,
        };
        let idx = *len;
        branches[idx] = Branch { gradient, children };
        *len = idx + 1;
        idx
    }
    debug_assert!(depth <= 3);
    visit(t, t.len() - 1, depth, choices, branches, len)
}

#[cfg(test)]
pub(super) fn shares_with(t: &Tape, pts: &[V3], s: V3, depth: u32, grads: impl FnOnce(&[usize]) -> Vec<Vec<[f64; 4]>>) -> Vec<Share> {
    let (mut flat, mut out) = (Vec::new(), Vec::with_capacity(pts.len()));
    let read = |roots: &[usize], buf: &mut Vec<[f64; 4]>| {
        buf.clear();
        for row in grads(roots) {
            buf.extend_from_slice(&row);
        }
    };
    shares_flat(t, pts.len(), s, depth, None, &mut flat, read, |_, v| out.push(v));
    out
}

/// A point's share of its cell, the centroid's offset and the spread.
type Share = (f64, V3, V3);

/// The shares of `n` points, each given to `out` in turn; `grads` fills `gradients` with a row of `n` for each root it is given.
fn shares_flat(
    t: &Tape,
    n: usize,
    s: V3,
    depth: u32,
    choices: Option<&[u8]>,
    gradients: &mut Vec<[f64; 4]>,
    grads: impl FnOnce(&[usize], &mut Vec<[f64; 4]>),
    mut out: impl FnMut(usize, Share),
) {
    let mut branches = [Branch { gradient: 0, children: None }; 15];
    let mut blen = 0usize;
    let root = collect_branches(t, depth, choices, &mut branches, &mut blen);
    let read = if branches[root].children.is_some() { root } else { root + 1 };
    let mut roots = [0usize; 15];
    for (dst, b) in roots[..read].iter_mut().zip(&branches[..read]) {
        *dst = b.gradient;
    }
    roots[..read].sort_unstable();
    let mut rlen = 0usize;
    for i in 0..read {
        if rlen == 0 || roots[i] != roots[rlen - 1] {
            roots[rlen] = roots[i];
            rlen += 1;
        }
    }
    grads(&roots[..rlen], gradients);
    for b in &mut branches[..read] {
        b.gradient = roots[..rlen].binary_search(&b.gradient).unwrap();
    }
    let mut values = [(0.0, [0.0; 3], [0.0; 3]); 15];
    for p in 0..n {
        for (idx, b) in branches[..blen].iter().enumerate() {
            values[idx] = match b.children {
                Some((a, b, intersection)) => combined(values[a], values[b], &gradients[branches[a].gradient * n + p], &gradients[branches[b].gradient * n + p], intersection),
                None => {
                    let g = &gradients[b.gradient * n + p];
                    let f = fraction(g, s);
                    let (c, v) = centroid(g, s, f);
                    (f, c, v)
                }
            };
        }
        out(p, values[root]);
    }
}

pub(super) fn centroid(f: &[f64; 4], s: V3, share: f64) -> (V3, V3) {
    let range: f64 = (0..3).map(|k| (f[k + 1] * s[k]).abs()).sum();
    if !(range > 0.0 && range.is_finite()) {
        return ([0.0; 3], s.map(|x| x * x / 12.0));
    }
    let part = |k: usize| (f[k + 1] * s[k]).abs() / range;
    let long = |k: usize| s[k] * (1.0 - (1.0 - share) * part(k));
    (std::array::from_fn(|k| -(1.0 - share) * 0.5 * s[k] * f[k + 1] * s[k] / range), std::array::from_fn(|k| long(k) * long(k) / 12.0))
}

pub(super) fn combined((fa, ca, va): (f64, V3, V3), (fb, cb, vb): (f64, V3, V3), ga: &[f64; 4], gb: &[f64; 4], intersection: bool) -> (f64, V3, V3) {
    let (na, nb) = ((ga[1] * ga[1] + ga[2] * ga[2] + ga[3] * ga[3]).sqrt(), (gb[1] * gb[1] + gb[2] * gb[2] + gb[3] * gb[3]).sqrt());
    let cos = (ga[1] * gb[1] + ga[2] * gb[2] + ga[3] * gb[3]) / (na * nb);
    let both = |a: f64, b: f64| match cos {
        c if c < -0.5 => (a + b - 1.0).max(0.0),
        c if c > 0.5 => a.min(b),
        _ => a * b,
    };
    let f = if intersection { both(fa, fb) } else { 1.0 - both(1.0 - fa, 1.0 - fb) };
    let f = if f.is_finite() {
        f.clamp(0.0, 1.0)
    } else if intersection {
        fa.min(fb)
    } else {
        fa.max(fb)
    };
    let c: V3 = match intersection {
        true => std::array::from_fn(|k| ca[k] + cb[k]),
        false if fa + fb > 0.0 => std::array::from_fn(|k| (fa * ca[k] + fb * cb[k]) / (fa + fb)),
        false => [0.0; 3],
    };
    let v: V3 = std::array::from_fn(|k| if intersection { va[k].min(vb[k]) } else { va[k].max(vb[k]) });
    (f, c, v)
}

#[inline]
pub(super) fn fraction(f: &[f64; 4], s: V3) -> f64 {
    if !f.iter().all(|x| x.is_finite()) {
        return if f[0] < 0.0 { 1.0 } else { 0.0 };
    }
    // f + sum_k g_k s_k (Y_k - 1/2) < 0, Y uniform on [0, 1]^3.
    let b: V3 = [f[1] * s[0], f[2] * s[1], f[3] * s[2]];
    let mut sum = 0.0;
    let mut neg = 0.0;
    for &x in &b {
        sum += x;
        if x < 0.0 {
            neg += x;
        }
    }
    let start = -f[0] + 0.5 * sum - neg;
    if !(start > 0.0) {
        return 0.0;
    }
    let c = [b[0].abs(), b[1].abs(), b[2].abs()];
    0.5 * (uniform_sum_below::<false>(c, start) + uniform_sum_below::<true>(c, start))
}
