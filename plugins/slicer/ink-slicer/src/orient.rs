//! Which face of a part rests on the bed (`--orient as-placed|auto`).
//!
//! `as-placed` prints the part as modelled. `auto` keeps that pose when nothing in it starts over
//! air, and otherwise slices the six axis-aligned poses and takes the one with the fewest walls
//! and islands starting over air, then the least overhang, then the lowest height: the same risk
//! pass `--verify` holds the print to, so a pose `auto` picks is one verification accepts
//! whenever any of the six is.

use crate::error::{Result, SlicerError};
use crate::risk::RiskReport;
pub use ink_lang::print_plan::Orientation;
use rayon::prelude::*;
use serde::Serialize;

/// A stated rotation prints one body in its own frame. Keep the handedness
/// selected by Ink, but drop the assembly translation before bounding the
/// field. Otherwise the same face can land on opposite sides of a layer
/// midpoint after the bed offset cancels an approximate translated bound.
pub(crate) fn place_for_print(
    view: &mut ink_lang::view::ModelView,
    item: &mut ink_lang::Item,
    plan: ink_lang::print_plan::PrintPlan,
) -> Result<()> {
    plan.place(view, item)
        .map_err(|e| SlicerError::InkLoad(e.message))?;
    if plan.orient.is_some_and(|o| o != Orientation::AsPlaced)
        && let Some((_, xf)) = &mut item.instance
    {
        xf.t = [view.doc.g.constant(0.); 3];
    }
    Ok(())
}

/// How well a pose prints without supports, by the slicer's own risk pass: lower is better.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct PoseScore {
    pub orientation: Orientation,
    /// Closed walls plus floating islands that start over air, plus ledges that hang too far
    /// over it.
    pub unsupported_starts: usize,
    pub overhang_area_mm2: f64,
    pub height_mm: f64,
}

impl PoseScore {
    pub fn of(orientation: Orientation, report: &RiskReport, height_mm: f64) -> Self {
        Self {
            orientation,
            unsupported_starts: report.unanchored_walls
                + report.floating_islands.len()
                + report.unsupported_ledges.len(),
            overhang_area_mm2: report.overhangs.iter().map(|o| o.estimated_area_mm2).sum(),
            height_mm,
        }
    }

    fn key(&self) -> (usize, f64, f64) {
        (
            self.unsupported_starts,
            self.overhang_area_mm2,
            self.height_mm,
        )
    }
}

/// The pose `--orient auto` prints: `as_placed` when it fits and nothing in it starts over air,
/// else the best scoring of every pose that fits the bed (ties go to the earlier one). A pose too
/// big for the bed, as placed included, is passed over; only when none fits is the build-volume
/// error returned. Returns the chosen candidate and every score taken.
pub fn choose<T: Sync + Send>(
    as_placed: T,
    others: impl FnOnce() -> Result<Vec<(Orientation, T)>>,
    score: impl Fn(Orientation, &T) -> Result<PoseScore> + Sync,
) -> Result<(Orientation, T, Vec<PoseScore>)> {
    let (mut best, too_big) = match score(Orientation::AsPlaced, &as_placed) {
        Ok(s) if s.unsupported_starts == 0 => {
            return Ok((Orientation::AsPlaced, as_placed, vec![s]));
        }
        Ok(s) => (Some((Orientation::AsPlaced, as_placed, s)), None),
        Err(e @ SlicerError::ExceedsBuildVolume { .. }) => (None, Some(e)),
        Err(e) => return Err(e),
    };
    let others = others()?;
    let scores: Vec<Option<PoseScore>> = others
        .par_iter()
        .map(|(o, t)| match score(*o, t) {
            Ok(s) => Ok(Some(s)),
            Err(SlicerError::ExceedsBuildVolume { .. }) => Ok(None),
            Err(e) => Err(e),
        })
        .collect::<Result<_>>()?;
    let mut all: Vec<PoseScore> = best.iter().map(|b| b.2).collect();
    for ((o, t), s) in others.into_iter().zip(scores) {
        let Some(s) = s else { continue };
        all.push(s);
        if best.as_ref().is_none_or(|b| s.key() < b.2.key()) {
            best = Some((o, t, s));
        }
    }
    match (best, too_big) {
        (Some((o, t, _)), _) => Ok((o, t, all)),
        (None, Some(too_big)) => Err(too_big),
        (None, None) => unreachable!("an as-placed pose that fits is always a candidate"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sdf::load_ink_str;
    use std::path::Path;

    /// Each pose turns the part exactly as the Ink transform it is named after.
    #[test]
    fn every_pose_matches_its_ink_transform() {
        let mut src = String::from(
            "(import \"std\")\n(body key (shape (min (box-bounds 0 7 1 4 2 3) (box-bounds 5 7 1 2 -1 3))))\n",
        );
        for o in &Orientation::ALL[1..] {
            src += &format!(
                "(assembly a{} (instance k key (at ({}))))\n",
                o.label().replace(' ', ""),
                o.label()
            );
        }
        let doc = load_ink_str(&src, "key", Path::new(".")).unwrap();
        let mut view = doc.pose(&[], 0.0).unwrap().view(doc);
        let key = view.doc.items("key").unwrap();
        let key = view.doc.placed_field(&key[0]);
        for o in &Orientation::ALL[1..] {
            let ink = view
                .doc
                .items(&format!("a{}", o.label().replace(' ', "")))
                .unwrap();
            let ink = view.doc.placed_field(&ink[0]);
            let ours = o.apply(&mut view.doc.g, key);
            let (ink, ours) = (view.clipped(ink), view.clipped(ours));
            for i in 0..400 {
                let t = i as f64;
                let p = [
                    (t * 0.37).sin() * 8.0,
                    (t * 0.71).cos() * 8.0,
                    (t * 1.13).sin() * 8.0,
                ];
                let (a, b) = (
                    ink_core::eval::eval_point(&ink, &view.ctx, p),
                    ink_core::eval::eval_point(&ours, &view.ctx, p),
                );
                assert!((a - b).abs() < 1e-9, "{}: {a} vs {b} at {p:?}", o.label());
            }
        }
    }
}
