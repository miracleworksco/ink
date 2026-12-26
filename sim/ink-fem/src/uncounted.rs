//! Material of a branch a sample's readings do not follow: a layer on the face they read that the
//! sample's count leaves out, and a point of whatever else lies there, for the walk to follow.
//!
//! A sample rebuilds what its box holds from the field's value and gradient at its centre and at
//! sixteen points about it. Where the field chooses between terms (a minimum, a maximum, a
//! select, however they are written, under whatever its sign can be followed through), each
//! reading follows the term chosen where it reads, so material can lie in the box with no
//! reading on it: a layer on a face, a blend's fillet past where its weight starts, a wire finer
//! than any point the sliver walk reads. Here the box's material is bounded from the field
//! itself. Its sign is a set
//! expression of half-spaces wherever its terms are near linear across the box (each term within
//! its interval gradient's spread of its tangent at the centre), and the volume of such an
//! expression in a cube is known to rounding: so what the box holds outside the terms its centre
//! follows is known to within those spreads, which halving the box quarters.
//!
//! A shape is where its field is below 0, and a region where the field is 0 is air
//! (`ink_core::sign`). Every bound here is kept on its own side of that: the most a set may hold
//! is never rounded down, nor the least it surely holds up, and each operator is inverted by the
//! values `ink_core::graph::scalar` gives it, off its domain too.

use crate::cells::{K, cell_box};
use crate::eval::{Ctx, eval_interval};
use crate::occupancy::{Cov, WHOLE, occupied_spread, plane_occupancy, unit_normal, unit_plane};
use crate::tape::{BOTH, FIRST, Op, SECOND, Tape};
use ink_core::graph::BinOp;
use ink_core::interval::I;
use ink_core::{V3, eval, interval, v3};
use std::sync::Arc;

mod read;
mod sets;
#[cfg(test)]
mod tests;
mod volume;
mod ways;

use sets::picked;
use volume::{Excess, Follows, NONE, spanned};
use ways::{Other, adds, blend_at, private_weight, ways};

/// A layer on a read face counts as lying on it within this share of a sample's side.
const LAYER: f64 = 0.125;

/// The least share of a sample box such a layer fills to be told: the band a flat face's own
/// material is given (`slivers`).
const LEAST: f64 = 1.0 / 512.0;

/// How far a sample box is halved to bound a curved term, and into how many cubes at most.
const DEPTH: u32 = 3;

const BOXES: usize = 64;

/// The least share of a sample box the bounds are sure of that is followed.
const SURE: f64 = 1e-8;

/// A term turning less than this share of its slope across a cube is flat to rounding.
const FLAT: f64 = 1e-9;

/// A term's gradient may turn this share of its slope across a cube for halving the cube to help.
const GENTLE: f64 = 0.25;

const TERMS: usize = 192;

/// The most half-spaces cut by, and parts of unions summed, to bound one set.
const CUTS: usize = 512;

/// The most of them spent taking a union's parts together and apart, before its parts are summed.
const EXACT: usize = 64;

/// A point of a layer on the face of `bare` that `mid` reads, the least layer's thickness past
/// one of `m` by `m` feet on the face, where the face crosses `mid`'s sample box: the first whose
/// way out to it is material of `field` and none of `bare`'s from half that thickness. The feet
/// are of points spread evenly across the box `within`, as seen along the face.
fn past_feet(field: &Tape, bare: &Tape, ctx: &Ctx, mid: V3, step: f64, m: usize, within: [V3; 2]) -> Option<V3> {
    let g = eval::eval_grads(bare, ctx, &[mid])[0];
    let (n, t) = crate::occupancy::unit_plane(&g)?;
    let rate = v3::dot([g[1], g[2], g[3]], n);
    // Two directions along the face.
    let least = (0..3).min_by(|&a, &b| n[a].abs().total_cmp(&n[b].abs())).expect("an axis");
    let u = v3::unit(v3::cross(n, std::array::from_fn(|a| f64::from(a == least))));
    let w = v3::cross(n, u);
    // Across the box `within`, as seen along the face.
    let across = |e: V3| -> [f64; 2] {
        let reach: f64 = (0..3).map(|a| 0.5 * (within[1][a] - within[0][a]) * e[a].abs()).sum();
        let middle = v3::dot(v3::sub(v3::scale(v3::add(within[0], within[1]), 0.5), mid), e);
        [middle - reach, middle + reach]
    };
    let (us, ws) = (across(u), across(w));
    let off = |k: usize, of: [f64; 2]| of[0] + (k as f64 + 0.5) / m as f64 * (of[1] - of[0]);
    let from: Vec<V3> = (0..m * m).map(|k| v3::add(mid, v3::add(v3::scale(u, off(k % m, us)), v3::scale(w, off(k / m, ws))))).collect();
    // The field need not be a distance, nor its face flat: steps along the normal by the field's
    // value and its rate at the centre, kept only where they close on the face.
    let mut out = vec![t; from.len()];
    let mut left = Vec::new();
    for _ in 0..3 {
        let at: Vec<V3> = (0..from.len()).map(|k| v3::add(from[k], v3::scale(n, out[k]))).collect();
        eval::eval_points(bare, ctx, &at, &mut left);
        (0..from.len()).for_each(|k| out[k] -= left[k] / rate);
    }
    let at: Vec<V3> = (0..from.len()).map(|k| v3::add(from[k], v3::scale(n, out[k]))).collect();
    eval::eval_points(bare, ctx, &at, &mut left);
    let inside = |p: &V3| (0..3).all(|a| (p[a] - mid[a]).abs() < 0.5 * step);
    let feet: Vec<[V3; 2]> = (0..from.len())
        .filter(|&k| left[k].abs() <= 0.125 * LEAST * step * rate)
        .map(|k| [0.5, 1.0].map(|h| v3::add(from[k], v3::scale(n, out[k] + h * LEAST * step))))
        .filter(|at| at.iter().all(inside))
        .collect();
    let at: Vec<V3> = feet.iter().flatten().copied().collect();
    let (mut whole, mut own) = (Vec::new(), Vec::new());
    eval::eval_points(field, ctx, &at, &mut whole);
    eval::eval_points(bare, ctx, &at, &mut own);
    (0..feet.len()).find(|&k| (2 * k..2 * k + 2).all(|j| whole[j] < 0.0 && own[j] >= 0.0)).map(|k| feet[k][1])
}

/// Whether the material outside a sample's terms at `p` is the thin edge of a body its own samples
/// read (the cusp a fillet runs out in on the face it meets, a wedge's tip), which the count of
/// the samples at that edge is no better for anywhere: a wedge on the face of `bare`, rising
/// across the sample's own box along the face, and on without a level stretch until it is a
/// sample thick. A layer level across its sample is a layer, whatever stands beside it: what
/// another sample's column holds clears nothing here. `whole` is the part's field and that with
/// only the sample's terms; `cell`, the same two over the sample's cell, and the cell's box.
fn thickens(whole: [&Tape; 2], cell: ([&Tape; 2], [I; 3]), ctx: &Ctx, p: V3, step: f64) -> bool {
    // The field and that of the sample's terms at a point: the cell's own within the cell, which
    // are the same there and many times shorter.
    let at = |x: V3| if (0..3).all(|a| cell.1[a].lo <= x[a] && x[a] <= cell.1[a].hi) { cell.0 } else { whole };
    // The foot of a point on the face, and the face's normal there.
    let foot = |mut q: V3| -> Option<(V3, V3)> {
        for _ in 0..3 {
            let (n, d) = crate::occupancy::unit_plane(&eval::eval_grads(at(q)[1], ctx, &[q])[0])?;
            q = v3::add(q, v3::scale(n, d));
        }
        Some((q, unit_normal(&eval::eval_grads(at(q)[1], ctx, &[q])[0])?))
    };
    // How far out from the face at `q` the material goes, up to a sample: from a 4096th of one,
    // doubling, then to a 1000th of the last doubling.
    let thickness = |q: V3| -> Option<f64> {
        let (f, n) = foot(q)?;
        let within = |t: f64| {
            let x = v3::add(f, v3::scale(n, t));
            let [field, bare] = at(x);
            eval::eval_point(field, ctx, x) < 0.0 && eval::eval_point(bare, ctx, x) >= 0.0
        };
        let out: Vec<f64> = (0..=12).rev().map(|k| step / f64::from(1u32 << k)).collect();
        let through = out.iter().take_while(|&&t| within(t)).count();
        if through == 0 {
            return Some(0.0);
        }
        // A sample thick: at sixteen points evenly out too, which a doubling's gaps could hide air from.
        if through == out.len() {
            let short = (1..16).find(|&k| !within(step * f64::from(k) / 16.0));
            return Some(short.map_or(step, |k| step * f64::from(k - 1) / 16.0));
        }
        let (mut lo, mut hi) = (out[through - 1], out[through]);
        for _ in 0..10 {
            let m = 0.5 * (lo + hi);
            if within(m) { lo = m } else { hi = m }
        }
        Some(lo)
    };
    // Thickness samples nominate a route. Every link must lie in the protruding
    // material, including the final column. Subdivision proves a connected polyline
    // (each rounded midpoint belongs to both boxes); uncertainty stops the proof.
    let connects = |a: V3, b: V3| {
        let mut links = vec![(a, b)];
        let mut remaining = 256;
        while let Some((p, q)) = links.pop() {
            let bx = std::array::from_fn(|k| I::new(p[k].min(q[k]), p[k].max(q[k])));
            let [field, bare] = if (0..3).all(|k| bx[k].lo >= cell.1[k].lo && bx[k].hi <= cell.1[k].hi) { cell.0 } else { whole };
            let material = eval_interval(field, ctx, bx, None);
            let own = eval_interval(bare, ctx, bx, None);
            if material.hi < 0.0 && own.lo >= 0.0 {
                continue;
            }
            if material.lo >= 0.0 || own.hi < 0.0 || remaining == 0 {
                return false;
            }
            let m = bx.map(|r| r.mid());
            if m == p || m == q {
                return false;
            }
            remaining -= 1;
            links.extend([(p, m), (m, q)]);
        }
        true
    };
    let above = |at, h| foot(at).map(|(f, n)| v3::add(f, v3::scale(n, h)));
    let Some((f, n)) = foot(p) else { return false };
    let Some(here) = thickness(f) else { return false };
    // A sample thick through the face here: a body, whose own samples read it.
    let full_column = |at, from| above(at, step).zip(above(at, step / 4096.0)).is_some_and(|(top, base)| connects(from, base) && connects(base, top));
    if here >= step {
        return full_column(f, p);
    }
    // Two directions along the face, and the eight ways they and their diagonals give.
    let least = (0..3).min_by(|&a, &b| n[a].abs().total_cmp(&n[b].abs())).expect("an axis");
    let u = v3::unit(v3::cross(n, std::array::from_fn(|a| f64::from(a == least))));
    let w = v3::cross(n, u);
    let ways: Vec<V3> = (0..8).map(|k| f64::from(k) * std::f64::consts::FRAC_PI_4).map(|a| v3::add(v3::scale(u, a.cos()), v3::scale(w, a.sin()))).collect();
    let rises = |from: f64, to: f64| to > from * (1.0 + RISE);
    // Across the sample's own box first: a quarter of a sample behind `p` and ahead of it, the
    // way it thickens most, it must rise from each to the next.
    let mut stride = 0.25 * step;
    let ahead = |at: V3, d: &V3, stride: f64| Some((thickness(v3::add(at, v3::scale(*d, stride)))?, *d));
    let Some((mut thick, mut way)) = ways.iter().filter_map(|d| ahead(f, d, stride)).max_by(|a, b| a.0.total_cmp(&b.0)) else { return false };
    let Some(behind) = thickness(v3::sub(f, v3::scale(way, stride))) else { return false };
    if !(here > 0.0 && rises(behind, here) && rises(here, thick)) {
        return false;
    }
    let mut at = v3::add(f, v3::scale(way, stride));
    // Follow the middle of the rising layer so both surfaces stay clear of the
    // path. Where a chord crosses a curved face, project an intermediate column
    // onto the face and certify both links. The samples only propose vertices.
    let mut last_at = f;
    let mut previous = v3::add(f, v3::scale(n, 0.5 * here));
    if !connects(p, previous) {
        return false;
    }
    for k in 0..THICKENS {
        let Some(inside) = above(at, 0.5 * thick) else { return false };
        let mut route = vec![((last_at, previous), (at, inside))];
        let mut remaining = 32;
        while let Some(((u, a), (v, b))) = route.pop() {
            if connects(a, b) {
                continue;
            }
            let middle = std::array::from_fn(|i| I::new(u[i].min(v[i]), u[i].max(v[i])).mid());
            if remaining == 0 || middle == u || middle == v {
                return false;
            }
            let Some(h) = thickness(middle).filter(|h| *h > 0.0) else { return false };
            let Some(point) = above(middle, 0.5 * h) else { return false };
            remaining -= 1;
            route.extend([((u, a), (middle, point)), ((middle, point), (v, b))]);
        }
        (last_at, previous) = (at, inside);
        if thick >= step && full_column(at, inside) {
            return true;
        }
        // On by the way within an eighth of a turn of the last that thickens it most: two samples
        // on by quarters, then by strides half as long again, a sample at most.
        if k >= 8 {
            stride = (1.5 * stride).min(step);
        }
        let Some((next, d)) = ways.iter().filter(|d| v3::dot(**d, way) > 0.7).filter_map(|d| ahead(at, d, stride)).max_by(|a, b| a.0.total_cmp(&b.0)) else { return false };
        // (A sample thick is as far as it is measured: it has risen to it.)
        if !(rises(thick, next) || next >= step) {
            return false;
        }
        (at, thick, way) = (v3::add(at, v3::scale(d, stride)), next, d);
    }
    false
}

/// Whether the sample at `mid` counts less than it holds, by half the least layer told: against the share of its box the
/// terms its centre follows (`bare`) hold, read anew in sixteenths of its side, and what lies on their face, by how
/// thick it is out from points of the face.
fn short(tape: &Tape, bare: &Tape, ctx: &Ctx, mid: V3, step: f64, counted: f64) -> bool {
    const N: usize = 16;
    let spread = |k: usize| (k as f64 + 0.5) / N as f64 - 0.5;
    let at: Vec<V3> = (0..N * N * N).map(|k| std::array::from_fn(|a| mid[a] + step * spread([k % N, k / N % N, k / (N * N)][a]))).collect();
    let share = |g: &[f64; 4]| unit_plane(g).map_or(f64::from(u8::from(g[0] < 0.0)), |(n, d)| plane_occupancy(&[-d, n[0], n[1], n[2]], step / N as f64));
    let own = eval::eval_grads(bare, ctx, &at).iter().map(share).sum::<f64>() / at.len() as f64;
    let Some((n, _)) = unit_plane(&eval::eval_grads(bare, ctx, &[mid])[0]) else { return true };
    let least = (0..3).min_by(|&a, &b| n[a].abs().total_cmp(&n[b].abs())).expect("an axis");
    let u = v3::unit(v3::cross(n, std::array::from_fn(|a| f64::from(a == least))));
    let w = v3::cross(n, u);
    // Points of the face as seen along it, over the box's diagonal, each with its share of that square.
    let wide = 3f64.sqrt() * step;
    let mut feet: Vec<V3> = (0..N * N).map(|k| v3::add(mid, v3::add(v3::scale(u, wide * spread(k % N)), v3::scale(w, wide * spread(k / N))))).collect();
    for _ in 0..4 {
        let g = eval::eval_grads(bare, ctx, &feet);
        for (f, g) in feet.iter_mut().zip(&g) {
            let rate = v3::dot([g[1], g[2], g[3]], n);
            if rate != 0.0 {
                *f = v3::sub(*f, v3::scale(n, g[0] / rate));
            }
        }
    }
    let within = |p: &V3, half: f64| (0..3).all(|a| (p[a] - mid[a]).abs() < half * step);
    let inside = |p: &V3| within(p, 0.5);
    let holds = |p: V3| inside(&p) && eval::eval_point(tape, ctx, p) < 0.0 && eval::eval_point(bare, ctx, p) >= 0.0;
    let thick = |f: &V3| {
        let out = |t: f64| v3::add(*f, v3::scale(n, t * step));
        // From a 4096th of a sample, doubling while it holds, then halved to a sixteenth of the last.
        let mut lo = 1.0 / 4096.0;
        if !holds(out(lo)) {
            return 0.0;
        }
        while lo < 1.0 && holds(out(2.0 * lo)) {
            lo *= 2.0;
        }
        let mut hi = 2.0 * lo;
        for _ in 0..4 {
            let m = 0.5 * (lo + hi);
            if holds(out(m)) { lo = m } else { hi = m }
        }
        0.5 * (lo + hi)
    };
    // (a face on the box's own side is of it: what lies on it may lie within)
    let layer = feet.iter().filter(|f| within(f, 0.5 + 1e-6)).map(thick).sum::<f64>() * (wide / step / N as f64).powi(2);
    counted + 0.5 * LEAST < own + layer
}

/// How many strides `thickens` follows a thin edge for.
const THICKENS: usize = 64;

/// The least a thin edge thickens by, each stride, to be rising.
const RISE: f64 = 1.0 / 256.0;

/// What a cell's samples leave out of terms their centres do not follow.
#[derive(Default)]
pub(crate) struct Told {
    /// A point of a layer on a face a sample's centre reads, thinner than a sample there, that
    /// the sample's count leaves out.
    pub(crate) layer: Option<V3>,
    /// The centre of a sample whose bounds are sure of material outside its centre's terms, with
    /// no point of it found: not followed, so told as it is.
    pub(crate) unsettled: Option<V3>,
    /// Points in each sample of what lies outside its centre's terms, however little: for the
    /// walk to follow to what it joins, where no sample of the cells holds them.
    pub(crate) apart: Vec<V3>,
}

/// `tape` is `whole` over the cell.
pub(crate) fn uncounted_in(tape: &Arc<Tape>, whole: &Arc<Tape>, ctx: &Ctx, size: f64, pts: &[V3], xis: &[V3], occ: &[(f64, V3, Cov)]) -> Told {
    uncounted_but(tape, whole, ctx, size, pts, xis, occ, &|_| false)
}

/// `uncounted_in`, passing over a layer at any point `known` holds at, for the next.
#[allow(clippy::too_many_arguments)]
pub(crate) fn uncounted_but(tape: &Arc<Tape>, whole: &Arc<Tape>, ctx: &Ctx, size: f64, pts: &[V3], xis: &[V3], occ: &[(f64, V3, Cov)], known: &dyn Fn(V3) -> bool) -> Told {
    let mut told = Told::default();
    if occ.iter().all(|o| o.0 == 1.0) {
        return told;
    }
    let n = tape.len();
    if !tape.ssa.iter().any(|ins| matches!(ins.op, Op::Bin(BinOp::Min | BinOp::Max | BinOp::Emax) | Op::Select)) {
        return told;
    }
    #[derive(Default)]
    struct Scratch {
        across: Vec<I>,
        none: Vec<u8>,
        settled: Vec<u8>,
        lowers: Vec<bool>,
        shared_weight: Vec<bool>,
        adds: Vec<bool>,
        add_indices: Vec<usize>,
        over: Vec<u8>,
        at: Vec<u8>,
        live: Vec<bool>,
        slots: Vec<I>,
        svals: Vec<I>,
    }
    thread_local! {
        static UNCOUNTED_SCRATCH: std::cell::Cell<Scratch> = std::cell::Cell::new(Scratch::default());
    }
    let mut sc = UNCOUNTED_SCRATCH.try_with(std::cell::Cell::take).unwrap_or_default();
    let step = size / K as f64;
    let cube = step.powi(3);
    let cell: [I; 3] = std::array::from_fn(|a| {
        let (lo, hi) = pts.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| (lo.min(p[a]), hi.max(p[a])));
        I::new(lo - 0.5 * step, hi + 0.5 * step)
    });
    eval::eval_interval_every_in(tape, ctx, cell, &mut sc.across);
    let across = &sc.across;
    let ways = ways(tape, across);
    // A choice the cell's bounds settle is open in none of its samples, and the term it is not
    // is not read through it.
    sc.none.clear();
    sc.none.resize(n, BOTH);
    sc.settled.clear();
    sc.settled.extend((0..n).map(|j| {
        let ins = tape.ssa[j];
        match (ins.op, picked(tape, &sc.none, across, j)) {
            (Op::Select, Some(p)) if p == ins.b as usize => FIRST,
            (Op::Select, Some(_)) => SECOND,
            (_, Some(p)) if p == ins.a as usize => FIRST,
            (_, Some(_)) => SECOND,
            _ => BOTH,
        }
    }));
    // A blend's weight taken as its own term where the centre has it above 0 only lowers the
    // blend, its fillet never under what the clamped weight gives: and with it the field, where
    // the field never falls as the blend rises. No material is added the way that choice falls.
    sc.lowers.clear();
    sc.lowers.resize(n, false);
    sc.shared_weight.clear();
    sc.shared_weight.resize(n, false);
    for i in (0..n).filter(|&i| ways[i].dir != 0) {
        if let Some((_, Some(c))) = blend_at(tape, across, i) {
            if private_weight(tape, c, i) {
                sc.lowers[c] = ways[i].dir == 1 && ways[i].plain;
            } else {
                sc.shared_weight[c] = true;
            }
        }
    }
    // Opposite uses of a shared clamp may cancel at the centre and part elsewhere.
    sc.adds.clear();
    sc.add_indices.clear();
    for j in 0..n {
        let is_add = (adds(tape, &ways, j) || sc.shared_weight[j]) && sc.settled[j] == BOTH;
        sc.adds.push(is_add);
        if is_add {
            sc.add_indices.push(j);
        }
    }
    if sc.add_indices.is_empty() {
        if sc.across.capacity() <= 65536 {
            let _ = UNCOUNTED_SCRATCH.try_with(|c| c.set(sc));
        }
        return told;
    }
    let (across, none, settled, lowers, shared_weight, adds, add_indices) = (&sc.across, &sc.none, &sc.settled, &sc.lowers, &sc.shared_weight, &sc.adds, &sc.add_indices);
    let weight = |j: usize, at: &[u8]| lowers[j] && tape.pick(at, j).is_some_and(|p| across[p as usize] != I::point(0.0));
    sc.over.clear();
    sc.over.resize(n, BOTH);
    sc.at.clear();
    sc.at.resize(n, BOTH);
    let (over, at, live, slots, svals) = (&mut sc.over, &mut sc.at, &mut sc.live, &mut sc.slots, &mut sc.svals);
    let (mut loose, mut unsettled) = (Vec::new(), None);
    let bare_cache: std::cell::RefCell<Vec<(Vec<u8>, Arc<Tape>)>> = std::cell::RefCell::new(Vec::new());
    let reach = LAYER * step;
    let affine_ok = tape.affine_eligible();
    // Coarse 2x2x2 octant screening with plain intervals: if an octant has pr.lo >= 0 or
    // no `add_indices` choice open, every sample box contained in it is guaranteed rejected.
    let cmid: V3 = std::array::from_fn(|a| cell[a].mid());
    let oct_boxes: [[I; 3]; 8] = std::array::from_fn(|o| std::array::from_fn(|a| if o >> a & 1 == 1 { I::new(cmid[a], cell[a].hi) } else { I::new(cell[a].lo, cmid[a]) }));
    let mut oct_live = [true; 8];
    if pts.len() >= 16 {
        let mut oct_has_uncut = [false; 8];
        for (i, &mid) in pts.iter().enumerate() {
            if occ[i].0 < 1.0 {
                let o = usize::from(mid[0] >= cmid[0]) | (usize::from(mid[1] >= cmid[1]) << 1) | (usize::from(mid[2] >= cmid[2]) << 2);
                oct_has_uncut[o] = true;
            }
        }
        for o in 0..8 {
            if !oct_has_uncut[o] {
                oct_live[o] = false;
                continue;
            }
            over.fill(BOTH);
            let pr = eval::eval_interval_plain_in(tape, ctx, oct_boxes[o], Some(over), slots);
            let mut live_o = pr.lo < 0.0 && add_indices.iter().any(|&j| over[j] == BOTH);
            if live_o && affine_ok {
                over.fill(BOTH);
                let ar = eval::eval_interval_in(tape, ctx, oct_boxes[o], Some(over), slots);
                live_o = ar.lo < 0.0 && add_indices.iter().any(|&j| over[j] == BOTH);
            }
            oct_live[o] = live_o;
        }
    }
    told.layer = pts.iter().enumerate().find_map(|(i, &mid)| {
        if occ[i].0 == 1.0 {
            return None;
        }
        let sbox = cell_box(mid, step);
        if pts.len() >= 16 {
            let o = usize::from(mid[0] >= cmid[0]) | (usize::from(mid[1] >= cmid[1]) << 1) | (usize::from(mid[2] >= cmid[2]) << 2);
            if !oct_live[o] && (0..3).all(|a| sbox[a].lo >= oct_boxes[o][a].lo && sbox[a].hi <= oct_boxes[o][a].hi) {
                return None;
            }
        }
        // Screen with plain intervals first: plain.lo >= 0 or all `adds` settled implies affine agrees,
        // skipping both affine interval evaluation and point-interval evaluation on ~90% of samples.
        over.fill(BOTH);
        let pr = eval::eval_interval_plain_in(tape, ctx, sbox, Some(over), slots);
        if !(pr.lo < 0.0 && add_indices.iter().any(|&j| over[j] == BOTH)) {
            return None;
        }
        if affine_ok {
            over.fill(BOTH);
            let ar = eval::eval_interval_in(tape, ctx, sbox, Some(over), slots);
            if !(ar.lo < 0.0 && add_indices.iter().any(|&j| over[j] == BOTH)) {
                return None;
            }
        }
        // The choices that can add, as the centre takes them, and those of them the box leaves
        // open: the other term may hold in it.
        at.fill(BOTH);
        eval::eval_interval_in(tape, ctx, mid.map(I::point), Some(at), slots);
        let orig_over_for_other = over.clone();
        let orig_at_for_other: &[u8] = at;
        over.iter_mut().zip(settled.iter()).filter(|(o, _)| **o == BOTH).for_each(|(o, s)| *o = *s);
        // A choice the centre ties at, its terms two fields across the box that part there, it
        // takes neither term of for its own: the sample is read with each taken in turn, the
        // other left out.
        // (An emax a point takes neither term of is their hypotenuse there: no tie.)
        let ties = |j: usize| !matches!(tape.ssa[j].op, Op::Bin(BinOp::Emax));
        let mut tied: Vec<usize> = add_indices.iter().copied().filter(|&j| over[j] == BOTH && at[j] == BOTH && ties(j)).collect();
        if !tied.is_empty() {
            eval::eval_interval_every_in(tape, ctx, sbox, svals);
            tied.retain(|&j| picked(tape, none, svals, j).is_none());
            // Only where its terms' slopes part at the centre, a crease through it: terms of one
            // value and one slope there are read alike, as far as a reading goes.
            tied.retain(|&j| {
                let ins = tape.ssa[j];
                let (p, q) = if matches!(ins.op, Op::Select) { (ins.b, ins.c) } else { (ins.a, ins.b) };
                let (p, q) = (p.min(q) as usize, p.max(q) as usize);
                p != q && {
                    let g = eval::eval_grads_at(tape, ctx, &[mid], &[p, q]);
                    (0..4).any(|k| (g[0][0][k] - g[1][0][k]).abs() > 1e-9 * (g[0][0][k].abs() + g[1][0][k].abs()))
                }
            });
        }
        let falls: &[u8] = if tied.is_empty() { &[BOTH] } else { &[FIRST, SECOND] };
        falls.iter().find_map(|&fall| {
            let (mut at, mut over) = (at.clone(), over.clone());
            tied.iter().for_each(|&j| at[j] = fall);
            let open: Vec<usize> = add_indices.iter().copied().filter(|&j| over[j] == BOTH && at[j] != BOTH && !weight(j, &at)).collect();
            // The centre's terms: the field with those choices, and only those, taken as the
            // centre takes them. Any other the box leaves open stays as it is written: one that
            // only lowers the field, and one inside a term whose shape is that term's own.
            // Where none of those taken falls the other way, the field is the centre's terms'.
            open.iter().for_each(|&j| over[j] = at[j]);
            tape.live_into(&over, live);
            let cover: Vec<usize> = open.into_iter().filter(|&j| live[j]).collect();
            if cover.is_empty() {
                return None;
            }
            // Each term's steepest slope within `reach` of the box, where a set grown asks it.
            let lip = std::cell::OnceCell::new();
            let lip = || -> &[f64] {
                lip.get_or_init(|| {
                    eval::eval_interval_grad_live(tape, ctx, cell_box(mid, step + 2.0 * reach), &over, &tape.live(&over)).iter().map(interval::lipschitz).collect::<Vec<f64>>()
                })
            };
            let follows = Follows { tape, ctx, adds, chosen: &over, none, cover: &cover, lip: &lip, reach };
            // Check whether any choice in `cover` can fall the other way and still hold material
            // BEFORE compiling `bare` or calling `occupied_spread(&bare, ...)`.
            let fall_cases = Excess::falls_for(&follows, mid, step, svals);
            if fall_cases.is_empty() {
                return None;
            }
            let bare_cell = std::cell::OnceCell::new();
            let bare = || -> &Arc<Tape> {
                bare_cell.get_or_init(|| {
                    if let Some((_, cached)) = bare_cache.borrow().iter().find(|(k, _)| *k == over) {
                        return cached.clone();
                    }
                    let t = tape.narrowed(&over);
                    bare_cache.borrow_mut().push((over.clone(), t.clone()));
                    t
                })
            };
            // In the sample's own box: its neighbour's is its neighbour's to tell.
            let within = |p: &V3| (0..3).all(|a| (p[a] - mid[a]).abs() < 0.5 * step);
            // Material, and none of the centre's own terms': a region where their field is 0 is air.
            let exclusive = |p: &V3| within(p) && eval::eval_point(tape, ctx, *p) < 0.0 && eval::eval_point(bare(), ctx, *p) >= 0.0;
            // A sample thick through the face at `p`, the other term is a body its own samples read, not a layer.
            let thick = |p: V3| {
                unit_normal(&eval::eval_grads(bare(), ctx, &[p])[0]).is_some_and(|n| {
                    [step, -step].iter().any(|&d| {
                        let q = v3::add(p, v3::scale(n, d));
                        // The cell's own field where the way stays in the cell: the whole part's is many times longer.
                        let field: &Tape = if (0..3).all(|a| cell[a].lo <= q[a] && q[a] <= cell[a].hi) { tape } else { whole };
                        Other::of(field, ctx, mid, step).is_some_and(|o| o.holds(field, ctx, p, q))
                    })
                })
            };
            let beside = |p: &V3| crate::occupancy::unit_plane(&eval::eval_grads(bare(), ctx, &[*p])[0]).is_some_and(|(_, d)| -d <= LAYER * step);
            // What the sample would count without the terms its centre does not follow.
            let read = std::cell::OnceCell::new();
            let read = || *read.get_or_init(|| occupied_spread(bare(), ctx, &[mid], &[xis[i]], size)[0]);
            // If `occ[i].0 == 0.0`, `occ[i] == read() && read().0 > 0.0` is always false: skip `read()`.
            let alone = occ[i].0 > 0.0 && occ[i] == read();
            let first = Excess::of_with_falls(&follows, mid, step, false, !alone, &fall_cases);
            let open = first.beside[0] < LEAST * cube && first.beside[1] >= LEAST * cube;
            let found = if alone && open {
                // The box what may lie on the face lies in: the feet are spread over it alone.
                let region = first.maybe.iter().fold(NONE.span, |s, m| spanned(s, m.2));
                let middle = first.maybe.iter().map(|m| m.1).find(|p| exclusive(p) && beside(p));
                middle.or_else(|| [1, 4, 12].into_iter().find_map(|m| past_feet(tape, bare(), ctx, mid, step, m, region)))
            } else {
                None
            };
            // Closer bounds, where halving can give them and the count may be short: the most that
            // may lie there too, and its cubes halved while that leaves a layer open.
            let closer = open && !alone && first.turn <= GENTLE && occ[i].0 < 1.0;
            let e = if closer {
                Excess::over(&follows, mid, step, LEAST * cube, Excess::of_with_falls(&follows, mid, step, false, false, &fall_cases), &|p| exclusive(&p) && thick(p))
            } else {
                first
            };
            // Points of what lies outside the centre's terms, for the walk: the middle of each part
            // the bounds are sure of; or where they are sure of none (a wire's round is too tight for
            // them) or no middle is in its part, one landed on.
            let points = |of: &[(f64, V3)]| -> Vec<V3> { of.iter().map(|p| p.1).filter(exclusive).collect() };
            let (mut outside, mut on) = (points(&e.sure), points(&e.near));
            if outside.len() < e.sure.len() {
                unsettled.get_or_insert(mid);
            }
            if outside.is_empty() && e.all[1] > 0.0 {
                outside.extend(Other::of_with_evals(tape, &orig_over_for_other, orig_at_for_other, svals).and_then(|o| o.lands(tape, ctx, mid, 2.0 * step)).filter(exclusive));
            }
            if outside.is_empty() && e.all[1] > 0.0 && cover.iter().any(|&j| shared_weight[j]) {
                outside.extend(follows.fallen_point(mid, step, exclusive));
                if outside.is_empty() && cover.iter().any(|&j| shared_weight[j] && ways[j].dir == 2) {
                    unsettled.get_or_insert(mid);
                }
            }
            loose.extend(outside.iter().copied());
            // Sure of some and no point in it: its parts' middles are in them, so only rounding
            // parts them. Not known to be none, and not followed: the sample is told as it is.
            if outside.is_empty() && e.all[0] >= SURE * cube {
                unsettled.get_or_insert(mid);
            }
            if e.beside[1] < LEAST * cube {
                return None;
            }
            // Points of the layer: the middles of the parts on the face the bounds are sure of, or
            // the point found, or those landed on, where they lie on that face. None, where the
            // bounds leave it open and every foot's way out misses: no layer is told.
            if on.is_empty() {
                on.extend(found);
            }
            if on.is_empty() {
                on.extend(outside.iter().copied().filter(beside));
            }
            if on.is_empty() {
                return None;
            }
            // What the sample would count without the terms its centre does not follow: all it counts,
            // and they added nothing; else they must add what they hold, less what a curved term's fit may err.
            let read = read();
            let (base, gain) = (read.0.min(e.rest / cube), e.all[0] / cube);
            let bounded = e.beside[0] >= LEAST * cube;
            let lost = if e.turn <= FLAT { occ[i].0 + WHOLE < base + gain } else { occ[i].0 < base + 0.5 * gain };
            if !(occ[i] == read || bounded && lost) {
                return None;
            }
            on.retain(|p| !thick(*p) && !known(*p));
            if on.is_empty() {
                return None;
            }
            // The whole field with only the centre's terms, as `bare` is the cell's.
            let m = whole.len();
            let (mut open, mut chosen) = (vec![BOTH; m], vec![BOTH; m]);
            eval_interval(whole, ctx, cell_box(mid, step), Some(&mut open));
            eval_interval(whole, ctx, mid.map(I::point), Some(&mut chosen));
            open.iter_mut().zip(&chosen).filter(|(o, _)| **o == BOTH).for_each(|(o, c)| *o = *c);
            let own = whole.narrowed(&open);
            let layer = on.into_iter().find(|&p| !thickens([whole, &own], ([tape, bare()], cell), ctx, p, step))?;
            // Where no bounds show the count short, by a closer reading: a curved face's one plane may count more than
            // a fillet's first thin rise on it holds, and then nothing is left out.
            (bounded && lost || short(tape, bare(), ctx, mid, step, occ[i].0)).then_some(layer)
        })
    });
    (told.apart, told.unsettled) = (loose, unsettled);
    if sc.across.capacity() <= 65536 {
        let _ = UNCOUNTED_SCRATCH.try_with(|c| c.set(sc));
    }
    told
}
