//! A flat pattern's forming instructions. Coordinates identify even an oblique
//! bend without adding leaders among the holes in the top view.

use super::Composer;
use crate::geom::{P, add, dot, mul, sub, unit};
use crate::model::{BendMark, Brake, Model};
use crate::sheet::{Anchor, Layer};
use crate::text::{number, width};
use ink_kernel::octree::Local;
use ink_kernel::query::{Side, ray_to};

/// Top-view XY from the blank's lower left in millimetres. Looking from
/// start to end, fold the left side by angle degrees (positive towards us).
pub struct Bend {
    pub start: P,
    pub end: P,
    pub angle: f64,
    pub radius: f64,
    /// Its place in the brake plan (1-based) and the tool to form it with.
    pub step: Option<usize>,
    pub tool: Option<String>,
}

/// std's mark field is a signed distance to a straight line. Trace the
/// clipping region *along* that line: a diagonal through grid vertices can
/// otherwise leave the sign of a rounded zero undecided. Positive is the
/// moving side, so its placed gradient is the left normal even in a mirror.
pub(super) fn spans(model: &Model, mark: &BendMark, z: f64) -> Result<Vec<(P, P)>, String> {
    let mid = std::array::from_fn(|i| (model.lo[i] + model.hi[i]) / 2.0);
    let [d, x, y, _] = ink_core::eval::eval_grad(&mark.line, &model.ctx, mid);
    if !d.is_finite() || !x.hypot(y).is_normal() {
        return Err("Cannot determine the direction of a bend on the blank.".into());
    }
    let normal = [x, y];
    let foot = sub([mid[0], mid[1]], mul(normal, d / dot(normal, normal)));
    let along = unit([y, -x]);
    let point = |t| add(foot, mul(along, t));
    let region = Local::whole(&mark.region, &model.ctx);
    let extent = model.extent();
    let origin = [foot[0], foot[1], z];
    let dir = [along[0], along[1], 0.0];
    let eps = 1e-9 * extent;
    // A line coincident with an edge can be undecidable for its entire
    // length. Treating each uncertain hit as a crossing would invent spans.
    let hit = |from, side| match ray_to(&region, origin, dir, (from, extent), side, eps) {
        Some(h) if h.rounding.is_some() => Err("Cannot resolve the bend at the outline. Check that its centre runs through the blank."),
        h => Ok(h.map(|h| h.t)),
    };
    let mut out = Vec::new();
    let mut from = -extent;
    while let Some(a) = hit(from, Side::Inside)? {
        let b = hit(a + eps, Side::Outside)?.ok_or("Cannot locate the end of a bend on the blank.")?;
        out.push((point(a), point(b)));
        from = b + eps;
    }
    if out.is_empty() {
        return Err("The bend line misses the flat pattern.".into());
    }
    Ok(out)
}

impl Composer {
    pub(super) fn bend_table(&mut self, bends: &[Bend], brake: Option<&Brake>) -> Result<(), String> {
        if bends.is_empty() {
            return Ok(());
        }
        let xy = |[x, y]: P| format!("{}, {}", number(x, 2), number(y, 2));
        let planned = brake.is_some_and(|p| !p.steps.is_empty());
        let mut head = vec!["START X,Y", "END X,Y", "FROM FLAT", "INSIDE R"];
        if planned {
            head.extend(["STEP", "TOOL"]);
        }
        let mut rows = vec![head.into_iter().map(str::to_owned).collect::<Vec<_>>()];
        for b in bends {
            let dir = if b.angle > 0.0 { "UP" } else { "DOWN" };
            let angle = number(b.angle.abs(), 4);
            let radius = number(b.radius, 4);
            if xy(b.start) == xy(b.end) || angle == "0" || (radius == "0" && b.radius != 0.0) {
                return Err("A bend is too small to label at drawing precision.".into());
            }
            let mut row = vec![xy(b.start), xy(b.end), format!("{angle}° {dir}"), radius];
            if planned {
                row.push(b.step.map_or("-".into(), |n| n.to_string()));
                row.push(b.tool.clone().unwrap_or_else(|| "-".into()));
            }
            rows.push(row.iter().map(|cell| self.figures(&if self.comma { cell.replace(", ", "; ") } else { cell.clone() })).collect());
        }
        let mut keys = vec!["BENDS   /   TOP VIEW   /   XY FROM LOWER LEFT".to_string(), "FOLD LEFT OF START TO END. UP TOWARD VIEWER.".into()];
        // A sheet that shows steps must never read as ready to form when the plan has issues.
        keys.push(match brake {
            Some(p) if p.clear() => self.figures(&format!("NOMINAL BRAKE ORDER. V-DIE OPENING {} MM.", number(p.opening_mm, 2))),
            Some(p) if !p.issues.is_empty() => {
                let n = p.issues.len();
                let what = if planned { "BRAKE PLAN" } else { "NO BRAKE PLAN" };
                format!("{what}: {n} ISSUE{}. NOT READY TO FORM.", if n == 1 { "" } else { "S" })
            }
            _ => "NO BRAKE PLAN. NOT CHECKED FOR FORMING.".into(),
        });
        let cols = rows[0].len();
        for h in [self.figure_height, 1.8] {
            let row = 2.0 * h;
            let mut widths = vec![0.0_f64; cols];
            for cells in &rows {
                for (w, cell) in widths.iter_mut().zip(cells) {
                    *w = w.max(width(cell, h) + 1.5 * h);
                }
            }
            let total = widths.iter().sum::<f64>();
            let w = keys.iter().map(|s| width(s, h) + 1.5 * h).fold(total, f64::max);
            let height = row * (rows.len() + keys.len()) as f64;
            let Some([x, y]) = self.table_spot([w, height]) else {
                continue;
            };
            self.figure_height = self.figure_height.min(h);
            let s = &mut self.sheet;
            let bounds = ([x, y], [x + w, y + height]);
            self.taken.push(bounds);
            self.no_cross.push(bounds);
            s.rect(bounds.0, bounds.1, Layer::Border);
            for (i, key) in keys.iter().enumerate() {
                s.text([x + w * 0.5, y + row * (i as f64 + 0.75)], h, key, Anchor::Middle, Layer::Text);
            }
            let top = y + row * keys.len() as f64;
            for (i, cells) in rows.iter().enumerate() {
                let at = top + row * i as f64;
                s.line([x, at], [x + w, at], Layer::Dimension);
                let mut left = x;
                for (j, cell) in cells.iter().enumerate() {
                    if i == 0 && j > 0 {
                        s.line([left, top], [left, y + height], Layer::Dimension);
                    }
                    let span = widths[j] + (w - total) / cols as f64;
                    s.text([left + span / 2.0, at + 0.75 * row], h, cell, Anchor::Middle, Layer::Text);
                    left += span;
                }
            }
            return Ok(());
        }
        Err("No room for the bend table. Use a larger sheet or omit the detail view with --no-detail.".into())
    }
}
