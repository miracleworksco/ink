//! Where the views go: the largest standard scale at which they fit the sheet.

use super::{GX, GY, Projection, SCALES, TB_H, TB_W, overlap};
use crate::geom::P;
use crate::sheet::Sheet;
use ink_core::V3;

/// The top-left of a free box of `size` in `region`, clear of `taken` by `pad`: the topmost,
/// then rightmost.
pub(super) fn find_free(size: P, taken: &[(P, P)], region: (P, P), pad: f64) -> Option<P> {
    let step = 3.0;
    let mut y = region.0[1];
    while y + size[1] <= region.1[1] {
        let mut x = region.1[0] - size[0];
        while x >= region.0[0] {
            let b = ([x, y], [x + size[0], y + size[1]]);
            if !taken.iter().any(|t| overlap(*t, b, pad)) {
                return Some([x, y]);
            }
            x -= step;
        }
        y += step;
    }
    None
}

pub(super) struct Layout {
    pub(super) s: f64,
    pub(super) s_iso: f64,
    /// Top-left corners on the sheet.
    pub(super) front: P,
    pub(super) top: P,
    pub(super) right: P,
    pub(super) section: Option<P>,
    pub(super) iso: P,
    /// What is taken: the views' boxes with room for their dimensions, the title block, the notes.
    pub(super) taken: Vec<(P, P)>,
}

/// The largest standard scale at which the views fit the sheet in `projection`, with an
/// isometric view no smaller than a third of it. `section` is the section view's size in model
/// millimetres, where there is one; `notes_box` the size of the notes at the sheet's lower left.
pub(super) fn layout(sheet: &Sheet, projection: Projection, size: V3, iso: P, section: Option<P>, bom_h: f64, notes_box: P, forced: Option<f64>, balloons: bool) -> Option<Layout> {
    let frame = sheet.frame();
    let block = ([frame.1[0] - TB_W, frame.1[1] - TB_H - bom_h], frame.1);
    let notes = ([frame.0[0], frame.1[1] - notes_box[1]], [frame.0[0] + notes_box[0], frame.1[1]]);
    let scales: Vec<f64> = match forced {
        Some(s) => vec![s],
        None => SCALES.to_vec(),
    };
    // The section goes right of the right view; where that runs the row under the title block
    // and costs a scale, above the right view instead (below it in first angle).
    let ways: &[bool] = if section.is_some() { &[false, true] } else { &[false] };
    // The isometric view closer to the rest before a smaller scale.
    let pads = if balloons { [20.0, 14.0] } else { [9.0, 4.0] };
    for s in scales {
        for (pad, &above) in pads.into_iter().flat_map(|p| ways.iter().map(move |w| (p, w))) {
            let (fw, fh, td) = (size[0] * s, size[2] * s, size[1] * s);
            let (sw, sh) = section.map_or((0.0, 0.0), |sec| (sec[0] * s, sec[1] * s));
            // The front row sits on the notes, and on the title block where it reaches under it.
            let floor = |right: f64, below_notes: f64, below_block: f64| {
                let on_notes = notes.0[1] - below_notes;
                if right + 14.0 > block.0[0] { on_notes.min(block.0[1] - below_block) } else { on_notes }
            };
            let (x_front, x_right, x_sec, row_right, y_front, y_top, y_sec);
            match projection {
                Projection::Third => {
                    x_front = frame.0[0] + 26.0;
                    x_right = x_front + fw + GX;
                    x_sec = if above { x_right } else { x_right + td + GX };
                    row_right = match section {
                        Some(_) if !above => x_sec + sw,
                        Some(_) => (x_right + td).max(x_sec + sw),
                        None => x_right + td,
                    };
                    y_front = floor(row_right, 29.0, 31.0) - fh;
                    y_top = y_front - GY - td;
                    // Its foot on the front row's, or on the top view's above the right view.
                    y_sec = if above { y_top + td - sh } else { y_front + fh - sh };
                }
                // The same turned about the front view: the section and the right view left of it, the
                // top view below. The front view's own dimensions are left of it and below it, now
                // between the views, so those gaps are wider.
                Projection::First => {
                    x_sec = frame.0[0] + 14.0;
                    x_right = if section.is_some() && !above { x_sec + sw + GX } else { x_sec };
                    x_front = x_right + td.max(if above { sw } else { 0.0 }) + GX + 14.0;
                    row_right = x_front + fw;
                    // A stacked section's foot is on the top view's, its letters clear of the right view.
                    let low = if above { td.max(sh - 14.0) } else { td };
                    y_top = floor(row_right, 16.0, 16.0) - low;
                    y_front = y_top - GY - 12.0 - fh;
                    y_sec = if above { y_top + low - sh } else { y_front + fh - sh };
                }
            }
            if y_top.min(y_sec).min(y_front) < frame.0[1] + 14.0 || row_right > frame.1[0] - 14.0 {
                continue;
            }
            // Lifted off the floor by a third of the room above: the views sit in the sheet, not on its edge.
            let lift = (0.35 * (y_top.min(y_sec).min(y_front) - frame.0[1] - 14.0)).floor();
            let (y_front, y_top, y_sec) = (y_front - lift, y_top - lift, y_sec - lift);
            let boxed = |at: P, w: f64, h: f64, left: f64, below: f64| ([at[0] - left, at[1] - 6.0], [at[0] + w + 6.0, at[1] + h + below]);
            let below = if balloons { 24.0 } else { 9.0 };
            let mut taken =
                vec![block, notes, boxed([x_front, y_front], fw, fh, 22.0, 27.0), boxed([x_front, y_top], fw, td, 22.0, 9.0), boxed([x_right, y_front], td, fh, 6.0, 9.0)];
            if section.is_some() {
                let (lo, hi) = boxed([x_sec, y_sec], sw, sh, if balloons { 16.0 } else { 6.0 }, below);
                // Its letters are above it.
                taken.push(([lo[0], lo[1] - 2.0], hi));
            }
            let region = ([frame.0[0] + pad, frame.0[1] + pad], [frame.1[0] - pad, frame.1[1] - pad - 8.0]);
            let found = SCALES.iter().filter(|&&i| i <= s && i >= s / 3.0).find_map(|&i| find_free([iso[0] * i, iso[1] * i], &taken, region, pad).map(|at| (i, at)));
            let Some((s_iso, at)) = found else { continue };
            taken.push(([at[0] - 4.0, at[1] - 4.0], [at[0] + iso[0] * s_iso + 4.0, at[1] + iso[1] * s_iso + below + 1.0]));
            return Some(Layout {
                s,
                s_iso,
                front: [x_front, y_front],
                top: [x_front, y_top],
                right: [x_right, y_front],
                section: section.map(|_| [x_sec, y_sec]),
                iso: at,
                taken,
            });
        }
    }
    None
}
