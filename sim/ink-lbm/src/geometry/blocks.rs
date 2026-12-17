//! The field near the lattice: its blocks' tapes, and the search along a link for its first wall.

use super::*;

/// Inside a field's region, its outside, or both (on blocks of nodes).
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Class {
    In,
    Out,
    Mixed,
}

/// The box seen as the flow sees it: along a periodic axis, space repeats
/// with the box's period, so a point beyond a periodic face is the point a
/// period back inside.
#[derive(Clone, Copy)]
pub(super) struct Domain {
    pub(super) lo: V3,
    pub(super) size: V3,
    pub(super) periodic: [bool; 3],
}

impl Domain {
    /// The shift (whole periods along periodic axes) that brings `p` into
    /// the box.
    pub(super) fn shift(&self, p: V3) -> V3 {
        std::array::from_fn(|a| if self.periodic[a] { -self.size[a] * ((p[a] - self.lo[a]) / self.size[a]).floor() } else { 0.0 })
    }

    /// Per axis, the stretches of the box [u, v] covers, each shifted into
    /// the box along periodic axes.
    fn pieces(&self, a: usize, u: f64, v: f64) -> Vec<(f64, f64)> {
        if !self.periodic[a] {
            return vec![(u, v)];
        }
        let (l0, l1) = (self.lo[a], self.lo[a] + self.size[a]);
        let mut p = vec![(u.max(l0), v.min(l1))];
        if u < l0 {
            p.push((u + self.size[a], l1));
        }
        if v > l1 {
            p.push((l0, v - self.size[a]));
        }
        p
    }

    /// The field over the box [u, v] (per axis) as the flow sees it: the
    /// hull of its bounds (`bound_centred`) on each of the pieces periodic
    /// faces cut it into; and in `choices`, the branch of each min and max
    /// that wins on every piece (`Tape::simplify`'s), where one does.
    fn bound(&self, tape: &Tape, ctx: &Ctx, u: V3, v: V3, s: &mut Vec<I>, choices: &mut [u8]) -> I {
        let p: [Vec<(f64, f64)>; 3] = std::array::from_fn(|a| self.pieces(a, u[a], v[a]));
        let mut r = I { lo: f64::INFINITY, hi: f64::NEG_INFINITY };
        let mut piece = vec![BOTH; tape.len()];
        let mut first = true;
        for x in &p[0] {
            for y in &p[1] {
                for z in &p[2] {
                    let bx = [I::new(x.0, x.1), I::new(y.0, y.1), I::new(z.0, z.1)];
                    let ch: &mut [u8] = if first { choices } else { &mut piece };
                    ch.fill(BOTH);
                    let mut b = eval_interval_in(tape, ctx, bx, Some(ch), s);
                    if !first {
                        for (c, q) in choices.iter_mut().zip(&piece) {
                            if c != q {
                                *c = BOTH;
                            }
                        }
                    }
                    first = false;
                    if b.lo < 0.0 && b.hi >= 0.0 {
                        b = bound_centred(tape, ctx, bx, slope(tape, ctx, bx), s);
                    }
                    r = I { lo: r.lo.min(b.lo), hi: r.hi.max(b.hi) };
                }
            }
        }
        r
    }
}

/// A field on the lattice by blocks of BLOCK^3 nodes: per block whether it
/// is negative on the whole box its nodes' links reach (the nodes one beyond
/// on every side, wrapped across periodic faces), positive, or either; and
/// where either, its tape there (`Tape::simplify`: the branches of min and
/// max its bounds show cannot win in that box dropped, so a union of many
/// parts costs a node only the parts near it). None: nothing dropped.
pub(super) struct Blocks<'a> {
    tape: &'a Tape,
    pub(super) nb: [usize; 3],
    pub(super) class: Vec<Class>,
    pub(super) near: Vec<Option<Tape>>,
}

impl<'a> Blocks<'a> {
    pub(super) fn classify(tape: &'a Tape, ctx: &Ctx, dom: Domain, h: f64, dims: [usize; 3]) -> Blocks<'a> {
        let nb: [usize; 3] = dims.map(|n| n.div_ceil(BLOCK));
        let (class, near) = (0..nb[0] * nb[1] * nb[2])
            .into_par_iter()
            .map_init(
                || (Vec::new(), vec![BOTH; tape.len()]),
                |(s, ch), b| {
                    let c = [b % nb[0], (b / nb[0]) % nb[1], b / (nb[0] * nb[1])];
                    let u: V3 = std::array::from_fn(|a| dom.lo[a] + ((c[a] * BLOCK) as f64 - 0.5) * h);
                    let v: V3 = std::array::from_fn(|a| dom.lo[a] + (((c[a] + 1) * BLOCK).min(dims[a]) as f64 + 0.5) * h);
                    let f = dom.bound(tape, ctx, u, v, s, ch);
                    if f.hi < 0.0 {
                        (Class::In, None)
                    } else if f.lo >= 0.0 {
                        (Class::Out, None)
                    } else {
                        (Class::Mixed, ch.iter().any(|&c| c != BOTH).then(|| tape.simplify(ch)))
                    }
                },
            )
            .unzip();
        Blocks { tape, nb, class, near }
    }

    fn of(&self, c: [usize; 3]) -> usize {
        c[0] / BLOCK + self.nb[0] * (c[1] / BLOCK + self.nb[1] * (c[2] / BLOCK))
    }

    pub(super) fn class(&self, c: [usize; 3]) -> Class {
        self.class[self.of(c)]
    }

    /// The field around node `c` (on its links): its block's tape.
    pub(super) fn near(&self, c: [usize; 3]) -> &Tape {
        self.near[self.of(c)].as_ref().unwrap_or(self.tape)
    }

    /// Per node, whether the field < 0 there: from its block's class,
    /// sampled in mixed blocks.
    pub(super) fn inside(&self, ctx: &Ctx, lo: V3, h: f64, dims: [usize; 3]) -> Vec<bool> {
        let [nx, ny, nz] = dims;
        let at = |id| ijk(id, dims);
        let mut v: Vec<bool> = (0..nx * ny * nz).into_par_iter().map(|id| self.class(at(id)) == Class::In).collect();
        let mut mixed: Vec<Vec<usize>> = vec![Vec::new(); self.class.len()];
        for id in 0..nx * ny * nz {
            let b = self.of(at(id));
            if self.class[b] == Class::Mixed {
                mixed[b].push(id);
            }
        }
        let signs: Vec<(usize, bool)> = mixed
            .par_iter()
            .filter(|ids| !ids.is_empty())
            .flat_map_iter(|ids| {
                let pts: Vec<V3> = ids.iter().map(|&id| node(lo, h, at(id))).collect();
                let mut f = Vec::new();
                sample(self.near(at(ids[0])), ctx, &pts, &mut f);
                ids.iter().zip(f).map(|(&id, f)| (id, inside(f))).collect::<Vec<_>>()
            })
            .collect();
        for (id, inside) in signs {
            v[id] = inside;
        }
        v
    }
}

/// The field at `pts` as ink reads every point (`ink_core::sign::drawn`):
/// a 0 where pieces meet flush inside it (a port's box set on a passage's
/// end) is inside, and a 0 on a surface is not. Read as `f < 0`, a flush
/// seam across a passage was a wall: a link whose sample landed on it was
/// closed there, and the port beyond met no fluid.
pub(crate) fn sample(tape: &Tape, ctx: &Ctx, pts: &[V3], out: &mut Vec<f64>) {
    eval_points(tape, ctx, pts, out);
    ink_core::sign::drawn(tape, ctx, pts, out, None);
}

/// Bounds of `tape` over the box `b`: its interval bounds, tightened by the
/// mean value theorem (its bounds at the box's centre, widened by the slope
/// bound ink's interval gradients give over the box, `lipschitz`, times the
/// half diagonal) where `slope` is that bound (None: not computed). The
/// centred form holds where interval arithmetic is loose: a formula whose
/// terms cancel (100000 x - (100000 x + 1) is -1, its interval bound spans
/// 2 x 10^5 per unit of box) has an exactly zero gradient bound.
fn bound_centred(tape: &Tape, ctx: &Ctx, b: [I; 3], slope: f64, s: &mut Vec<I>) -> I {
    let f = eval_interval_in(tape, ctx, b, None, s);
    if f.hi < 0.0 || f.lo >= 0.0 || !slope.is_finite() {
        return f;
    }
    let c: V3 = b.map(|x| 0.5 * (x.lo + x.hi));
    let hw: V3 = std::array::from_fn(|a| (c[a] - b[a].lo).max(b[a].hi - c[a]).next_up());
    let fc = eval_interval_in(tape, ctx, c.map(I::point), None, s);
    let r = mul_up(slope, norm(hw));
    I { lo: f.lo.max((fc.lo - r).next_down()), hi: f.hi.min((fc.hi + r).next_up()) }
}

/// The slope bound of `tape` over `b` (infinite where it has none).
pub(super) fn slope(tape: &Tape, ctx: &Ctx, b: [I; 3]) -> f64 {
    let l = lipschitz(&eval_interval_grad(tape, ctx, b));
    if l.is_nan() { f64::INFINITY } else { l }
}

/// Along the segment p0 + t d, in the domain (cut at periodic faces, each
/// piece wrapped into the box), where the field first reaches 0 from a
/// fluid start: bounded on halves of the segment, nearest first (interval
/// bounds, tightened by the centred form), down to DEPTH halvings; a piece
/// the bounds still do not decide is sampled, and the first solid sample's
/// crossing refined. A piece neither bound nor samples show solid is taken
/// as its samples say (fluid), and marked `undecided`: neither a wall nor a
/// passage was shown there.
pub(super) struct Segment<'a> {
    pub(super) tape: &'a Tape,
    pub(super) ctx: &'a Ctx,
    pub(super) dom: Domain,
    pub(super) p0: V3,
    pub(super) d: V3,
}

impl Segment<'_> {
    pub(super) fn at(&self, t: f64) -> V3 {
        std::array::from_fn(|a| self.p0[a] + t * self.d[a])
    }

    /// The point at t, wrapped into the box: a point on a periodic seam
    /// belongs to the box's low face, whichever piece reaches it.
    fn wrapped(&self, t: f64) -> V3 {
        let p = self.at(t);
        let sh = self.dom.shift(p);
        std::array::from_fn(|a| p[a] + sh[a])
    }

    /// The first solid along [t0, t1] (its fraction), and whether a piece
    /// before it was undecided. The periodic faces it crosses cut it into
    /// pieces, found once, in order: each is searched whole in its own
    /// period (cuts recomputed from rounded points can land on their own
    /// endpoints and never end).
    pub(super) fn first_solid(&self, t0: f64, t1: f64, s: &mut Vec<I>, out: &mut Vec<f64>, undecided: &mut Option<f64>) -> Option<f64> {
        let mut cuts = vec![t0, t1];
        for a in 0..3 {
            if !self.dom.periodic[a] || self.d[a] == 0.0 {
                continue;
            }
            let (x0, x1) = (self.at(t0)[a], self.at(t1)[a]);
            let (u, v) = (x0.min(x1), x0.max(x1));
            let mut m = ((u - self.dom.lo[a]) / self.dom.size[a]).floor() + 1.0;
            loop {
                let face = self.dom.lo[a] + m * self.dom.size[a];
                if face >= v {
                    break;
                }
                let t = (face - self.p0[a]) / self.d[a];
                if t > t0 && t < t1 {
                    cuts.push(t);
                }
                m += 1.0;
            }
        }
        cuts.sort_by(f64::total_cmp);
        let mut run = Undecided::default();
        let hit = cuts.windows(2).filter(|w| w[0] < w[1]).find_map(|w| {
            let shift = self.dom.shift(self.at(0.5 * (w[0] + w[1])));
            let piece = Piece { shift, slope: None };
            self.search(w[0], w[1], 0, piece, s, out, &mut run)
        });
        // Undecided pieces that run unbroken up to the wall found are the
        // wall's own: next to a crossing the field is within its bounds'
        // slack of zero (a bore's wall, on every link that meets it: up to
        // six pieces), and a solid in them would move the wall by their
        // length, under 2^-10 of the link (`WALL_RUN` pieces), less than
        // any closure resolves. Others are reported (`Closed::undecided`).
        if let (Some(h), Some((a, b))) = (hit, run.first)
            && run.unbroken
            && h <= run.end + (b - a)
            && h - a <= WALL_RUN * (b - a)
        {
            return hit;
        }
        if let Some((a, _)) = run.first {
            undecided.get_or_insert(a);
        }
        hit
    }

    fn search(&self, t0: f64, t1: f64, depth: u32, mut piece: Piece, s: &mut Vec<I>, out: &mut Vec<f64>, undecided: &mut Undecided) -> Option<f64> {
        let (u, v) = (self.at(t0), self.at(t1));
        let bx: [I; 3] = std::array::from_fn(|a| I::new(u[a].min(v[a]) + piece.shift[a], u[a].max(v[a]) + piece.shift[a]));
        let mut f = eval_interval_in(self.tape, self.ctx, bx, None, s);
        if f.lo < 0.0 && f.hi >= 0.0 {
            // the piece's slope bound, once, over the whole piece (it holds
            // on every part of it)
            let l = *piece.slope.get_or_insert_with(|| slope(self.tape, self.ctx, bx));
            f = bound_centred(self.tape, self.ctx, bx, l, s);
        }
        if f.hi < 0.0 {
            return None;
        }
        if depth < DEPTH && f.lo < 0.0 {
            let tm = 0.5 * (t0 + t1);
            return self.search(t0, tm, depth + 1, piece, s, out, undecided).or_else(|| self.search(tm, t1, depth + 1, piece, s, out, undecided));
        }
        // sample the piece; refine between the last fluid and first solid
        // sample
        let (mut a, mut b) = (t0, t1);
        for round in 0..6 {
            let ts: Vec<f64> = (0..=8).map(|k| a + (b - a) * k as f64 / 8.0).collect();
            let pts: Vec<V3> = ts.iter().map(|t| self.wrapped(*t)).collect();
            sample(self.tape, self.ctx, &pts, out);
            match out.iter().position(|f| !inside(*f)) {
                None if round == 0 => {
                    undecided.add(t0, t1);
                    return None;
                }
                None => return Some(b),
                Some(0) => return Some(a),
                Some(k) => (a, b) = (ts[k - 1], ts[k]),
            }
        }
        Some(0.5 * (a + b))
    }
}

/// The pieces of a segment its search could not decide (`Segment::search`):
/// the first (its ends), where the last ends, and whether they run unbroken
/// from the first to the last.
#[derive(Default)]
struct Undecided {
    first: Option<(f64, f64)>,
    end: f64,
    unbroken: bool,
}

impl Undecided {
    fn add(&mut self, t0: f64, t1: f64) {
        match self.first {
            None => (self.first, self.unbroken) = (Some((t0, t1)), true),
            Some(_) => self.unbroken &= t0 == self.end,
        }
        self.end = t1;
    }
}

/// The most pieces (2^-DEPTH of a link) from where undecided pieces begin
/// to the wall found after them for them to be the wall's own
/// (`Segment::first_solid`): 2^-10 of the link.
const WALL_RUN: f64 = 16.0;

/// A periodic piece of a segment: its shift into the box, and the field's
/// slope bound over it once computed.
#[derive(Clone, Copy)]
struct Piece {
    shift: V3,
    slope: Option<f64>,
}
