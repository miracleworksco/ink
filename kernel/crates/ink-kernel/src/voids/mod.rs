//! Material components and enclosed voids counted by proof to an accuracy e: a void holding a closed ball of radius e in air is never
//! ruled out (the upper bound keeps it), and counts once a cube of half-side e in it is shown air. Never falsely 0.

mod ask;
mod bridges;
mod count;
mod land;
mod reach;
mod sort;

#[cfg(test)]
mod tests;

use crate::octree::{Cell, Grid};
use crate::query::Ended;
use crate::search::{Node, Smear, Test};
use ask::Ask;
use count::count;
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval};
use ink_core::interval::I;
use ink_core::tape::Tape;
use sort::{Term, search, sort, whole_terms};
use std::sync::Arc;

pub const MAX_CELLS: usize = 1_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Voids {
    pub at_least: usize,
    pub at_most: Option<usize>,
    pub at: Option<V3>,
    pub cells: usize,
    pub finest: f64,
    pub undecided: Option<(f64, f64)>,
    pub ended: Option<Ended>,
    pub accuracy: f64,
    pub thin: usize,
    pub thin_at: Option<V3>,
}

impl Voids {
    pub fn count(&self) -> Option<usize> {
        (self.at_most == Some(self.at_least)).then_some(self.at_least)
    }

    pub fn why_undecided(&self) -> Option<(String, String)> {
        if self.count().is_some() {
            return None;
        }
        let (a, b) = self.undecided.unwrap_or((self.finest, self.finest));
        let sides = if a == b { format!("{a} mm across") } else { format!("{a} to {b} mm across") };
        let stuck = "flush mouths whose pieces read no value in common there and are rounded apart (two formulas for one face, each in its own turned frame) stay undecided at any res: write the face once, or move them apart or overlap them";
        let thin = match self.accuracy > 0.0 {
            true => format!(", air no deeper than the accuracy ({} mm) that may lead out of a void, a void about as deep as it", self.accuracy),
            false => String::new(),
        };
        Some(match self.ended {
            Some(Ended::Limit) => (
                format!(
                    "voids in cells it could not decide ({sides}) when it stopped to stay within its budget of {MAX_CELLS} cells (or was forecast past it), before halving them to {} mm",
                    self.finest
                ),
                format!("a finer res will not help: count a smaller region, (max f (box ...)) round where it is undecided, or simplify the shape there; {stuck}"),
            ),
            Some(Ended::Stopped) => (
                format!("voids in cells it could not decide ({sides}) when the call's time limit passed, before halving them to {} mm", self.finest),
                "give the call more time, or count a smaller region".into(),
            ),
            _ => (
                format!("voids in cells at its finest ({sides}) it could not decide: a wall or gap thinner than them, a face flush with another{thin}"),
                format!("a finer (res r), under the thinnest wall or gap there; {stuck}"),
            ),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Airless,
    Air,
    Slope(u8),
    Thin,
    Open,
}

struct Leaf {
    cell: Cell,
    kind: Kind,
    /// Its parent's, shared with its siblings: one per cell would hold gigabytes.
    tape: Arc<Tape>,
    thin: std::sync::OnceLock<bool>,
    faces: [std::sync::OnceLock<Face>; 6],
    terms: std::sync::OnceLock<Option<Vec<Term>>>,
}

/// Air on a face joins the air either side only where it is clear of the field's 0: faces placed flush read 0 with
/// the shape on every side, inside, so a 0 shows no air across them.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Face {
    Airless,
    Air,
    May,
}

impl Leaf {
    fn new(cell: Cell, kind: Kind, tape: Arc<Tape>) -> Leaf {
        Leaf { cell, kind, tape, thin: std::sync::OnceLock::new(), faces: Default::default(), terms: std::sync::OnceLock::new() }
    }

    fn face(&self, k: usize, s: i64, ctx: &Ctx, grid: &Grid) -> Face {
        *self.faces[2 * k + (s > 0) as usize].get_or_init(|| {
            let mut b = grid.cell_box(self.cell);
            b[k] = I::point(if s > 0 { b[k].hi } else { b[k].lo });
            let r = eval_interval(&self.tape, ctx, b, None);
            if r.all_inside() {
                Face::Airless
            } else if r.clear_of_surface() || eval_interval(&self.tape, ctx, b.map(|x| I::point(x.mid())), None).clear_of_surface() {
                Face::Air
            } else {
                Face::May
            }
        })
    }

    fn thin(&self, ask: &Ask, ctx: &Ctx, grid: &Grid) -> bool {
        *self.thin.get_or_init(|| self.kind == Kind::Thin || ask.thin(&self.tape, ctx, grid.cell_box(self.cell)))
    }

    fn terms(&self, ask: &Ask, ctx: &Ctx, grid: &Grid) -> Option<&[Term]> {
        self.terms.get_or_init(|| whole_terms(ask, ctx, grid.cell_box(self.cell))).as_deref()
    }
}

type State = (Arc<Tape>, bool);

pub fn voids(tape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, h: f64, e: f64) -> Voids {
    regions(Ask::new(tape, e), ctx, lo, hi, h)
}

/// Count material with the same two connectivity bounds as voids. Positive on
/// the reversed field means material. A whole region of zeros is still air.
pub fn solids(tape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, h: f64, e: f64) -> Voids {
    use ink_core::graph::UnOp;
    use ink_core::tape::{Ins, Op};
    let neg = Ins { op: Op::Un(UnOp::Neg), out: 0, a: tape.len() as u32 - 1, b: 0, c: 0 };
    let mut ask = Ask::new(&Arc::new(tape.appended(&[neg])), e);
    ask.material = true;
    regions(ask, ctx, lo, hi, h)
}

fn regions(ask: Ask, ctx: &Ctx, lo: V3, hi: V3, h: f64) -> Voids {
    let h = 2f64.powi(h.log2().floor() as i32);
    let tape = &ask.whole;
    let e = ask.cover.tol;
    // A cell's pad: the root's faces lie outside lo..hi, in air.
    let origin = lo.map(|x| ((x - h) / h).floor() * h);
    let n = (0..3).map(|k| ((hi[k] + h - origin[k]) / h).ceil() as u64).max().unwrap_or(1).max(1);
    // The search bisects in world coordinates. Reconstructing its cells
    // from one integer side requires every grid line to be representable
    // on every axis, even when the padded root reaches far past the shape.
    let unknown = || Voids { finest: h, accuracy: e, ..Default::default() };
    const EXACT: u64 = 1 << 52;
    if n > EXACT || !(h > 0.0 && h.is_finite()) {
        return unknown();
    }
    let root = Cell { i: [0; 3], size: n.next_power_of_two() as i64 };
    let span = h * root.size as f64;
    if (0..3).any(|k| {
        let start = origin[k];
        let end = start + span;
        !(start < lo[k] && hi[k] < end && end.is_finite() && (start / h).abs() <= EXACT as f64 && (end / h).abs() <= EXACT as f64)
    }) {
        return unknown();
    }
    let grid = Grid::new(origin, h);
    let ctx = Arc::new(ctx.clone());
    let first = Node { b: grid.cell_box(root), ctx: ctx.clone(), state: (tape.clone(), true) };
    // A strict sign on a face must hold in a neighbourhood. With a
    // discontinuous field an isolated positive sheet can otherwise
    // falsely split a regular solid. Leave both bounds open without a
    // finite slope bound, including on the padded faces of the root.
    if ask.material && !ink_core::interval::lipschitz(&ink_core::eval::eval_interval_grad(tape, &ctx, first.b)).is_finite() {
        return Voids { finest: h, accuracy: e, ..Default::default() };
    }
    let (test, leaf) = sort(&first, &grid, &ask);
    let mut leaves: Vec<Leaf> = leaf.into_iter().collect();
    let (mut pass, mut tested) = (vec![(first, test)], 1);
    loop {
        let (more, used, ended) = search(pass, &grid, &ask, h, MAX_CELLS.saturating_sub(tested));
        leaves.extend(more);
        tested += used;
        let (found, halve, settles) = count(&ask, &ctx, &grid, root, &leaves);
        if halve.is_empty() || ended.is_some() || tested >= MAX_CELLS {
            let ended = ended.or((!halve.is_empty()).then_some(Ended::Limit));
            return Voids { cells: leaves.len(), finest: h, ended: ended.filter(|_| found.count().is_none()), accuracy: e, ..found };
        }
        let mut keep = vec![true; leaves.len()];
        halve.iter().for_each(|&i| keep[i] = false);
        let smear = |c: Cell| Smear { space: [h * c.size as f64; 3], ..Default::default() };
        pass = halve
            .iter()
            .map(|&i| {
                let state = (leaves[i].tape.clone(), settles);
                (Node { b: grid.cell_box(leaves[i].cell), ctx: ctx.clone(), state: state.clone() }, Test::Open { bound: 0.0, smear: smear(leaves[i].cell), state })
            })
            .collect();
        let mut keep = keep.into_iter();
        leaves.retain(|_| keep.next().unwrap());
    }
}
