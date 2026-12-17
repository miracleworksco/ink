use super::*;

pub(super) const DIRECT_MAX: usize = 4;

pub(super) enum Gathered {
    Overflow,
    Direct([u32; DIRECT_MAX], usize),
    Lanes,
}

impl MeshDistance {
    #[cfg(test)]
    pub(super) fn closest(&self, p: V3) -> (f64, V3, u32, u8) {
        self.closest_within(p, f64::INFINITY)
    }

    pub(super) fn closest_within(&self, p: V3, reach: f64) -> (f64, V3, u32, u8) {
        self.closest_from(p, (reach * reach * (1.0 + 1e-9), [0.0; 3], 0u32, 0u8))
    }

    pub(super) fn closest_from(&self, p: V3, mut best: (f64, V3, u32, u8)) -> (f64, V3, u32, u8) {
        let slack = 1e-12 * (1.0 + p.iter().fold(0.0f64, |m, x| m.max(x.abs())));
        let mut stack = [(0.0f64, 0u32); 64];
        let mut sp = 0usize;
        let root = &self.nodes[0];
        let mut d0 = Self::node_aabb_d2(root, p);
        if d0 < best.0 {
            d0 = fmax64(d0, self.node_obb_d2(0, root, p, slack));
            if d0 < best.0 {
                stack[0] = (d0, 0);
                sp = 1;
            }
        }
        while sp > 0 {
            sp -= 1;
            let (d, id) = stack[sp];
            if d >= best.0 {
                continue;
            }
            let n = self.nodes[id as usize];
            if n.is_leaf() {
                let (start, count) = n.leaf_range();
                for &t in &self.order[start..start + count] {
                    let hit = self.triangle_hit(p, t);
                    if hit.0 < best.0 {
                        best = hit;
                    }
                }
            } else {
                let c = n.a;
                let (nl, nr) = (&self.nodes[c as usize], &self.nodes[c as usize + 1]);
                let mut dl = Self::node_aabb_d2(nl, p);
                let mut dr = Self::node_aabb_d2(nr, p);
                if dl < best.0 {
                    dl = fmax64(dl, self.node_obb_d2(c, nl, p, slack));
                }
                if dr < best.0 {
                    dr = fmax64(dr, self.node_obb_d2(c + 1, nr, p, slack));
                }
                let far_first = if dl < dr { [(dr, c + 1), (dl, c)] } else { [(dl, c), (dr, c + 1)] };
                for (d, id) in far_first {
                    if d < best.0 {
                        stack[sp] = (d, id);
                        sp += 1;
                    }
                }
            }
        }
        best
    }

    pub(super) fn gather_from_tree(
        &self,
        all: &[TriBox],
        b: &Block,
        reach: f64,
        w: &Witness,
        limit: usize,
        near: &mut Vec<(f32, u32)>,
        bins: &mut Vec<u8>,
        sorted: &mut Vec<u32>,
        out: &mut BoxesF32,
    ) -> Gathered {
        let reach = reach + b.slack;
        let r2 = reach * reach;
        near.clear();
        let mut stack = [0u32; 64];
        let mut sp = 1usize;
        while sp > 0 {
            sp -= 1;
            let id = stack[sp];
            let n = self.nodes[id as usize];
            let mut apart = 0.0;
            for k in 0..3 {
                let d = fmax64(fmax64(n.lo[k] as f64 - b.hi[k], b.lo[k] - n.hi[k] as f64), 0.0);
                apart += d * d;
            }
            if apart > r2 || self.node_obb_box_d2(id, &n, b) > r2 {
                continue;
            }
            let d2 = fmax64(Self::node_aabb_d2(&n, b.c), self.node_obb_d2(id, &n, b.c, b.slack));
            if w.beyond(b, d2.sqrt(), Self::node_far(&n, w.q)) {
                continue;
            }
            if !n.is_leaf() {
                stack[sp] = n.a;
                stack[sp + 1] = n.a + 1;
                sp += 2;
                continue;
            }
            let (start, count) = n.leaf_range();
            for (k, tb) in all[start..start + count].iter().enumerate() {
                let (boxed, at) = tri_box_d2(tb, b.c, b.half);
                if boxed <= r2 {
                    if near.len() == limit {
                        return Gathered::Overflow;
                    }
                    near.push((f32_lo(at.min(f32::MAX as f64)), (start + k) as u32));
                }
            }
        }
        if near.len() <= DIRECT_MAX {
            let mut ts = [0u32; DIRECT_MAX];
            for (i, &(_, k)) in near.iter().enumerate() {
                ts[i] = all[k as usize].t;
            }
            return Gathered::Direct(ts, near.len());
        }
        bin_sort(near, bins, sorted, &mut out.lane_key, 1.0);
        out.anchor = b.c;
        out.pad = b.slack + 1e-6 * b.r;
        out.pack_lanes(sorted, |k| {
            let tb = &all[k as usize];
            let (mut lo, mut hi) = ([0.0f32; 3], [0.0f32; 3]);
            for a in 0..3 {
                let u = tb.axes[a];
                let shift = u[0] as f64 * b.c[0] + u[1] as f64 * b.c[1] + u[2] as f64 * b.c[2];
                let lo_rel = tb.lo[a] - shift;
                let hi_rel = tb.hi[a] - shift;
                let eps = 16.0 * f32::EPSILON as f64 * (lo_rel.abs().max(hi_rel.abs()) + b.r) + b.slack;
                lo[a] = (lo_rel - eps).min(f32::MAX as f64) as f32;
                hi[a] = (hi_rel + eps).max(f32::MIN as f64) as f32;
            }
            (tb.axes, lo, hi, tb.t)
        });
        Gathered::Lanes
    }

    pub(super) fn gather_sub(
        parent: &Block,
        src: &BoxesF32,
        b: &Block,
        reach: f64,
        w: &Witness,
        near: &mut Vec<(f32, u32)>,
        bins: &mut Vec<u8>,
        sorted: &mut Vec<u32>,
        dst: &mut BoxesF32,
    ) -> Gathered {
        let reach = reach + b.slack;
        src.near(parent, b, reach, w, near);
        if near.len() > MOST {
            return Gathered::Overflow;
        }
        if near.len() <= DIRECT_MAX {
            let mut ts = [0u32; DIRECT_MAX];
            for (i, &(_, k)) in near.iter().enumerate() {
                ts[i] = src.lanes[k as usize / LW].t[k as usize % LW];
            }
            return Gathered::Direct(ts, near.len());
        }
        bin_sort(near, bins, sorted, &mut dst.lane_key, 1.0 - 3e-6);
        dst.anchor = src.anchor;
        dst.pad = src.pad.max(b.slack + 1e-6 * b.r);
        dst.pack_lanes(sorted, |k| {
            let (s, i) = (&src.lanes[k as usize / LW], k as usize % LW);
            let axes = std::array::from_fn(|a| [s.axes[a].ux[i], s.axes[a].uy[i], s.axes[a].uz[i]]);
            let lo = std::array::from_fn(|a| s.axes[a].lo[i]);
            let hi = std::array::from_fn(|a| s.axes[a].hi[i]);
            (axes, lo, hi, s.t[i])
        });
        Gathered::Lanes
    }

    // One pass bounds every lane in the window and keeps the nearest box; that triangle is
    // measured first, so the second pass measures only boxes within its distance.
    pub(super) fn scan_point(&self, b: &Block, near: &BoxesF32, p: V3, mut best: (f64, u32), lane_d2: &mut Vec<[f32; LW]>) -> (f64, u32) {
        let pc = norm(sub(p, b.c));
        let root = best.0.sqrt();
        let key_limit = f32_hi((root + pc) * (1.0 + 4e-6) + near.pad);
        let nlanes = count_at_most(&near.lane_key, key_limit);
        if nlanes == 0 {
            return best;
        }
        let mut most = most_f32(best.0, near.pad);
        let dp = [(p[0] - near.anchor[0]) as f32, (p[1] - near.anchor[1]) as f32, (p[2] - near.anchor[2]) as f32];
        if lane_d2.len() < nlanes {
            lane_d2.resize(nlanes, [0.0; LW]);
        }
        let (least, least_at) = scan_lanes(&near.lanes[..nlanes], dp, &mut lane_d2[..nlanes]);
        let j = (0..LW).fold(0, |m, j| if least[j] < least[m] { j } else { m });
        let first = (least[j] <= most).then(|| near.lanes[least_at[j] as usize].t[j]);
        if let Some(t) = first.filter(|&t| t != best.1) {
            let d2 = self.triangle_hit(p, t).0;
            if d2 < best.0 {
                best = (d2, t);
                most = most_f32(d2, near.pad);
            }
        }
        for (l, d2) in near.lanes[..nlanes].iter().zip(lane_d2.iter()) {
            let mut m = 0u32;
            for j in 0..LW {
                m |= ((d2[j] <= most) as u32) << j;
            }
            while m != 0 {
                let j = m.trailing_zeros() as usize;
                m &= m - 1;
                let t = l.t[j];
                if d2[j] > most || t == best.1 || Some(t) == first {
                    continue;
                }
                let d2 = self.triangle_hit(p, t).0;
                if d2 < best.0 {
                    best = (d2, t);
                    most = most_f32(d2, near.pad);
                }
            }
        }
        best
    }

    // The centre's hit point witnesses the whole block; its farthest corner bounds every point.
    #[cfg(test)]
    pub(super) fn block_reach(&self, b: &Block, centre: (f64, u32)) -> f64 {
        self.block_reach_and_witness(b, centre).0
    }

    pub(super) fn block_reach_and_witness(&self, b: &Block, centre: (f64, u32)) -> (f64, Witness) {
        let (d2, q, _, _) = self.triangle_hit(b.c, centre.1);
        let corners = self.corners(centre.1);
        let off = Witness::off(b, q, corners);
        let farthest: V3 = std::array::from_fn(|a| (b.lo[a] - q[a]).abs().max((b.hi[a] - q[a]).abs()));
        let reach = (norm(farthest).min(centre.0.sqrt() + b.r) + off) * (1.0 + 1e-9);
        let w = Witness::of(b, d2, q, corners);
        (reach, w)
    }

    pub(super) fn closest_seeded(&self, p: V3, t: u32) -> (f64, u32) {
        let (d2, _, t, _) = self.closest_from(p, self.triangle_hit(p, t));
        (d2, t)
    }

    #[inline]
    pub(super) fn triangle_hit(&self, p: V3, t: u32) -> (f64, V3, u32, u8) {
        let [a, b, c] = self.corners(t);
        let (q, feat) = if self.fitting || (self.fit_mask[t as usize >> 6] >> (t & 63)) & 1 != 0 {
            closest_on_fitting(p, a, b, c)
        } else {
            #[cfg(test)]
            MEASURED.with(|m| m.set(m.get() + 1));
            closest_on_triangle_scaled(p, a, b, c)
        };
        let d = sub(p, q);
        (dot(d, d), q, t, feat)
    }
}
