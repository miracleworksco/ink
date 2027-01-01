use crate::InkError;
use crate::claims::{self, Check, ClaimOptions, Evidence, Status, checked};
use crate::view::ModelView;
use crate::{Claim, Cmp, Xf};
use ink_core::V3;
use ink_core::eval::Ctx;
use ink_core::graph::{BinOp, DriveRead, MotionRead, Node, UnOp, Var};
use ink_core::interval;
use ink_core::tape::Tape;
pub use ink_kernel::motion::{MAX_STEPS, Motion};
use ink_kernel::rigid::{Isometry, TurnBounds};
pub use knots::{playback_events, playback_knots};

mod apart;
mod asked;
mod belts;
mod blend;
mod boxes;
mod carried_turn;
mod chains;
mod clash;
mod clock;
mod combined;
mod drives;
mod framed;
mod frames;
mod knots;
mod leaps;
mod over;
mod pivots;
pub(crate) mod riding;
mod rollers;
mod sampling;
mod search;
mod sockets;
mod span;
mod spun;
mod stair;
mod stand;
mod standing;
mod turning;

pub use asked::*;
use blend::*;
pub use boxes::*;
pub(crate) use carried_turn::carried_turn;
pub(crate) use chains::{Piece, pieces_of};
pub use clash::{Clash, Met, clash};
pub use clock::*;
pub(crate) use combined::value_range;
use combined::*;
use drives::*;
pub(crate) use framed::*;
pub(crate) use frames::split_turn;
use frames::*;
pub use over::*;
use pivots::*;
pub use riding::{Carried, carried};
pub use sampling::*;
pub(crate) use search::*;
pub(crate) use span::*;
#[cfg(test)]
use spun::as_spun;
pub(crate) use spun::{ROUNDING, round_within};
use turning::*;

/// Placements on one side of a claim, counting a placed name and what it names once.
fn outer_on(doc: &crate::Doc, side: u32) -> Vec<(u32, crate::Placed)> {
    let reached = doc.g.reachable(&[side]);
    let placed = doc.placements().into_iter().filter(|(w, _)| reached.binary_search(w).is_ok()).collect();
    outer_placements(&doc.g, placed)
}

/// A placement is inside another exactly when it is reachable from a child of any placement:
/// the graph is acyclic. Walk all those children together, including a corner's two shapes.
fn outer_placements(g: &ink_core::graph::Graph, mut placed: Vec<(u32, crate::Placed)>) -> Vec<(u32, crate::Placed)> {
    if placed.len() > 1 {
        let children: Vec<u32> = placed.iter().flat_map(|&(w, _)| node_reads(g, w)).collect();
        let inner = g.reachable(&children);
        placed.retain(|(w, _)| inner.binary_search(w).is_err());
    }
    placed
}

/// A claim held outright over the whole span, by a proof made with t ranged.
fn proven(span: (f64, f64), note: &'static str) -> Check {
    let m = Motion::none(ink_kernel::ranged::Status::Proven, span);
    Check {
        motion: Some(Stepped { ranged: true, ..Stepped::of(m, true, None) }),
        held: Some(claims::Held::Outright),
        note: Some(note),
        ..checked(Status::Holds, Evidence::Stepped)
    }
}

/// `proven`, by a cover of where and when two shapes' boxes meet.
pub(crate) fn proven_in_pieces(span: (f64, f64)) -> Check {
    proven(span, "proven clear over every piece of space and time the parts' boxes meet in. Elsewhere the boxes are apart")
}

/// `proven`, by the walk that laid a free wire over the motion.
pub(crate) fn proven_as_followed(span: (f64, f64)) -> Check {
    proven(span, "no overlap anywhere in the motion along the wire's estimated path, shown as the wire was laid")
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod unsound;
