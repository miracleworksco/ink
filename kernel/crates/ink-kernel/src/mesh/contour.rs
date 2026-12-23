use super::brick::{B, Brick, vidx};
use super::build::Cells;
use super::samples::Samples;
use crate::octree::{Grid, Local};
use ink_core::V3;
use ink_core::sign::inside;

/// Corner bits: x = 1, y = 2, z = 4; the 12 edges join corners differing in one bit.
pub(super) const EDGES: [(usize, usize); 12] = {
    let mut e = [(0, 0); 12];
    let mut n = 0;
    let mut c = 0;
    while c < 8 {
        let mut bit = 1;
        while bit < 8 {
            if c & bit == 0 {
                e[n] = (c, c | bit);
                n += 1;
            }
            bit <<= 1;
        }
        c += 1;
    }
    e
};

fn edge_id(a: usize, b: usize) -> usize {
    let (a, b) = (a.min(b), a.max(b));
    EDGES.iter().position(|&e| e == (a, b)).unwrap()
}

pub(super) struct Face {
    axis: usize,
    pub(super) ring: [usize; 4],
    pub(super) edges: [usize; 4],
}

impl Face {
    pub(super) fn covered(&self, mask: u16) -> bool {
        self.edges.iter().all(|&e| mask & (1 << e) != 0)
    }
}

pub(super) fn faces() -> &'static [Face; 6] {
    static F: std::sync::OnceLock<[Face; 6]> = std::sync::OnceLock::new();
    F.get_or_init(|| {
        std::array::from_fn(|f| {
            let (axis, side) = (f / 2, f % 2);
            let (a, u, v) = (1 << axis, 1 << ((axis + 1) % 3), 1 << ((axis + 2) % 3));
            let base = if side == 1 { a } else { 0 };
            let ring = [base, base | u, base | u | v, base | v];
            let edges = std::array::from_fn(|k| edge_id(ring[k], ring[(k + 1) % 4]));
            Face { axis, ring, edges }
        })
    })
}

/// If the saddle centre matches corner 0, the arcs cut off 1 and 3.
/// Otherwise they cut off 0 and 2. Indices follow the face ring.
fn saddle_arcs(matches_zero: bool) -> [[usize; 2]; 2] {
    if matches_zero { [[0, 1], [2, 3]] } else { [[1, 2], [3, 0]] }
}

pub(super) fn patches(inside_c: &[bool; 8], face_center_inside: impl Fn(usize) -> bool) -> Vec<u16> {
    let mut parent: [usize; 12] = std::array::from_fn(|i| i);
    fn find(p: &mut [usize; 12], mut x: usize) -> usize {
        while p[x] != x {
            x = p[x];
        }
        x
    }
    let union = |p: &mut [usize; 12], a: usize, b: usize| {
        let (ra, rb) = (find(p, a), find(p, b));
        p[ra] = rb;
    };
    for (fi, f) in faces().iter().enumerate() {
        let r = f.ring.map(|c| inside_c[c]);
        let crossing: Vec<usize> = (0..4).filter(|&k| r[k] != r[(k + 1) % 4]).collect();
        match crossing.len() {
            2 => union(&mut parent, f.edges[crossing[0]], f.edges[crossing[1]]),
            4 => {
                for [i, j] in saddle_arcs(face_center_inside(fi) == r[0]) {
                    union(&mut parent, f.edges[i], f.edges[j]);
                }
            }
            _ => {}
        }
    }
    let mut out: Vec<(usize, u16)> = Vec::new();
    for (e, &(a, b)) in EDGES.iter().enumerate() {
        if inside_c[a] == inside_c[b] {
            continue;
        }
        let root = find(&mut parent, e);
        match out.iter_mut().find(|(r, _)| *r == root) {
            Some((_, m)) => *m |= 1 << e,
            None => out.push((root, 1 << e)),
        }
    }
    out.into_iter().map(|(_, m)| m).collect()
}

pub(super) fn face_key(cell: [i64; 3], f: &Face) -> ([i64; 3], usize) {
    let mut g = cell;
    g[f.axis] += ((f.ring[0] >> f.axis) & 1) as i64;
    (g, f.axis)
}

/// From the canonical key alone, so every cell sharing the face gets bit-identical coordinates.
pub(super) fn face_center(grid: &Grid, (g, axis): ([i64; 3], usize)) -> V3 {
    std::array::from_fn(|a| {
        let i = g[a] as f64 + if a == axis { 0.0 } else { 0.5 };
        grid.origin[a] + grid.h * i
    })
}

pub(super) const REFINE_STEPS: usize = 6;

type Edge = (V3, f64, V3, f64);

fn interpolate((pa, va, pb, vb): Edge, inset: f64) -> V3 {
    let diff = va - vb;
    let t = if va == vb {
        0.5
    } else if diff.is_finite() {
        va / diff
    } else {
        (0.5 * va) / (0.5 * va - 0.5 * vb)
    };
    let t = t.clamp(inset, 1.0 - inset);
    if t == 0.0 {
        return pa;
    }
    if t == 1.0 {
        return pb;
    }
    std::array::from_fn(|k| {
        let (a, b) = (pa[k], pb[k]);
        let v = if (b - a).is_finite() { a + (b - a) * t } else { (1.0 - t) * a + t * b };
        v.clamp(a.min(b), a.max(b))
    })
}

fn outside_bracket(a: V3, b: V3, p: V3) -> Option<bool> {
    let k = (0..3).max_by(|&u, &v| (0.5 * b[u] - 0.5 * a[u]).abs().total_cmp(&(0.5 * b[v] - 0.5 * a[v]).abs())).unwrap();
    if a[k] < b[k] {
        (p[k] < a[k]).then_some(true).or_else(|| (p[k] > b[k]).then_some(false))
    } else if a[k] > b[k] {
        (p[k] > a[k]).then_some(true).or_else(|| (p[k] < b[k]).then_some(false))
    } else {
        None
    }
}

fn advance(edge: &mut Edge, p: V3, f: f64) {
    if inside(f) {
        (edge.0, edge.1) = (p, f);
    } else {
        (edge.2, edge.3) = (p, f);
    }
}

/// Use the two probes in edge order. Reversed signs witness three
/// crossings. Agreeing signs may pass the trial only if it shares their side.
fn narrow_from_probes(samples: &Samples, b: &mut Edge, p: V3, f: f64, q: &[V3; 2], v: &[f64; 2], shown: &[bool; 2]) -> bool {
    let (lower, upper) = if q[0] != b.0 && q[1] != b.2 && samples.strict_pair(q, v) {
        (v[0], v[1])
    } else {
        let lower = if q[0] == b.0 { Some(b.1) } else { samples.drawn_at(q[0], v[0], Some(shown[0])) };
        let upper = if q[1] == b.2 { Some(b.3) } else { samples.drawn_at(q[1], v[1], Some(shown[1])) };
        let (Some(lower), Some(upper)) = (lower, upper) else { return false };
        (lower, upper)
    };
    match (inside(lower), inside(upper)) {
        (false, true) => return false,
        (true, false) => *b = (q[0], lower, q[1], upper),
        (side, _) => {
            if !samples.whole_matches(p, f, side) {
                return false;
            }
            if side { advance(b, q[1], upper) } else { advance(b, q[0], lower) }
        }
    }
    true
}

/// A rounded secant proposes vertex positions. Only certified signs narrow
/// the crossing bracket. Clamp the final proposal to that bracket.
pub(super) fn refine_crossings(samples: &Samples, br: &mut [Edge]) -> (Vec<V3>, Vec<V3>) {
    let mut open = Vec::new();
    let mut estimates = br.to_vec();
    let inset = 0.1_f64;
    let reach = 0.5 * inset.powi(REFINE_STEPS as i32);
    let reaches: Vec<V3> = br.iter().map(|(a, _, b, _)| std::array::from_fn(|k| b[k] * reach - a[k] * reach)).collect();
    let mut refining = vec![true; br.len()];
    let (mut trials, mut values, mut probes, mut sides) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut proof_indices = Vec::new();
    // A brick with no bound of its own has each probe and trial asked of its sides (`Samples::sided`): a
    // step's are asked together, the sides read at all of them in one pass, each answered as alone.
    let (mut asked, mut at) = (Vec::new(), Vec::new());
    for _ in 0..REFINE_STEPS {
        // Sample once wherever the drawing and proof still use the same trial.
        trials.clear();
        trials.extend(estimates.iter().map(|&e| interpolate(e, inset)));
        proof_indices.clear();
        for (i, &b) in br.iter().enumerate().filter(|(i, _)| refining[*i]) {
            let p = interpolate(b, inset);
            let j = if p == trials[i] {
                i
            } else {
                trials.push(p);
                trials.len() - 1
            };
            proof_indices.push((i, j));
        }
        samples.raw(&trials, &mut values);
        probes.clear();
        for &(i, j) in &proof_indices {
            let (p, f) = (trials[j], values[j]);
            if f != 0.0 && samples.certain(f) {
                continue;
            }
            let (a, _, b, _) = br[i];
            probes.extend([-1.0, 1.0].map(|s| std::array::from_fn(|k| (p[k] + s * reaches[i][k]).clamp(a[k].min(b[k]), a[k].max(b[k])))));
        }
        sides.clear();
        if !probes.is_empty() {
            samples.raw(&probes, &mut sides);
        }
        // Only the probes `narrow_from_probes` asks: one at its bracket's end is that end's sample.
        asked.clear();
        if samples.has_sides() {
            let mut ends = proof_indices.iter().filter(|&&(_, j)| !(values[j] != 0.0 && samples.certain(values[j]))).map(|&(i, _)| [br[i].0, br[i].2]);
            for (q, v) in probes.as_chunks::<2>().0.iter().zip(sides.as_chunks::<2>().0) {
                let end = ends.next().unwrap();
                asked.extend([0, 1].map(|k| if q[k] == end[k] { f64::NAN } else { v[k] }));
            }
        }
        let shown = if asked.is_empty() { Vec::new() } else { samples.shown(&probes, &asked) };
        let mut shown = shown.as_chunks::<2>().0.iter();
        let mut pairs = probes.as_chunks::<2>().0.iter().zip(sides.as_chunks::<2>().0);
        for &(i, j) in &proof_indices {
            let (p, f) = (trials[j], values[j]);
            let before = br[i];
            if f != 0.0 && samples.certain(f) {
                advance(&mut br[i], p, f);
            } else {
                let (q, v) = pairs.next().unwrap();
                if !narrow_from_probes(samples, &mut br[i], p, f, q, v, shown.next().unwrap_or(&[false; 2])) {
                    open.push(p);
                }
            }
            // An unresolved trial or an identical bracket would repeat the same proof.
            refining[i] = br[i] != before;
        }
        // The trials asked below: outside their brackets, their signs not certain.
        asked.clear();
        at.clear();
        if samples.has_sides() {
            for (i, (&p, &f)) in trials.iter().zip(&values).take(estimates.len()).enumerate() {
                let asks = f != 0.0 && !samples.certain(f) && outside_bracket(br[i].0, br[i].2, p).is_some();
                at.push(if asks { asked.len() } else { usize::MAX });
                if asks {
                    asked.push(f);
                }
            }
        }
        let shown = match asked.is_empty() {
            true => Vec::new(),
            false => samples.shown(&trials.iter().zip(&at).filter(|a| *a.1 != usize::MAX).map(|a| *a.0).collect::<Vec<_>>(), &asked),
        };
        for (i, e) in estimates.iter_mut().enumerate() {
            let (p, f) = (trials[i], values[i]);
            let outside = outside_bracket(br[i].0, br[i].2, p);
            let certified = if f != 0.0 && samples.certain(f) {
                Some(f)
            } else if f == 0.0 || outside.is_some() {
                samples.drawn_at(p, f, Some(at.get(i).and_then(|&k| shown.get(k)).copied().unwrap_or(false)))
            } else {
                None
            };
            if let Some(on_solid) = outside
                && let Some(c) = certified
                && inside(c) != on_solid
            {
                open.push(p);
            }
            let nominal = if f == 0.0 { certified.unwrap_or(f) } else { f };
            if nominal.is_finite() {
                advance(e, p, nominal);
            } else {
                *e = br[i];
            }
        }
    }
    let cross = estimates
        .into_iter()
        .zip(br)
        .map(|(e, b)| {
            let p = interpolate(e, 0.0);
            std::array::from_fn(|k| p[k].clamp(b.0[k].min(b.2[k]), b.0[k].max(b.2[k])))
        })
        .collect();
    (cross, open)
}

/// Minimize sum (n . (v - p))^2 + lambda |v - mass|^2, clamped near the cell.
pub(super) fn qef(pts: &[V3], grads: &[[f64; 4]], cmin: V3, h: f64) -> (V3, V3) {
    let n = pts.len() as f64;
    let mut mass = [0.0; 3];
    for p in pts {
        for a in 0..3 {
            mass[a] += p[a] / n;
        }
    }
    let lambda = 0.05;
    let mut m = [[0.0; 3]; 3];
    let mut rhs = [0.0; 3];
    for a in 0..3 {
        m[a][a] = lambda;
    }
    for (p, g) in pts.iter().zip(grads) {
        let len = (g[1] * g[1] + g[2] * g[2] + g[3] * g[3]).sqrt();
        if !(len > 0.0 && len.is_finite()) {
            continue;
        }
        let nn = [g[1] / len, g[2] / len, g[3] / len];
        let d = nn[0] * (p[0] - mass[0]) + nn[1] * (p[1] - mass[1]) + nn[2] * (p[2] - mass[2]);
        for a in 0..3 {
            for b in 0..3 {
                m[a][b] += nn[a] * nn[b];
            }
            rhs[a] += nn[a] * d;
        }
    }
    // Cramer's rule: m is lambda I plus outer products of unit normals, so det >= lambda^3.
    let x = ink_core::v3::solve3(&m, rhs);
    // Features can sit just outside the cell whose edges found them: half a cell of slack.
    let m = 0.5 * h;
    (std::array::from_fn(|a| (mass[a] + x[a]).clamp(cmin[a] - m, cmin[a] + h + m)), std::array::from_fn(|a| mass[a].clamp(cmin[a], cmin[a] + h)))
}

/// Ties within evaluation error break by grid coordinates, so one-bit roundoff cannot flip triangles.
/// When the midpoint-preferred diagonal folds a concave quad back onto itself while the other diagonal
/// stays unfolded, confirm against the field gradient at the triangle centroids so sharp creases stay intact.
pub(super) fn split_quads(local: &Local, verts: &[V3], cells: &[[i64; 3]], quads: Vec<[u32; 4]>, h: f64, stopped: &dyn Fn() -> bool) -> Option<Vec<[u32; 3]>> {
    use ink_core::v3::{dot, norm, normal};
    let mid = |a: u32, b: u32| {
        let (p, q) = (verts[a as usize], verts[b as usize]);
        [(p[0] + q[0]) / 2.0, (p[1] + q[1]) / 2.0, (p[2] + q[2]) / 2.0]
    };
    let cent = |p: [V3; 3]| std::array::from_fn(|k| (p[0][k] + p[1][k] + p[2][k]) / 3.0);
    let pair = |a: u32, b: u32| {
        let (ca, cb) = (cells[a as usize], cells[b as usize]);
        if ca <= cb { (ca, cb) } else { (cb, ca) }
    };
    let dihedral_cos = |na: V3, nb: V3| -> Option<f64> {
        let (la2, lb2) = (dot(na, na), dot(nb, nb));
        (la2 > 0.0 && lb2 > 0.0).then(|| dot(na, nb) / (la2 * lb2).sqrt())
    };
    let align = |n: V3, g: [f64; 4]| -> Option<f64> {
        let nl = norm(n);
        let gv = [g[1], g[2], g[3]];
        let gl = norm(gv);
        (nl > 0.0 && gl > 0.0 && gl.is_finite()).then(|| dot(n, gv) / (nl * gl))
    };
    let mut out = Vec::with_capacity(quads.len() * 2);
    for run in quads.chunks(1 << 15) {
        if stopped() {
            return None;
        }
        let pts: Vec<V3> = run.iter().flat_map(|q| [mid(q[0], q[2]), mid(q[1], q[3])]).collect();
        let f = local.eval(&pts);
        let mut choices = Vec::with_capacity(run.len());
        let mut suspect: Vec<(usize, bool, [V3; 4])> = Vec::new();
        let mut grad_pts: Vec<V3> = Vec::new();
        for (k, q) in run.iter().enumerate() {
            let (a, b) = (f[2 * k].abs(), f[2 * k + 1].abs());
            let reach = pts[2 * k].iter().chain(&pts[2 * k + 1]).fold(h, |m, v| m.max(v.abs()));
            let tol = 1e-12 * a.max(b).max(reach);
            let mut first = if (a - b).abs() <= tol { pair(q[0], q[2]) <= pair(q[1], q[3]) } else { a < b };
            let p = q.map(|i| verts[i as usize]);
            let (n0a, n0b) = (normal([p[0], p[1], p[2]]), normal([p[0], p[2], p[3]]));
            let (n1a, n1b) = (normal([p[0], p[1], p[3]]), normal([p[1], p[2], p[3]]));
            let (c0, c1) = (dihedral_cos(n0a, n0b), dihedral_cos(n1a, n1b));
            let (chosen_c, other_c) = if first { (c0, c1) } else { (c1, c0) };
            match (chosen_c, other_c) {
                (None, Some(co)) if co > 0.0 => first = !first,
                (Some(cc), Some(co)) if cc <= 0.0 && co > 0.0 => {
                    let fold_pts = if first { [p[0], p[2], p[1], p[3]] } else { [p[1], p[3], p[0], p[2]] };
                    if super::fold::Coordinates::Binary.overlaps(fold_pts) {
                        first = !first;
                    } else if cc < -0.8 && co > 0.8 {
                        grad_pts.extend([cent([p[0], p[1], p[2]]), cent([p[0], p[2], p[3]]), cent([p[0], p[1], p[3]]), cent([p[1], p[2], p[3]])]);
                        suspect.push((k, first, [n0a, n0b, n1a, n1b]));
                    }
                }
                _ => {}
            }
            choices.push(first);
        }
        if !suspect.is_empty() {
            let grads = local.grads(&grad_pts);
            for (s, &(k, first, [n0a, n0b, n1a, n1b])) in suspect.iter().enumerate() {
                let g = &grads[4 * s..4 * s + 4];
                let a0 = align(n0a, g[0]).zip(align(n0b, g[1])).map(|(x, y)| x.min(y));
                let a1 = align(n1a, g[2]).zip(align(n1b, g[3])).map(|(x, y)| x.min(y));
                let (min_chosen, min_other) = if first { (a0, a1) } else { (a1, a0) };
                if let (Some(mc), Some(mo)) = (min_chosen, min_other)
                    && ((mc <= 0.0 && mo > 0.0) || (mo > 0.5 && mc < 0.25))
                {
                    choices[k] = !first;
                }
            }
        }
        for (q, first) in run.iter().zip(choices) {
            if first {
                out.push([q[0], q[1], q[2]]);
                out.push([q[0], q[2], q[3]]);
            } else {
                out.push([q[0], q[1], q[3]]);
                out.push([q[1], q[2], q[3]]);
            }
        }
    }
    Some(out)
}

pub(super) fn quads(b: &Brick, cells: &Cells, owners: &[(u16, u32)], block_of: &(dyn Fn([i64; 3]) -> Option<u32> + Sync)) -> (Vec<[u32; 4]>, Vec<(u32, [u32; 2])>) {
    let (mut out, mut rims) = (Vec::new(), Vec::new());
    if b.patches.is_empty() {
        return (out, rims);
    }
    let vertex = |cell: [i64; 3], g: [i64; 3], d: usize| -> Option<u32> {
        let &(start, count) = cells.get(&cell)?;
        let c0 = ((g[0] - cell[0]) | ((g[1] - cell[1]) << 1) | ((g[2] - cell[2]) << 2)) as usize;
        let e = edge_id(c0, c0 | (1 << d));
        owners[start as usize..start as usize + count as usize].iter().find(|(m, _)| m & (1 << e) != 0).map(|&(_, v)| v)
    };
    for k in 0..B as usize {
        for j in 0..B as usize {
            for i in 0..B as usize {
                let v0 = b.vals[vidx(i, j, k)];
                let g = [b.i0[0] + i as i64, b.i0[1] + j as i64, b.i0[2] + k as i64];
                for d in 0..3 {
                    let v1 = match d {
                        0 => b.vals[vidx(i + 1, j, k)],
                        1 => b.vals[vidx(i, j + 1, k)],
                        _ => b.vals[vidx(i, j, k + 1)],
                    };
                    if inside(v0) == inside(v1) {
                        continue;
                    }
                    // (d, u, v) is a right-handed cyclic triple.
                    let (u, v) = ((d + 1) % 3, (d + 2) % 3);
                    let at = |du: i64, dv: i64| {
                        let mut c = g;
                        c[u] -= du;
                        c[v] -= dv;
                        c
                    };
                    let cs = [at(1, 1), at(0, 1), at(0, 0), at(1, 0)];
                    let (Some(q00), Some(q10), Some(q11), Some(q01)) = (vertex(cs[0], g, d), vertex(cs[1], g, d), vertex(cs[2], g, d), vertex(cs[3], g, d)) else {
                        continue;
                    };
                    let blocks = cs.map(block_of);
                    if blocks[0].is_some() && blocks.iter().all(|k| *k == blocks[0]) {
                        continue;
                    }
                    // Counter-clockwise around +d when the surface normal points along +d.
                    let (q, k) = if inside(v0) { ([q00, q10, q11, q01], [0, 1, 2, 3]) } else { ([q00, q01, q11, q10], [0, 3, 2, 1]) };
                    for e in 0..4 {
                        if let (Some(x), Some(y)) = (blocks[k[e]], blocks[k[(e + 1) % 4]])
                            && x == y
                        {
                            rims.push((x, [q[e], q[(e + 1) % 4]]));
                        }
                    }
                    out.push(q);
                }
            }
        }
    }
    (out, rims)
}

pub(super) struct Saddle {
    cell: [i64; 3],
    axis: usize,
    cross: [V3; 4],
    matches_zero: bool,
    short: [bool; 4],
}

impl Saddle {
    /// A fan centre belongs to the interior of its grid edge, and an
    /// arc midpoint to the interior of its face, even in float exports.
    /// Leave room for a midpoint on either side: several saddles can
    /// use this edge with different arc pairings. Work in both world
    /// coordinates and distances from the far end (near zero a float
    /// step can disappear when subtracting a neighbouring vertex).
    pub(super) fn new(cell: [i64; 3], axis: usize, mut cross: [V3; 4], matches_zero: bool) -> Self {
        let raw = cross;
        for i in 0..4 {
            // The adjacent edges hold the two fixed endpoint coordinates.
            let d = (axis + 1 + i % 2) % 3;
            let (a, b) = (cross[(i + 1) % 4][d], cross[(i + 3) % 4][d]);
            let (lo, hi) = (a.min(b), a.max(b));
            let span = hi - lo;
            let step = span - (span as f32).next_down() as f64;
            let left = lo + 2.0 * step.max((lo as f32).next_up() as f64 - lo);
            let right = hi - 2.0 * step.max(hi - (hi as f32).next_down() as f64);
            // A cell finer than float spacing has no such interval.
            if left <= right {
                cross[i][d] = cross[i][d].clamp(left, right);
            }
        }
        let mut short = [false; 4];
        for [i, j] in saddle_arcs(matches_zero) {
            // Both endpoints had to move away from their common corner.
            let moved = |i: usize, j: usize| {
                let d = (axis + 1 + i % 2) % 3;
                (cross[i][d] - raw[j][d]).abs() > (raw[i][d] - raw[j][d]).abs()
            };
            short[i] = moved(i, j) && moved(j, i);
            short[j] = short[i];
        }
        Self { cell, axis, cross, matches_zero, short }
    }
}

/// If the *same* two patch loops share both arcs of a saddle, four
/// quads would use the same dual edge. Give each arc its own midpoint
/// and fan the incident quads from their refined grid-edge crossings.
/// This keeps the centre decision even when several sides of a quad split.
pub(super) fn split_saddles(bricks: &[Brick], cells: &Cells, owners: &[(u16, u32)], cell_of: &[[i64; 3]], verts: &mut Vec<V3>, quads: &mut Vec<[u32; 4]>) -> Vec<[u32; 3]> {
    let first = verts.len() as u32;
    let mut join = Vec::new();
    let mut arcs = std::collections::HashMap::new();
    let mut touches = Vec::new();
    for s in bricks.iter().flat_map(|b| &b.saddles) {
        let owner = |side: usize| {
            let mut c = s.cell;
            c[s.axis] += side as i64;
            let &(start, n) = cells.get(&c)?;
            let face = &faces()[2 * s.axis + 1 - side];
            owners[start as usize..start as usize + n as usize].iter().find(|(m, _)| face.covered(*m)).map(|&(_, v)| v)
        };
        let (Some(a), Some(b)) = (owner(0), owner(1)) else { continue };
        if touches.is_empty() {
            touches.resize(verts.len(), false);
        }
        touches[a as usize] = true;
        touches[b as usize] = true;
        let mut via = [0; 4];
        for [i, j] in saddle_arcs(s.matches_zero) {
            via[i] = verts.len() as u32;
            via[j] = via[i];
            verts.push(std::array::from_fn(|k| 0.5 * s.cross[i][k] + 0.5 * s.cross[j][k]));
        }
        arcs.insert((a.min(b), a.max(b)), (s, via));
    }
    let mut out = Vec::new();
    if arcs.is_empty() {
        return out;
    }
    quads.retain(|q| {
        let mut via = [None; 4];
        let mut centre = None;
        for i in 0..4 {
            let (a, b) = (q[i], q[(i + 1) % 4]);
            if !touches[a as usize] || !touches[b as usize] {
                continue;
            }
            let Some((s, ids)) = arcs.get(&(a.min(b), a.max(b))) else { continue };
            // The next cell across the quad tells which side of the face
            // owns this crossing. The ring runs along +u,+v,-u,-v.
            let (u, v) = ((s.axis + 1) % 3, (s.axis + 2) % 3);
            let c = cell_of[q[(i + 2) % 4] as usize];
            let k = if c[v] < s.cell[v] {
                0
            } else if c[u] > s.cell[u] {
                1
            } else if c[v] > s.cell[v] {
                2
            } else {
                3
            };
            via[i] = Some(ids[k]);
            if s.short[k] {
                join.push((ids[k], verts.len() as u32));
            }
            centre = Some(s.cross[k]);
        }
        let Some(p) = centre else { return true };
        let v = verts.len() as u32;
        verts.push(p);
        for i in 0..4 {
            let (a, b) = (q[i], q[(i + 1) % 4]);
            if let Some(m) = via[i] {
                out.extend([[a, m, v], [m, b, v]]);
            } else {
                out.push([a, b, v]);
            }
        }
        false
    });
    if !join.is_empty() {
        join_fans(first, verts, &mut out, join);
    }
    out
}

/// A sub-float arc would leave slivers whose sides weld together
/// when cut by paint. Join the fans along such arcs only if they
/// form a disc: glue along a tree of spokes, and check that the
/// boundary visits each neighbour once. A cycle can surround a hole,
/// so keep its separate, representable vertices.
fn join_fans(first: u32, verts: &mut Vec<V3>, tris: &mut Vec<[u32; 3]>, join: Vec<(u32, u32)>) {
    use super::find;
    let n = verts.len() as u32 - first;
    let mut parent: Vec<u32> = (0..n).collect();
    let mut separate = vec![false; n as usize];
    for (m, v) in join {
        let a = find(&mut parent, m - first);
        let b = find(&mut parent, v - first);
        parent[a.max(b) as usize] = a.min(b);
        separate[a.min(b) as usize] = a == b || separate[a as usize] || separate[b as usize];
    }
    for i in 0..n {
        parent[i as usize] = find(&mut parent, i);
    }
    // A fan triangle has one or two new vertices. Two in the
    // same group lie on an internal spoke and disappear together.
    let mut boundary = std::collections::HashSet::new();
    for t in tris.iter() {
        let ring = t.map(|v| if v < first { v } else { first + parent[(v - first) as usize] });
        if ring[0] == ring[2] || ring[1] == ring[2] {
            continue;
        }
        for k in 0..3 {
            let v = ring[k];
            if v >= first && !boundary.insert((v, ring[(k + 1) % 3])) {
                separate[(v - first) as usize] = true;
            }
        }
    }
    // Roots precede their children, so compact in place.
    let mut end = first;
    for i in 0..n {
        let root = parent[i as usize];
        if root == i || separate[root as usize] {
            verts[end as usize] = verts[(first + i) as usize];
            parent[i as usize] = end;
            end += 1;
        } else {
            parent[i as usize] = parent[root as usize];
        }
    }
    verts.truncate(end as usize);
    tris.retain_mut(|t| {
        *t = t.map(|v| if v < first { v } else { parent[(v - first) as usize] });
        t[0] != t[1] && t[1] != t[2] && t[2] != t[0]
    });
}
