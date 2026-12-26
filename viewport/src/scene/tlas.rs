use super::{GpuInst, Scene, TLAS_DEPTH, TNode};
use bytemuck::Zeroable;

fn inverse(xf: &[f32; 12]) -> Option<[f64; 12]> {
    if !xf.iter().all(|v| v.is_finite()) {
        return None;
    }
    let m = |r: usize, c: usize| xf[r * 4 + c] as f64;
    let det = m(0, 0) * (m(1, 1) * m(2, 2) - m(1, 2) * m(2, 1)) - m(0, 1) * (m(1, 0) * m(2, 2) - m(1, 2) * m(2, 0)) + m(0, 2) * (m(1, 0) * m(2, 1) - m(1, 1) * m(2, 0));
    if !(det.is_finite() && det != 0.0) {
        return None;
    }
    let mut inv = [0f64; 12];
    for r in 0..3 {
        for c in 0..3 {
            let (a, b) = ((c + 1) % 3, (c + 2) % 3);
            let (p, q) = ((r + 1) % 3, (r + 2) % 3);
            inv[r * 4 + c] = (m(a, p) * m(b, q) - m(a, q) * m(b, p)) / det;
        }
    }
    for r in 0..3 {
        inv[r * 4 + 3] = -(inv[r * 4] * m(0, 3) + inv[r * 4 + 1] * m(1, 3) + inv[r * 4 + 2] * m(2, 3));
    }
    inv.iter().all(|v| v.is_finite()).then_some(inv)
}

type Bounds = ([f32; 3], [f32; 3]);

/// A tree's boxes made again from its leaves', each placed body's in `bounds`: false where one of
/// them has none. (Every node's children are after it.)
pub(crate) fn refit(nodes: &mut [TNode], bounds: &[Option<Bounds>]) -> bool {
    for k in (0..nodes.len()).rev() {
        let n = nodes[k];
        let (lo, hi) = if n.b == u32::MAX {
            let Some(b) = bounds.get(n.a as usize).copied().flatten() else { return false };
            b
        } else {
            let (x, y) = (nodes[n.a as usize], nodes[n.a as usize + 1]);
            (std::array::from_fn(|a| x.lo[a].min(y.lo[a])), std::array::from_fn(|a| x.hi[a].max(y.hi[a])))
        };
        (nodes[k].lo, nodes[k].hi) = (lo, hi);
    }
    true
}

/// What a ray costs a tree, about: its inner boxes' faces, all together, over the largest's.
pub(crate) fn tree_cost(nodes: &[TNode]) -> f64 {
    let area = |n: &TNode| {
        let e: [f64; 3] = std::array::from_fn(|a| f64::from(n.hi[a] - n.lo[a]).max(0.0));
        e[0] * e[1] + e[1] * e[2] + e[2] * e[0]
    };
    let (sum, most) = nodes.iter().filter(|n| n.b != u32::MAX).map(area).fold((0.0, 0.0f64), |(s, m), a| (s + a, m.max(a)));
    sum / most.max(1e-30)
}

pub(super) fn tlas(boxes: &[([f32; 3], [f32; 3])]) -> Vec<TNode> {
    type B = ([f32; 3], [f32; 3]);
    const BINS: usize = 16;
    const NONE: B = ([f32::MAX; 3], [f32::MIN; 3]);
    #[inline]
    fn grow(a: &mut B, b: &B) {
        for k in 0..3 {
            a.0[k] = a.0[k].min(b.0[k]);
            a.1[k] = a.1[k].max(b.1[k]);
        }
    }
    #[inline]
    fn area(b: &B) -> f64 {
        let e: [f64; 3] = std::array::from_fn(|k| (b.1[k] - b.0[k]).max(0.0) as f64);
        e[0] * e[1] + e[1] * e[2] + e[2] * e[0]
    }
    #[inline]
    fn vol(b: &B) -> f64 {
        let e: [f64; 3] = std::array::from_fn(|k| (b.1[k] - b.0[k]).max(1e-6) as f64);
        e[0] * e[1] * e[2]
    }
    #[inline]
    fn least(n: usize) -> usize {
        1 + n.next_power_of_two().trailing_zeros() as usize
    }
    /// Returns `(representative_inst, volume)` for hierarchical LOD proxy packing into `TNode.b >> 2`.
    fn go(nodes: &mut Vec<TNode>, at: usize, ids: &mut [u32], boxes: &[B], level: usize) -> (u32, f64) {
        let mut all = NONE;
        for &i in ids.iter() {
            grow(&mut all, &boxes[i as usize]);
        }
        let (lo, hi) = all;
        let n = ids.len();
        if n == 1 {
            let id = ids[0];
            nodes[at] = TNode { lo, a: id, hi, b: u32::MAX };
            return (id, vol(&boxes[id as usize]));
        }
        let fits = |k: usize| k > 0 && k < n && level + 1 + least(k.max(n - k)) <= TLAS_DEPTH;
        let off = |k: usize| k.abs_diff(n - k);
        let (axis, split_k) = if n <= 32 {
            // Exact SAH sort-and-sweep for small clusters.
            let mut cut = (f64::MAX, 0usize, n / 2);
            let mut after = [0f64; 32];
            for axis in 0..3 {
                let mid = |i: u32| boxes[i as usize].0[axis] + boxes[i as usize].1[axis];
                ids.sort_by(|&a, &b| mid(a).total_cmp(&mid(b)).then(a.cmp(&b)));
                let mut b = NONE;
                for k in (1..n).rev() {
                    grow(&mut b, &boxes[ids[k] as usize]);
                    after[k] = area(&b) * (n - k) as f64;
                }
                let mut b = NONE;
                for k in 1..n {
                    grow(&mut b, &boxes[ids[k - 1] as usize]);
                    let cost = area(&b) * k as f64 + after[k];
                    if fits(k) && (cost < cut.0 || (cost == cut.0 && off(k) < off(cut.2))) {
                        cut = (cost, axis, k);
                    }
                }
            }
            let axis = cut.1;
            let mid = |i: u32| boxes[i as usize].0[axis] + boxes[i as usize].1[axis];
            ids.sort_by(|&a, &b| mid(a).total_cmp(&mid(b)).then(a.cmp(&b)));
            (axis, cut.2)
        } else {
            // Fast O(N) 16-bin SAH with in-place partition for large assemblies (10k-500k+ instances).
            let mut c_lo = [f32::MAX; 3];
            let mut c_hi = [f32::MIN; 3];
            for &i in ids.iter() {
                let b = &boxes[i as usize];
                for a in 0..3 {
                    let c = b.0[a] + b.1[a];
                    c_lo[a] = c_lo[a].min(c);
                    c_hi[a] = c_hi[a].max(c);
                }
            }
            let mut best = (f64::MAX, 0usize, 0usize, 0usize); // (cost, axis, bin_cut, left_count)
            for axis in 0..3 {
                let span = c_hi[axis] - c_lo[axis];
                if !(span > 0.0 && span.is_finite()) {
                    continue;
                }
                let scale = (BINS as f32) / span;
                let mut b_box = [NONE; BINS];
                let mut b_cnt = [0usize; BINS];
                for &i in ids.iter() {
                    let bx = &boxes[i as usize];
                    let bin = (((bx.0[axis] + bx.1[axis] - c_lo[axis]) * scale) as usize).min(BINS - 1);
                    grow(&mut b_box[bin], bx);
                    b_cnt[bin] += 1;
                }
                let mut r_area = [0f64; BINS];
                let mut rb = NONE;
                let mut rc = 0usize;
                for k in (1..BINS).rev() {
                    if b_cnt[k] > 0 {
                        grow(&mut rb, &b_box[k]);
                        rc += b_cnt[k];
                    }
                    r_area[k] = if rc > 0 { area(&rb) * rc as f64 } else { 0.0 };
                }
                let mut lb = NONE;
                let mut lc = 0usize;
                for k in 1..BINS {
                    if b_cnt[k - 1] > 0 {
                        grow(&mut lb, &b_box[k - 1]);
                        lc += b_cnt[k - 1];
                    }
                    if fits(lc) {
                        let cost = area(&lb) * lc as f64 + r_area[k];
                        if cost < best.0 || (cost == best.0 && off(lc) < off(best.3)) {
                            best = (cost, axis, k, lc);
                        }
                    }
                }
            }
            if best.0 < f64::MAX {
                let (_, axis, bin_cut, _) = best;
                let scale = (BINS as f32) / (c_hi[axis] - c_lo[axis]);
                let mut l = 0usize;
                let mut r = n;
                while l < r {
                    let i = ids[l];
                    let bx = &boxes[i as usize];
                    let bin = (((bx.0[axis] + bx.1[axis] - c_lo[axis]) * scale) as usize).min(BINS - 1);
                    if bin < bin_cut {
                        l += 1;
                    } else {
                        r -= 1;
                        ids.swap(l, r);
                    }
                }
                (axis, l)
            } else {
                // Coincident centroids or tight depth cap: balanced median partition on widest axis.
                let axis = (0..3).max_by(|&a, &b| (hi[a] - lo[a]).total_cmp(&(hi[b] - lo[b]))).unwrap();
                let mid = n / 2;
                let key = |i: u32| boxes[i as usize].0[axis] + boxes[i as usize].1[axis];
                ids.select_nth_unstable_by(mid, |&a, &b| key(a).total_cmp(&key(b)).then(a.cmp(&b)));
                (axis, mid)
            }
        };
        let first = nodes.len();
        nodes.push(TNode::zeroed());
        nodes.push(TNode::zeroed());
        let (l, r) = ids.split_at_mut(split_k);
        let (rep_l, vol_l) = go(nodes, first, l, boxes, level + 1);
        let (rep_r, vol_r) = go(nodes, first + 1, r, boxes, level + 1);
        let (rep, rep_vol) = if vol_l >= vol_r { (rep_l, vol_l) } else { (rep_r, vol_r) };
        debug_assert!(rep < (1u32 << 30));
        nodes[at] = TNode { lo, a: first as u32, hi, b: (axis as u32 & 3) | (rep << 2) };
        (rep, rep_vol)
    }
    let mut nodes = Vec::with_capacity(boxes.len().saturating_mul(2).max(1));
    nodes.push(TNode::zeroed());
    let mut ids: Vec<u32> = (0..boxes.len() as u32).collect();
    if !ids.is_empty() {
        assert!(least(ids.len()) <= TLAS_DEPTH, "{} placed bodies: more than a tree of {TLAS_DEPTH} levels holds", ids.len());
        go(&mut nodes, 0, &mut ids, boxes, 0);
    }
    nodes
}

impl Scene {
    /// The bodies as they are at `t`, placed at `xf`.
    pub fn place(&mut self, t: f64, xf: &[[f32; 12]]) {
        self.turn_to(t);
        assert_eq!(xf.len(), self.inst_body.len(), "a placement for every placed body");
        self.xf.clear();
        self.xf.extend_from_slice(xf);
        self.place_current();
    }

    /// `place`, the top tree's boxes grown to where the bodies are now and nothing else of it made
    /// again: false, and the tree left, where it no longer holds the same bodies.
    pub(crate) fn place_loosely(&mut self, t: f64, xf: &[[f32; 12]]) -> bool {
        self.turn_to(t);
        assert_eq!(xf.len(), self.inst_body.len(), "a placement for every placed body");
        self.xf.clear();
        self.xf.extend_from_slice(xf);
        self.bounds.clear();
        self.bounds.resize(xf.len(), None);
        let world = self.place_bodies();
        for &(i, lo, hi) in &world {
            self.bounds[i as usize] = Some((lo, hi));
        }
        self.tlas.len() + 1 == 2 * world.len() && refit(&mut self.tlas, &self.bounds)
    }

    /// Where each placed body is in the world, as `place_loosely` last had it.
    pub(crate) fn world_bounds(&self) -> &[Option<Bounds>] {
        &self.bounds
    }

    /// Each body's record for where it is, and its box in the world (none for one of no boxes).
    fn place_bodies(&mut self) -> Vec<(u32, [f32; 3], [f32; 3])> {
        const IDENTITY: [f64; 12] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let count = self.xf.len();
        self.inst.clear();
        self.inst.reserve(count);
        self.to_body.clear();
        self.to_body.reserve(count);
        let mut world = Vec::with_capacity(count);
        for (i, (x, &body)) in self.xf.iter().zip(&self.inst_body).enumerate() {
            let b = &self.placing[self.shown[body as usize] as usize];
            let valid_xf = inverse(x);
            let inv = valid_xf.unwrap_or(IDENTITY);
            let mut m = [[0f32; 4]; 3];
            let mut s = [[0f32; 4]; 3];
            for r in 0..3 {
                for c in 0..3 {
                    let v = inv[r * 4 + c] / b.unit[r];
                    m[r][c] = v as f32;
                    s[r][c] = (v - m[r][c] as f64) as f32;
                }
            }
            self.inst.push(GpuInst {
                m,
                s,
                n: b.n,
                anchor: b.anchor,
                lo: [b.lo[0] as f32, b.lo[1] as f32, b.lo[2] as f32, self.moves.get(i).map_or(0.0, |&m| f32::from(m) * (1.0 + self.turns.get(i).copied().unwrap_or(0.0)))],
                unit: [b.unit[0] as f32, b.unit[1] as f32, b.unit[2] as f32, f32::from(self.placing[body as usize].deforming)],
                root: b.root,
                depth: b.depth,
                la: b.la,
                body,
            });
            self.to_body.push((inv, b.lo, b.unit));
            if b.empty || valid_xf.is_none() {
                continue;
            }
            let mut lo = [f32::MAX; 3];
            let mut hi = [f32::MIN; 3];
            for corner in 0..8 {
                let p: [f64; 3] = std::array::from_fn(|k| if corner >> k & 1 == 1 { b.bounds.1[k] as f64 } else { b.bounds.0[k] as f64 });
                for r in 0..3 {
                    let v = x[r * 4] as f64 * p[0] + x[r * 4 + 1] as f64 * p[1] + x[r * 4 + 2] as f64 * p[2] + x[r * 4 + 3] as f64;
                    lo[r] = lo[r].min((v - 1e-3) as f32);
                    hi[r] = hi[r].max((v + 1e-3) as f32);
                }
            }
            if lo.iter().chain(&hi).all(|v| v.is_finite()) && (0..3).all(|k| lo[k] <= hi[k]) {
                world.push((i as u32, lo, hi));
            }
        }
        world
    }

    pub(crate) fn place_current(&mut self) {
        let world = self.place_bodies();
        let boxes: Vec<_> = world.iter().map(|w| (w.1, w.2)).collect();
        self.tlas = tlas(&boxes);
        if !world.is_empty() {
            for n in &mut self.tlas {
                if n.b == u32::MAX {
                    n.a = world[n.a as usize].0;
                } else {
                    let axis = n.b & 3;
                    let rep = world[(n.b >> 2) as usize].0;
                    n.b = axis | (rep << 2);
                }
            }
        }
    }

    pub fn set_eye(&mut self, eye: [f64; 3]) {
        for (g, body) in self.inst.iter_mut().zip(&self.to_body) {
            for (r, [hi, low]) in eye_in_body(body, eye).into_iter().enumerate() {
                g.m[r][3] = hi;
                g.s[r][3] = low;
            }
        }
    }
}

/// The last column of each instance's two matrices, in row order.
pub(crate) fn eye_in_body((inv, lo, unit): &([f64; 12], [f64; 3], [f64; 3]), eye: [f64; 3]) -> [[f32; 2]; 3] {
    std::array::from_fn(|r| {
        let v = (inv[r * 4] * eye[0] + inv[r * 4 + 1] * eye[1] + inv[r * 4 + 2] * eye[2] + inv[r * 4 + 3] - lo[r]) / unit[r];
        let hi = v as f32;
        [hi, (v - hi as f64) as f32]
    })
}
