//! One moment of the machine. Nothing else holds where a switch stands or what a line carries, and nothing but `Plan::state` makes one.

use crate::Pin;
use crate::signal::{Reads, reads};
use crate::states::{Goes, Moves, Plan, Unsaid};
use crate::world::World;

/// Where each switch stands, and what each coil, line, output and supply is: all the machine remembers. Two are the same where all of it is.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct State {
    /// Of each switch, which of its states: it stands in one.
    set: Vec<usize>,
    /// Of what moves, whether it is in, or high, or gives; and of inputs on one line the same.
    is: Vec<bool>,
}

impl State {
    pub fn set(&self) -> &[usize] {
        &self.set
    }

    pub fn is(&self) -> &[bool] {
        &self.is
    }
}

impl Plan<'_> {
    /// The state with the switches so, and what moves so. Of inputs that a contact joins the line has one level, which is what it reads, or
    /// where nobody knows low, and the other way high; that may open or close a contact, and join others. None where that comes to no end: each
    /// level the lines could have is contradicted by the contacts that follow it.
    pub fn state(&self, set: Vec<usize>, is: Vec<bool>, by: Unsaid) -> Option<State> {
        let mut state = State { set, is };
        for _ in 0..=self.moves.iter().filter(|m| matches!(m, Moves::Input(_))).count() {
            let lines = self.lines(&self.world(&state, vec![]));
            let torn: Vec<_> = lines.into_iter().filter(|(line, _)| line.iter().any(|&i| state.is[i] != state.is[line[0]])).collect();
            if torn.is_empty() {
                return Some(state);
            }
            for (line, goes) in torn {
                let level = if let Goes::To(to) = goes { to } else { by == Unsaid::Other };
                line.into_iter().for_each(|i| state.is[i] = level);
            }
        }
        None
    }

    /// Each line that inputs are on, by which of what moves they are, and what becomes of it: what all of them read, else nobody knows.
    pub fn lines(&self, world: &World) -> Vec<(Vec<usize>, Goes)> {
        let mut lines: Vec<(Pin, Vec<usize>, Goes)> = vec![];
        for (i, m) in self.moves.iter().enumerate() {
            let Moves::Input(p) = m else { continue };
            let goes = match reads(world, *p) {
                Reads::Only(level) => Goes::To(level == crate::Level::High),
                Reads::Asked(out) => Goes::To(self.moves.iter().zip(&world.state.is).any(|(m, is)| *is && *m == Moves::Output(out))),
                Reads::Unknown => Goes::Unknown,
            };
            match lines.iter_mut().find(|l| world.copper.same(l.0, *p)) {
                Some((_, line, of)) => {
                    line.push(i);
                    if *of != goes {
                        *of = Goes::Unknown;
                    }
                }
                None => lines.push((*p, vec![i], goes)),
            }
        }
        lines.into_iter().map(|(_, line, goes)| (line, goes)).collect()
    }
}
