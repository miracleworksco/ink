use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Status {
    Holds,
    Fails,
    Unknown,
}

impl Status {
    pub const ALL: [Status; 3] = [Status::Holds, Status::Fails, Status::Unknown];

    pub fn as_str(self) -> &'static str {
        match self {
            Status::Holds => "holds",
            Status::Fails => "fails",
            Status::Unknown => "unknown",
        }
    }

    pub fn of(s: ranged::Status) -> Status {
        match s {
            ranged::Status::Proven => Status::Holds,
            ranged::Status::Disproven => Status::Fails,
            ranged::Status::Unknown => Status::Unknown,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Evidence {
    Empty(Proof),
    Print(ink_kernel::query::PrintProof),
    Vacuous(&'static str),
    Unexamined,
    ClearanceSearch {
        verdict: Verdict,
        pair: Option<(V3, V3)>,
        res: f64,
    },
    Integral {
        integrals: Vec<(f64, Status)>,
        bounds: Option<Vec<(f64, f64)>>,
        res: f64,
        sampled: Option<Sampled>,
    },
    Mean {
        weight: f64,
        weight_bounds: Option<(f64, f64)>,
        means: Vec<(f64, Status)>,
        bounds: Option<Vec<(f64, f64)>>,
        res: f64,
        sampled: Option<Sampled>,
    },
    Metric {
        measured: Measured,
        head: &'static str,
        form: String,
        of: Option<String>,
        quantity: Option<crate::Quantity>,
        undecided: Option<(String, String)>,
        estimate: Option<String>,
        grid_error: Option<(f64, &'static str)>,
        /// How far under its value it may lie, where that is not `grid_error`.
        grid_under: Option<f64>,
    },
    Value(f64),
    ValueSpan(ValueSpan),
    NotCovered(String),
    Unproven(String),
    Overlaps(Proof, Option<f64>),
    Touches {
        overlap: Box<Evidence>,
        gap: Box<Evidence>,
    },
    Point {
        at: V3,
        bounds: (f64, f64),
    },
    Stepped,
    Unsolved(InkError),
    NotChecked(&'static str),
    Stopped,
    Outside(String),
}

impl Evidence {
    pub fn stopped(&self) -> bool {
        use ink_kernel::query::Ended;
        match self {
            Evidence::Stopped => true,
            Evidence::Unsolved(e) => e.open == Some(crate::Open::Stopped),
            Evidence::Empty(p) | Evidence::Overlaps(p, _) => matches!(p.verdict, ink_kernel::query::Verdict::Unknown { ended: Ended::Stopped, .. }),
            Evidence::Print(p) => matches!(p.verdict, ink_kernel::query::Verdict::Unknown { ended: Ended::Stopped, .. }),
            Evidence::ClearanceSearch { verdict, .. } => matches!(verdict, ink_kernel::query::Verdict::Unknown { ended: Ended::Stopped, .. }),
            Evidence::ValueSpan(vs) => vs.ended == Some(Ended::Stopped),
            Evidence::Touches { overlap, gap } => overlap.stopped() || gap.stopped(),
            _ => false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Sampled {
    pub values: usize,
    pub failing: Option<Vec<(u32, f64)>>,
}

#[derive(Clone, Debug)]
pub struct Check {
    pub status: Status,
    pub accuracy: Option<f64>,
    pub asked: Option<f64>,
    pub quantity: Option<crate::units::Quantity>,
    pub evidence: Evidence,
    pub in_window: Option<Status>,
    pub unbounded: bool,
    pub ranged: Vec<(u32, (f64, f64))>,
    pub note: Option<&'static str>,
    pub inexact: crate::Inexact,
    pub motion: Option<crate::motion::Stepped>,
    pub one_moment: Option<f64>,
    pub held: Option<Held>,
    pub at_gap: Option<Box<AtGap>>,
}

/// A gap that is the one asked as nearly as can be told: the same question, asked of a little less, holds, and of a hair
/// more, fails.
#[derive(Clone, Debug)]
pub struct AtGap {
    pub asked: f64,
    pub proven: f64,
    /// What it fails by: two points hardly farther apart than asked, when, and at which values of what is ranged.
    pub found: Check,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Held {
    Outright,
    ToAccuracy { near: Option<(f64, Option<(V3, At)>)> },
    SetAside { cells: usize, at: Option<V3> },
}

const NEAR_SAMPLES: usize = 8;
const CONFIRM_TRIES: usize = 16;

impl Held {
    pub fn charged(self, charge: f64) -> Held {
        match self {
            Held::Outright if charge > 0.0 => Held::ToAccuracy { near: None },
            h => h,
        }
    }

    pub fn scoped(p: &Proof, tape: &Tape, ctx: &Ctx) -> Vec<(V3, At)> {
        let (mut values, mut below) = (Vec::new(), Vec::new());
        for l in &p.loose {
            let [lo, hi] = l.cell;
            let over = l.scope(ctx);
            let mut ch = vec![ink_core::tape::BOTH; tape.len()];
            eval_interval(tape, &over, std::array::from_fn(|k| I::new(lo[k], hi[k])), Some(&mut ch));
            let sub = tape.simplify(&ch);
            let points: Vec<V3> = (0..NEAR_SAMPLES.pow(3))
                .map(|i| {
                    let at = [i % NEAR_SAMPLES, i / NEAR_SAMPLES % NEAR_SAMPLES, i / NEAR_SAMPLES / NEAR_SAMPLES];
                    std::array::from_fn(|k| lo[k] + (hi[k] - lo[k]) * (at[k] as f64 + 0.5) / NEAR_SAMPLES as f64)
                })
                .collect();
            let mid = ink_kernel::scope::middle(&over, over.t_span.is_some());
            let centre = std::array::from_fn(|k| 0.5 * (lo[k] + hi[k]));
            let pushed = ink_kernel::scope::pushed(&[&sub], &over, centre).map(|x| x.0);
            for at in std::iter::once(mid).chain(pushed) {
                eval_points(&sub, &at, &points, &mut values);
                below.extend(values.iter().zip(&points).filter(|x| ink_core::sign::inside(*x.0)).map(|(f, c)| (*f, *c, At::of(&at))));
            }
        }
        below.sort_by(|a, b| a.0.total_cmp(&b.0));
        below.into_iter().take(CONFIRM_TRIES).map(|x| (x.1, x.2)).collect()
    }

    pub fn confirmed_at(exact: bool, points: impl IntoIterator<Item = (V3, At)>, world: &Tape, ctx: &Ctx) -> Held {
        if exact {
            return Held::Outright;
        }
        let bound = |c: V3, at: &At| {
            let mut x = Ctx { t: at.t, ..ctx.clone() };
            for &(k, v) in &at.params {
                x.params[k as usize] = v;
            }
            eval_interval(world, &x.point(), c.map(I::point), None).hi
        };
        let deepest = points.into_iter().map(|(c, at)| (bound(c, &at), (c, at))).filter(|x| ink_core::sign::inside(x.0)).min_by(|a, b| a.0.total_cmp(&b.0));
        let depth = deepest.as_ref().map_or(0.0, |d| -d.0);
        Held::ToAccuracy { near: Some(Held::near(depth, deepest.map(|d| d.1))) }
    }

    /// The full shape may have supplied the point. Only report what is inside
    /// the original field even at the other end of its allowances.
    pub(super) fn confirm_near(&mut self, g: &ink_core::graph::Graph, f: u32, over: &Ctx) {
        if let Held::ToAccuracy { near: Some((_, Some(point))) } = self {
            *self = Held::confirmed_at(false, [point.clone()], &Tape::new(g, f), over);
        }
    }

    pub fn near(depth: f64, at: Option<(V3, At)>) -> (f64, Option<(V3, At)>) {
        // To 1e-6 mm and no more than was found; under half of 1e-3 mm it is none.
        let depth = if depth < 5e-4 { 0.0 } else { (depth * 1e6).floor() / 1e6 };
        (depth, at.filter(|_| depth > 0.0))
    }
}

impl Check {
    pub(crate) fn estimate(self) -> Check {
        Check { accuracy: None, ..self }
    }

    pub fn holds_guaranteed(&self) -> bool {
        self.status == Status::Holds && self.accuracy.is_some()
    }

    pub fn stopped(&self) -> bool {
        self.status == Status::Unknown && (self.evidence.stopped() || self.motion.as_ref().is_some_and(|m| m.motion.stopped > 0 && m.motion.stopped == m.motion.undecided.len()))
    }

    pub(crate) fn settle(self, tol: f64) -> Check {
        let asked = self.accuracy.map(|a| a.max(tol));
        Check { asked, accuracy: asked.filter(|_| self.status != Status::Unknown), ..self }
    }

    /// The hair by which a search stopped short, where the gap it was asked for seems to be the shapes' own. It says nothing
    /// of the claim: [`at_the_gap`] asks that.
    pub(crate) fn stuck(&self) -> Option<f64> {
        match &self.evidence {
            Evidence::ClearanceSearch { verdict: Verdict::Unknown { attained: Some(hair), .. }, pair: Some(_), .. } if self.status == Status::Unknown => Some(*hair),
            _ => None,
        }
    }

    pub(crate) fn without_attained(mut self) -> Check {
        if let (None, Evidence::ClearanceSearch { verdict: Verdict::Unknown { attained, .. }, .. }) = (self.stuck(), &mut self.evidence) {
            *attained = None;
        }
        self
    }

    pub fn attained(&self) -> Option<(f64, bool)> {
        let own = self.status == Status::Unknown
            && self.asked.is_some()
            && self.quantity == Some(crate::units::Quantity::Length)
            && self.motion.is_none()
            && self.stuck().is_none()
            && !self.inexact.any();
        match &self.evidence {
            Evidence::ClearanceSearch { verdict: Verdict::Unknown { attained: Some(a), .. }, .. } if own => Some((*a, self.unbounded)),
            Evidence::Empty(Proof { verdict: ink_kernel::query::Verdict::Unknown { attained: Some(a), .. }, .. }) if own => Some((*a, self.unbounded)),
            _ => None,
        }
    }
}

/// What a search does whose gap seems to be the one asked.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum LevelGap {
    /// Says so, once [`at_the_gap`] shows it.
    #[default]
    Say,
    /// Stops there, for its caller to say.
    Stop,
    /// Goes on, as one of them did not hold.
    Pass,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ClaimOptions {
    pub res: Option<f64>,
    pub accuracy: Option<f64>,
    pub beside: bool,
    pub in_pieces: bool,
    /// A moment the claim is already seen to be too close to call at: it cannot hold over the motion, and may still
    /// fail at another moment.
    pub level: Option<f64>,
    pub level_gap: LevelGap,
    /// A node every read of t passes through, to try as the drive before any found.
    pub through: Option<u32>,
    /// A simulated screw must move at least once for its slip to be informative.
    pub simulated_screw_rate: Option<u32>,
    /// It is asked on the way to a claim already shown not to jump, over the same motion: what holds here at every moment
    /// makes that hold at each, so whether this may jump is not asked. A piece of a belt does, where the belt does not.
    pub goes_on: bool,
}

#[derive(Clone, Debug)]
pub struct AssertResult {
    pub name: String,
    pub claim: String,
    pub setup: Option<String>,
    pub source: String,
    pub declared_at: Option<String>,
    pub res: Option<(f64, ResBy)>,
    pub check: Check,
    pub ms: f64,
    pub cached: bool,
    pub terms: Vec<(String, f64)>,
    pub accuracy_by: Option<AccuracyBy>,
    pub at_witness: Vec<Vec<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResBy {
    Claim,
    Run,
}

pub fn claim_res(own: Option<f64>, run: Option<f64>) -> Option<(f64, ResBy)> {
    match (own, run) {
        (Some(c), Some(r)) if c < r => Some((c, ResBy::Claim)),
        (Some(c), None) => Some((c, ResBy::Claim)),
        (_, Some(r)) => Some((r, ResBy::Run)),
        (None, None) => None,
    }
}

#[derive(Clone, Debug)]
pub struct AssertReport {
    pub asserts: Vec<AssertResult>,
    pub imported_not_run: Option<usize>,
}

impl AssertReport {
    pub fn note(&self) -> Option<String> {
        assert_note(&self.asserts)
    }
}

pub(super) fn assert_note(asserts: &[AssertResult]) -> Option<String> {
    one_moment_note(&asserts.iter().filter_map(|a| Some((format!("claim {}", a.name), a.check.one_moment?))).collect::<Vec<_>>())
}
