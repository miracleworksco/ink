use ink_core::V3;
use ink_core::eval::{Ctx, eval_grad, eval_interval, eval_point, eval_points};
use ink_core::interval::I;
use ink_core::sign::{drawn, inside};
use ink_core::tape::{BOTH, Tape};
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct Loop {
    pub pts: Vec<[f64; 2]>,
    pub closed: bool,
    /// Positive for material boundaries (counter-clockwise), negative for holes.
    pub area: f64,
    pub perimeter: f64,
}

pub fn slice_axes(axis: usize) -> (usize, usize) {
    match axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    }
}

type EdgeKey = (i64, i64, u8);

struct Seg {
    a: EdgeKey,
    b: EdgeKey,
    pa: [f64; 2],
    pb: [f64; 2],
}

pub fn slice(tape: &Arc<Tape>, ctx: &Ctx, axis: usize, at: f64, lo: V3, hi: V3, h: f64) -> Vec<Loop> {
    slice_checked(tape, ctx, axis, at, lo, hi, h).0
}

pub fn slice_checked(tape: &Arc<Tape>, ctx: &Ctx, axis: usize, at: f64, lo: V3, hi: V3, h: f64) -> (Vec<Loop>, Vec<V3>) {
    let (u, v) = slice_axes(axis);
    let o = [lo[u] - h, lo[v] - h];
    let ext = (hi[u] - lo[u]).max(hi[v] - lo[v]) + 2.0 * h;
    let mut size = 1i64;
    while (size as f64) * h < ext {
        size *= 2;
    }
    let to3 = |p: [f64; 2]| {
        let mut q = [0.0; 3];
        q[axis] = at;
        q[u] = p[0];
        q[v] = p[1];
        q
    };
    let open = std::sync::Mutex::new(Vec::new());
    let segs = quad_descend(tape, tape, ctx, &to3, o, h, axis, at, (u, v), [0, 0], size, &open);
    let mut open = open.into_inner().unwrap();
    open.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    open.dedup();
    (join(segs), open)
}

pub fn slice_mark(g: &Arc<Tape>, region: &Tape, ctx: &Ctx, axis: usize, at: f64, lo: V3, hi: V3, h: f64) -> (Vec<Loop>, Vec<V3>) {
    let (u, v) = slice_axes(axis);
    let to3 = |p: [f64; 2]| {
        let mut q = [at; 3];
        q[u] = p[0];
        q[v] = p[1];
        q
    };
    let r = |p: [f64; 2]| eval_point(region, ctx, to3(p)).max(lo[u] - p[0]).max(p[0] - hi[u]).max(lo[v] - p[1]).max(p[1] - hi[v]);
    let cross = |a: [f64; 2], b: [f64; 2], ra: f64| {
        let (mut a, mut b) = (a, b);
        for _ in 0..40 {
            if ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt() < h * 1e-6 {
                break;
            }
            let m = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
            if inside(r(m)) == inside(ra) { a = m } else { b = m }
        }
        [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])]
    };
    let length = |pts: &[[f64; 2]]| pts.windows(2).map(|w| ((w[1][0] - w[0][0]).powi(2) + (w[1][1] - w[0][1]).powi(2)).sqrt()).sum::<f64>();
    let mut out = Vec::new();
    let (loops, open) = slice_checked(g, ctx, axis, at, lo, hi, h);
    // Never by the region's value at it, which is no distance.
    let open: Vec<V3> = open
        .into_iter()
        .filter(|q| {
            let c: [I; 3] = std::array::from_fn(|k| if k == axis { I::point(at) } else { I::new((q[k] - h).max(lo[k]), (q[k] + h).min(hi[k])) });
            c.iter().all(|x| x.lo <= x.hi) && eval_interval(region, ctx, c, None).may_be_inside()
        })
        .collect();
    for l in loops {
        let mut pts = l.pts;
        let mut rs: Vec<f64> = pts.iter().map(|&p| r(p)).collect();
        if l.closed {
            match rs.iter().position(|&x| !inside(x)) {
                None => {
                    let mut p = pts.clone();
                    p.push(pts[0]);
                    out.push(Loop { perimeter: length(&p), pts, closed: true, area: 0.0 });
                    continue;
                }
                Some(k) => {
                    pts.rotate_left(k);
                    rs.rotate_left(k);
                    pts.push(pts[0]);
                    rs.push(rs[0]);
                }
            }
        }
        let mut cur: Vec<[f64; 2]> = Vec::new();
        for k in 0..pts.len() {
            let within = inside(rs[k]);
            if k > 0 && within != inside(rs[k - 1]) {
                cur.push(cross(pts[k - 1], pts[k], rs[k - 1]));
                if !within {
                    out.push(Loop { perimeter: length(&cur), pts: std::mem::take(&mut cur), closed: false, area: 0.0 });
                }
            }
            if within {
                cur.push(pts[k]);
            }
        }
        if cur.len() >= 2 {
            out.push(Loop { perimeter: length(&cur), pts: cur, closed: false, area: 0.0 });
        }
    }
    out.retain(|l| l.pts.len() >= 2);
    (out, open)
}

fn quad_descend(
    full: &Tape,
    tape: &Arc<Tape>,
    ctx: &Ctx,
    to3: &(dyn Fn([f64; 2]) -> V3 + Sync),
    o: [f64; 2],
    h: f64,
    axis: usize,
    at: f64,
    uv: (usize, usize),
    i: [i64; 2],
    size: i64,
    open: &std::sync::Mutex<Vec<V3>>,
) -> Vec<Seg> {
    // Same formula as the corner positions in `march`, so bounds agree bit-for-bit.
    let lo = [o[0] + h * i[0] as f64, o[1] + h * i[1] as f64];
    let hi = [o[0] + h * (i[0] + size) as f64, o[1] + h * (i[1] + size) as f64];
    let mut b = [I::point(0.0); 3];
    b[axis] = I::point(at);
    b[uv.0] = I::new(lo[0], hi[0]);
    b[uv.1] = I::new(lo[1], hi[1]);
    let mut ch = vec![BOTH; tape.len()];
    let r = eval_interval(tape, ctx, b, Some(&mut ch));
    if r.none_inside() || r.all_inside() {
        return Vec::new();
    }
    let sub = tape.narrowed(&ch);
    if size == 1 {
        return march(full, &sub, ctx, to3, o, h, i, open);
    }
    let hs = size / 2;
    let kids = [[0, 0], [hs, 0], [0, hs], [hs, hs]];
    let parts: Vec<Vec<Seg>> = kids.par_iter().map(|k| quad_descend(full, &sub, ctx, to3, o, h, axis, at, uv, [i[0] + k[0], i[1] + k[1]], hs, open)).collect();
    parts.into_iter().flatten().collect()
}

fn march(full: &Tape, tape: &Tape, ctx: &Ctx, to3: &(dyn Fn([f64; 2]) -> V3 + Sync), o: [f64; 2], h: f64, i: [i64; 2], open: &std::sync::Mutex<Vec<V3>>) -> Vec<Seg> {
    let p = |a: i64, b: i64| [o[0] + h * a as f64, o[1] + h * b as f64];
    let (x, y) = (i[0], i[1]);
    let c = [(x, y), (x + 1, y), (x + 1, y + 1), (x, y + 1)].map(|(a, b)| p(a, b));
    let center = [o[0] + h * (x as f64 + 0.5), o[1] + h * (y as f64 + 0.5)];
    let mut v = Vec::new();
    let pts = [to3(c[0]), to3(c[1]), to3(c[2]), to3(c[3]), to3(center)];
    eval_points(tape, ctx, &pts, &mut v);
    // The curve is where the field changes sign: a corner on 0 inside the material reads with it.
    let undecided = drawn(full, ctx, &pts, &mut v, None);
    if !undecided.is_empty() {
        open.lock().unwrap().extend(undecided);
    }
    let ins = [0, 1, 2, 3].map(|k| inside(v[k]));
    // Edges (from lower to higher grid corner): e0 c0-c1, e1 c1-c2, e2 c3-c2, e3 c0-c3.
    let edges: [(usize, usize, EdgeKey); 4] = [(0, 1, (x, y, 0)), (1, 2, (x + 1, y, 1)), (3, 2, (x, y + 1, 0)), (0, 3, (x, y, 1))];
    let cross = |e: usize| {
        let (a, b, _) = edges[e];
        let d = v[a] - v[b];
        let t = if d == 0.0 { 0.5 } else { (v[a] / d).clamp(0.0, 1.0) };
        [c[a][0] + (c[b][0] - c[a][0]) * t, c[a][1] + (c[b][1] - c[a][1]) * t]
    };
    let crossing: Vec<usize> = (0..4).filter(|&e| ins[edges[e].0] != ins[edges[e].1]).collect();
    let pairs: Vec<(usize, usize)> = match crossing.len() {
        2 => vec![(crossing[0], crossing[1])],
        4 => {
            if inside(v[4]) == ins[0] {
                vec![(0, 1), (2, 3)]
            } else {
                vec![(3, 0), (1, 2)]
            }
        }
        _ => vec![],
    };
    // Orientation is topological, never geometric (segments can have zero length): walking the cell
    // counter-clockwise, a segment runs from where the walk leaves material to where it enters.
    let ccw = [(0, 1), (1, 2), (2, 3), (3, 0)];
    let exits = |e: usize| ins[ccw[e].0] && !ins[ccw[e].1];
    let mut out = Vec::new();
    for (ea, eb) in pairs {
        let (from, to) = if exits(ea) { (ea, eb) } else { (eb, ea) };
        out.push(Seg { a: edges[from].2, b: edges[to].2, pa: cross(from), pb: cross(to) });
    }
    out
}

fn join(segs: Vec<Seg>) -> Vec<Loop> {
    let starts: HashMap<EdgeKey, usize> = segs.iter().enumerate().map(|(i, s)| (s.a, i)).collect();
    let mut used = vec![false; segs.len()];
    let mut loops = Vec::new();
    let ends: std::collections::HashSet<EdgeKey> = segs.iter().map(|s| s.b).collect();
    let heads = (0..segs.len()).filter(|&i| !ends.contains(&segs[i].a));
    let order: Vec<usize> = heads.chain(0..segs.len()).collect();
    for s0 in order {
        if used[s0] {
            continue;
        }
        used[s0] = true;
        let mut pts = vec![segs[s0].pa, segs[s0].pb];
        let mut end = segs[s0].b;
        let mut closed = false;
        while let Some(&n) = starts.get(&end) {
            if n == s0 {
                closed = true;
                pts.pop();
                break;
            }
            if used[n] {
                break;
            }
            used[n] = true;
            pts.push(segs[n].pb);
            end = segs[n].b;
        }
        let m = pts.len();
        let mut area = 0.0;
        let mut perim = 0.0;
        for k in 0..m {
            if !closed && k == m - 1 {
                break;
            }
            let (a, b) = (pts[k], pts[(k + 1) % m]);
            area += a[0] * b[1] - b[0] * a[1];
            perim += ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
        }
        loops.push(Loop { pts, closed, area: area / 2.0, perimeter: perim });
    }
    loops.sort_by(|a, b| b.area.abs().total_cmp(&a.area.abs()));
    loops
}

/// How far a drawn cut contour strays from the section it cuts, each the largest distance (mm) from a sample on it
/// to the section's boundary (searched down the field's slope, so never short of the nearest): `intrusion` from the
/// air (material the cut leaves where the section has none, narrowing a hole), `overcut` from the material
/// (material the cut takes away).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stray {
    pub intrusion: f64,
    pub overcut: f64,
}

/// Samples along each side, ends included, before searching between them for the peaks.
const SAMPLES: usize = 16;
/// Rays a sample's search for the nearest boundary also tries, all round.
const RAYS: usize = 16;
/// Boundary normals further apart than 5 degrees (this cosine) have a corner between them.
const TURN: f64 = 0.996_194_698;

/// Where a sample's search for the boundary ended: its signed distance (positive from the air), the boundary
/// point, and the field's unit slope at the sample (zero where it has none).
struct Reach {
    r: f64,
    at: [f64; 2],
    normal: [f64; 2],
}

#[derive(Clone, Copy)]
struct Side {
    stray: Stray,
    /// How far to move the side along its normal for its samples to leave the air.
    push: f64,
    /// The section's boundary nearest the side's worst interior sample, and nearest its middle.
    worst: [f64; 2],
    mid: [f64; 2],
}

/// The plane's field cut down to a box about one side, read only inside it.
struct Local {
    tape: Tape,
    lo: [f64; 2],
    hi: [f64; 2],
}

struct Plane<'a> {
    tape: &'a Tape,
    tol: f64,
    /// Intrusion this small is none: the field's rounding and the search's own precision.
    none: f64,
    ctx: &'a Ctx,
    axis: usize,
    at: f64,
}

impl Plane<'_> {
    fn at3(&self, p: [f64; 2]) -> V3 {
        let (u, v) = slice_axes(self.axis);
        let mut q = [self.at; 3];
        q[u] = p[0];
        q[v] = p[1];
        q
    }

    fn local(&self, lo: [f64; 2], hi: [f64; 2]) -> Local {
        let (u, v) = slice_axes(self.axis);
        let mut b = [I::point(self.at); 3];
        b[u] = I::new(lo[0], hi[0]);
        b[v] = I::new(lo[1], hi[1]);
        let mut ch = vec![BOTH; self.tape.len()];
        eval_interval(self.tape, self.ctx, b, Some(&mut ch));
        Local { tape: self.tape.simplify(&ch), lo, hi }
    }

    /// Signed distance from `p` to the section's boundary, searched down the field's slope (along `n`, pointing
    /// into the material, where it has none) and never short of the nearest boundary: positive from the
    /// air, negative from the material, infinite when nothing flips. With the boundary point it reaches.
    fn reach(&self, l: &Local, p: [f64; 2], n: [f64; 2]) -> Reach {
        let (u, v) = slice_axes(self.axis);
        let tape = |q: [f64; 2]| if (0..2).all(|k| l.lo[k] <= q[k] && q[k] <= l.hi[k]) { &l.tape } else { self.tape };
        let g = eval_grad(tape(p), self.ctx, self.at3(p));
        let air = !inside(g[0]);
        let slope = g[1 + u].hypot(g[1 + v]);
        // Downhill from the air, uphill from the material.
        let normal = if slope > 0.0 && slope.is_finite() { [g[1 + u] / slope, g[1 + v] / slope] } else { [0.0; 2] };
        let sign = if air { -1.0 } else { 1.0 };
        let dir = if slope > 0.0 && slope.is_finite() { [sign * g[1 + u] / slope, sign * g[1 + v] / slope] } else { [-sign * n[0], -sign * n[1]] };
        let to = |t: f64| [p[0] + dir[0] * t, p[1] + dir[1] * t];
        let flipped = |t: f64| inside(eval_point(tape(to(t)), self.ctx, self.at3(to(t)))) == air;
        // Nearer than this the field's rounding decides, not the shape.
        let near = 1e-9 * (1.0 + p[0].abs().max(p[1].abs()));
        // A distance field's own reading brackets the boundary in two samples; any other is searched for.
        let est = g[0].abs() / slope;
        let est = if est.is_finite() { est } else { 0.0 };
        let (mut lo, mut hi) = (0.0, est * (1.0 + 5e-5) + near);
        if flipped(hi) {
            let below = est * (1.0 - 5e-5) - near;
            if below > 0.0 && flipped(below) {
                hi = below;
            } else {
                lo = below.max(0.0);
            }
        } else {
            while !flipped(hi) {
                if hi > 1e12 {
                    return Reach { r: if air { f64::INFINITY } else { f64::NEG_INFINITY }, at: p, normal };
                }
                (lo, hi) = (hi, hi * 2.0);
            }
        }
        while hi - lo > (1e-4 * hi).max(near) {
            let m = 0.5 * (lo + hi);
            if flipped(m) { hi = m } else { lo = m }
        }
        let mut best = (hi, to(0.5 * (lo + hi)));
        // A field that is no distance (a max of terms, say) can slope past a nearer boundary: look for one nearer
        // all round, so the reach is the nearest crossing of these rays.
        if hi > self.none {
            for k in 0..RAYS {
                let a = std::f64::consts::TAU * k as f64 / RAYS as f64;
                let ray = [a.cos(), a.sin()];
                let at = |t: f64| [p[0] + ray[0] * t, p[1] + ray[1] * t];
                let flips = |t: f64| inside(eval_point(tape(at(t)), self.ctx, self.at3(at(t)))) == air;
                // Probe at the best reach; when that is past `tol`, which a near boundary would not leave, nearer
                // too, halving, and keep the nearest crossing: a ray can cross a hole and come out again.
                // (Never under `near`: a `tol` of 0 would halve the probe toward 0 without end.)
                let floor = (if best.0 > self.tol { self.tol / 16.0 } else { best.0 } * (1.0 - 1e-4)).max(near);
                let (mut t, mut hi) = (best.0 * (1.0 - 1e-4), f64::INFINITY);
                while t >= floor {
                    if flips(t) {
                        hi = t;
                    }
                    t *= 0.5;
                }
                if !hi.is_finite() {
                    continue;
                }
                let mut lo = 0.5 * hi;
                while hi - lo > (1e-4 * hi).max(near) {
                    let m = 0.5 * (lo + hi);
                    if flips(m) { hi = m } else { lo = m }
                }
                best = (hi, at(0.5 * (lo + hi)));
            }
        }
        Reach { r: if air { best.0 } else { -best.0 }, at: best.1, normal }
    }

    fn side(&self, a: [f64; 2], b: [f64; 2]) -> Side {
        let d = [b[0] - a[0], b[1] - a[1]];
        let len = d[0].hypot(d[1]);
        let mut s = Side { stray: Stray::default(), push: 0.0, worst: a, mid: a };
        if len == 0.0 {
            return s;
        }
        // Material lies left of every loop `join` draws, outer or hole.
        let n = [-d[1] / len, d[0] / len];
        let margin = 4.0 * self.tol + 0.25 * len;
        let l = self.local([a[0].min(b[0]) - margin, a[1].min(b[1]) - margin], [a[0].max(b[0]) + margin, a[1].max(b[1]) + margin]);
        let read = |t: f64| (t, self.reach(&l, [a[0] + d[0] * t, a[1] + d[1] * t], n));
        let mut read_at: Vec<(f64, Reach)> = (0..=SAMPLES).map(|k| read(k as f64 / SAMPLES as f64)).collect();
        // Between samples the stray is smooth unless the boundary turns a corner there, where it peaks sharply:
        // bisect toward each corner until it is pinned within `none` (strays change no faster than the distance
        // along the side).
        let turns = |x: &Reach, y: &Reach| x.normal[0] * y.normal[0] + x.normal[1] * y.normal[1] < TURN;
        let fine = self.none / len;
        let mut corners: Vec<(usize, usize)> = (0..SAMPLES).filter(|&k| turns(&read_at[k].1, &read_at[k + 1].1)).map(|k| (k, k + 1)).collect();
        while let Some((i, j)) = corners.pop() {
            let (t0, t1) = (read_at[i].0, read_at[j].0);
            if t1 - t0 <= fine || read_at.len() > 8 * SAMPLES {
                continue;
            }
            read_at.push(read(0.5 * (t0 + t1)));
            let m = read_at.len() - 1;
            for (x, y) in [(i, m), (m, j)] {
                if turns(&read_at[x].1, &read_at[y].1) {
                    corners.push((x, y));
                }
            }
        }
        // Each way, search the samples either side of the furthest for its true peak.
        read_at.sort_by(|x, y| x.0.total_cmp(&y.0));
        for way in [1.0, -1.0] {
            let k = (0..read_at.len()).max_by(|&i, &j| (way * read_at[i].1.r).total_cmp(&(way * read_at[j].1.r))).unwrap();
            let (mut lo, mut hi) = (read_at[k.saturating_sub(1)].0, read_at[(k + 1).min(read_at.len() - 1)].0);
            const G: f64 = 0.381_966_011_250_105_2;
            let (mut x, mut y) = (lo + G * (hi - lo), hi - G * (hi - lo));
            let (mut fx, mut fy) = (read(x), read(y));
            while hi - lo > fine {
                if way * fx.1.r >= way * fy.1.r {
                    (hi, y, fy) = (y, x, fx);
                    x = lo + G * (hi - lo);
                    fx = read(x);
                } else {
                    (lo, x, fx) = (x, y, fy);
                    y = hi - G * (hi - lo);
                    fy = read(y);
                }
            }
            read_at.extend([fx, fy]);
        }
        let mut peak = -1.0;
        for (t, q) in &read_at {
            s.stray.intrusion = s.stray.intrusion.max(q.r);
            s.stray.overcut = s.stray.overcut.max(-q.r);
            // Searched downhill, the boundary is that far; along the normal, further by the angle between.
            let along = if q.normal == [0.0; 2] { 1.0 } else { -(q.normal[0] * n[0] + q.normal[1] * n[1]) };
            if q.r > 0.0 {
                s.push = s.push.max(q.r / along.max(0.25));
            }
            if *t == 0.5 {
                s.mid = q.at;
            }
            if *t > 0.0 && *t < 1.0 && q.r.abs() > peak {
                (peak, s.worst) = (q.r.abs(), q.at);
            }
        }
        s
    }

    fn sides(&self, pts: &[[f64; 2]]) -> Vec<Side> {
        (0..pts.len()).into_par_iter().map(|i| self.side(pts[i], pts[(i + 1) % pts.len()])).collect()
    }
}

/// Moves each side into the material by how far it strays into the air, its corners to where the moved sides meet
/// (cut off where the material turns away sharply). A side its neighbours' moves overrun, so it would run backward,
/// is dropped and they meet instead. Returns the corners, each with the one it moved from.
fn push_out(pts: &[[f64; 2]], sides: &[Side], none: f64) -> Vec<([f64; 2], usize)> {
    struct Line {
        from: usize,
        p: [f64; 2],
        d: [f64; 2],
        n: [f64; 2],
        off: f64,
    }
    let m = pts.len();
    let mut lines: Vec<Line> = (0..m)
        .map(|i| {
            let (a, b) = (pts[i], pts[(i + 1) % m]);
            let d = [b[0] - a[0], b[1] - a[1]];
            let len = d[0].hypot(d[1]).max(f64::MIN_POSITIVE);
            let n = [-d[1] / len, d[0] / len];
            let off = Some(sides[i].push).filter(|&e| e > none && e.is_finite()).unwrap_or(0.0);
            Line { from: i, p: [a[0] + n[0] * off, a[1] + n[1] * off], d, n, off }
        })
        .collect();
    loop {
        let k = lines.len();
        if k < 3 {
            return pts.iter().copied().zip(0..).collect();
        }
        // The corner (one point, or two across a cut-off) where line j-1 ends and line j starts.
        let corners: Vec<Vec<[f64; 2]>> = (0..k)
            .map(|j| {
                let (a, b) = (&lines[(j + k - 1) % k], &lines[j]);
                let v = pts[b.from];
                if a.off == 0.0 && b.off == 0.0 && (a.from + 1) % m == b.from {
                    return vec![v];
                }
                let cross = a.d[0] * b.d[1] - a.d[1] * b.d[0];
                let meet = (cross.abs() > 1e-12 * a.d[0].hypot(a.d[1]) * b.d[0].hypot(b.d[1])).then(|| {
                    let t = ((b.p[0] - a.p[0]) * b.d[1] - (b.p[1] - a.p[1]) * b.d[0]) / cross;
                    [a.p[0] + a.d[0] * t, a.p[1] + a.d[1] * t]
                });
                // Turning left, into the material, the moved sides cross: meet there. Turning right they part:
                // meet unless that is a long spike into the material, then cut it off.
                match meet {
                    Some(q) if cross > 0.0 || (q[0] - v[0]).hypot(q[1] - v[1]) <= 4.0 * a.off.max(b.off) => vec![q],
                    _ => vec![[v[0] + a.n[0] * a.off, v[1] + a.n[1] * a.off], [v[0] + b.n[0] * b.off, v[1] + b.n[1] * b.off]],
                }
            })
            .collect();
        let backward = (0..k).find(|&j| {
            let (s, e) = (corners[j][corners[j].len() - 1], corners[(j + 1) % k][0]);
            (e[0] - s[0]) * lines[j].d[0] + (e[1] - s[1]) * lines[j].d[1] < 0.0
        });
        match backward {
            Some(j) => _ = lines.remove(j),
            None => {
                let mut out: Vec<([f64; 2], usize)> = corners.into_iter().zip(&lines).flat_map(|(c, l)| c.into_iter().map(move |q| (q, l.from))).collect();
                out.dedup_by(|a, b| a.0 == b.0);
                while out.len() > 1 && out[0].0 == out[out.len() - 1].0 {
                    out.pop();
                }
                return out;
            }
        }
    }
}

fn worst(sides: &[Side]) -> Stray {
    sides.iter().fold(Stray::default(), |a, s| Stray { intrusion: a.intrusion.max(s.stray.intrusion), overcut: a.overcut.max(s.stray.overcut) })
}

/// Puts back the sharp corners a drawn contour cuts across, `h` apart or less: where the section's normal turns past 5
/// degrees between neighbouring points on its boundary and the tangents there meet on the boundary, at that point.
/// Returns the points, each with whether it is such a corner.
pub fn sharpen(tape: &Tape, ctx: &Ctx, axis: usize, at: f64, pts: &[[f64; 2]], closed: bool, h: f64) -> Vec<([f64; 2], bool)> {
    let (u, v) = slice_axes(axis);
    let at3 = |p: [f64; 2]| {
        let mut q = [at; 3];
        q[u] = p[0];
        q[v] = p[1];
        q
    };
    // The field's value over its slope (a distance, near the boundary) and its unit slope.
    let read = |p: [f64; 2]| {
        let g = eval_grad(tape, ctx, at3(p));
        let slope = g[1 + u].hypot(g[1 + v]);
        if slope > 0.0 && slope.is_finite() { (g[0] / slope, [g[1 + u] / slope, g[1 + v] / slope]) } else { (f64::INFINITY, [0.0; 2]) }
    };
    let normals: Vec<(f64, [f64; 2])> = pts.par_iter().map(|&p| read(p)).collect();
    let m = pts.len();
    let mut out = Vec::with_capacity(m);
    for i in 0..m {
        out.push((pts[i], false));
        if !closed && i + 1 == m {
            break;
        }
        let j = (i + 1) % m;
        let ((da, na), (db, nb)) = (normals[i], normals[j]);
        // A point read off a cell's edge across the corner is a little off its face: onto it first.
        let onto = |p: [f64; 2], d: f64, n: [f64; 2]| if d.is_finite() { [p[0] - d * n[0], p[1] - d * n[1]] } else { p };
        let (a, b) = (onto(pts[i], da, na), onto(pts[j], db, nb));
        let det = na[0] * nb[1] - na[1] * nb[0];
        if na[0] * nb[0] + na[1] * nb[1] >= TURN || det.abs() < 1e-9 {
            continue;
        }
        let (ra, rb) = (na[0] * a[0] + na[1] * a[1], nb[0] * b[0] + nb[1] * b[1]);
        let c = [(ra * nb[1] - rb * na[1]) / det, (na[0] * rb - nb[0] * ra) / det];
        if (c[0] - 0.5 * (a[0] + b[0])).hypot(c[1] - 0.5 * (a[1] + b[1])) <= 2.0 * h && read(c).0.abs() <= 1e-4 * h {
            out.push((c, true));
        }
    }
    out
}

/// Fits closed cut contours, each drawn with material on its left and its corners on the section's boundary, to the
/// exact section it cuts. Sides that sag into the air (chords across a hole, a concave corner cut across) move into
/// the material by their sag, so the cut never narrows an opening; sides that would then stray past `tol` split at
/// the boundary first, into pieces no shorter than `min_len`. Returns each contour and how far it strays.
pub fn fit_cuts(tape: &Tape, ctx: &Ctx, axis: usize, at: f64, loops: &[Vec<[f64; 2]>], tol: f64, min_len: f64) -> Vec<(Vec<[f64; 2]>, Stray)> {
    // What counts as no stray, and how finely a side's searches look: never under the field's own rounding
    // (`Plane::reach`'s `near`), which a `tol` of 0 (a contour kept as sampled) would put it at, and no search
    // down to it would end.
    let rounding = 1e-9 * loops.iter().flatten().fold(1.0, |m: f64, p| m.max(1.0 + p[0].abs().max(p[1].abs())));
    let none = (1e-3 * tol).min(1e-6).max(rounding);
    let plane = Plane { tape, tol, none, ctx, axis, at };
    let mut fits: Vec<(Vec<[f64; 2]>, Stray)> = loops.iter().map(|pts| fit_loop(&plane, pts, tol, min_len)).collect();
    // A loop finer than the grid can draw (slivers of a slot narrower than a cell) can fold, or run into
    // another, as it moves: cut those as drawn instead, and say how far they stray.
    let drawn: Vec<&[[f64; 2]]> = fits.iter().map(|f| f.0.as_slice()).collect();
    let mut bad = crossing(&drawn);
    for (k, pts) in loops.iter().enumerate() {
        bad[k] |= fits[k].0.len() >= 3 && area(&fits[k].0) * area(pts) <= 0.0;
    }
    for (k, pts) in loops.iter().enumerate() {
        if bad[k] {
            fits[k] = (pts.clone(), worst(&plane.sides(pts)));
        }
    }
    fits
}

fn area(p: &[[f64; 2]]) -> f64 {
    (0..p.len()).map(|k| p[k][0] * p[(k + 1) % p.len()][1] - p[(k + 1) % p.len()][0] * p[k][1]).sum::<f64>() / 2.0
}

/// Which closed polylines a side of crosses (another side, of it or of another, sharing no corner with it): sides
/// swept in order of their least x.
fn crossing(loops: &[&[[f64; 2]]]) -> Vec<bool> {
    let ends = |(l, i): (usize, usize)| (loops[l][i], loops[l][(i + 1) % loops[l].len()]);
    let mut sides: Vec<(usize, usize)> = loops.iter().enumerate().flat_map(|(l, p)| (0..p.len()).map(move |i| (l, i))).collect();
    let lo = |s: (usize, usize)| ends(s).0[0].min(ends(s).1[0]);
    let hi = |s: (usize, usize)| ends(s).0[0].max(ends(s).1[0]);
    sides.sort_by(|&a, &b| lo(a).total_cmp(&lo(b)));
    let turn = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    let mut bad = vec![false; loops.len()];
    for (k, &x) in sides.iter().enumerate() {
        for &y in &sides[k + 1..] {
            if lo(y) > hi(x) {
                break;
            }
            let ((a, b), (c, d)) = (ends(x), ends(y));
            let m = loops[x.0].len();
            if x.0 == y.0 && ((x.1 + 1) % m == y.1 || (y.1 + 1) % m == x.1) {
                continue;
            }
            if turn(a, b, c) * turn(a, b, d) < 0.0 && turn(c, d, a) * turn(c, d, b) < 0.0 {
                (bad[x.0], bad[y.0]) = (true, true);
            }
        }
    }
    bad
}

fn fit_loop(plane: &Plane, pts: &[[f64; 2]], tol: f64, min_len: f64) -> (Vec<[f64; 2]>, Stray) {
    let none = plane.none;
    // Corners stay on the boundary here; only the drawn contour moves off it.
    let mut on = pts.to_vec();
    let mut rounds = 0;
    loop {
        let m = on.len();
        let sides = plane.sides(&on);
        if m < 3 {
            return (on, worst(&sides));
        }
        let moved = push_out(&on, &sides, none);
        let drawn: Vec<[f64; 2]> = moved.iter().map(|q| q.0).collect();
        let after = if drawn == on { sides.clone() } else { plane.sides(&drawn) };
        let w = worst(&after);
        rounds += 1;
        if w.intrusion <= none && w.overcut <= tol || rounds > 24 {
            return (drawn, w);
        }
        // Split the sides straying past `tol` all told at their worst, and those beside a moved corner that
        // strays at their middle.
        let mut split: Vec<Option<[f64; 2]>> = sides.iter().map(|s| (s.stray.intrusion + s.stray.overcut > tol).then_some(s.worst)).collect();
        for (j, s) in after.iter().enumerate() {
            if s.stray.intrusion > none || s.stray.overcut > tol {
                for k in [moved[j].1, moved[(j + 1) % moved.len()].1] {
                    for i in [(k + m - 1) % m, k] {
                        split[i] = split[i].or(Some(sides[i].mid));
                    }
                }
            }
        }
        let mut next = Vec::with_capacity(2 * m);
        for i in 0..m {
            next.push(on[i]);
            let b = on[(i + 1) % m];
            let apart = |q: [f64; 2]| (q[0] - on[i][0]).hypot(q[1] - on[i][1]).min((q[0] - b[0]).hypot(q[1] - b[1])) >= min_len;
            if let Some(q) = split[i].map(|q| if apart(q) { q } else { sides[i].mid }).filter(|&q| apart(q)) {
                next.push(q);
            }
        }
        if next.len() > m {
            on = next;
        } else if w.intrusion > none && drawn != on {
            // Too short to split, still in the air: move the moved contour on.
            on = drawn;
        } else {
            return (drawn, w);
        }
    }
}
