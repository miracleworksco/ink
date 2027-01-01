use crate::InkError;
use crate::claims::{self, Check, Status};
use crate::pairs::Framed;
use crate::view::ModelView;
use crate::{Claim, Inexact, Item, PlacedRelation};
use ink_core::V3;
use ink_core::eval::Ctx;
use std::collections::HashMap;
use std::sync::Arc;

mod judging;
mod looks;
mod planning;
mod posed;
mod run;
mod spacing;
mod spun;
#[cfg(test)]
mod tests;
mod turn;

pub use self::judging::Row;
pub use self::planning::{Excuse, at_one_moment, default_items, plan, plan_where};
pub use self::run::{Watch, shared_volume};
pub use self::spacing::{Ask, KeepOut, Near, Spacing, gap_accuracy, keep_apart, keep_out_item, knowing};

/// The accuracy asked where none is given, mm: a micron, or finer where the file's own dimensions are. A pin 0.02 mm too big
/// for its hole does not go in, at rest or at any moment of a motion.
pub fn accuracy(v: &ModelView) -> f64 {
    v.accuracy().min(1e-3)
}

#[derive(Default)]
pub struct Plan {
    pub accuracy: f64,
    pub planning_incomplete: bool,
    /// The pairs a stop left unplanned, where it came late enough to know them.
    pub unplanned: Vec<[String; 2]>,
    pub unsolved_items: Vec<(String, InkError)>,
    pub unbounded_items: Vec<String>,
    pub apart: usize,
    pub boxed_apart: usize,
    /// Pairs apart only on the commanded path, without the springs' give.
    pub spring_unchecked: usize,
    /// What the kernel made and does not ask of itself, a cable chain's links on each other: its path, how many pairs, why,
    /// and the claims that ask it instead, a wire's in the links.
    pub within: Vec<(String, usize, String, Vec<String>)>,
    pub relations: Vec<PlacedRelation>,
    pub one_moment: Vec<(String, f64)>,
    items: Vec<Item>,
    candidates: Vec<(usize, usize)>,
    regions: Vec<(V3, V3)>,
    /// Each item's boxes over pieces of the motion, one for all of it where it stands still: none
    /// where it has no proven box.
    over: Vec<Arc<crate::view::Pieces>>,
    boxed: Vec<bool>,
    facts: Vec<Facts>,
    zones: Vec<Option<u32>>,
    unsolved: Vec<Option<String>>,
    riding: Vec<bool>,
    /// Pairs of a free wire and a part the load proved it clear of, over all of the motion and with nothing cut away.
    followed: Vec<bool>,
    /// Of a pair that stands still and reads an allowance, what it is proven from: a search at every value of it.
    ready: HashMap<usize, Arc<claims::Prepared>>,
    /// Pairs that stand still and whose claims have to be asked themselves.
    alone: Vec<usize>,
    questions: Vec<Question>,
    asks: Vec<(usize, usize, Option<Framed>)>,
    tols: Vec<f64>,
    planned: Option<Numbers>,
}

/// The document a view is of and all its fields are read at: a plan is asked under what it was made under.
struct Numbers {
    doc: u64,
    ctx: Ctx,
    motion: Option<(f64, f64)>,
    allowances: Vec<(usize, f64)>,
}

impl Numbers {
    fn of(v: &ModelView) -> Numbers {
        Numbers { doc: v.doc.id.0, ctx: v.ctx.clone(), motion: v.motion, allowances: v.doc.allowances.clone() }
    }

    /// An error where `v` is no longer of them, or has a param more.
    fn still(&self, v: &ModelView) -> Result<(), InkError> {
        match self.doc == v.doc.id.0 && self.motion == v.motion && self.allowances == v.doc.allowances && self.ctx.same_values(&v.ctx) {
            true => Ok(()),
            false => Err(InkError::msg("the design, a param, the moment, the motion or a tolerance has changed since the pairs were planned: plan them again")),
        }
    }
}

pub struct Pair {
    pub items: [String; 2],
    pub zones: Vec<usize>,
    /// It has declared zones that excuse less than they say ([`plan_where`]), or nothing: then `zones` is empty and its
    /// bare solids were asked.
    pub set_aside: bool,
    pub relations: Vec<usize>,
    pub inexact: Inexact,
    pub whole: bool,
    pub accuracy_by: Option<claims::AccuracyBy>,
    pub answer: Answer,
    pub ms: Option<f64>,
    pub cached: Option<bool>,
    pub one_moment: Option<f64>,
    /// About how far apart a look at the motion saw the two parts, or, of two that stand still where an estimate puts them,
    /// a look at them there. None where none was had, and no bound.
    pub near: Option<f64>,
    /// A moment a search refined to its finest size and still showed neither a clash nor clear.
    pub level: Option<f64>,
    /// It holds by a rule of what is shown it ([`Plan::run_watched`]), which allows what the two share: not by its own proof.
    pub excused: bool,
    pub spring_motion: bool,
}

pub enum Answer {
    Still {
        check: Check,
        volume: Option<Volume>,
    },
    Moving {
        check: Check,
    },
    /// Not told yet, asked to `tol`: a brief search was over first. Shown once, for a rule to settle before the search that
    /// may take a thousand times as long; no answer that is returned.
    Open {
        tol: f64,
    },
    NotBegun,
    Unsolved(String),
}

pub struct Volume {
    pub estimate: f64,
}

impl Pair {
    pub fn overlaps(&self) -> bool {
        self.status() == Status::Fails
    }

    pub fn status(&self) -> Status {
        match &self.answer {
            Answer::Still { check, .. } | Answer::Moving { check, .. } => check.status,
            Answer::Open { .. } | Answer::NotBegun | Answer::Unsolved(_) => Status::Unknown,
        }
    }
}

struct Facts {
    items: [String; 2],
    zones: Vec<usize>,
    set_aside: bool,
    spring: bool,
    /// Why an overlap here may be one a declared contact is for ([`Excuse::But`]).
    unread: Option<&'static str>,
    relations: Vec<usize>,
    inexact: Inexact,
    whole: bool,
    one_moment: Option<f64>,
    accuracy_by: Option<claims::AccuracyBy>,
    world: Option<u32>,
}

impl Facts {
    fn pair(&self, answer: Answer, ms: Option<f64>, cached: Option<bool>) -> Pair {
        let answer = match (self.unread, self.spring, answer) {
            (Some(why), _, Answer::Still { check, .. } | Answer::Moving { check }) if check.status != Status::Holds => Answer::Unsolved(why.into()),
            (_, true, Answer::Still { check, .. } | Answer::Moving { check }) if check.status == Status::Holds => Answer::Unsolved(crate::SPRING_WARNING.into()),
            (_, _, answer) => answer,
        };
        // A yes with an accuracy is a proof on the largest solids the features could be: it rests on no estimate.
        let proven = matches!(&answer, Answer::Still { check, .. } | Answer::Moving { check } if check.holds_guaranteed());
        let inexact = if proven && self.inexact.only_features() { Inexact::default() } else { self.inexact.clone() };
        Pair {
            items: self.items.clone(),
            zones: self.zones.clone(),
            set_aside: self.set_aside,
            relations: self.relations.clone(),
            inexact,
            whole: self.whole,
            accuracy_by: self.accuracy_by.clone(),
            answer,
            ms,
            cached,
            one_moment: self.one_moment,
            near: None,
            level: None,
            excused: false,
            spring_motion: self.spring,
        }
    }
}

struct Question {
    /// Only a clearance proof on the largest possible solids may replace the nominal answer.
    outer: bool,
    node: u32,
    region: (V3, V3),
    framed: bool,
    turn: Option<turn::Frame>,
    tol: f64,
    except: Option<(u32, u32)>,
    /// As in [`Plan::ready`], and its question where the allowances add least (`Prepared::thinnest`).
    ready: Option<Arc<claims::Prepared>>,
    thinnest: Option<(u32, Option<(u32, u32)>)>,
}

/// What breaks `claim` of a pair in a box, and of a zone what it is but for.
fn clipped(v: &mut ModelView, claim: &Claim, (lo, hi): (V3, V3)) -> (u32, Option<(u32, u32)>) {
    match *claim {
        Claim::Subset(a, z) => {
            let h = claims::subset_field(&mut v.doc.g, a, z);
            (v.doc.clip(h, lo, hi), Some((v.doc.clip(a, lo, hi), z)))
        }
        Claim::Disjoint(a, b) => {
            let f = v.doc.g.max(a, b);
            (v.doc.clip(f, lo, hi), None)
        }
        _ => unreachable!("a pair is asked one of the two"),
    }
}

fn placed_fields(v: &mut ModelView, items: &[Item], (i, j): (usize, usize)) -> (u32, u32) {
    (v.doc.placed_field(&items[i]), v.doc.placed_field(&items[j]))
}

fn placed_intersection(v: &mut ModelView, items: &[Item], pair: (usize, usize)) -> u32 {
    let (a, b) = placed_fields(v, items, pair);
    v.doc.g.max(a, b)
}

fn reads_inexact(seen: &mut HashMap<u32, bool>, v: &ModelView, certified: &[u32], f: u32) -> bool {
    *seen.entry(f).or_insert_with(|| v.inexact(&[f], certified).any())
}
