use crate::InkError;
use crate::claims::{self, Check, Status};
use crate::pairs::Framed;
use crate::view::ModelView;
use crate::{Inexact, Item, PlacedRelation};
use ink_core::V3;
use ink_core::eval::Ctx;
use std::collections::HashMap;

mod judging;
mod planning;
mod run;
#[cfg(test)]
mod tests;
mod turn;

pub use self::judging::Row;
pub use self::planning::{at_one_moment, default_items, plan};

#[derive(Default)]
pub struct Plan {
    pub accuracy: f64,
    pub planning_incomplete: bool,
    pub unsolved_items: Vec<(String, InkError)>,
    pub unbounded_items: Vec<String>,
    pub apart: usize,
    pub boxed_apart: usize,
    pub relations: Vec<PlacedRelation>,
    pub one_moment: Vec<(String, f64)>,
    items: Vec<Item>,
    candidates: Vec<(usize, usize)>,
    regions: Vec<(V3, V3)>,
    boxed: Vec<bool>,
    facts: Vec<Facts>,
    zones: Vec<Option<u32>>,
    unsolved: Vec<Option<String>>,
    riding: Vec<bool>,
    banded_still: Vec<BandedPair>,
    questions: Vec<Question>,
    asks: Vec<(usize, usize, Option<Framed>)>,
    tols: Vec<f64>,
    planned_motion: Option<(f64, f64)>,
    planned_ctx: Option<Ctx>,
}

pub struct Pair {
    pub items: [String; 2],
    pub zones: Vec<usize>,
    pub relations: Vec<usize>,
    pub inexact: Inexact,
    pub whole: bool,
    pub accuracy_by: Option<claims::AccuracyBy>,
    pub answer: Answer,
    pub ms: Option<f64>,
    pub cached: Option<bool>,
    pub one_moment: Option<f64>,
}

pub enum Answer {
    Still { check: Check, volume: Option<Volume> },
    Moving { check: Check },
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
            Answer::NotBegun | Answer::Unsolved(_) => Status::Unknown,
        }
    }
}

struct Facts {
    items: [String; 2],
    zones: Vec<usize>,
    relations: Vec<usize>,
    inexact: Inexact,
    whole: bool,
    one_moment: Option<f64>,
    accuracy_by: Option<claims::AccuracyBy>,
    world: Option<u32>,
}

impl Facts {
    fn pair(&self, answer: Answer, ms: Option<f64>, cached: Option<bool>) -> Pair {
        Pair {
            items: self.items.clone(),
            zones: self.zones.clone(),
            relations: self.relations.clone(),
            inexact: self.inexact.clone(),
            whole: self.whole,
            accuracy_by: self.accuracy_by.clone(),
            answer,
            ms,
            cached,
            one_moment: self.one_moment,
        }
    }
}

struct BandedPair {
    k: usize,
    /// Carrier-local fields `(a, b, zone)` when the pair rides one rigid moving carrier
    /// whose carrier transform is an exact isometry with no error bands or allowances.
    carried: Option<(u32, u32, Option<u32>)>,
}

struct Question {
    node: u32,
    region: (V3, V3),
    framed: bool,
    turn: Option<turn::Frame>,
    tol: f64,
    except: Option<(u32, u32)>,
}

fn clipped_overlap(v: &mut ModelView, f: u32, zone: Option<u32>, (lo, hi): (V3, V3)) -> (u32, Option<(u32, u32)>) {
    match zone {
        None => (v.doc.clip(f, lo, hi), None),
        Some(z) => {
            let h = claims::subset_field(&mut v.doc.g, f, z);
            (v.doc.clip(h, lo, hi), Some((v.doc.clip(f, lo, hi), z)))
        }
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
    *seen.entry(f).or_insert_with(|| v.doc.inexact(&[f], certified).any())
}
