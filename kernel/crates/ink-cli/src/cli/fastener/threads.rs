//! Every thread a screw can reach in another part: wherever the motion and every ranged value may put the screw, and
//! however the thread is written.
//!
//! A contact excuses the overlap of a screw and a part, so here nothing is taken for granted: a thread that is there and
//! was not read is said to be ([`Reached::unread`]), and only a part that shows none, or none but the screw's own, is
//! left out.

use super::{BoreField, compose, inverse};
use crate::*;
use ink::eval::{Ctx, eval_interval, eval_point};
use ink::fastener::{AnnularCylZ, FastenerSpec, Meeting, groove_radius, thread_of, threads_about};
use ink::graph::{BinOp, Node};
use ink::interval::I;

/// The most pieces of the motion and the ranged values that are looked at for where a screw stands.
const PIECES: usize = 1 << 14;
/// Points read round a bore.
const ROUND: usize = 32;
/// The most points read along one line a screw stands on.
const POINTS: usize = 1 << 19;

/// What a screw can reach in a part, as fields over the part's own frame.
#[derive(Default)]
pub(super) struct Reached {
    /// Threads the screw does not turn into.
    pub other: Vec<u32>,
    /// Threads nobody could read.
    pub unread: Vec<u32>,
}

/// A line a screw may stand on: the screw's frame in the part's, and from where to where on it the screw's stem may be.
struct Line {
    at: Rigid,
    z: (f64, f64),
}

/// `None` where not even the places the screw can stand at are known.
pub(super) fn reached(s: &mut Session, spec: &FastenerSpec, [screw, mate]: [&Item; 2], tapes: &[Tape; 2], still: bool, moment: &Ctx) -> Option<Reached> {
    let (d, p, (tip, top)) = thread_of(spec)?;
    let (lo, hi, _) = s.bounds(mate.shape)?;
    let lines = lines(s, spec, [screw, mate], (lo, hi), still, moment)?;
    let mut out = Reached::default();
    // A contact then excuses nothing.
    let everywhere = |s: &mut Session| Reached { other: vec![], unread: vec![s.doc.g.constant(-1.0)] };
    for at in shapes_at(s, [screw, mate], moment)? {
        let around = |bore: &BoreField, axis: &Rigid, span| {
            let meeting = Meeting { spec, screw: &|x| eval_point(&tapes[0], &at, x), mate: &|x| bore.at(x) };
            threads_about(meeting, axis, span)
        };
        let Some(axes) = axes(s, mate.shape, &at, &lines, d) else { return Some(everywhere(s)) };
        let mirrored = lines.first().is_some_and(|l| l.at.det() < 0.0);
        let mut found: Vec<(Rigid, AnnularCylZ, Option<bool>)> = Vec::new();
        for mut a in axes {
            if mirrored {
                a.at.r.iter_mut().for_each(|row| row[0] = -row[0]);
            }
            // A thread it is only a little way into is read as far as the screw is long, to tell whose it is.
            let ((from, to), long) = (inverse(&a.at).aabb(lo, hi), top - tip);
            let z = (from[2].max(a.z.0 - long) - p, to[2].min(a.z.1 + long) + p);
            let bore = BoreField::new(&tapes[1], &at, &a.at, d, z);
            found.extend(around(&bore, &a.at, z).into_iter().map(|(ring, takes)| (a.at, ring, takes)));
        }
        for l in &lines {
            let (from, to) = inverse(&l.at).aabb(lo, hi);
            let z = (l.z.0.max(from[2] - p), l.z.1.min(to[2] + p));
            if z.0 >= z.1 {
                continue;
            }
            let bore = BoreField::new(&tapes[1], &at, &l.at, d, z);
            let Some(walls) = Walls::read(&bore, &l.at, z, d, p) else { return Some(everywhere(s)) };
            if walls.ridges(&found, 1).is_none() {
                continue;
            }
            // Something there is no name for: the screw's own axis may be the thread's.
            // About it a thread already found looks like another, seen from beside.
            let there = inverse(&l.at);
            let beside = |ring: &AnnularCylZ| {
                found.iter().any(|(axis, known, _)| {
                    let ends = [known.z_lo, known.z_hi].map(|z| there.apply(axis.apply([0.0, 0.0, z])));
                    let (low, high) = (ends[0][2].min(ends[1][2]), ends[0][2].max(ends[1][2]));
                    ends.iter().any(|e| f64::hypot(e[0], e[1]) <= known.r_out + ring.r_out) && low <= ring.z_hi && ring.z_lo <= high
                })
            };
            let own: Vec<_> = around(&bore, &l.at, z).into_iter().filter(|(ring, _)| !beside(ring)).map(|(ring, takes)| (l.at, ring, takes)).collect();
            found.extend(own);
            if let Some((from, to)) = walls.ridges(&found, RIDGES) {
                found.push((l.at, AnnularCylZ { r_in: 0.0, r_out: 0.5 * d + 0.5 * p, z_lo: from - p, z_hi: to + p }, None));
            }
        }
        for (axis, ring, takes) in found {
            let into = match takes {
                Some(true) => continue,
                Some(false) => &mut out.other,
                None => &mut out.unread,
            };
            let g = &mut s.doc.g;
            let ring = ring.build_sdf(g);
            let xf = Xf { r: axis.r.map(|row| row.map(|v| g.constant(v))), t: axis.t.map(|v| g.constant(v)) };
            into.push(s.doc.warped(ring, &xf));
        }
    }
    Some(out)
}

/// The lines the screw may stand on near a part's box, over every moment and ranged value at once: each piece of them is
/// halved until the screw is within an eighth of its diameter of one line throughout it, so no visit is too short to see.
fn lines(s: &mut Session, spec: &FastenerSpec, [screw, mate]: [&Item; 2], (lo, hi): (V3, V3), still: bool, moment: &Ctx) -> Option<Vec<Line>> {
    // All of its stem: a plain shank does not go into another's thread either.
    let ((d, p, (tip, _)), top) = (thread_of(spec)?, 0.0_f64);
    let [a, b] = unshared(s, screw, mate);
    let g = &mut s.doc.g;
    let mut sum = |f: &dyn Fn(&mut ink::graph::Graph, usize) -> (u32, u32)| {
        let parts: Vec<u32> = (0..3)
            .map(|k| {
                let (x, y) = f(g, k);
                g.bin(BinOp::Mul, x, y)
            })
            .collect();
        let two = g.bin(BinOp::Add, parts[0], parts[1]);
        g.bin(BinOp::Add, two, parts[2])
    };
    let mut nodes: Vec<u32> = (0..3).map(|i| sum(&|_, k| (b.r[k][i], a.r[k][2]))).collect();
    nodes.extend((0..3).map(|i| sum(&|g, k| (b.r[k][i], g.bin(BinOp::Sub, a.t[k], b.t[k])))).collect::<Vec<_>>());
    let tapes: Vec<Tape> = nodes.iter().map(|&n| Tape::new(&s.doc.g, n)).collect();
    // What it depends on: the clock first, then each ranged value.
    let clock = s.motion.filter(|_| !still && ink::claims::reads_t(s, &nodes));
    let ranged = ranged(s, &nodes);
    let mut whole: Vec<(f64, f64)> = clock.into_iter().collect();
    whole.extend(ranged.iter().map(|&k| moment.p_spans.get(k).expect("a ranged value")));
    if !whole.is_empty() && !s.doc.solves_read(&nodes).is_empty() {
        return None;
    }
    let over = |cell: &[(f64, f64)]| {
        let mut ctx = moment.clone();
        let of_clock = clock.map(|_| cell[0]);
        if let Some((from, to)) = of_clock {
            (ctx.t, ctx.t_span) = (0.5 * (from + to), Some((from, to)));
        }
        for (&k, &span) in ranged.iter().zip(&cell[usize::from(clock.is_some())..]) {
            ctx.p_spans.narrow(k, span);
            ctx.params[k as usize] = 0.5 * (span.0 + span.1);
        }
        ctx.derive();
        ctx
    };
    let reach = (0.5 * d + p, tip.abs().max(top.abs()));
    let near = d / 8.0;
    let (mut left, mut seen) = (vec![whole.clone()], 0);
    let mut out: Vec<Line> = Vec::new();
    while let Some(cell) = left.pop() {
        seen += 1;
        if seen > PIECES || ink::stop::reached() {
            return None;
        }
        let ctx = over(&cell);
        let v: Vec<I> = tapes.iter().map(|t| eval_interval(t, &ctx, [I::point(0.0); 3], None)).collect();
        let away = (0..3).any(|i| {
            let ends = [v[i].lo * tip, v[i].hi * tip, v[i].lo * top, v[i].hi * top];
            let (from, to) = ends.into_iter().fold((0.0, 0.0), |(l, h), x| (f64::min(l, x), f64::max(h, x)));
            v[3 + i].lo + from - reach.0 > hi[i] || v[3 + i].hi + to + reach.0 < lo[i]
        });
        if away {
            continue;
        }
        let half = |k: usize| (0..3).map(|i| (0.5 * (v[k + i].hi - v[k + i].lo)).powi(2)).sum::<f64>().sqrt();
        if half(3) + half(0) * reach.1 <= near {
            let mut ctx = over(&cell);
            ctx.t_span = None;
            let pose = |x: &Xf| {
                let v: Vec<f64> = x.r.iter().flatten().chain(&x.t).map(|&n| s.doc.scalar(n, &ctx)).collect();
                Rigid::from_entries(v.try_into().expect("twelve numbers"))
            };
            let at = compose(&inverse(&pose(&b)), &pose(&a));
            if !super::rigid(&at) {
                return None;
            }
            add(&mut out, Line { at, z: (tip - near, top + near) }, near);
            continue;
        }
        // The one of them with the most of its span left.
        let share = |k: usize| (cell[k].1 - cell[k].0) / (whole[k].1 - whole[k].0);
        let k = (0..cell.len()).filter(|&k| cell[k].1 > cell[k].0).max_by(|&a, &b| share(a).total_cmp(&share(b)))?;
        let mid = 0.5 * (cell[k].0 + cell[k].1);
        for half in [(cell[k].0, mid), (mid, cell[k].1)] {
            let mut part = cell.clone();
            part[k] = half;
            left.push(part);
        }
    }
    Some(out)
}

/// Adds a line, or where it runs along one there is.
fn add(lines: &mut Vec<Line>, l: Line, near: f64) {
    for k in lines.iter_mut() {
        let there = inverse(&k.at);
        let ends = [l.z.0, l.z.1].map(|z| there.apply(l.at.apply([0.0, 0.0, z])));
        if ends.iter().all(|e| f64::hypot(e[0], e[1]) <= 0.5 * near) {
            k.z = ends.iter().fold(k.z, |z, e| (z.0.min(e[2]), z.1.max(e[2])));
            return;
        }
    }
    lines.push(l);
}

/// The placements of two parts past what carries them both.
fn unshared(s: &mut Session, a: &Item, b: &Item) -> [Xf; 2] {
    let placed = |s: &mut Session, it: &Item| it.instance.as_ref().map_or_else(|| s.doc.identity(), |i| i.1);
    let own = [placed(s, a), placed(s, b)];
    let shared = a.links.iter().zip(&b.links).take_while(|(x, y)| x.path == y.path && x.at == y.at).count();
    let mut fold = |links: &[ink::lang::Link]| links.iter().fold(s.doc.identity(), |x, l| s.doc.compose(&l.at, &x));
    if shared == 0 || [a, b].iter().zip(&own).any(|(it, x)| fold(&it.links) != *x) {
        return own;
    }
    [fold(&a.links[shared..]), fold(&b.links[shared..])]
}

/// The ranged values `nodes` depend on.
fn ranged(s: &Session, nodes: &[u32]) -> Vec<u32> {
    let spans = &s.ctx.p_spans;
    let mut out: Vec<u32> = s
        .doc
        .params_read(nodes)
        .into_iter()
        .map(|k| k as u32)
        .flat_map(|k| if spans.is_derived(k) { spans.sources(k) } else { vec![k] })
        .filter(|&k| spans.get(k).is_some())
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Where two shapes are read: at `moment`, or, where one of them changes with the clock or a ranged value, at the ends and the
/// middle of each. `None` where there are too many.
fn shapes_at(s: &Session, items: [&Item; 2], moment: &Ctx) -> Option<Vec<Ctx>> {
    let shapes = items.map(|it| it.shape);
    let of = |(from, to): (f64, f64)| [from, 0.5 * (from + to), to];
    let mut out = vec![moment.clone()];
    if let Some(span) = s.motion.filter(|_| ink::claims::reads_t(s, &shapes)) {
        out = of(span).iter().map(|&t| Ctx { t, ..moment.clone() }).collect();
    }
    let ranged = ranged(s, &shapes);
    for &k in &ranged {
        let span = moment.p_spans.get(k)?;
        out = out.iter().flat_map(|c| of(span).map(|x| at_value(c, k, x))).collect();
        if out.len() > 27 {
            return None;
        }
    }
    let at = |c: Ctx| if ranged.is_empty() { c } else { c.param_mids() };
    Some(out.into_iter().map(|c| Ctx { p_spans: Default::default(), ..at(c) }).collect())
}

/// `c` with ranged value `k` at `x` alone.
fn at_value(c: &Ctx, k: u32, x: f64) -> Ctx {
    let mut out = c.clone();
    out.p_spans.narrow(k, (x, x));
    out
}

/// The lines a shape turns about near where the screw may stand, each as a frame about z: where it reads the angle of two
/// directions square to one another, there. A row or a ring of threads is one formula folded onto itself, so its directions are
/// read where the screw is, and not taken to be the same all over. `None` where a thread's own formula changes with the clock or
/// a ranged value.
fn axes(s: &Session, shape: u32, at: &Ctx, lines: &[Line], d: f64) -> Option<Vec<Line>> {
    let g = &s.doc.g;
    let nodes = g.reachable(&[shape]);
    let mut pairs: Vec<(u32, u32, u32)> = Vec::new();
    for &n in &nodes {
        if let Node::Bin(BinOp::Atan2, v, u) = g.nodes[n as usize]
            && !pairs.iter().any(|q| (q.0, q.1) == (u, v))
        {
            pairs.push((u, v, n));
        }
    }
    let step = 0.5 * d;
    let points = |l: &Line| -> Vec<V3> {
        let n = ((l.z.1 - l.z.0) / step).ceil().clamp(1.0, 4096.0) as usize;
        let at = move |k: usize| l.z.0 + (l.z.1 - l.z.0) * k as f64 / n as f64;
        (0..=n).flat_map(|k| [[0.0; 2], [step, 0.0], [-step, 0.0], [0.0, step], [0.0, -step]].map(|[x, y]| l.at.apply([x, y, at(k)]))).collect()
    };
    let points: Vec<V3> = lines.iter().flat_map(points).collect();
    let mut out: Vec<Line> = Vec::new();
    for (u, v, turn) in pairs {
        let tapes = [u, v].map(|f| Tape::new(g, f));
        let mut near = false;
        for &q in &points {
            let known = |a: &Line| {
                let x = inverse(&a.at).apply(q);
                (f64::hypot(x[0], x[1]) <= 2.0 * d).then_some(x[2])
            };
            let Some(axis) = axis_at(&tapes, at, q, d) else { continue };
            let line = Line { at: axis, z: (0.0, 0.0) };
            let Some(z) = known(&line) else { continue };
            near = true;
            let same = |a: &Line| {
                let there = inverse(&a.at);
                [z - d, z + d].iter().all(|&z| there.apply(axis.apply([0.0, 0.0, z])).iter().take(2).all(|c| c.abs() < 1e-6))
            };
            match out.iter_mut().find(|a| same(a)) {
                Some(a) => {
                    let z = known(a).unwrap_or(a.z.0);
                    a.z = (a.z.0.min(z - step), a.z.1.max(z + step));
                }
                None => out.push(Line { at: axis, z: (z - step, z + step) }),
            }
        }
        if near && changes(s, &nodes, turn) {
            return None;
        }
    }
    Some(out)
}

/// The line near `q` two fields are both 0 on, as a frame about it, if they go as two directions square to one another there.
fn axis_at(tapes: &[Tape; 2], at: &Ctx, q: V3, d: f64) -> Option<Rigid> {
    let slopes = |f: &Tape| -> Option<(f64, V3)> {
        let of = |x: V3| eval_point(f, at, x);
        let off = |k: usize, by: f64| of(std::array::from_fn(|i| q[i] + if i == k { by } else { 0.0 }));
        let f0 = of(q);
        let h = d / 16.0;
        let slope: V3 = std::array::from_fn(|k| (off(k, h) - off(k, -h)) / (2.0 * h));
        let said = |k: usize, by: f64| (off(k, by) - f0 - slope[k] * by).abs() <= 1e-7 * (1.0 + f0.abs());
        (f0.is_finite() && slope.iter().all(|c| c.is_finite()) && (0..3).all(|k| said(k, h) && said(k, 2.0 * h) && said(k, -2.0 * h))).then_some((f0, slope))
    };
    let ((u0, u), (v0, v)) = (slopes(&tapes[0])?, slopes(&tapes[1])?);
    let dot = |a: V3, b: V3| (0..3).map(|k| a[k] * b[k]).sum::<f64>();
    let (uu, vv) = (dot(u, u), dot(v, v));
    if !(uu > 1e-12 && vv > 1e-12) || dot(u, v).abs() > 1e-6 * (uu * vv).sqrt() {
        return None;
    }
    let (x, y): (V3, V3) = (u.map(|c| c / uu.sqrt()), v.map(|c| c / vv.sqrt()));
    let z = ink::v3::cross(x, y);
    let t: V3 = std::array::from_fn(|k| q[k] - u0 * u[k] / uu - v0 * v[k] / vv);
    Some(Rigid { r: std::array::from_fn(|k| [x[k], y[k], z[k]]), t })
}

/// Whether what a thread is made of about its angle `turn`, up to where it is joined to other shapes, reads the clock or a
/// ranged value: then it is another thread at another of them.
fn changes(s: &Session, nodes: &[u32], turn: u32) -> bool {
    let g = &s.doc.g;
    let joins = |n: u32| matches!(g.nodes[n as usize], Node::Bin(BinOp::Min | BinOp::Max, ..));
    let (mut of, mut seen) = (vec![turn], std::collections::HashSet::from([turn]));
    while let Some(n) = of.pop() {
        let over = nodes.iter().copied().filter(|&m| {
            let (children, k) = g.nodes[m as usize].children();
            children[..k].contains(&n)
        });
        for m in over.collect::<Vec<_>>() {
            if !joins(m) && seen.insert(m) {
                of.push(m);
            }
        }
    }
    let made: Vec<u32> = seen.into_iter().collect();
    !ranged(s, &made).is_empty() || (s.motion.is_some() && ink::claims::reads_t(s, &made))
}

/// How often a wall goes from air to metal and back along a line for it to be ridged: two grooves.
const RIDGES: usize = 4;

/// A part's wall along a line, where a thread of the screw's size would have its groove.
struct Walls {
    at: Rigid,
    r: f64,
    /// Where each ring of points is.
    z: Vec<f64>,
    solid: Vec<[bool; ROUND]>,
    pitch: f64,
}

impl Walls {
    /// `None` if it is too long to read.
    fn read(bore: &BoreField, line: &Rigid, (z0, z1): (f64, f64), d: f64, p: f64) -> Option<Walls> {
        let (r, n) = (groove_radius(d, p), ((z1 - z0) / (0.125 * p).min(0.06)).ceil().max(1.0));
        if n * ROUND as f64 > POINTS as f64 {
            return None;
        }
        let z: Vec<f64> = (0..=n as usize).map(|k| z0 + (z1 - z0) * k as f64 / n).collect();
        let points: Vec<V3> = z.iter().flat_map(|&z| (0..ROUND).map(move |k| line.apply(round(r, k, z)))).collect();
        let f = eval_points_many_par(bore.tape(&points), bore.ctx, &points);
        let solid = f.chunks(ROUND).map(|c| std::array::from_fn(|k| c[k].is_finite() && c[k] < 0.0)).collect();
        Some(Walls { at: *line, r, z, solid, pitch: p })
    }

    /// From where to where the wall is ridged, `times` or more on one side of it and closer than two pitches, by what is in none
    /// of the threads found. What is the same all round is a groove or a step, and no thread.
    fn ridges(&self, found: &[(Rigid, AnnularCylZ, Option<bool>)], times: usize) -> Option<(f64, f64)> {
        let back: Vec<Rigid> = found.iter().map(|f| inverse(&f.0)).collect();
        let known = |k: usize, z: f64| {
            let q = self.at.apply(round(self.r, k, z));
            found.iter().zip(&back).any(|((_, ring, _), back)| {
                let x = back.apply(q);
                f64::hypot(x[0], x[1]) <= ring.r_out && (ring.z_lo..=ring.z_hi).contains(&x[2])
            })
        };
        let mixed = |ring: &[bool; ROUND]| ring.iter().any(|&s| s != ring[0]);
        let mut all: Option<(f64, f64)> = None;
        for k in 0..ROUND {
            let mut run: Vec<f64> = Vec::new();
            for i in 1..self.z.len() {
                if self.solid[i][k] == self.solid[i - 1][k] || !(mixed(&self.solid[i]) || mixed(&self.solid[i - 1])) || known(k, self.z[i]) {
                    continue;
                }
                if run.last().is_some_and(|&z| self.z[i] - z > 2.0 * self.pitch) {
                    run.clear();
                }
                run.push(self.z[i]);
                if run.len() >= times {
                    let (from, to) = all.unwrap_or((run[0], run[0]));
                    all = Some((from.min(run[0]), to.max(self.z[i])));
                }
            }
        }
        all
    }
}

fn round(r: f64, k: usize, z: f64) -> V3 {
    let (s, c) = (std::f64::consts::TAU * k as f64 / ROUND as f64).sin_cos();
    [r * c, r * s, z]
}
