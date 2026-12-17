use super::*;

pub(super) const IDENTITY: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

pub(super) const LEAF_BIT: u32 = 1 << 31;

// Sibling pairs sit at (2m, 2m + 1). Branch: a = left child. Leaf: a = first in `order`,
// b = count | LEAF_BIT. Boxes are rounded outward.
#[derive(Clone, Copy)]
#[repr(C, align(32))]
pub(super) struct Node {
    pub(super) lo: [f32; 3],
    pub(super) hi: [f32; 3],
    pub(super) a: u32,
    pub(super) b: u32,
}

pub(super) const EMPTY_NODE: Node = Node { lo: [0.0; 3], hi: [0.0; 3], a: 0, b: LEAF_BIT };

impl Node {
    #[inline]
    pub(super) fn leaf(lo: V3, hi: V3, start: u32, count: u32) -> Node {
        Node { lo: lo.map(to_f32_down), hi: hi.map(to_f32_up), a: start, b: count | LEAF_BIT }
    }

    #[inline]
    pub(super) fn branch(lo: V3, hi: V3, child: u32) -> Node {
        Node { lo: lo.map(to_f32_down), hi: hi.map(to_f32_up), a: child, b: 0 }
    }

    #[inline(always)]
    pub(super) fn is_leaf(&self) -> bool {
        (self.b & LEAF_BIT) != 0
    }

    #[inline(always)]
    pub(super) fn leaf_range(&self) -> (usize, usize) {
        (self.a as usize, (self.b & !LEAF_BIT) as usize)
    }
}

#[derive(Clone, Copy)]
pub(super) struct NodeOriented {
    pub(super) axes: [[f32; 3]; 3],
    pub(super) lo: [f32; 3],
    pub(super) hi: [f32; 3],
}

impl MeshDistance {
    /// Must stay Rayon-free: runs inside `MeshDistance::pseudo`'s `OnceLock::get_or_init`,
    /// which is reached from Rayon workers (`sample`, `probe_max_deviation`, and callers'
    /// `par_iter`s). Entering Rayon here lets the initializing worker steal a sibling query
    /// on the same `MeshDistance` and self-deadlock on the `OnceLock` futex.
    pub(super) fn build_pseudo_normals(&self) -> PseudoNormals {
        let face_n: Vec<V3> = self
            .at
            .iter()
            .map(|v| {
                let n = normal(*v);
                let l = norm(n).max(1e-300);
                n.map(|c| c / l)
            })
            .collect();
        let mut vert_n = vec![[0.0; 3]; self.verts.len()];
        let mut edge_n: Map<(u32, u32), (V3, u32)> = Map::with_capacity_and_hasher(self.tris.len() * 3 / 2, Default::default());
        for (t, n) in self.tris.iter().zip(&face_n) {
            for k in 0..3 {
                let (a, b, c) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
                let (e1, e2) = (sub(self.verts[b as usize], self.verts[a as usize]), sub(self.verts[c as usize], self.verts[a as usize]));
                let ang = libm::acos((dot(e1, e2) / (norm(e1) * norm(e2)).max(1e-300)).clamp(-1.0, 1.0));
                for d in 0..3 {
                    vert_n[a as usize][d] += ang * n[d];
                }
                let e = edge_n.entry((a.min(b), a.max(b))).or_insert(([0.0; 3], 0));
                for d in 0..3 {
                    e.0[d] += n[d];
                }
                e.1 += 1;
            }
        }
        PseudoNormals { face_n, vert_n, edge_n }
    }

    fn count_odd_edges(tris: &[[u32; 3]]) -> usize {
        use rayon::prelude::*;
        if tris.is_empty() {
            return 0;
        }
        let mut edges: Vec<u64> = Vec::with_capacity(tris.len() * 3);
        if tris.len() >= 8_192 {
            edges.par_extend(tris.par_iter().flat_map_iter(|&t| {
                let e = |a: u32, b: u32| ((a.min(b) as u64) << 32) | (a.max(b) as u64);
                [e(t[0], t[1]), e(t[1], t[2]), e(t[2], t[0])]
            }));
            edges.par_sort_unstable();
        } else {
            for &t in tris {
                let e = |a: u32, b: u32| ((a.min(b) as u64) << 32) | (a.max(b) as u64);
                edges.push(e(t[0], t[1]));
                edges.push(e(t[1], t[2]));
                edges.push(e(t[2], t[0]));
            }
            edges.sort_unstable();
        }
        let mut odd = 0usize;
        let mut i = 0usize;
        let len = edges.len();
        while i < len {
            let cur = edges[i];
            let mut j = i + 1;
            while j < len && edges[j] == cur {
                j += 1;
            }
            if (j - i) & 1 == 1 {
                odd += 1;
            }
            i = j;
        }
        odd
    }

    fn dedup_tris(tris_in: &[[V3; 3]], stopped: &(dyn Fn() -> bool + Sync)) -> Option<(Vec<V3>, Vec<[u32; 3]>)> {
        use rayon::prelude::*;
        use std::sync::atomic::{AtomicU32, Ordering};
        if tris_in.len() < 8_192 {
            let mut index: Map<[u64; 3], u32> = Map::with_capacity_and_hasher(tris_in.len(), Default::default());
            let mut verts = Vec::with_capacity(tris_in.len());
            let mut tris = Vec::with_capacity(tris_in.len());
            for (i, t) in tris_in.iter().enumerate() {
                if i % (1 << 16) == 0 && stopped() {
                    return None;
                }
                let ids = t.map(|v| {
                    *index.entry(v.map(|c| (c + 0.0).to_bits())).or_insert_with(|| {
                        verts.push(v);
                        (verts.len() - 1) as u32
                    })
                });
                if ids[0] != ids[1] && ids[1] != ids[2] && ids[0] != ids[2] {
                    tris.push(ids);
                }
            }
            return Some((verts, tris));
        }
        const BUCKETS: usize = 64;
        const CHUNK: usize = 16_384;
        #[inline(always)]
        fn vert_bucket(k: [u64; 3]) -> usize {
            let mut h = k[0].wrapping_mul(0x9e37_79b9_7f4a_7c15);
            h ^= k[1].wrapping_mul(0xbf58_476d_1ce4_e5b9);
            h ^= k[2].wrapping_mul(0x94d0_49bb_1331_11eb);
            ((h ^ (h >> 32)) >> 58) as usize
        }
        let chunk_buckets: Option<Vec<Vec<Vec<([u64; 3], u32)>>>> = tris_in
            .par_chunks(CHUNK)
            .enumerate()
            .map(|(ci, chunk)| {
                if stopped() {
                    return None;
                }
                let mut bs: Vec<Vec<([u64; 3], u32)>> = (0..BUCKETS).map(|_| Vec::with_capacity(chunk.len() * 3 / BUCKETS + 16)).collect();
                let base = ci * CHUNK * 3;
                for (ti, tri) in chunk.iter().enumerate() {
                    let c0 = base + ti * 3;
                    for (vi, &v) in tri.iter().enumerate() {
                        let k = v.map(|c| (c + 0.0).to_bits());
                        bs[vert_bucket(k)].push((k, (c0 + vi) as u32));
                    }
                }
                Some(bs)
            })
            .collect();
        let chunk_buckets = chunk_buckets?;
        let per_bucket: Option<Vec<(Vec<(u32, V3)>, Vec<(u32, u32)>)>> = (0..BUCKETS)
            .into_par_iter()
            .map(|b| {
                if stopped() {
                    return None;
                }
                let total_in: usize = chunk_buckets.iter().map(|cb| cb[b].len()).sum();
                let mut map: Map<[u64; 3], u32> = Map::with_capacity_and_hasher(total_in / 3 + 16, Default::default());
                let mut local_verts = Vec::with_capacity(total_in / 3 + 16);
                let mut pairs = Vec::with_capacity(total_in);
                for cb in &chunk_buckets {
                    for &(k, corner) in &cb[b] {
                        let id = *map.entry(k).or_insert_with(|| {
                            local_verts.push((corner, k.map(f64::from_bits)));
                            (local_verts.len() - 1) as u32
                        });
                        pairs.push((corner, id));
                    }
                }
                Some((local_verts, pairs))
            })
            .collect();
        let per_bucket = per_bucket?;
        let mut offsets = [0u32; BUCKETS + 1];
        for b in 0..BUCKETS {
            offsets[b + 1] = offsets[b] + per_bucket[b].0.len() as u32;
        }
        let n_verts = offsets[BUCKETS] as usize;
        // Preserve exact first-appearance vertex order for bit-identical surface_points() sampling.
        let mut order: Vec<(u32, u32)> = Vec::with_capacity(n_verts);
        for (b, (lv, _)) in per_bucket.iter().enumerate() {
            let off = offsets[b];
            for (li, &(first_corner, _)) in lv.iter().enumerate() {
                order.push((first_corner, off + li as u32));
            }
        }
        order.par_sort_unstable_by_key(|&(c, _)| c);
        let mut remap = vec![0u32; n_verts];
        let mut flat_verts: Vec<V3> = Vec::with_capacity(n_verts);
        for (lv, _) in &per_bucket {
            flat_verts.extend(lv.iter().map(|&(_, v)| v));
        }
        let mut verts = Vec::with_capacity(n_verts);
        for (new_id, &(_, old_id)) in order.iter().enumerate() {
            remap[old_id as usize] = new_id as u32;
            verts.push(flat_verts[old_id as usize]);
        }
        let corner_ids: Vec<AtomicU32> = (0..tris_in.len() * 3).map(|_| AtomicU32::new(0)).collect();
        per_bucket.par_iter().enumerate().for_each(|(b, (_, pairs))| {
            let off = offsets[b];
            for &(corner, lid) in pairs {
                corner_ids[corner as usize].store(remap[(off + lid) as usize], Ordering::Relaxed);
            }
        });
        let tris: Vec<[u32; 3]> = corner_ids
            .par_chunks_exact(3)
            .filter_map(|c| {
                let ids = [c[0].load(Ordering::Relaxed), c[1].load(Ordering::Relaxed), c[2].load(Ordering::Relaxed)];
                (ids[0] != ids[1] && ids[1] != ids[2] && ids[0] != ids[2]).then_some(ids)
            })
            .collect();
        Some((verts, tris))
    }

    pub(super) fn made(tris_in: &[[V3; 3]], timed: bool) -> Option<MeshDistance> {
        let stopped = || timed && ink_kernel::stop::reached();
        let (verts, mut tris) = Self::dedup_tris(tris_in, &stopped)?;
        tris.shrink_to_fit();
        Self::made_indexed(verts, tris, timed, true)
    }

    pub(super) fn made_indexed(verts: Vec<V3>, tris: Vec<[u32; 3]>, timed: bool, check_closed: bool) -> Option<MeshDistance> {
        use rayon::prelude::*;
        let stopped = || timed && ink_kernel::stop::reached();
        if stopped() {
            return None;
        }
        let odd = if check_closed { Self::count_odd_edges(&tris) } else { 0 };
        if stopped() {
            return None;
        }
        let at: Vec<[V3; 3]> =
            if tris.len() >= 8_192 { tris.par_iter().map(|t| t.map(|i| verts[i as usize])).collect() } else { tris.iter().map(|t| t.map(|i| verts[i as usize])).collect() };
        let n_words = at.len().div_ceil(64);
        let mask: Vec<u64> = if at.len() >= 8_192 {
            at.par_chunks(64)
                .map(|chunk| {
                    let mut w = 0u64;
                    for (bit, &[a, b, c]) in chunk.iter().enumerate() {
                        if fits_triangle(a, b, c) {
                            w |= 1u64 << bit;
                        }
                    }
                    w
                })
                .collect()
        } else {
            let mut m = vec![0u64; n_words];
            for (i, &[a, b, c]) in at.iter().enumerate() {
                if fits_triangle(a, b, c) {
                    m[i >> 6] |= 1u64 << (i & 63);
                }
            }
            m
        };
        let last_bits = at.len() & 63;
        let last_full = if last_bits == 0 { u64::MAX } else { (1u64 << last_bits) - 1 };
        let fitting = mask.is_empty() || (mask[..mask.len() - 1].iter().all(|&w| w == u64::MAX) && *mask.last().unwrap() == last_full);
        let fit_mask = if fitting { Vec::new() } else { mask };
        let mut md = MeshDistance {
            at,
            verts,
            tris,
            pseudo: std::sync::OnceLock::new(),
            bounds: EMPTY_BOX,
            nodes: Vec::new(),
            order: Vec::new(),
            turned: Vec::new(),
            closed: check_closed && odd == 0,
            odd,
            fitting,
            fit_mask,
        };
        let mut order: Vec<u32> = (0..md.tris.len() as u32).collect();
        let bounds = |v: &[V3; 3]| (std::array::from_fn(|a| v[0][a].min(v[1][a]).min(v[2][a])), std::array::from_fn(|a| v[0][a].max(v[1][a]).max(v[2][a])));
        let boxes: Vec<(V3, V3)> = if md.at.len() >= 8_192 { md.at.par_iter().map(bounds).collect() } else { md.at.iter().map(bounds).collect() };
        let mut sizes = Map::default();
        let total_nodes = Self::tree_size(order.len(), &mut sizes);
        // Slot 1 is padding so each sibling pair shares a 64-byte cache line.
        let mut nodes = vec![EMPTY_NODE; if total_nodes == 1 { 1 } else { total_nodes + 1 }];
        let bounds = if total_nodes == 1 {
            let (lo, hi) = order.iter().map(|&t| boxes[t as usize]).fold(EMPTY_BOX, box_union);
            nodes[0] = Node::leaf(lo, hi, 0, order.len() as u32);
            (lo, hi)
        } else {
            let (root_slice, rest) = nodes.split_at_mut(2);
            Self::build(&boxes, &mut order, 0, &mut root_slice[0], rest, 2, &sizes, &stopped)
        };
        if stopped() {
            return None;
        }
        (md.bounds, md.nodes, md.order) = (bounds, nodes, order);
        md.turned = md.oriented();
        if stopped() {
            return None;
        }
        Some(md)
    }

    pub(super) fn tree_size(n: usize, sizes: &mut Map<usize, usize>) -> usize {
        if n <= 4 {
            return 1;
        }
        if let Some(&k) = sizes.get(&n) {
            return k;
        }
        let k = 1 + Self::tree_size(n / 2, sizes) + Self::tree_size(n - n / 2, sizes);
        sizes.insert(n, k);
        k
    }

    #[inline]
    pub(super) fn corners(&self, t: u32) -> [V3; 3] {
        self.at[t as usize]
    }

    pub(super) fn build(
        boxes: &[(V3, V3)],
        order: &mut [u32],
        start: usize,
        node_out: &mut Node,
        desc: &mut [Node],
        desc_id: u32,
        sizes: &Map<usize, usize>,
        stopped: &(dyn Fn() -> bool + Sync),
    ) -> (V3, V3) {
        let n = order.len();
        if n > 1 << 12 && stopped() {
            return EMPTY_BOX;
        }
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        let mut clo = [f64::INFINITY; 3];
        let mut chi = [f64::NEG_INFINITY; 3];
        for &t in order.iter() {
            let (tlo, thi) = boxes[t as usize];
            for a in 0..3 {
                lo[a] = lo[a].min(tlo[a]);
                hi[a] = hi[a].max(thi[a]);
                let c = tlo[a] + thi[a];
                clo[a] = clo[a].min(c);
                chi[a] = chi[a].max(c);
            }
        }
        if n <= 4 {
            *node_out = Node::leaf(lo, hi, start as u32, n as u32);
            return (lo, hi);
        }
        let axis = (0..3).max_by(|&a, &b| (chi[a] - clo[a]).total_cmp(&(chi[b] - clo[b]))).unwrap();
        let mid = n / 2;
        if chi[axis] > clo[axis] {
            let key = |t: &u32| boxes[*t as usize].0[axis] + boxes[*t as usize].1[axis];
            order.select_nth_unstable_by(mid, |x, y| key(x).total_cmp(&key(y)).then_with(|| x.cmp(y)));
        }
        let left_size = if mid <= 4 { 1 } else { sizes[&mid] };
        let left_desc = left_size - 1;
        *node_out = Node::branch(lo, hi, desc_id);
        let (lo_o, hi_o) = order.split_at_mut(mid);
        let (children, rest) = desc.split_at_mut(2);
        let (l_node, r_node) = children.split_at_mut(1);
        let (l_desc, r_desc) = rest.split_at_mut(left_desc);
        let l_desc_id = desc_id + 2;
        let r_desc_id = l_desc_id + left_desc as u32;
        if n > 1 << 10 {
            rayon::join(
                || Self::build(boxes, lo_o, start, &mut l_node[0], l_desc, l_desc_id, sizes, stopped),
                || Self::build(boxes, hi_o, start + mid, &mut r_node[0], r_desc, r_desc_id, sizes, stopped),
            );
        } else {
            Self::build(boxes, lo_o, start, &mut l_node[0], l_desc, l_desc_id, sizes, stopped);
            Self::build(boxes, hi_o, start + mid, &mut r_node[0], r_desc, r_desc_id, sizes, stopped);
        }
        (lo, hi)
    }

    pub(super) fn oriented(&self) -> Vec<NodeOriented> {
        use rayon::prelude::*;
        const DIRECT_MAX: u32 = 32;
        let n_nodes = self.nodes.len();
        let area: Vec<f64> = if self.tris.len() >= 8_192 {
            (0..self.tris.len() as u32).into_par_iter().map(|t| norm(normal(self.corners(t)))).collect()
        } else {
            (0..self.tris.len() as u32).map(|t| norm(normal(self.corners(t)))).collect()
        };
        let mut runs = vec![(0u32, 0u32); n_nodes];
        let mut big_tri = vec![u32::MAX; n_nodes];
        for (i, n) in self.nodes.iter().enumerate().rev() {
            if i == 1 && n_nodes > 1 {
                continue;
            }
            if n.is_leaf() {
                let (s, c) = n.leaf_range();
                runs[i] = (s as u32, (s + c) as u32);
                if let Some(&big) = self.order[s..s + c].iter().max_by(|&&x, &&y| area[x as usize].total_cmp(&area[y as usize])) {
                    big_tri[i] = big;
                }
            } else {
                let l = n.a as usize;
                let r = l + 1;
                runs[i] = (runs[l].0, runs[r].1);
                let bl = big_tri[l];
                let br = big_tri[r];
                big_tri[i] = match (bl == u32::MAX, br == u32::MAX) {
                    (true, true) => u32::MAX,
                    (true, false) => br,
                    (false, true) => bl,
                    (false, false) => {
                        if area[bl as usize].total_cmp(&area[br as usize]) == std::cmp::Ordering::Greater {
                            bl
                        } else {
                            br
                        }
                    }
                };
            }
        }
        let slack = self.slack();
        let empty = NodeOriented { axes: IDENTITY, lo: [f32::INFINITY; 3], hi: [f32::NEG_INFINITY; 3] };
        let direct = |i: usize| {
            let (s, e) = runs[i];
            if (1..=DIRECT_MAX).contains(&(e - s)) && big_tri[i] != u32::MAX {
                self.node_turned_to(&self.nodes[i], &self.order[s as usize..e as usize], big_tri[i], slack)
            } else {
                empty
            }
        };
        let mut turned: Vec<_> = if n_nodes >= 2048 { (0..n_nodes).into_par_iter().map(direct).collect() } else { (0..n_nodes).map(direct).collect() };
        for i in (0..n_nodes).rev() {
            if i == 1 && n_nodes > 1 {
                continue;
            }
            let (s, e) = runs[i];
            if e - s <= DIRECT_MAX || big_tri[i] == u32::MAX {
                continue;
            }
            let n = self.nodes[i];
            let l = n.a as usize;
            let r = l + 1;
            turned[i] = self.node_turned_from_children(&n, big_tri[i], &self.nodes[l], &turned[l], &self.nodes[r], &turned[r], slack);
        }
        turned
    }

    fn node_turned_from_children(&self, node: &Node, big: u32, nl: &Node, ol: &NodeOriented, nr: &Node, or: &NodeOriented, slack: f64) -> NodeOriented {
        let unbounded = NodeOriented { axes: IDENTITY, lo: [f32::NEG_INFINITY; 3], hi: [f32::INFINITY; 3] };
        let Some(centre) = Self::node_centre(node) else {
            return unbounded;
        };
        let axes_f32: [[f32; 3]; 3] = self.tri_axes(big).map(|u| u.map(|x| x as f32));
        let axes_f64: [V3; 3] = axes_f32.map(|u| u.map(|x| x as f64));
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for (nc, oc) in [(nl, ol), (nr, or)] {
            let Some(cc) = Self::node_centre(nc) else {
                return unbounded;
            };
            if !(oc.lo.iter().chain(&oc.hi).all(|x| x.is_finite())) {
                return unbounded;
            }
            let dc = sub(cc, centre);
            let h_aabb = [0.5 * (nc.hi[0] as f64 - nc.lo[0] as f64), 0.5 * (nc.hi[1] as f64 - nc.lo[1] as f64), 0.5 * (nc.hi[2] as f64 - nc.lo[2] as f64)];
            let obb_rad =
                (oc.lo[0] as f64).abs().max((oc.hi[0] as f64).abs()) + (oc.lo[1] as f64).abs().max((oc.hi[1] as f64).abs()) + (oc.lo[2] as f64).abs().max((oc.hi[2] as f64).abs());
            let dc_mag = dc[0].abs() + dc[1].abs() + dc[2].abs();
            for a in 0..3 {
                let u = axes_f64[a];
                let mid = dot(u, dc);
                let rad_aabb = u[0].abs() * h_aabb[0] + u[1].abs() * h_aabb[1] + u[2].abs() * h_aabb[2];
                let pad_aabb = 16.0 * f64::EPSILON * (mid.abs() + rad_aabb + dc_mag) + slack;
                let a_lo = mid - rad_aabb - pad_aabb;
                let a_hi = mid + rad_aabb + pad_aabb;
                let mut o_lo = mid;
                let mut o_hi = mid;
                for b in 0..3 {
                    let p = u[0] * oc.axes[b][0] as f64 + u[1] * oc.axes[b][1] as f64 + u[2] * oc.axes[b][2] as f64;
                    let x0 = oc.lo[b] as f64 * p;
                    let x1 = oc.hi[b] as f64 * p;
                    o_lo += x0.min(x1);
                    o_hi += x0.max(x1);
                }
                let pad_obb = 2e-5 * obb_rad + 16.0 * f64::EPSILON * (mid.abs() + obb_rad + dc_mag) + slack;
                o_lo -= pad_obb;
                o_hi += pad_obb;
                let (c_lo, c_hi) = if a_lo.max(o_lo) <= a_hi.min(o_hi) { (a_lo.max(o_lo), a_hi.min(o_hi)) } else { (a_lo, a_hi) };
                if !(c_lo.is_finite() && c_hi.is_finite()) {
                    return unbounded;
                }
                lo[a] = lo[a].min(c_lo);
                hi[a] = hi[a].max(c_hi);
            }
        }
        NodeOriented { axes: axes_f32, lo: lo.map(|x| to_f32_down(x - slack)), hi: hi.map(|x| to_f32_up(x + slack)) }
    }

    pub(super) fn tri_axes(&self, big: u32) -> [V3; 3] {
        let v = self.corners(big);
        let len = |k: usize| norm(sub(v[(k + 1) % 3], v[k]));
        let k = (0..3).max_by(|&x, &y| len(x).total_cmp(&len(y))).unwrap();
        direction(sub(v[(k + 1) % 3], v[k]))
            .and_then(|u| {
                // A closed-form pair perpendicular to u keeps the axes orthonormal even when a
                // collinear triangle's normal is rounding noise.
                let min_axis = (0..3).min_by(|&x, &y| u[x].abs().total_cmp(&u[y].abs())).unwrap();
                let mut e = [0.0; 3];
                e[min_axis] = 1.0;
                let w = direction(cross(u, e))?;
                let t = cross(u, w);
                let n = normal(v);
                let (nw, nt) = (dot(n, w), dot(n, t));
                let n = direction(std::array::from_fn(|a| nw * w[a] + nt * t[a])).unwrap_or(w);
                let c = cross(n, u);
                let axes = [u, n, c];
                let ok = dot(u, n).abs() <= 1e-14 && dot(u, c).abs() <= 1e-14 && dot(n, c).abs() <= 1e-14 && axes.iter().all(|&x| (norm(x) - 1.0).abs() <= 1e-14);
                ok.then_some(axes)
            })
            .unwrap_or([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]])
    }

    #[inline(always)]
    pub(super) fn node_centre(n: &Node) -> Option<V3> {
        let c = [0.5 * (n.lo[0] as f64 + n.hi[0] as f64), 0.5 * (n.lo[1] as f64 + n.hi[1] as f64), 0.5 * (n.lo[2] as f64 + n.hi[2] as f64)];
        // Finite f32 sums cannot overflow f64: non-finite means some bound is.
        (c[0] + c[1] + c[2]).is_finite().then_some(c)
    }

    pub(super) fn node_turned_to(&self, node: &Node, ts: &[u32], big: u32, slack: f64) -> NodeOriented {
        let Some(centre) = Self::node_centre(node) else {
            return NodeOriented { axes: IDENTITY, lo: [f32::NEG_INFINITY; 3], hi: [f32::INFINITY; 3] };
        };
        let axes_f32: [[f32; 3]; 3] = self.tri_axes(big).map(|u| u.map(|x| x as f32));
        let axes_f64: [V3; 3] = axes_f32.map(|u| u.map(|x| x as f64));
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for &t in ts {
            for c in self.corners(t) {
                let d = sub(c, centre);
                for a in 0..3 {
                    let x = dot(axes_f64[a], d);
                    lo[a] = lo[a].min(x);
                    hi[a] = hi[a].max(x);
                }
            }
        }
        NodeOriented { axes: axes_f32, lo: lo.map(|x| to_f32_down(x - slack)), hi: hi.map(|x| to_f32_up(x + slack)) }
    }

    pub(super) fn slack(&self) -> f64 {
        let mag = if self.tris.is_empty() { 0.0 } else { self.bounds.0.into_iter().chain(self.bounds.1).fold(0.0f64, |m, x| m.max(x.abs())) };
        1e-12 * (1.0 + mag)
    }

    pub(super) fn turned_boxes(&self) -> Vec<TriBox> {
        use rayon::prelude::*;
        let slack = self.slack();
        self.order
            .par_iter()
            .map(|&t| {
                let axes_f32: [[f32; 3]; 3] = self.tri_axes(t).map(|u| u.map(|x| x as f32));
                let axes_f64: [V3; 3] = axes_f32.map(|u| u.map(|x| x as f64));
                let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
                for c in self.corners(t) {
                    for a in 0..3 {
                        let x = dot(axes_f64[a], c);
                        lo[a] = lo[a].min(x);
                        hi[a] = hi[a].max(x);
                    }
                }
                TriBox { axes: axes_f32, lo: lo.map(|x| x - slack), hi: hi.map(|x| x + slack), t }
            })
            .collect()
    }

    #[inline(always)]
    pub(super) fn node_aabb_d2(n: &Node, p: V3) -> f64 {
        let mut aa = 0.0;
        for a in 0..3 {
            let d = fmax64(fmax64(n.lo[a] as f64 - p[a], p[a] - n.hi[a] as f64), 0.0);
            aa += d * d;
        }
        aa
    }

    // The farthest corner of n's box from q: every triangle under n is within it.
    #[inline(always)]
    pub(super) fn node_far(n: &Node, q: V3) -> f64 {
        let mut f = 0.0;
        for a in 0..3 {
            let d = fmax64((q[a] - n.lo[a] as f64).abs(), (n.hi[a] as f64 - q[a]).abs());
            f += d * d;
        }
        f.sqrt() * (1.0 + 1e-9)
    }

    #[inline(always)]
    pub(super) fn node_obb_d2(&self, id: u32, n: &Node, p: V3, slack: f64) -> f64 {
        let Some(c) = Self::node_centre(n) else {
            return 0.0;
        };
        let o = &self.turned[id as usize];
        let dp = [p[0] - c[0], p[1] - c[1], p[2] - c[2]];
        let mut oo = 0.0;
        for a in 0..3 {
            let u = o.axes[a];
            let x = u[0] as f64 * dp[0] + u[1] as f64 * dp[1] + u[2] as f64 * dp[2];
            let e = fmax64(fmax64(o.lo[a] as f64 - x, x - o.hi[a] as f64) - slack, 0.0);
            oo += e * e;
        }
        oo * (1.0 - 2e-6)
    }

    #[inline(always)]
    pub(super) fn node_obb_box_d2(&self, id: u32, n: &Node, b: &Block) -> f64 {
        let Some(c) = Self::node_centre(n) else {
            return 0.0;
        };
        let o = &self.turned[id as usize];
        let dp = [b.c[0] - c[0], b.c[1] - c[1], b.c[2] - c[2]];
        let mut oo = 0.0;
        for a in 0..3 {
            let u = [o.axes[a][0] as f64, o.axes[a][1] as f64, o.axes[a][2] as f64];
            let x = u[0] * dp[0] + u[1] * dp[1] + u[2] * dp[2];
            let r = u[0].abs() * b.half[0] + u[1].abs() * b.half[1] + u[2].abs() * b.half[2];
            let e = fmax64(fmax64(o.lo[a] as f64 - x, x - o.hi[a] as f64) - r - b.slack, 0.0);
            oo += e * e;
        }
        oo * (1.0 - 2e-6)
    }
}
