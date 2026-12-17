//! Split planar motion in the frame of a sprocket or a neighbouring link. A cell near a tooth
//! only has to follow intervals in which a roller can reach that cell.
use super::*;
use crate::Placed;
use ink_core::eval::{Inputs, eval_interval, eval_interval_clamped, eval_interval_scope, eval_interval_scope_every};
use ink_core::interval::{I, add_o, mag, mul_o, mul_up, sub_o};
use ink_core::tape::Op;

type Cell = [I; 2];

pub(super) fn clear(v: &mut ModelView, claim: &Claim, span: (f64, f64)) -> Option<Check> {
    let g = &v.doc.g;
    if let Claim::Subset(a, b) = *claim
        && matches!(g.nodes[a as usize], Node::Bin(BinOp::Min, ..))
        && !g.depends_on_t(b)
        && contained(v, a, b, span).is_some()
    {
        return Some(proven(span, "covered every moving part inside the fixed region"));
    }
    let g = &v.doc.g;
    let (a, b, zone) = match *claim {
        Claim::Disjoint(a, b) => (a, b, None),
        Claim::Subset(f, n) => match g.nodes[n as usize] {
            Node::Un(UnOp::Neg, b) => (f, b, None),
            _ => {
                let Node::Bin(BinOp::Max, a, b) = g.nodes[f as usize] else { return None };
                (a, b, Some(v.doc.placement_of(n)?))
            }
        },
        _ => return None,
    };
    let (p, q) = (v.doc.placement_of(a)?, v.doc.placement_of(b)?);
    let travels = |f: Xf| f.t.iter().any(|&n| g.depends_on_t(n));
    let (link, other) = if zone.is_some_and(|z| z.at == p.at) || (!travels(p.at) && matches!(claim, Claim::Disjoint(..))) { (q, p) } else { (p, q) };
    // Routing hints only. The actual placements and fields decide the proof.
    let periodic = |f: Xf| g.reachable(&f.t).into_iter().any(|n| matches!(g.nodes[n as usize], Node::Un(UnOp::Floor, _)));
    let polar = |f| g.reachable(&[f]).into_iter().any(|n| matches!(g.nodes[n as usize], Node::Bin(BinOp::Atan2, _, _)));
    let candidate = if travels(other.at) { periodic(other.at) } else { polar(other.shape) };
    if !travels(link.at) || !candidate || !periodic(link.at) {
        return None;
    }
    let ctx = Ctx { t_span: Some(span), ..v.ctx.clone() };
    let roots = claim.fields();
    if !ctx.p_spans.is_empty() || !claims::banded_reads(v, &roots).is_empty() || roots.iter().any(|&n| g.motion_reads(n).iter().any(|m| matches!(m, MotionRead::Drive(_)))) {
        return None;
    }
    for p in [link, other] {
        rigid(v, p, &ctx)?;
    }
    if (0..3).any(|i| link.at.r[i][2] != other.at.r[i][2]) {
        return None;
    }
    // A shared pin permits overlap strictly inside its contact zone.
    // In the zone owner's coordinates, max(other, -zone) > 0 means
    // either there is no material there or that precise point is allowed.
    let obstacle = if let Some(z) = zone {
        if z.at != other.at || g.depends_on_t(z.shape) || g.motion_sensitive_fractions(&[z.shape]) {
            return None;
        }
        let outside = v.doc.g.neg(z.shape);
        v.doc.g.max(other.shape, outside)
    } else {
        other.shape
    };
    // Two proper rotations with the same third column differ by a
    // rotation about z. Its first column (c,s) determines both columns.
    let pose = frames::relative_pose(&mut v.doc.g, other.at, link.at).0;
    let g = &v.doc.g;
    let path = Tape::from_roots(g, &[pose.t[0], pose.t[1], pose.r[0][0], pose.r[1][0]]);
    let dz = eval_interval_scope(&Tape::new(g, pose.t[2]), &ctx, [I::point(0.); 3], None);
    let moving = Tape::new(g, link.shape);
    let stationary = Tape::new(g, obstacle);
    if !dz.is_finite() || !v.whole(link.shape) {
        return None;
    }
    let (lo, hi, _) = v.bounds_checked(link.shape).ok()??;
    let body: [I; 3] = std::array::from_fn(|i| I::new(lo[i], hi[i]));
    if !body.iter().all(|x| x.is_finite()) {
        return None;
    }
    let proved = ink_kernel::cache::memo_region(
        crate::code(),
        "roller-path",
        &[&moving, &stationary, &path],
        &ctx,
        (lo, hi),
        |fp| {
            fp.f64(dz.lo).f64(dz.hi);
        },
        |ctx| prove(&path, &moving, &stationary, ctx, body, dz, span).is_some(),
    );
    if !proved {
        return None;
    }
    Some(proven(span, "covered the full roller path in the rotating frame"))
}

fn proven(span: (f64, f64), note: &'static str) -> Check {
    let m = Motion::none(ink_kernel::ranged::Status::Proven, span);
    Check {
        motion: Some(Stepped { ranged: true, ..Stepped::of(m, true, None) }),
        held: Some(claims::Held::Outright),
        note: Some(note),
        ..checked(Status::Holds, Evidence::Stepped)
    }
}

fn rigid(v: &ModelView, p: Placed, ctx: &Ctx) -> Option<Isometry> {
    let g = &v.doc.g;
    let xf = p.at;
    if g.depends_on_t(p.shape)
        || g.motion_sensitive_fractions(&[p.shape])
        || xf.motion_sensitive_fractions(&v.doc)
        || xf.r.iter().flatten().chain(&xf.t).any(|&n| g.depends_on_spatial(n))
    {
        return None;
    }
    Isometry::over(g, &xf.r, &xf.t, ctx)
}

// A chain may have many independently moving links. Keep each one's local
// bounds (including profile allowances), and require the entire swept box
// on each closed time interval to lie strictly inside the target.
fn contained(v: &mut ModelView, a: u32, b: u32, span: (f64, f64)) -> Option<()> {
    let g = &v.doc.g;
    if !v.ctx.p_spans.is_empty() || v.doc.inexact(&[a, b], &[]).any() || [a, b].iter().any(|&f| g.motion_reads(f).iter().any(|m| matches!(m, MotionRead::Drive(_)))) {
        return None;
    }
    let target = Tape::new(g, b);
    over_bands(v, &[a, b], |v, _| {
        let ctx = Ctx { t_span: Some(span), ..v.ctx.clone() };
        let mut todo = vec![a];
        let mut seen = std::collections::HashSet::new();
        while let Some(n) = todo.pop() {
            if !seen.insert(n) {
                continue;
            }
            if ink_kernel::stop::reached() {
                return None;
            }
            let Some(&p) = v.doc.placed.get(&n) else {
                let Node::Bin(BinOp::Min, i, j) = v.doc.g.nodes[n as usize] else { return None };
                todo.extend([i, j]);
                continue;
            };
            let iso = rigid(v, p, &ctx)?;
            if !v.whole(p.shape) {
                return None;
            }
            let (lo, hi, _) = v.bounds_checked(p.shape).ok()??;
            for (_, (l, h)) in boxes::swept(&v.doc.g, &ctx, &boxes::Sweep::from(&iso), (lo, hi), span, false)? {
                let cell = std::array::from_fn(|j| I::new(l[j], h[j]));
                if !eval_interval(&target, &ctx, cell, None).all_inside() {
                    return None;
                }
            }
        }
        Some(())
    })
}

fn prove(path: &Tape, link: &Tape, wheel: &Tape, ctx: &Ctx, body: [I; 3], dz: I, span: (f64, f64)) -> Option<()> {
    let cover = cover(link, ctx, body)?;
    let inputs = Inputs::of([path], ctx);
    // Output slots stay live to the end. Find their writers in the
    // instruction-indexed enclosure returned by eval_interval_scope_every.
    let out = path.outputs().iter().map(|&s| path.code.iter().rposition(|i| i.out as usize == s).unwrap()).collect();
    let mut tree = Tree { path, ctx: ctx.clone(), inputs, out, nodes: vec![], work: 0 };
    tree.add(I::new(span.0, span.1))?;
    // Bound the swept link, not just the wheel's material. In a subset
    // claim even a zero plateau outside that material must be excluded.
    let extent = interval::add_up(mag(body[0]), mag(body[1]));
    let root = tree.nodes[0].p.map(|x| add_o(x, I::new(-extent, extent)));
    if !root.iter().all(|x| x.is_finite()) {
        return None;
    }
    for (z, radius) in cover.bands() {
        tree.check(wheel, root, add_o(z, dz), radius, &cover)?;
    }
    Some(())
}

// The middle travels as a pair of disks. Above and below it, keep
// the whole bounding box, so a plate can still hit a tooth or a hub.
struct Cover {
    body: [I; 3],
    half: f64,
    pitch: f64,
    radius: f64,
}

impl Cover {
    fn bands(&self) -> Vec<(I, Option<f64>)> {
        let z = self.body[2];
        let mut layers = vec![(I::new(-self.half, self.half), Some(self.radius))];
        if z.lo < -self.half {
            layers.push((I::new(z.lo, -self.half), None));
        }
        if z.hi > self.half {
            layers.push((I::new(self.half, z.hi), None));
        }
        layers
    }
}

// Find radial reads about (0,0) and (pitch,0). The field itself must
// exclude everything outside both cylinders in the middle slab.
fn cover(t: &Tape, ctx: &Ctx, mut b: [I; 3]) -> Option<Cover> {
    let mut radii = vec![];
    for (i, ins) in t.ssa.iter().enumerate() {
        if !matches!(ins.op, Op::Un(UnOp::Sqrt)) {
            continue;
        }
        let node = |j: u32| t.ssa[j as usize];
        let sum = node(ins.a);
        if !matches!(sum.op, Op::Bin(BinOp::Add)) {
            continue;
        }
        for (x, y) in [(sum.a, sum.b), (sum.b, sum.a)] {
            if ![x, y].iter().all(|&k| matches!(node(k).op, Op::Un(UnOp::Square))) || !matches!(node(node(y).a).op, Op::Var(Var::Y)) {
                continue;
            }
            let x = node(node(x).a);
            let off = match x.op {
                Op::Var(Var::X) => 0.,
                Op::Bin(BinOp::Sub) if matches!(node(x.a).op, Op::Var(Var::X)) => {
                    let Op::Const(p) = node(x.b).op else { continue };
                    p
                }
                _ => continue,
            };
            radii.push((off, i));
        }
    }
    let mut half = mag(b[2]);
    if radii.is_empty() {
        // A small probe at a pin can use one circumscribed disk.
        let radius = interval::sqrt_up(interval::add_up(mul_up(mag(b[0]), mag(b[0])), mul_up(mag(b[1]), mag(b[1]))));
        return Some(Cover { body: b, half, pitch: 0., radius });
    }
    radii.sort_by(|x, y| x.0.total_cmp(&y.0));
    let [(0., a), (pitch, c)] = radii[..] else { return None };
    if !pitch.is_finite() {
        return None;
    }
    // Tighten the two plate faces. The gap between adjacent plates
    // may be smaller than the rounding of the initial bounding box.
    let mut inside = 0.;
    for _ in 0..12 {
        let mid = half.midpoint(inside);
        let empty = |z| eval_interval(t, ctx, [b[0], b[1], z], None).none_inside();
        if (b[2].lo >= -mid || empty(I::new(b[2].lo, -mid))) && (b[2].hi <= mid || empty(I::new(mid, b[2].hi))) {
            half = mid;
        } else {
            inside = mid;
        }
    }
    b[2] = I::new(-half, half);
    // Bisection only proposes a cover. Each accepted radius and slab
    // must exclude negative field outside both disks, including any web.
    let mut vals = vec![];
    let mut fits = |h: f64, r: f64| {
        let outside = I::new(r, f64::INFINITY);
        eval_interval_clamped(t, ctx, [b[0], b[1], I::new(-h, h)], &[(a, outside), (c, outside)], &mut vals).is_none_or(I::none_inside)
    };
    let mut radius = mag(b[1]);
    if !fits(0., radius) {
        return None;
    }
    let mut lo = 0.0f64;
    for _ in 0..18 {
        let mid = lo.midpoint(radius);
        if fits(0., mid) { radius = mid } else { lo = mid }
    }
    lo = 0.;
    for _ in 0..12 {
        let mid = lo.midpoint(half);
        if fits(mid, radius) { lo = mid } else { half = mid }
    }
    (lo > 0.).then_some(Cover { body: b, half: lo, pitch, radius })
}

#[derive(Clone, Copy)]
struct Piece {
    time: I,
    p: Cell,
    dir: Cell,
    kids: Option<usize>,
}

// Share each time enclosure across spatial cells and all three slabs.
// Limits only abandon this proof. The ordinary search can still find
// witnesses, including collisions strictly between the endpoints.
const MAX_PIECES: usize = 32_768;
const MAX_WORK: usize = 16_000_000;

struct Tree<'a> {
    path: &'a Tape,
    ctx: Ctx,
    inputs: Inputs,
    out: Vec<usize>,
    nodes: Vec<Piece>,
    work: usize,
}

fn width(x: I) -> f64 {
    x.hi - x.lo
}

impl Tree<'_> {
    fn add(&mut self, time: I) -> Option<()> {
        self.work += self.path.code.len();
        if self.nodes.len() >= MAX_PIECES || self.work > MAX_WORK || ink_kernel::stop::reached() {
            return None;
        }
        self.ctx.t_span = Some((time.lo, time.hi));
        self.ctx.t = time.mid();
        let s = eval_interval_scope_every(self.path, &self.ctx, &self.inputs, [I::point(0.); 3], false);
        let [x, y, c, sin] = std::array::from_fn(|k| s.v[self.out[k]]);
        self.nodes.push(Piece { time, p: [x, y], dir: [c, sin], kids: None });
        Some(())
    }

    fn check(&mut self, w: &Tape, root: Cell, z: I, r: Option<f64>, cover: &Cover) -> Option<()> {
        let mut spatial = vec![(root, vec![0usize])];
        let [u, v, _] = cover.body;
        let pitch = I::point(cover.pitch);
        let scale = if r.is_some() { cover.pitch.abs() } else { mag(u) + mag(v) };
        while let Some(([x, y], mut times)) = spatial.pop() {
            self.work += w.code.len();
            if ink_kernel::stop::reached() || self.work > MAX_WORK {
                return None;
            }
            if eval_interval(w, &self.ctx, [x, y, z], None).lo > 0. {
                continue;
            }
            let size = width(x).max(width(y));
            let mut active = Vec::new();
            while let Some(k) = times.pop() {
                self.work += 1;
                if self.work > MAX_WORK {
                    return None;
                }
                let piece = self.nodes[k];
                let [a, b] = piece.p;
                let [c, s] = piece.dir;
                let dx = sub_o(x, a);
                let dy = sub_o(y, b);
                if let Some(r) = r {
                    let outside = |x: I, y: I| add_o(interval::un(UnOp::Square, x), interval::un(UnOp::Square, y)).lo > mul_up(r, r);
                    if outside(dx, dy) && outside(sub_o(dx, mul_o(c, pitch)), sub_o(dy, mul_o(s, pitch))) {
                        continue;
                    }
                } else {
                    let apart = |a: I, b: I| a.hi < b.lo || b.hi < a.lo;
                    if apart(add_o(mul_o(dx, c), mul_o(dy, s)), u) || apart(sub_o(mul_o(dy, c), mul_o(dx, s)), v) {
                        continue;
                    }
                }
                // Split time while pose uncertainty dominates the cell.
                // This choice affects cost only. Both halves are closed.
                let spread = width(a).max(width(b)) + scale * width(c).max(width(s));
                if spread <= size {
                    active.push(k);
                    continue;
                }
                let j = if let Some(j) = piece.kids {
                    j
                } else {
                    let t = piece.time;
                    let m = t.mid();
                    if !(t.lo < m && m < t.hi) {
                        return None;
                    }
                    let j = self.nodes.len();
                    self.nodes[k].kids = Some(j);
                    self.add(I::new(t.lo, m))?;
                    self.add(I::new(m, t.hi))?;
                    j
                };
                times.extend([j, j + 1]);
            }
            if active.is_empty() {
                continue;
            }
            let (mut left, mut right) = ([x, y], [x, y]);
            let k = usize::from(width(x) < width(y));
            let mid = left[k].mid();
            if !(left[k].lo < mid && mid < right[k].hi) {
                return None;
            }
            left[k].hi = mid;
            right[k].lo = mid;
            spatial.extend([(left, active.clone()), (right, active)]);
        }
        Some(())
    }
}
