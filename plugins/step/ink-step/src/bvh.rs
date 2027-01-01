//! Compact flat-array triangle BVH for exact point-to-mesh distance queries
//! (Gate 2B Ink->STEP) and exact ray-parity inside/outside queries (STEP->Ink import).

use crate::math::{cross3, dot3};

/// Axis-aligned bounding box.
#[derive(Clone, Copy, Debug)]
struct Aabb {
    min: [f64; 3],
    max: [f64; 3],
}

impl Aabb {
    const EMPTY: Self = Self { min: [f64::INFINITY; 3], max: [f64::NEG_INFINITY; 3] };

    #[inline]
    fn from_tri(tri: &[[f64; 3]; 3]) -> Self {
        Self {
            min: [tri[0][0].min(tri[1][0]).min(tri[2][0]), tri[0][1].min(tri[1][1]).min(tri[2][1]), tri[0][2].min(tri[1][2]).min(tri[2][2])],
            max: [tri[0][0].max(tri[1][0]).max(tri[2][0]), tri[0][1].max(tri[1][1]).max(tri[2][1]), tri[0][2].max(tri[1][2]).max(tri[2][2])],
        }
    }

    #[inline]
    fn union(self, other: Self) -> Self {
        Self {
            min: [self.min[0].min(other.min[0]), self.min[1].min(other.min[1]), self.min[2].min(other.min[2])],
            max: [self.max[0].max(other.max[0]), self.max[1].max(other.max[1]), self.max[2].max(other.max[2])],
        }
    }

    #[inline]
    fn expand_point(&mut self, p: [f64; 3]) {
        self.min[0] = self.min[0].min(p[0]);
        self.min[1] = self.min[1].min(p[1]);
        self.min[2] = self.min[2].min(p[2]);
        self.max[0] = self.max[0].max(p[0]);
        self.max[1] = self.max[1].max(p[1]);
        self.max[2] = self.max[2].max(p[2]);
    }

    #[inline]
    fn dist_sq_to_point(&self, p: [f64; 3]) -> f64 {
        let dx = if p[0] < self.min[0] {
            self.min[0] - p[0]
        } else if p[0] > self.max[0] {
            p[0] - self.max[0]
        } else {
            0.0
        };
        let dy = if p[1] < self.min[1] {
            self.min[1] - p[1]
        } else if p[1] > self.max[1] {
            p[1] - self.max[1]
        } else {
            0.0
        };
        let dz = if p[2] < self.min[2] {
            self.min[2] - p[2]
        } else if p[2] > self.max[2] {
            p[2] - self.max[2]
        } else {
            0.0
        };
        dx * dx + dy * dy + dz * dz
    }

    #[inline]
    fn ray_hits(&self, orig: [f64; 3], dir: [f64; 3]) -> bool {
        let mut tmin = 0.0_f64;
        let mut tmax = f64::INFINITY;
        for k in 0..3 {
            if dir[k].abs() < 1e-18 {
                if orig[k] < self.min[k] || orig[k] > self.max[k] {
                    return false;
                }
                continue;
            }
            let inv = 1.0 / dir[k];
            let t0 = (self.min[k] - orig[k]) * inv;
            let t1 = (self.max[k] - orig[k]) * inv;
            let (lo, hi) = if t0 <= t1 { (t0, t1) } else { (t1, t0) };
            tmin = tmin.max(lo);
            tmax = tmax.min(hi);
            if tmax < tmin {
                return false;
            }
        }
        tmax > 1e-9
    }
}

struct Node {
    bounds: Aabb,
    /// When `count > 0`, leaf covering `tris[left_or_first .. left_or_first + count]`.
    /// When `count == 0`, internal node with children `left_or_first` and `left_or_first + 1`.
    left_or_first: u32,
    count: u32,
}

/// Flat-array bounding volume hierarchy over a triangle soup.
pub struct TriBvh {
    tris: Vec<[[f64; 3]; 3]>,
    /// Where each stood in the list the tree was built from.
    order: Vec<u32>,
    nodes: Vec<Node>,
}

impl TriBvh {
    pub fn build(tris: Vec<[[f64; 3]; 3]>) -> Self {
        if tris.is_empty() {
            return Self { tris, order: Vec::new(), nodes: Vec::new() };
        }
        let n = tris.len();
        let mut items: Vec<(usize, Aabb, [f64; 3])> = tris
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let bb = Aabb::from_tri(t);
                let c = [(t[0][0] + t[1][0] + t[2][0]) * (1.0 / 3.0), (t[0][1] + t[1][1] + t[2][1]) * (1.0 / 3.0), (t[0][2] + t[1][2] + t[2][2]) * (1.0 / 3.0)];
                (i, bb, c)
            })
            .collect();
        let mut nodes = Vec::with_capacity(n * 2);
        nodes.push(Node { bounds: Aabb::EMPTY, left_or_first: 0, count: n as u32 });
        Self::build_node(0, &mut items, 0, n, &mut nodes);
        let ordered_tris: Vec<[[f64; 3]; 3]> = items.iter().map(|(i, _, _)| tris[*i]).collect();
        Self { tris: ordered_tris, order: items.iter().map(|i| i.0 as u32).collect(), nodes }
    }

    fn build_node(node_idx: usize, items: &mut [(usize, Aabb, [f64; 3])], start: usize, end: usize, nodes: &mut Vec<Node>) {
        let mut bb = Aabb::EMPTY;
        let mut cbb = Aabb::EMPTY;
        for item in &items[start..end] {
            bb = bb.union(item.1);
            cbb.expand_point(item.2);
        }
        let count = end - start;
        nodes[node_idx].bounds = bb;
        if count <= 4 {
            nodes[node_idx].left_or_first = start as u32;
            nodes[node_idx].count = count as u32;
            return;
        }
        let ext = [cbb.max[0] - cbb.min[0], cbb.max[1] - cbb.min[1], cbb.max[2] - cbb.min[2]];
        let axis = if ext[0] >= ext[1] && ext[0] >= ext[2] {
            0
        } else if ext[1] >= ext[2] {
            1
        } else {
            2
        };
        if ext[axis] <= 1e-12 {
            nodes[node_idx].left_or_first = start as u32;
            nodes[node_idx].count = count as u32;
            return;
        }
        let mid = start + count / 2;
        items[start..end].select_nth_unstable_by(mid - start, |a, b| a.2[axis].total_cmp(&b.2[axis]));

        let left_idx = nodes.len();
        nodes.push(Node { bounds: Aabb::EMPTY, left_or_first: 0, count: 0 });
        nodes.push(Node { bounds: Aabb::EMPTY, left_or_first: 0, count: 0 });
        nodes[node_idx].left_or_first = left_idx as u32;
        nodes[node_idx].count = 0;

        Self::build_node(left_idx, items, start, mid, nodes);
        Self::build_node(left_idx + 1, items, mid, end, nodes);
    }

    /// Exact minimum Euclidean distance from `p` to any triangle in the BVH.
    pub fn min_dist(&self, p: [f64; 3]) -> f64 {
        if self.nodes.is_empty() {
            return f64::INFINITY;
        }
        let mut best_sq = f64::INFINITY;
        let mut stack = Vec::with_capacity(64);
        stack.push((0usize, self.nodes[0].bounds.dist_sq_to_point(p)));

        while let Some((ni, lower_sq)) = stack.pop() {
            if lower_sq >= best_sq {
                continue;
            }
            let node = &self.nodes[ni];
            if node.count > 0 {
                let first = node.left_or_first as usize;
                let end = first + node.count as usize;
                for &tri in &self.tris[first..end] {
                    let d2 = point_to_tri_dist_sq(p, tri);
                    if d2 < best_sq {
                        best_sq = d2;
                    }
                }
            } else {
                let l = node.left_or_first as usize;
                let r = l + 1;
                let dl = self.nodes[l].bounds.dist_sq_to_point(p);
                let dr = self.nodes[r].bounds.dist_sq_to_point(p);
                // Push farther child first so closer child is popped first for tighter pruning.
                if dl < dr {
                    if dr < best_sq {
                        stack.push((r, dr));
                    }
                    if dl < best_sq {
                        stack.push((l, dl));
                    }
                } else {
                    if dl < best_sq {
                        stack.push((l, dl));
                    }
                    if dr < best_sq {
                        stack.push((r, dr));
                    }
                }
            }
        }
        best_sq.sqrt()
    }

    /// Count ray hits (`t > 1e-9`) using Möller-Trumbore with BVH slab culling.
    pub fn ray_hit_count(&self, orig: [f64; 3], dir: [f64; 3]) -> usize {
        let mut hits = 0usize;
        self.each_hit(orig, dir, |_, _| hits += 1);
        hits
    }

    /// Every hit of a ray, unsorted: how far along it, and which triangle of those the tree was
    /// built from.
    pub fn ray_hits(&self, orig: [f64; 3], dir: [f64; 3]) -> Vec<(f64, usize)> {
        let mut hits = Vec::new();
        self.each_hit(orig, dir, |t, tri| hits.push((t, tri)));
        hits
    }

    #[inline]
    fn each_hit(&self, orig: [f64; 3], dir: [f64; 3], mut found: impl FnMut(f64, usize)) {
        if self.nodes.is_empty() || !self.nodes[0].bounds.ray_hits(orig, dir) {
            return;
        }
        let mut stack = Vec::with_capacity(64);
        stack.push(0usize);
        while let Some(ni) = stack.pop() {
            let node = &self.nodes[ni];
            if node.count > 0 {
                let first = node.left_or_first as usize;
                let end = first + node.count as usize;
                for i in first..end {
                    if let Some(t) = ray_tri_hit(orig, dir, self.tris[i]) {
                        found(t, self.order[i] as usize);
                    }
                }
            } else {
                let l = node.left_or_first as usize;
                let r = l + 1;
                if self.nodes[r].bounds.ray_hits(orig, dir) {
                    stack.push(r);
                }
                if self.nodes[l].bounds.ray_hits(orig, dir) {
                    stack.push(l);
                }
            }
        }
    }

    /// Point-in-solid test via 3 irrational-direction ray-parity majority vote.
    pub fn point_inside(&self, pt: [f64; 3]) -> bool {
        if self.nodes.is_empty() {
            return false;
        }
        // Fast AABB reject: outside root bounds is guaranteed outside solid.
        let root = &self.nodes[0].bounds;
        if pt[0] < root.min[0] || pt[0] > root.max[0] || pt[1] < root.min[1] || pt[1] > root.max[1] || pt[2] < root.min[2] || pt[2] > root.max[2] {
            return false;
        }
        const DIRS: [[f64; 3]; 3] = [
            [0.873_495_099_139_147_5, 0.391_892_384_933_442_6, 0.290_033_362_493_556_2],
            [-0.412_891_358_786_532_3, 0.781_235_011_240_765_4, 0.468_172_266_657_740_4],
            [0.231_874_103_465_552_2, -0.519_283_707_761_125_2, 0.822_567_312_293_947_4],
        ];
        let odd = |i: usize| self.ray_hit_count(pt, DIRS[i]) % 2 == 1;
        let (a, b) = (odd(0), odd(1));
        if a == b { a } else { odd(2) }
    }
}

#[inline]
pub fn point_to_tri_dist_sq(p: [f64; 3], tri: [[f64; 3]; 3]) -> f64 {
    let a = tri[0];
    let b = tri[1];
    let c = tri[2];
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let ap = [p[0] - a[0], p[1] - a[1], p[2] - a[2]];

    let d1 = dot3(ab, ap);
    let d2 = dot3(ac, ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return dot3(ap, ap);
    }
    let bp = [p[0] - b[0], p[1] - b[1], p[2] - b[2]];
    let d3 = dot3(ab, bp);
    let d4 = dot3(ac, bp);
    if d3 >= 0.0 && d4 <= d3 {
        return dot3(bp, bp);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        let q = [a[0] + v * ab[0], a[1] + v * ab[1], a[2] + v * ab[2]];
        let d = [p[0] - q[0], p[1] - q[1], p[2] - q[2]];
        return dot3(d, d);
    }
    let cp = [p[0] - c[0], p[1] - c[1], p[2] - c[2]];
    let d5 = dot3(ab, cp);
    let d6 = dot3(ac, cp);
    if d6 >= 0.0 && d5 <= d6 {
        return dot3(cp, cp);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        let q = [a[0] + w * ac[0], a[1] + w * ac[1], a[2] + w * ac[2]];
        let d = [p[0] - q[0], p[1] - q[1], p[2] - q[2]];
        return dot3(d, d);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        let q = [b[0] + w * (c[0] - b[0]), b[1] + w * (c[1] - b[1]), b[2] + w * (c[2] - b[2])];
        let d = [p[0] - q[0], p[1] - q[1], p[2] - q[2]];
        return dot3(d, d);
    }
    let denom = 1.0 / (va + vb + vc);
    let v = vb * denom;
    let w = vc * denom;
    let q = [a[0] + ab[0] * v + ac[0] * w, a[1] + ab[1] * v + ac[1] * w, a[2] + ab[2] * v + ac[2] * w];
    let d = [p[0] - q[0], p[1] - q[1], p[2] - q[2]];
    dot3(d, d)
}

#[inline]
fn ray_tri_hit(orig: [f64; 3], dir: [f64; 3], tri: [[f64; 3]; 3]) -> Option<f64> {
    let e1 = [tri[1][0] - tri[0][0], tri[1][1] - tri[0][1], tri[1][2] - tri[0][2]];
    let e2 = [tri[2][0] - tri[0][0], tri[2][1] - tri[0][1], tri[2][2] - tri[0][2]];
    let pvec = cross3(dir, e2);
    let det = dot3(e1, pvec);
    if det.abs() < 1e-12 {
        return None;
    }
    let inv_det = 1.0 / det;
    let tvec = [orig[0] - tri[0][0], orig[1] - tri[0][1], orig[2] - tri[0][2]];
    let u = dot3(tvec, pvec) * inv_det;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let qvec = cross3(tvec, e1);
    let v = dot3(dir, qvec) * inv_det;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = dot3(e2, qvec) * inv_det;
    (t > 1e-9).then_some(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit_cube_tris() -> Vec<[[f64; 3]; 3]> {
        let v = [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0, 10.0, 0.0], [0.0, 10.0, 0.0], [0.0, 0.0, 10.0], [10.0, 0.0, 10.0], [10.0, 10.0, 10.0], [0.0, 10.0, 10.0]];
        let idx = [[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7], [0, 1, 5], [0, 5, 4], [2, 3, 7], [2, 7, 6], [1, 2, 6], [1, 6, 5], [3, 0, 4], [3, 4, 7]];
        idx.into_iter().map(|[a, b, c]| [v[a], v[b], v[c]]).collect()
    }

    #[test]
    fn bvh_min_dist_matches_brute_force() {
        let tris = unit_cube_tris();
        let bvh = TriBvh::build(tris.clone());
        let queries = [[5.0, 5.0, 5.0], [15.0, 5.0, 5.0], [-3.0, -4.0, 0.0], [10.0, 10.0, 10.0], [2.5, 7.5, 10.25], [12.0, 13.0, 14.0]];
        for p in queries {
            let brute = tris.iter().map(|&t| point_to_tri_dist_sq(p, t)).fold(f64::INFINITY, f64::min).sqrt();
            let got = bvh.min_dist(p);
            assert!((got - brute).abs() < 1e-12, "query {p:?}: bvh={got} brute={brute}");
        }
    }

    #[test]
    fn bvh_point_inside_cube() {
        let bvh = TriBvh::build(unit_cube_tris());
        assert!(bvh.point_inside([5.0, 5.0, 5.0]));
        assert!(bvh.point_inside([0.1, 0.1, 0.1]));
        assert!(!bvh.point_inside([-0.1, 5.0, 5.0]));
        assert!(!bvh.point_inside([10.1, 5.0, 5.0]));
        assert!(!bvh.point_inside([5.0, 5.0, 15.0]));
    }
}
