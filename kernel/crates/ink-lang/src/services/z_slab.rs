use super::cache::lookup_slab_grid;
use super::*;
use crate::graph::Node;
use rayon::prelude::*;

fn unwrap_tag(g: &Graph, mut n: NodeId) -> NodeId {
    while let Node::Tag(_, inner) = g.nodes[n as usize] {
        n = inner;
    }
    n
}

fn const_val(g: &Graph, n: NodeId, ctx: &Ctx) -> Option<f64> {
    if g.value_depends_on(n, |v| matches!(v, Var::X | Var::Y | Var::Z | Var::T)) {
        return None;
    }
    let t = Tape::new(g, n);
    let v = crate::eval::eval_point(&t, ctx, [0.0; 3]);
    v.is_finite().then_some(v)
}

fn is_var(g: &Graph, n: NodeId, var: Var) -> bool {
    matches!(g.nodes[unwrap_tag(g, n) as usize], Node::Var(v) if v == var)
}

fn z_interval(g: &Graph, n: NodeId, ctx: &Ctx) -> Option<(f64, f64)> {
    let u = unwrap_tag(g, n);
    match g.nodes[u as usize] {
        Node::Bin(BinOp::Sub, a, b) => {
            let h = const_val(g, b, ctx)?;
            if !(h > 0.0) {
                return None;
            }
            let Node::Un(UnOp::Abs, inner) = g.nodes[unwrap_tag(g, a) as usize] else {
                return None;
            };
            let ui = unwrap_tag(g, inner);
            if matches!(g.nodes[ui as usize], Node::Var(Var::Z)) {
                return Some((-h, h));
            }
            match g.nodes[ui as usize] {
                Node::Bin(BinOp::Sub, lhs, rhs) if is_var(g, lhs, Var::Z) => {
                    let c = const_val(g, rhs, ctx)?;
                    Some((c - h, c + h))
                }
                Node::Bin(BinOp::Add, lhs, rhs) => {
                    let other = if is_var(g, lhs, Var::Z) {
                        rhs
                    } else if is_var(g, rhs, Var::Z) {
                        lhs
                    } else {
                        return None;
                    };
                    let c = const_val(g, other, ctx)?;
                    Some((-c - h, -c + h))
                }
                _ => None,
            }
        }
        Node::Bin(BinOp::Max, a, b) => {
            let bound = |x: NodeId| -> Option<(bool, f64)> {
                match g.nodes[unwrap_tag(g, x) as usize] {
                    Node::Bin(BinOp::Sub, lhs, rhs) if is_var(g, lhs, Var::Z) => Some((true, const_val(g, rhs, ctx)?)),
                    Node::Bin(BinOp::Sub, lhs, rhs) if is_var(g, rhs, Var::Z) => Some((false, const_val(g, lhs, ctx)?)),
                    _ => None,
                }
            };
            let ((ka, va), (kb, vb)) = (bound(a)?, bound(b)?);
            match (ka, kb) {
                (false, true) if va < vb => Some((va, vb)),
                (true, false) if vb < va => Some((vb, va)),
                _ => None,
            }
        }
        _ => None,
    }
}

pub(super) struct SlabInfo {
    pub(super) field_2d: NodeId,
    pub(super) z0: f64,
    pub(super) z1: f64,
    pub(super) eval_z: f64,
}

pub(super) fn detect(g: &Graph, f: NodeId, ctx: &Ctx) -> Option<SlabInfo> {
    if g.value_depends_on(f, |v| v == Var::T) || ctx.t_span.is_some() || !ctx.p_spans.is_empty() {
        return None;
    }
    match g.nodes[unwrap_tag(g, f) as usize] {
        Node::Bin(BinOp::Max, a, b) => {
            for (slab_n, field_n) in [(b, a), (a, b)] {
                if let Some((z0, z1)) = z_interval(g, slab_n, ctx)
                    && !g.value_depends_on(field_n, |v| matches!(v, Var::Z | Var::T))
                {
                    return Some(SlabInfo { field_2d: field_n, z0, z1, eval_z: 0.0 });
                }
            }
            None
        }
        Node::Bin(BinOp::Add, a, b) => {
            let (gn, q) = if let Some(q) = const_val(g, b, ctx) { (a, q) } else { (b, const_val(g, a, ctx)?) };
            detect_shifted_grid(g, f, gn, q)
        }
        Node::Bin(BinOp::Sub, a, b) => detect_shifted_grid(g, f, a, -const_val(g, b, ctx)?),
        _ => None,
    }
}

fn detect_shifted_grid(g: &Graph, whole: NodeId, gn: NodeId, q: f64) -> Option<SlabInfo> {
    if !(q > 0.0) {
        return None;
    }
    let ug = unwrap_tag(g, gn);
    let (gid, [ax, ay, az]) = match g.nodes[ug as usize] {
        Node::Grid(gid, _, at) => (gid, at),
        Node::Read(gid, path, _, frame) if g.paths[path as usize].is_empty() => {
            let Node::Frame(at) = g.nodes[frame as usize] else {
                return None;
            };
            (gid, at)
        }
        _ => return None,
    };
    if !(is_var(g, ax, Var::X) && is_var(g, ay, Var::Y) && is_var(g, az, Var::Z)) {
        return None;
    }
    let (z0, z1, grid_h) = lookup_slab_grid(&g.grids[gid as usize])?;
    if !(z1 - z0 > 2.0 * q + 2.5 * grid_h) {
        return None;
    }
    Some(SlabInfo { field_2d: whole, z0: z0 + q, z1: z1 - q, eval_z: 0.5 * (z0 + z1) })
}

struct SegNode {
    lo: [f64; 2],
    hi: [f64; 2],
    a: u32,
    b: u32,
}

struct SegBvh2D {
    segs: Vec<([f64; 2], [f64; 2])>,
    nodes: Vec<SegNode>,
}

impl SegBvh2D {
    fn build(mut segs: Vec<([f64; 2], [f64; 2])>) -> Self {
        let mut nodes = Vec::with_capacity(segs.len());
        nodes.push(SegNode { lo: [0.0; 2], hi: [0.0; 2], a: 0, b: 0 });
        let n = segs.len();
        Self::build_rec(&mut segs, &mut nodes, 0, 0, n);
        Self { segs, nodes }
    }

    fn build_rec(segs: &mut [([f64; 2], [f64; 2])], nodes: &mut Vec<SegNode>, id: usize, start: usize, end: usize) {
        let mut lo = [f64::INFINITY; 2];
        let mut hi = [f64::NEG_INFINITY; 2];
        for &(p, q) in &segs[start..end] {
            for a in 0..2 {
                lo[a] = lo[a].min(p[a]).min(q[a]);
                hi[a] = hi[a].max(p[a]).max(q[a]);
            }
        }
        let count = end - start;
        if count <= 4 {
            nodes[id] = SegNode { lo, hi, a: start as u32, b: count as u32 };
            return;
        }
        let axis = usize::from(hi[1] - lo[1] > hi[0] - lo[0]);
        let mid = count / 2;
        segs[start..end].select_nth_unstable_by(mid, |x, y| (x.0[axis] + x.1[axis]).total_cmp(&(y.0[axis] + y.1[axis])));
        let child = nodes.len() as u32;
        nodes.push(SegNode { lo: [0.0; 2], hi: [0.0; 2], a: 0, b: 0 });
        nodes.push(SegNode { lo: [0.0; 2], hi: [0.0; 2], a: 0, b: 0 });
        nodes[id] = SegNode { lo, hi, a: child, b: 0 };
        Self::build_rec(segs, nodes, child as usize, start, start + mid);
        Self::build_rec(segs, nodes, child as usize + 1, start + mid, end);
    }

    #[inline(always)]
    fn box_d2(n: &SegNode, p: [f64; 2]) -> f64 {
        let dx = (n.lo[0] - p[0]).max(p[0] - n.hi[0]).max(0.0);
        let dy = (n.lo[1] - p[1]).max(p[1] - n.hi[1]).max(0.0);
        dx * dx + dy * dy
    }

    #[inline(always)]
    fn seg_d2(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
        let (abx, aby) = (b[0] - a[0], b[1] - a[1]);
        let (apx, apy) = (p[0] - a[0], p[1] - a[1]);
        let len2 = abx * abx + aby * aby;
        let t = if len2 > 0.0 { ((apx * abx + apy * aby) / len2).clamp(0.0, 1.0) } else { 0.0 };
        let (dx, dy) = (apx - t * abx, apy - t * aby);
        dx * dx + dy * dy
    }

    fn closest_d2(&self, p: [f64; 2], mut best: f64) -> f64 {
        let mut stack = [(0.0f64, 0u32); 64];
        let mut sp = 0usize;
        let d0 = Self::box_d2(&self.nodes[0], p);
        if d0 < best {
            stack[0] = (d0, 0);
            sp = 1;
        }
        while sp > 0 {
            sp -= 1;
            let (d, id) = stack[sp];
            if d >= best {
                continue;
            }
            let n = &self.nodes[id as usize];
            if n.b != 0 {
                let s = n.a as usize;
                for &(a, b) in &self.segs[s..s + n.b as usize] {
                    best = best.min(Self::seg_d2(p, a, b));
                }
            } else {
                let (l, r) = (n.a, n.a + 1);
                let (dl, dr) = (Self::box_d2(&self.nodes[l as usize], p), Self::box_d2(&self.nodes[r as usize], p));
                let pair = if dl < dr { [(dr, r), (dl, l)] } else { [(dl, l), (dr, r)] };
                for (cd, cid) in pair {
                    if cd < best {
                        stack[sp] = (cd, cid);
                        sp += 1;
                    }
                }
            }
        }
        best
    }
}

pub(super) fn redistance(tape_2d: &Tape, ctx: &Ctx, lo: V3, hi: V3, origin: V3, h: f64, dims: [usize; 3], slab: &SlabInfo) -> Option<Vec<f32>> {
    let hm = 0.5 * h;
    let (ox, oy) = (lo[0] - 2.0 * hm, lo[1] - 2.0 * hm);
    let nx = (((hi[0] + 2.0 * hm - ox) / hm).ceil() as usize + 1).max(2);
    let ny = (((hi[1] + 2.0 * hm - oy) / hm).ceil() as usize + 1).max(2);
    if nx.checked_mul(ny).is_none_or(|p| p > 16_000_000) {
        return None;
    }
    let z_eval = slab.eval_z;
    let rows: Option<Vec<Vec<f64>>> = (0..ny)
        .into_par_iter()
        .map(|j| {
            if ink_kernel::stop::reached() {
                return None;
            }
            let y = oy + hm * j as f64;
            let pts: Vec<V3> = (0..nx).map(|i| [ox + hm * i as f64, y, z_eval]).collect();
            let mut out = Vec::with_capacity(nx);
            crate::eval::eval_points(tape_2d, ctx, &pts, &mut out);
            out.iter().all(|v| !v.is_nan()).then_some(out)
        })
        .collect();
    let rows = rows?;

    let eval2 = |x: f64, y: f64| crate::eval::eval_point(tape_2d, ctx, [x, y, z_eval]);
    let edge_root = |a: [f64; 2], a_in: bool, b: [f64; 2]| -> [f64; 2] {
        let (mut lo_t, mut hi_t) = (0.0f64, 1.0f64);
        for _ in 0..18 {
            let m = 0.5 * (lo_t + hi_t);
            let (mx, my) = (a[0] + m * (b[0] - a[0]), a[1] + m * (b[1] - a[1]));
            if ink_core::sign::inside(eval2(mx, my)) == a_in {
                lo_t = m;
            } else {
                hi_t = m;
            }
        }
        let t = 0.5 * (lo_t + hi_t);
        [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]
    };
    let eps = 1e-4 * hm;
    let unit_grad = |p: [f64; 2]| -> Option<[f64; 2]> {
        let gx = eval2(p[0] + eps, p[1]) - eval2(p[0] - eps, p[1]);
        let gy = eval2(p[0], p[1] + eps) - eval2(p[0], p[1] - eps);
        let len = gx.hypot(gy);
        (len > 1e-30 && len.is_finite()).then(|| [gx / len, gy / len])
    };
    let emit_pair = |p0: [f64; 2], p1: [f64; 2], x0: f64, x1: f64, y0: f64, y1: f64, out: &mut Vec<([f64; 2], [f64; 2])>| {
        if let (Some(n0), Some(n1)) = (unit_grad(p0), unit_grad(p1)) {
            let d = n0[0] * n1[0] + n0[1] * n1[1];
            if d < 0.9999 {
                let det = n0[0] * n1[1] - n0[1] * n1[0];
                if det.abs() > 1e-4 {
                    let (r0, r1) = (n0[0] * p0[0] + n0[1] * p0[1], n1[0] * p1[0] + n1[1] * p1[1]);
                    let (qx, qy) = ((r0 * n1[1] - n0[1] * r1) / det, (n0[0] * r1 - r0 * n1[0]) / det);
                    let pad = 0.05 * hm;
                    if qx >= x0 - pad && qx <= x1 + pad && qy >= y0 - pad && qy <= y1 + pad {
                        out.push((p0, [qx, qy]));
                        out.push(([qx, qy], p1));
                        return;
                    }
                }
            }
        }
        out.push((p0, p1));
    };

    let seg_rows: Option<Vec<Vec<([f64; 2], [f64; 2])>>> = (0..ny - 1)
        .into_par_iter()
        .map(|cy| {
            if ink_kernel::stop::reached() {
                return None;
            }
            let (y0, y1) = (oy + hm * cy as f64, oy + hm * (cy + 1) as f64);
            let (r0, r1) = (&rows[cy], &rows[cy + 1]);
            let mut local = Vec::new();
            for cx in 0..nx - 1 {
                let (b00, b10, b11, b01) = (ink_core::sign::inside(r0[cx]), ink_core::sign::inside(r0[cx + 1]), ink_core::sign::inside(r1[cx + 1]), ink_core::sign::inside(r1[cx]));
                if b00 == b10 && b10 == b11 && b11 == b01 {
                    continue;
                }
                let (x0, x1) = (ox + hm * cx as f64, ox + hm * (cx + 1) as f64);
                let corners = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
                let flags = [b00, b10, b11, b01];
                let mut pts = [[0.0; 2]; 4];
                let mut k = 0usize;
                for e in 0..4 {
                    let next = (e + 1) % 4;
                    if flags[e] != flags[next] {
                        pts[k] = edge_root(corners[e], flags[e], corners[next]);
                        k += 1;
                    }
                }
                if k == 2 {
                    emit_pair(pts[0], pts[1], x0, x1, y0, y1, &mut local);
                } else if k == 4 {
                    let bm = ink_core::sign::inside(eval2(0.5 * (x0 + x1), 0.5 * (y0 + y1)));
                    if bm == b00 {
                        emit_pair(pts[0], pts[3], x0, x1, y0, y1, &mut local);
                        emit_pair(pts[1], pts[2], x0, x1, y0, y1, &mut local);
                    } else {
                        emit_pair(pts[0], pts[1], x0, x1, y0, y1, &mut local);
                        emit_pair(pts[2], pts[3], x0, x1, y0, y1, &mut local);
                    }
                }
            }
            Some(local)
        })
        .collect();
    let segs: Vec<([f64; 2], [f64; 2])> = seg_rows?.into_iter().flatten().collect();
    if segs.is_empty() || ink_kernel::stop::reached() {
        return None;
    }
    let bvh = SegBvh2D::build(segs);
    let [gx, gy, gz] = dims;
    let layer = gx * gy;
    let d_rows: Option<Vec<Vec<f64>>> = (0..gy)
        .into_par_iter()
        .map(|j| {
            if ink_kernel::stop::reached() {
                return None;
            }
            let y = origin[1] + h * j as f64;
            let pts: Vec<V3> = (0..gx).map(|i| [origin[0] + h * i as f64, y, z_eval]).collect();
            let mut fvals = Vec::with_capacity(gx);
            crate::eval::eval_points(tape_2d, ctx, &pts, &mut fvals);
            let mut row = Vec::with_capacity(gx);
            let mut prev_d: Option<f64> = None;
            for (i, &fv) in fvals.iter().enumerate() {
                let x = origin[0] + h * i as f64;
                let init = prev_d.map_or(f64::INFINITY, |d| {
                    let r = (d + h) * (1.0 + 1e-6) + 1e-9;
                    r * r
                });
                let d = bvh.closest_d2([x, y], init).sqrt();
                prev_d = Some(d);
                row.push(if ink_core::sign::inside(fv) { -d } else { d });
            }
            Some(row)
        })
        .collect();
    let d_rows = d_rows?;
    let mut d_2d = Vec::with_capacity(layer);
    for r in d_rows {
        d_2d.extend_from_slice(&r);
    }
    let (z0, z1) = (slab.z0, slab.z1);
    let max_dz = (z0 - origin[2]).abs().max((origin[2] + h * (gz - 1) as f64 - z1).abs());
    if !(max_dz as f32).is_finite() || d_2d.iter().any(|&v| v.is_finite() && !(v as f32).is_finite()) {
        return None;
    }
    let mut values = vec![0.0f32; layer * gz];
    values.par_chunks_mut(layer).enumerate().for_each(|(k, slice)| {
        let z = origin[2] + h * k as f64;
        let dz = (z0 - z).max(z - z1);
        if dz <= 0.0 {
            for (dst, &dxy) in slice.iter_mut().zip(&d_2d) {
                *dst = dxy.max(dz) as f32;
            }
        } else {
            for (dst, &dxy) in slice.iter_mut().zip(&d_2d) {
                *dst = (if dxy <= 0.0 { dz } else { dxy.hypot(dz) }) as f32;
            }
        }
    });
    if values.iter().any(|v| !v.is_finite()) {
        return None;
    }
    Some(values)
}
