use crate::scene::{Dump, Scene, TNode};

#[derive(Clone)]
pub struct Tables {
    pub irec: Vec<[u32; 4]>,
    pub looks: Vec<[f32; 8]>,
    pub trees: Vec<TNode>,
    pub roots: [u32; 2],
    pub clear_instances: usize,
}

pub(crate) fn linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// What a surface shows that its colour, metal and roughness do not: a
/// look's seventh number (shade.wgsl `Finish`), held as a whole number below
/// 2^24 so the float carries it exactly. 0 is none, and a model with no grain
/// in any look is shaded without the grain's code (the `//B:` lines).
///
/// - bits 0..2: the grain, a ripple in how the surface turns that only the
///   shading sees (never the shape, its hits or its shadows): 0 none,
///   `GRAINS[k - 1]` otherwise;
/// - bits 2..4: the body's axis the grain follows (brushed along it, turned around it);
/// - bits 4..12: how steep the grain's slopes are (255: 0.25);
/// - bits 12..24: the light it gives of itself, in 64ths of its colour's
///   (an LED's lens; a later frame may write it again to switch it).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Finish {
    pub grain: u32,
    pub axis: u32,
    pub steep: u32,
    pub glow: f32,
}

/// `(attr grain "…")`: lines along the body's longest axis, rings around
/// it, or an even stipple.
pub const GRAINS: [&str; 3] = ["brushed", "turned", "blasted"];
/// The most light a finish gives of itself, its colour's times.
pub const MOST_GLOW: f32 = 4095.0 / 64.0;

impl Finish {
    /// A named grain on a body of box `lo..hi` (mm), at its usual steepness.
    pub fn grain(name: &str, lo: [f32; 3], hi: [f32; 3]) -> Option<Finish> {
        let k = GRAINS.iter().position(|g| *g == name)?;
        let axis = (0..3).max_by(|&a, &b| (hi[a] - lo[a]).total_cmp(&(hi[b] - lo[b]))).unwrap() as u32;
        Some(Finish { grain: k as u32 + 1, axis, steep: [150, 130, 110][k], glow: 0.0 })
    }

    pub fn word(&self) -> f32 {
        let glow = (self.glow.clamp(0.0, MOST_GLOW) * 64.0).round() as u32;
        (self.grain.min(3) | self.axis.min(2) << 2 | self.steep.min(255) << 4 | glow << 12) as f32
    }
}

pub fn of_bodies(d: &Dump, s: &Scene, body: &[[f32; 6]]) -> Tables {
    of_bodies_finished(d, s, body, &[])
}

/// As `of_bodies`, body k's look given `finish[k]` (none past its end).
pub fn of_bodies_finished(d: &Dump, s: &Scene, body: &[[f32; 6]], finish: &[Finish]) -> Tables {
    let look = |(k, l): (usize, &[f32; 6])| {
        let f = finish.get(k).map_or(0.0, Finish::word);
        [linear(l[0]), linear(l[1]), linear(l[2]), l[3], l[4].max(0.08), l[5], f, 0.0]
    };
    let mut t = Tables { irec: Vec::new(), looks: body.iter().enumerate().map(look).collect(), trees: Vec::new(), roots: [0; 2], clear_instances: 0 };
    for i in &d.instances {
        let b = i.body as usize;
        let clear = body[b][5] >= 0.3;
        t.irec.push([clear as u32, b as u32, u32::MAX, 0]);
        t.clear_instances += clear as usize;
    }
    t.grow_trees(s);
    t
}

pub const NO_TREE: u32 = u32::MAX;

impl Tables {
    /// Whether any look has a grain (its shade pass is made with the `//B:` lines).
    pub fn grained(&self) -> bool {
        self.looks.iter().any(|l| l[6] as u32 & 3 != 0)
    }

    pub fn grow_trees(&mut self, s: &Scene) {
        let leaf: Vec<&TNode> = s.tlas.iter().filter(|n| n.b == u32::MAX && n.hi[0] >= n.lo[0]).collect();
        self.trees = s.tlas.clone();
        for (k, clear) in [false, true].into_iter().enumerate() {
            let mut ids: Vec<usize> = (0..leaf.len()).filter(|&i| (self.irec[leaf[i].a as usize][0] == 1) == clear).collect();
            self.roots[k] = NO_TREE;
            if !ids.is_empty() {
                self.roots[k] = self.trees.len() as u32;
                self.trees.push(*leaf[0]);
                split(&mut self.trees, self.roots[k] as usize, &mut ids, &leaf);
            }
        }
    }
}

pub(crate) fn split(nodes: &mut Vec<TNode>, at: usize, ids: &mut [usize], leaf: &[&TNode]) {
    const BINS: usize = 16;
    fn least(n: usize) -> usize {
        1 + n.next_power_of_two().trailing_zeros() as usize
    }
    fn area(lo: [f32; 3], hi: [f32; 3]) -> f64 {
        let e: [f64; 3] = std::array::from_fn(|k| (hi[k] - lo[k]).max(0.0) as f64);
        e[0] * e[1] + e[1] * e[2] + e[2] * e[0]
    }
    fn vol(lo: [f32; 3], hi: [f32; 3]) -> f64 {
        let e: [f64; 3] = std::array::from_fn(|k| (hi[k] - lo[k]).max(1e-6) as f64);
        e[0] * e[1] * e[2]
    }
    fn go(nodes: &mut Vec<TNode>, at: usize, ids: &mut [usize], leaf: &[&TNode], level: usize) -> (u32, f64) {
        let mut lo = [f32::MAX; 3];
        let mut hi = [f32::MIN; 3];
        for &i in ids.iter() {
            for k in 0..3 {
                lo[k] = lo[k].min(leaf[i].lo[k]);
                hi[k] = hi[k].max(leaf[i].hi[k]);
            }
        }
        let n = ids.len();
        if n == 1 {
            let inst = leaf[ids[0]].a;
            nodes[at] = TNode { lo, a: inst, hi, b: u32::MAX };
            return (inst, vol(lo, hi));
        }
        let fits = |k: usize| k > 0 && k < n && level + 1 + least(k.max(n - k)) <= crate::scene::TLAS_DEPTH;
        let off = |k: usize| k.abs_diff(n - k);
        let (axis, split_k) = if n <= 32 {
            let mut cut = (f64::MAX, 0usize, n / 2);
            let mut after = [0f64; 32];
            for axis in 0..3 {
                ids.sort_by(|&a, &b| (leaf[a].lo[axis] + leaf[a].hi[axis]).total_cmp(&(leaf[b].lo[axis] + leaf[b].hi[axis])).then(a.cmp(&b)));
                let (mut bl, mut bh) = ([f32::MAX; 3], [f32::MIN; 3]);
                for k in (1..n).rev() {
                    let b = leaf[ids[k]];
                    for d in 0..3 {
                        bl[d] = bl[d].min(b.lo[d]);
                        bh[d] = bh[d].max(b.hi[d]);
                    }
                    after[k] = area(bl, bh) * (n - k) as f64;
                }
                let (mut bl, mut bh) = ([f32::MAX; 3], [f32::MIN; 3]);
                for k in 1..n {
                    let b = leaf[ids[k - 1]];
                    for d in 0..3 {
                        bl[d] = bl[d].min(b.lo[d]);
                        bh[d] = bh[d].max(b.hi[d]);
                    }
                    let cost = area(bl, bh) * k as f64 + after[k];
                    if fits(k) && (cost < cut.0 || (cost == cut.0 && off(k) <= off(cut.2))) {
                        cut = (cost, axis, k);
                    }
                }
            }
            let axis = cut.1;
            ids.sort_by(|&a, &b| (leaf[a].lo[axis] + leaf[a].hi[axis]).total_cmp(&(leaf[b].lo[axis] + leaf[b].hi[axis])).then(a.cmp(&b)));
            (axis, cut.2)
        } else {
            let (mut c_lo, mut c_hi) = ([f32::MAX; 3], [f32::MIN; 3]);
            for &i in ids.iter() {
                let b = leaf[i];
                for a in 0..3 {
                    let c = b.lo[a] + b.hi[a];
                    c_lo[a] = c_lo[a].min(c);
                    c_hi[a] = c_hi[a].max(c);
                }
            }
            let mut best = (f64::MAX, 0usize, 0usize, 0usize);
            for axis in 0..3 {
                let span = c_hi[axis] - c_lo[axis];
                if !(span > 0.0 && span.is_finite()) {
                    continue;
                }
                let scale = (BINS as f32) / span;
                let mut b_lo = [[f32::MAX; 3]; BINS];
                let mut b_hi = [[f32::MIN; 3]; BINS];
                let mut b_cnt = [0usize; BINS];
                for &i in ids.iter() {
                    let bx = leaf[i];
                    let bin = (((bx.lo[axis] + bx.hi[axis] - c_lo[axis]) * scale) as usize).min(BINS - 1);
                    for d in 0..3 {
                        b_lo[bin][d] = b_lo[bin][d].min(bx.lo[d]);
                        b_hi[bin][d] = b_hi[bin][d].max(bx.hi[d]);
                    }
                    b_cnt[bin] += 1;
                }
                let mut r_area = [0f64; BINS];
                let (mut rl, mut rh, mut rc) = ([f32::MAX; 3], [f32::MIN; 3], 0usize);
                for k in (1..BINS).rev() {
                    if b_cnt[k] > 0 {
                        for d in 0..3 {
                            rl[d] = rl[d].min(b_lo[k][d]);
                            rh[d] = rh[d].max(b_hi[k][d]);
                        }
                        rc += b_cnt[k];
                    }
                    r_area[k] = if rc > 0 { area(rl, rh) * rc as f64 } else { 0.0 };
                }
                let (mut ll, mut lh, mut lc) = ([f32::MAX; 3], [f32::MIN; 3], 0usize);
                for k in 1..BINS {
                    if b_cnt[k - 1] > 0 {
                        for d in 0..3 {
                            ll[d] = ll[d].min(b_lo[k - 1][d]);
                            lh[d] = lh[d].max(b_hi[k - 1][d]);
                        }
                        lc += b_cnt[k - 1];
                    }
                    if fits(lc) {
                        let cost = area(ll, lh) * lc as f64 + r_area[k];
                        if cost < best.0 || (cost == best.0 && off(lc) <= off(best.3)) {
                            best = (cost, axis, k, lc);
                        }
                    }
                }
            }
            if best.0 < f64::MAX {
                let (_, axis, bin_cut, _) = best;
                let scale = (BINS as f32) / (c_hi[axis] - c_lo[axis]);
                let (mut l, mut r) = (0usize, n);
                while l < r {
                    let bx = leaf[ids[l]];
                    let bin = (((bx.lo[axis] + bx.hi[axis] - c_lo[axis]) * scale) as usize).min(BINS - 1);
                    if bin < bin_cut {
                        l += 1;
                    } else {
                        r -= 1;
                        ids.swap(l, r);
                    }
                }
                (axis, l)
            } else {
                let axis = (0..3).max_by(|&a, &b| (hi[a] - lo[a]).total_cmp(&(hi[b] - lo[b]))).unwrap();
                let mid = n / 2;
                ids.select_nth_unstable_by(mid, |&a, &b| (leaf[a].lo[axis] + leaf[a].hi[axis]).total_cmp(&(leaf[b].lo[axis] + leaf[b].hi[axis])).then(a.cmp(&b)));
                (axis, mid)
            }
        };
        let first = nodes.len();
        nodes.push(*leaf[0]);
        nodes.push(*leaf[0]);
        let (l, r) = ids.split_at_mut(split_k);
        let (rep_l, vol_l) = go(nodes, first, l, leaf, level + 1);
        let (rep_r, vol_r) = go(nodes, first + 1, r, leaf, level + 1);
        let (rep, rep_vol) = if vol_l >= vol_r { (rep_l, vol_l) } else { (rep_r, vol_r) };
        debug_assert!(rep < (1u32 << 30));
        nodes[at] = TNode { lo, a: first as u32, hi, b: (axis as u32 & 3) | (rep << 2) };
        (rep, rep_vol)
    }
    go(nodes, at, ids, leaf, 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finish_is_a_whole_number_the_float_holds() {
        assert_eq!(Finish::default().word(), 0.0, "no finish: the shade pass's grain code is left out");
        let f = Finish::grain("turned", [0.0; 3], [5.0, 5.0, 40.0]).unwrap();
        assert_eq!((f.grain, f.axis), (2, 2), "turned around the longest axis");
        assert!(Finish::grain("knurled", [0.0; 3], [1.0; 3]).is_none());
        let most = Finish { grain: 9, axis: 9, steep: 999, glow: 1e9 }.word();
        assert_eq!(most as u32, (1 << 24) - 1 - 4, "every field held to its bits (axis at most 2: bit 2 of the 4 unset)");
        assert_eq!(most, ((1u32 << 24) - 5) as f32, "below 2^24: exact as a float");
        assert_eq!(Finish { glow: 1.0 / 64.0, ..Finish::default() }.word() as u32, 1 << 12);
    }
}
