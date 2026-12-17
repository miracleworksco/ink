use super::*;

/// A run of walls trimmed where they were drafted to nothing (`run`, each with its
/// slope), between the walls left either side (`side`: theirs in the construction
/// that carries it). Past there it stays trimmed only while, drawn back in between
/// those walls, its first and last edges have no length: else it comes back. Each
/// join of that chain where a line meets a circle takes the meeting it took when
/// drawn (`branch`: +1 or -1 along the line from the circle's centre), convex or
/// reflex. Once a later trim takes a wall either side, the run has no edge between
/// the walls left to draw back in: each of its walls is watched (`watch`) against
/// the corner the walls left meet at, and comes back only where that corner crosses
/// it, from the side (+1 inside its wall, -1 past it) the corner was on there. A
/// straight wall the corner crosses cutting no edge is watched on either way (0):
/// the corner may cross it again, back, where it does. Each wall of the run is
/// named by its edge (`what`), a run drawn back in by its first.
#[derive(Clone)]
pub(super) struct Ghost {
    pub(super) run: Vec<(Wall, f64)>,
    pub(super) side: [usize; 2],
    pub(super) near: P,
    pub(super) branch: Vec<f64>,
    pub(super) watch: Option<f64>,
    pub(super) what: Vec<String>,
}

/// Which of a line's two meetings with a circle (centre c) the point x is: +1 or -1
/// along the line from the circle's centre (0 where the walls are not a line and a
/// circle).
pub(super) fn branch(a: Wall, b: Wall, x: P) -> f64 {
    match (a, b) {
        (Wall::Line(n, _), Wall::Circle(c, ..)) | (Wall::Circle(c, ..), Wall::Line(n, _)) => {
            if dot(sub(x, c), [-n[1], n[0]]) < 0.0 {
                -1.0
            } else {
                1.0
            }
        }
        _ => 0.0,
    }
}

/// Edge g of a trimmed run drawn back in: a line's length along it; an arc's signed
/// sweep as r sin(sweep), its radius, and what is >= 0 where each wall beside it
/// meets its circle; or an arc ended (its radius drafted to nothing: its cone has its
/// apex), with no edge to draw back.
enum Tip {
    Line(X),
    Arc(X, X, Vec<X>),
    Ended,
}

impl Ghost {
    /// The run's edges drawn back in between the walls either side, over from..to (a
    /// line meeting a circle on the meeting its join took when drawn): those `of` the
    /// chain (1 the run's first, the walls either side 0 and its length + 1).
    fn tips(&self, w: &Walls, from: f64, to: f64, of: impl Fn(usize) -> Vec<usize>) -> Vec<Tip> {
        use curve::{kx, pcross, pdot, pk, psub, xlin, xmul};
        let slack = 100.0 * w.eps;
        let span = |(wl, s): (Wall, f64)| (wl.moved(s * from), wl.moved(s * to));
        let left = |i: usize| (w.walls[i], w.slopes[i]);
        let chain: Vec<(Wall, f64)> = std::iter::once(left(self.side[0])).chain(self.run.iter().copied()).chain([left(self.side[1])]).collect();
        let at = |k: usize| span(chain[k]);
        let meets = |k: usize| {
            let near = match (chain[k - 1].0, chain[k].0) {
                (Wall::Line(n, _), Wall::Circle(c, ..)) | (Wall::Circle(c, ..), Wall::Line(n, _)) => add(c, mul([-n[1], n[0]], self.branch[k - 1])),
                _ => self.near,
            };
            meet_x(at(k - 1), at(k), near, w.eps)
        };
        let tip = |g: usize| {
            let ((a, qa), (b, qb)) = (meets(g), meets(g + 1));
            match at(g) {
                (Wall::Line(n, _), _) => Tip::Line(pdot(&psub(&b, &a), &pk([-n[1], n[0]]))),
                (Wall::Circle(_, r0, _), _) if r0 <= slack => Tip::Ended,
                (Wall::Circle(c, r0, s), Wall::Circle(_, r1, _)) => {
                    let sin = xmul(&kx(s), &pcross(&psub(&a, &pk(c)), &psub(&b, &pk(c))));
                    Tip::Arc(sin, xlin(r0, r1), [qa, qb].into_iter().flatten().collect())
                }
                _ => unreachable!("a wall is a line or a circle at both ends"),
            }
        };
        of(chain.len()).into_iter().map(tip).collect()
    }

    pub(super) fn conds(&self, w: &Walls, from: f64, to: f64) -> Vec<Cond> {
        use curve::{kx, pcross, pdot, pk, pnorm, psub, xlin, xmul, xsub};
        let slack = 100.0 * w.eps;
        let cond = |qs: Vec<X>, holds: Box<dyn Fn(&[I]) -> bool>| Cond { qs: Tape::new(&qs), holds, what: "an edge drafted to nothing stays gone", at: 0, cert: false };
        let span = |(wl, s): (Wall, f64)| (wl.moved(s * from), wl.moved(s * to));
        let left = |i: usize| (w.walls[i], w.slopes[i]);
        if let Some(sense) = self.watch {
            let (corner, _) = meet_x(span(left(self.side[0])), span(left(self.side[1])), self.near, w.eps);
            // A wall's direction at the corner, the way its profile runs (an arc's
            // scaled by its radius).
            let along = |i: usize| match w.walls[i] {
                Wall::Line(n, _) => pk([-n[1], n[0]]),
                Wall::Circle(c, _, o) => {
                    let u = psub(&corner, &pk(c));
                    [xmul(&kx(-o), &u[1]), xmul(&kx(o), &u[0])]
                }
            };
            return match span(self.run[0]) {
                // A straight wall comes back where the corner crosses its line and
                // there cuts an edge between the walls either side, read on their
                // directions at the corner (an arc's turning as the corner moves round
                // it): it meets the wall before behind the corner and the wall after
                // past it, the corner convex where it comes back from inside and
                // reflex from outside. Its line crossing the corner anywhere else
                // makes no edge there. Watched from one side, the corner reaching its
                // line at all stops this construction, however little it crosses (an
                // excursion under the allowance can still turn back where it cuts):
                // `event` judges the crossing, and a harmless one leaves it watched
                // both ways on, so a crossing back is judged too. Watched both ways,
                // the corner past it on either side must cut no edge beyond the
                // allowance.
                (Wall::Line(n, k0), Wall::Line(_, k1)) => {
                    let (ta, tb) = (along(self.side[0]), along(self.side[1]));
                    let side = xsub(&pdot(&pk(n), &corner), &xlin(k0, k1));
                    let qs = vec![side, pdot(&pk(n), &ta), pdot(&pk(n), &tb), pcross(&ta, &tb)];
                    let out = move |b: &[I]| b[0].hi <= slack || b[1].hi <= 0.0 || b[2].lo >= 0.0 || b[3].hi <= 0.0;
                    let back = move |b: &[I]| b[0].lo >= -slack || b[1].lo >= 0.0 || b[2].hi <= 0.0 || b[3].lo >= 0.0;
                    let holds: Box<dyn Fn(&[I]) -> bool> = if sense > 0.0 {
                        Box::new(move |b| b[0].hi < 0.0)
                    } else if sense < 0.0 {
                        Box::new(move |b| b[0].lo > 0.0)
                    } else {
                        Box::new(move |b| out(b) && back(b))
                    };
                    vec![cond(qs, holds)]
                }
                // Past its cone's apex (r <= 0) an arc has no circle to come back on.
                (Wall::Circle(c, r0, o), Wall::Circle(_, r1, _)) if r0 > slack => {
                    let r = xlin(r0, r1);
                    vec![cond(vec![xmul(&kx(sense * o), &xsub(&pnorm(&psub(&corner, &pk(c))), &r)), r], Box::new(move |b| b[1].hi <= 0.0 || b[0].hi <= slack))]
                }
                _ => Vec::new(),
            };
        }
        // The run's first and last edges each stay gone while they have no length: an
        // arc's read as s (a - c) x (b - c) <= slack r so as not to divide by r, and
        // gone for good past its cone's apex (r <= 0) and where a wall beside it
        // misses its circle (it has nothing to come back between).
        self.tips(w, from, to, |m| if m > 3 { vec![1, m - 2] } else { vec![1] })
            .into_iter()
            .filter_map(|t| match t {
                Tip::Line(l) => Some(cond(vec![l], Box::new(move |b| b[0].hi <= slack))),
                Tip::Arc(sin, r, meets) => {
                    let mut qs = vec![xsub(&sin, &xmul(&kx(slack), &r)), r];
                    qs.extend(meets);
                    Some(cond(qs, Box::new(|b| b[1].hi <= 0.0 || b[2..].iter().any(|q| q.hi < 0.0) || b[0].hi <= 0.0)))
                }
                Tip::Ended => None,
            })
            .collect()
    }

    /// Which walls of the run (any of it, not only its ends) have ended for good
    /// somewhere over from..to: an arc whose radius is drafted past its cone's apex,
    /// or with a wall beside it in the run's chain missing its circle. Past there it
    /// has no circle to come back on, or nothing to come back between, however the
    /// walls move on: it is retired, never watched again. A straight wall never ends.
    pub(super) fn ended(&self, w: &Walls, from: f64, to: f64) -> Vec<bool> {
        use curve::xlin;
        let gone = |qs: Vec<X>| {
            let tape = Tape::new(&qs);
            let (_, fail) = curve::reach(|t| tape.at(Sl::of(t)).iter().all(|q| q.e.lo > 0.0), 0.0, 1.0);
            // Certainly ended at a height from the first it may have on to `to`.
            (0..=40).map(|k| if k == 40 { 1.0 } else { fail + (1.0 - fail) * (1.0 - 0.5f64.powi(k)) }).any(|t| {
                let b = tape.at(I::point(t));
                b[0].hi <= 0.0 || b[1..].iter().any(|q| q.hi < 0.0)
            })
        };
        match self.watch {
            Some(_) => self
                .run
                .iter()
                .map(|&(wl, s)| match (wl.moved(s * from), wl.moved(s * to)) {
                    (Wall::Circle(_, r0, _), Wall::Circle(_, r1, _)) => gone(vec![xlin(r0, r1)]),
                    _ => false,
                })
                .collect(),
            None => self
                .tips(w, from, to, |m| (1..m - 1).collect())
                .into_iter()
                .map(|t| match t {
                    Tip::Ended => true,
                    Tip::Arc(_, r, meets) => gone(std::iter::once(r).chain(meets).collect()),
                    Tip::Line(_) => false,
                })
                .collect(),
        }
    }
}
