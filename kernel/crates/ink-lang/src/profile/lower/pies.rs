//! A drafted piece whose arcs meet walls of other drafts at moving corners, lowered
//! with no line through those corners. Its hull lines would run through points that
//! move on square roots (where a wall cuts a cone, or a hull line touches one), so
//! sweep surfaces no field form reads exactly. Instead the piece is a straight profile
//! of linearly moving points, with each arc's pie added (an arc bulging out) or cut (one
//! bulging in). A pie is its cone, beside a line through its centre c along each wall's
//! normal (one line through both feet where those are one), and, where the arc meets a
//! wall at an angle, beside that wall too.
//!
//! An arc whose walls turn under 84 degrees is drawn as their corner V, so both edges
//! beside it are walls and no line turns as walls of different drafts lean. Against
//! the loop through c and the feet q0, q1 (where the pie is exact, held below), the
//! loop through V adds the kite c, q0, V, q1 where V lies past both feet, and lacks a
//! wedge (behind one wall, past the other, short of its foot) where V lies before one:
//! a wall leaning across a cone's tangent wall moves V past its foot. So the kite is
//! cut (an arc bulging out; added for one bulging in), and the wedges added (or cut),
//! each by planes alone: the kite is the arc's side of both lines through c, behind
//! both walls, and ahead of c along the feet's bisector by half the least radius (what
//! lies behind that is in the disc, so in the pie: the feet's directions are within 42
//! degrees of the bisector), so points far behind a narrow corner keep their distance.
//!
//! An arc between walls that do not turn so (parallel, or turning back) is drawn as the
//! feet of c on its walls (through c where those lie in different directions from it).
//! Where that leaves a notch (a reflex corner whose neighbours' walls meet beyond it),
//! the loop is read as the convex one with the notch filled, less the quadrant its two
//! walls leave, so every line of the straight profile is a plane.
//!
//! Why it is the profile: the loop through each arc's centre and the profile's loop
//! differ only by each arc's closed path (wall, arc, wall, feet, centre), which lies in
//! that arc's disc; a corner's kite and wedges lie in a disc about c through V and
//! where c's lines meet the other wall. Outside every such disc the loops wind alike;
//! within one no other edge of the straight loop enters and no other disc reaches (held
//! below), so there the loop through c is the side of that path away from the arc, and
//! the pie is the region the path closes. Each line of a pie through a centre is moved
//! off it by half its radius, into the profile (where the pie is added) or out of it
//! (where cut), as is each wall the arc pokes past, so the two overlap and no seam
//! reads zero. A straight profile's hull may change within a piece; it is then built
//! again in parts over the piece's height, each held where it holds and joined as
//! pieces are.

use super::*;
use curve::{Sl, Tape, X, XP};
use ink_core::interval::I;

mod build;

struct Pie {
    c: XP,
    r: X,
    ends: [XP; 2],
    walls: [usize; 2],
    n: [P; 2],
    k: [X; 2],
    d: [X; 2],
    q: [XP; 2],
    /// Where the arc meets a wall at an angle, the side of the wall's line it keeps.
    side: [Option<f64>; 2],
    /// Its lines (normal, a point on it, the arc's side).
    lines: Vec<(P, XP, f64)>,
    /// Where it is drawn as its walls' corner: that corner, the sign taking each wall's
    /// normal to its foot's direction from c, the bisector of those directions, how far
    /// ahead of c along it the kite is cut from (and how far each wedge reaches past its
    /// wall), and a radius about c holding all it reads.
    corner: Option<Corner>,
    /// Whether each angled end lies on the arc's side of its line: there the pie is
    /// that side and the wall's; else (the wall's foot past the end) either.
    ins: [bool; 2],
    convex: bool,
    /// Turning of the arc about its centre: 1 counter-clockwise.
    w: f64,
    /// Where its path starts in the straight loop, and how many points it has there.
    at: usize,
    len: usize,
}

struct Corner {
    v: XP,
    e: [f64; 2],
    u: P,
    ahead: f64,
    /// Whether the corner may lie before each foot, so that wall's wedge is read.
    wedges: [bool; 2],
    /// A radius about c every set the corner reads lies within.
    reach: f64,
}

struct Built {
    t: T,
    pts: Vec<XP>,
    walls: Vec<Vec<usize>>,
    /// The piece's walls, and after them each line through both feet of a pie whose
    /// walls are parallel: its straight edge between those feet, read as the pie's line.
    planes: Vec<Option<(P, f64, f64)>>,
    pies: Vec<Pie>,
    /// Notches filled to make `pts` convex, each carved back out after.
    fills: Vec<Fill>,
}

/// A reflex corner of the straight loop, filled by meeting the walls beside its two
/// neighbours: the loop is the filled one outside the quadrant those two walls leave
/// (each plane, signed positive in the quadrant).
struct Fill {
    planes: [usize; 2],
    signs: [f64; 2],
}

type Cond = (Vec<X>, Box<dyn Fn(&[I]) -> bool>);

fn lin_of(x: &X) -> Option<(f64, f64)> {
    match **x {
        curve::Ex::K(v) => Some((v, 0.0)),
        curve::Ex::Lin(a, b) => Some((a, b)),
        _ => None,
    }
}

fn linear_p(p: &XP) -> bool {
    p.iter().all(curve::linear)
}

fn perp(v: P) -> P {
    [-v[1], v[0]]
}

fn inside(poly: &[P], p: P) -> bool {
    let mut on = false;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]) {
            on = !on;
        }
    }
    on
}

/// How far from `from` toward `to` a condition holds throughout.
fn reach(c: &Cond, from: f64, to: f64) -> f64 {
    let tape = Tape::new(&c.0);
    curve::reach(|t| (c.1)(&tape.at(Sl::of(t)).iter().map(|q| q.e).collect::<Vec<_>>()), from, to).0
}

/// A piece's straight profiles over lo..hi, each with the part of it it holds over; None
/// where more than a few would be needed, or one does not hold.
fn parts(mv: &walls::Path, lo: f64, hi: f64, allow: f64, corners: bool) -> Option<Vec<(f64, f64, Built)>> {
    let mut parts: Vec<(f64, f64, Built)> = Vec::new();
    let mut todo = vec![(lo, hi)];
    while let Some((a, b)) = todo.pop() {
        if parts.len() + todo.len() >= 8 {
            return None;
        }
        let m = 0.5 * (a + b);
        let (built, conds) = build::built(mv, m, lo, hi, allow, corners)?;
        let up = conds.iter().map(|c| reach(c, m, b)).fold(b, f64::min);
        let down = conds.iter().map(|c| reach(c, m, a)).fold(a, f64::max);
        if !(up > down) {
            return None;
        }
        if down > a {
            todo.push((a, down));
        }
        if up < b {
            todo.push((up, b));
        }
        parts.push((down, up, built));
    }
    parts.sort_by(|x, y| x.0.total_cmp(&y.0));
    Some(parts)
}

impl Doc {
    /// The piece lowered as its straight profile and its arcs' pies, where that holds over
    /// its whole span; None where its points all move linearly already, or where it does not.
    pub(super) fn pies(&mut self, mv: &walls::Path, sp: &Span) -> Option<Result<NodeId, String>> {
        let n = mv.pts.len();
        if n < 3 || mv.pts.iter().all(linear_p) || !mv.arcs.iter().any(|&a| a) {
            return None;
        }
        let (lo, hi) = (sp.ta.min(sp.tb), sp.ta.max(sp.tb));
        let parts = [true, false].into_iter().find_map(|corners| parts(mv, lo, hi, sp.allow, corners))?;
        let corner = |p: &Pie| p.corner.as_ref().map(|k| [0.0, 1.0].map(|t| curve::at(&k.v, t)));
        let alike = |p: &Pie, q: &Pie| {
            (p.side, p.ins, p.convex, p.at, p.len) == (q.side, q.ins, q.convex, q.at, q.len)
                && corner(p) == corner(q)
                && p.lines.len() == q.lines.len()
                && p.lines
                    .iter()
                    .zip(&q.lines)
                    .all(|(l, k)| l.0 == k.0 && l.2 == k.2 && curve::at(&l.1, 0.0) == curve::at(&k.1, 0.0) && curve::at(&l.1, 1.0) == curve::at(&k.1, 1.0))
        };
        // Each pie alike in every part is added once, to the parts joined; the others, to
        // each part.
        let n = parts[0].2.pies.len();
        let same = parts.iter().all(|p| p.2.pies.len() == n);
        let shared: Vec<bool> = (0..n).map(|i| same && parts.iter().all(|p| alike(&p.2.pies[i], &parts[0].2.pies[i]))).collect();
        Some(self.lower_parts(&parts, &shared, mv, sp))
    }

    fn lower_parts(&mut self, parts: &[(f64, f64, Built)], shared: &[bool], mv: &walls::Path, sp: &Span) -> Result<NodeId, String> {
        let z = self.g.var(Var::Z);
        let height = |t: f64| sp.z0 + t * (sp.z1 - sp.z0);
        let mut raw = Vec::with_capacity(parts.len());
        let mut ranges = Vec::with_capacity(parts.len());
        for (a, b, built) in parts {
            let (za, zb) = (height(*a), height(*b));
            let (zl, zh) = (za.min(zb), za.max(zb));
            let path = walls::Path {
                z: mv.z,
                pts: built.pts.clone(),
                circles: vec![(curve::pk([0.0, 0.0]), curve::kx(0.0)); built.pts.len()],
                on_walls: built.walls.clone(),
                planes: built.planes.clone(),
                arcs: vec![false; built.pts.len()],
                eps: mv.eps,
            };
            let zc = if parts.len() == 1 {
                sp.zc
            } else {
                let (l, h) = (self.g.constant(zl), self.g.constant(zh));
                let m = self.g.min(z, h);
                self.g.max(m, l)
            };
            // Read over the whole piece where its lines hold there, so parts share them;
            // each part is kept to its own heights by the slabs below.
            let part = Span { part: (parts.len() > 1).then_some((*a, *b, zc)), mv: &path, ..*sp };
            let mut f = self.lower_profile(&built.t, Some(&part))?;
            // Each notch filled is carved back out: the profile is the filled loop where
            // either of its walls keeps it.
            for fl in &built.fills {
                let (x, y) = (self.g.var(Var::X), self.g.var(Var::Y));
                let sides: Vec<NodeId> = (0..2)
                    .map(|j| {
                        let (nv, k, sl) = built.planes[fl.planes[j]].expect("a line wall");
                        let e = fl.signs[j];
                        self.unit_plane([e * nv[0], e * nv[1], -e * sl, -e * k], [x, y, sp.zc])
                    })
                    .collect();
                let out = self.reduce(BinOp::Min, &sides);
                f = self.g.max(f, out);
            }
            if parts.len() > 1 {
                let own: Vec<&Pie> = built.pies.iter().enumerate().filter(|(i, _)| !shared.get(*i).copied().unwrap_or(false)).map(|(_, p)| p).collect();
                f = self.add_pies(f, &own, &part, mv)?;
            }
            raw.push(f);
            ranges.push([zl, zh]);
        }
        let once: Vec<&Pie> = parts[0].2.pies.iter().enumerate().filter(|(i, _)| parts.len() == 1 || shared[*i]).map(|(_, p)| p).collect();
        if parts.len() == 1 {
            return self.add_pies(raw[0], &once, sp, mv);
        }
        // The straight profile's parts joined as a drafted polygon's pieces are: each one
        // beyond its own heights, and each two neighbours over both, so no seam reads zero
        // between them. The pies alike in every part are then added once.
        let slab = |d: &mut Doc, mut f: NodeId, lo: Option<f64>, hi: Option<f64>| {
            if let Some(lo) = lo {
                let r0 = d.g.constant(lo);
                let below = d.g.sub(r0, z);
                f = d.g.max(f, below);
            }
            if let Some(hi) = hi {
                let r1 = d.g.constant(hi);
                let above = d.g.sub(z, r1);
                f = d.g.max(f, above);
            }
            f
        };
        let last = raw.len() - 1;
        let mut fs = Vec::with_capacity(2 * raw.len());
        for k in 0..=last {
            fs.push(slab(self, raw[k], (k > 0).then(|| ranges[k][0]), (k < last).then(|| ranges[k][1])));
        }
        for k in 0..last {
            let f = self.g.max(raw[k], raw[k + 1]);
            fs.push(slab(self, f, (k > 0).then(|| ranges[k][0]), (k + 1 < last).then(|| ranges[k + 1][1])));
        }
        let f = self.reduce(BinOp::Min, &fs);
        self.add_pies(f, &once, sp, mv)
    }

    /// The plane n·(p - o(z)) - off, o moving linearly.
    fn through(&mut self, n: P, o: &XP, off: f64, sp: &Span) -> NodeId {
        let (x, y) = (self.g.var(Var::X), self.g.var(Var::Y));
        let dz = sp.z1 - sp.z0;
        let o = o.clone().map(|x| lin_of(&x).expect("a linear point"));
        let (a, b) = (n[0] * o[0].0 + n[1] * o[1].0, n[0] * o[0].1 + n[1] * o[1].1);
        self.unit_plane([n[0], n[1], -b / dz, -(a - b * sp.z0 / dz) - off], [x, y, sp.zc])
    }

    fn add_pies(&mut self, mut f: NodeId, pies: &[&Pie], sp: &Span, mv: &walls::Path) -> Result<NodeId, String> {
        let (x, y) = (self.g.var(Var::X), self.g.var(Var::Y));
        for pie in pies {
            if let Some(k) = &pie.corner {
                // Each wall's side c is on (`behind`, by `by` further), each line through c's
                // arc side (positive there).
                let behind = |doc: &mut Doc, j: usize, by: f64| {
                    let (nv, kw, sl) = mv.planes[pie.walls[j]].expect("a line wall");
                    let e = k.e[j];
                    doc.unit_plane([e * nv[0], e * nv[1], -e * sl, -e * kw + by], [x, y, sp.zc])
                };
                let ahead: Vec<NodeId> = pie.lines.iter().map(|(tau, o, s)| self.through(mul(*tau, *s), o, 0.0, sp)).collect();
                // The kite: the arc's side of both lines through c, ahead of c, behind both
                // walls. Out of the profile through c, so cut (an arc bulging out) or added.
                let mut kite: Vec<NodeId> = ahead.iter().map(|&l| self.g.neg(l)).collect();
                let front = self.through(k.u, &pie.c, k.ahead, sp);
                kite.push(self.g.neg(front));
                kite.extend((0..2).map(|j| behind(self, j, 0.0)));
                let kite = self.reduce(BinOp::Max, &kite);
                // Each wedge: behind one wall and past the other (reaching back behind it as
                // the pie reaches over its lines), on the other side of its own line through c.
                // In the profile through c, so added (bulging out) or cut.
                let wedges: Vec<NodeId> = (0..2)
                    .filter(|&j| k.wedges[j])
                    .map(|j| {
                        let (mine, other) = (behind(self, j, 0.0), behind(self, 1 - j, k.ahead));
                        let past = self.g.neg(other);
                        self.reduce(BinOp::Max, &[mine, past, ahead[j]])
                    })
                    .collect();
                if pie.convex {
                    let cut = self.g.neg(kite);
                    f = self.g.max(f, cut);
                    f = self.reduce(BinOp::Min, &[&[f][..], &wedges].concat());
                } else {
                    f = self.g.min(f, kite);
                    let cuts: Vec<NodeId> = wedges.iter().map(|&w| self.g.neg(w)).collect();
                    f = self.reduce(BinOp::Max, &[&[f][..], &cuts].concat());
                }
            }
            let mut terms = vec![self.moving_disc(&pie.c, &pie.r, sp)?];
            let shift = 0.5 * pie.r.at(sp.ta).min(pie.r.at(sp.tb));
            let lines: Vec<NodeId> = pie.lines.iter().map(|(tau, o, s)| self.through(mul(*tau, -*s), o, shift, sp)).collect();
            for j in 0..2 {
                let l = lines[j.min(lines.len() - 1)];
                let Some(sd) = pie.side[j] else {
                    terms.push(l);
                    continue;
                };
                // Where the arc keeps the wall's far side from c (poking past it), the pie
                // reaches back over the wall by the shift too, into the profile beside it
                // (that strip of the disc is the profile's), so no seam along it reads zero.
                let (nv, k, sl) = mv.planes[pie.walls[j]].expect("a line wall");
                let back = if sd == pie.d[j].at(0.5 * (sp.ta + sp.tb)).signum() { shift } else { 0.0 };
                let wall = self.unit_plane([-sd * nv[0], -sd * nv[1], sd * sl, sd * k - back], [x, y, sp.zc]);
                if pie.ins[j] {
                    terms.extend([l, wall]);
                } else {
                    terms.push(self.g.min(l, wall));
                }
            }
            let term = self.reduce(BinOp::Max, &terms);
            f = if pie.convex {
                self.g.min(f, term)
            } else {
                let cut = self.g.neg(term);
                self.g.max(f, cut)
            };
        }
        Ok(f)
    }
}
