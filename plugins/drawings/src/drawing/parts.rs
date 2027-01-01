//! An assembly's parts: the parts list and the balloons that point at each part.

use super::callouts::{segment_hits_box, segments_cross};
use super::furniture::CellText;
use super::{BOM_ROW, BomRow, Composer, Placed, TB_W, mass_text, overlap};
use crate::edges::NONE;
use crate::geom::*;
use crate::model::{Model, PartKind};
use crate::sheet::{Anchor, Layer};
use crate::text;
use crate::view::View;
use rayon::prelude::*;

/// The parts list: the model's parts counted by what each is an instance of (its body's file,
/// shape, stated material or mass, and hand), in the model's order. Two different parts that
/// share a name are two rows, each named with its file's folder. A handed part placed through a mirror
/// is its body's other hand: a row of its own, `NAME (mirror image)`.
pub fn bom(model: &Model) -> Vec<BomRow> {
    bom_rows(model, true)
}

/// Same BOM grouping and name disambiguation as [`bom`], without triggering volume/mass
/// integration on each body (used by multi-sheet package discovery so body measurements run in
/// parallel with drawing views instead of synchronously upfront).
pub(crate) fn bom_structure(model: &Model) -> Vec<BomRow> {
    bom_rows(model, false)
}

fn bom_rows(model: &Model, with_mass: bool) -> Vec<BomRow> {
    let mut rows: Vec<BomRow> = Vec::new();
    for (k, p) in model.parts.iter().enumerate() {
        // A reference can have exactly the same solid and material as a part to make.
        let reference = p.kind == PartKind::Reference;
        let qty = usize::from(!reference);
        match rows.iter_mut().find(|r| r.is_reference() == reference && model.parts[r.parts[0]].source == p.source) {
            Some(r) => {
                r.qty += qty;
                r.parts.push(k);
            }
            None => rows.push(BomRow {
                item: rows.len() + 1,
                name: p.name.clone(),
                qty,
                material: p.material.clone(),
                unit_mass_bounds: with_mass.then(|| p.measures().mass_bounds).flatten(),
                unit_mass: with_mass.then(|| p.measures().mass).flatten(),
                parts: vec![k],
            }),
        }
    }
    // Find all collisions before renaming any rows in this pass.
    let shared = |rows: &[BomRow]| {
        let mut order: Vec<_> = (0..rows.len()).collect();
        order.sort_unstable_by_key(|&i| &rows[i].name);
        order.chunk_by(|&a, &b| rows[a].name == rows[b].name).filter(|group| group.len() > 1).flatten().copied().collect::<Vec<_>>()
    };
    // Rows that share a name take on their files' folders, nearest first, until they differ.
    for depth in 1..=8 {
        let same = shared(&rows);
        if same.is_empty() {
            return rows;
        }
        for i in same {
            let p = &model.parts[rows[i].parts[0]];
            let file = std::path::Path::new(p.source.split('#').next().unwrap_or(""));
            let mut folders: Vec<&str> = file.parent().into_iter().flat_map(|d| d.iter()).filter_map(|c| c.to_str()).rev().take(depth).collect();
            folders.reverse();
            folders.push(&p.name);
            rows[i].name = folders.join("/");
        }
    }
    // Distinct bodies in the same file may still share a name.
    for i in shared(&rows) {
        let own = &model.parts[rows[i].parts[0]].body_name;
        if !own.is_empty() {
            rows[i].name = format!("{} {own}", rows[i].name);
        }
    }
    for i in shared(&rows) {
        rows[i].name = format!("{} #{}", rows[i].name, rows[i].item);
    }
    rows
}

// Reserve enough width for compound material specifications before wrapping.
const COLUMNS: [(&str, f64, Anchor); 6] = [
    ("ITEM", 11.0, Anchor::Middle),
    ("PART", 63.0, Anchor::Start),
    ("QTY", 10.0, Anchor::Middle),
    ("MATERIAL", 58.0, Anchor::Start),
    ("UNIT MASS", 19.0, Anchor::End),
    ("TOTAL MASS", 19.0, Anchor::End),
];

pub(super) struct PartsList(Vec<(f64, [CellText; 6])>);

impl PartsList {
    pub(super) fn new(rows: &[BomRow], comma: bool) -> Self {
        let row = |r: &BomRow| {
            let mass = |qty: f64| match (r.unit_mass, r.unit_mass_bounds) {
                (Some(g), Some((lo, hi))) => {
                    let value = mass_text(g * qty, (lo * qty, hi * qty));
                    if comma { text::decimal_commas(&value) } else { value }
                }
                _ => "-".into(),
            };
            let (qty, total) = if r.is_reference() { ("REF".into(), "-".into()) } else { (r.qty.to_string(), mass(r.qty as f64)) };
            let values = [r.item.to_string(), r.name.to_uppercase(), qty, r.material.as_ref().map_or("-".into(), |m| m.to_uppercase()), mass(1.0), total];
            let cells = std::array::from_fn(|i| {
                let (_, width, align) = COLUMNS[i];
                let pad = if align == Anchor::Middle { 1.6 } else { 2.6 };
                CellText::fit(&values[i], width - pad, 2.5)
            });
            let height = cells.iter().map(|c| c.height() + 2.5).fold(BOM_ROW, f64::max);
            (height, cells)
        };
        Self(rows.iter().map(row).collect())
    }

    pub(super) fn height(&self) -> f64 {
        BOM_ROW + self.0.iter().map(|(h, _)| h).sum::<f64>()
    }
}

impl Composer {
    /// Each row of the parts list (`rows`) ballooned where its part is best seen: on the isometric
    /// view first, then the section (what is inside), then the others. Returns how far below each
    /// view's bottom edge any balloon placed on that view reaches, so view labels sit cleanly below.
    pub(super) fn place_balloons(&mut self, model: &Model, views: &[Placed], rows: &[BomRow]) -> Result<Vec<f64>, String> {
        let tb = std::time::Instant::now();
        let on: Vec<usize> = [Some(3), views.iter().position(|v| v.name == "section"), Some(0), Some(1), Some(2)].into_iter().flatten().collect();
        let mut done = vec![false; rows.len()];
        let mut small = vec![None; rows.len()];
        let mut per_view: Vec<Vec<(usize, P, Layer)>> = vec![Vec::new(); views.len()];
        for &vi in &on {
            let v = &views[vi];
            let seen = landings(&v.view);
            for (ri, row) in rows.iter().enumerate() {
                if done[ri] {
                    continue;
                }
                let best = seen.iter().filter(|l| row.parts.contains(&(l.0 as usize))).max_by(|a, b| a.2.total_cmp(&b.2));
                // Seen for at least a millimetre of paper around the landing.
                if let Some(l) = best.filter(|l| l.2 * v.scale >= 0.8) {
                    per_view[vi].push((ri, v.at(l.1), Layer::Dimension));
                    done[ri] = true;
                } else if let Some(l) = best {
                    let width = l.2 * v.scale;
                    if small[ri].is_none_or(|(_, _, w)| width > w) {
                        small[ri] = Some((vi, v.at(l.1), width));
                    }
                }
            }
        }
        // Prefer even a narrow visible patch over a concealed landing.
        for (ri, &spot) in small.iter().enumerate() {
            if let Some((vi, p, _)) = spot
                && !done[ri]
            {
                per_view[vi].push((ri, p, Layer::Dimension));
                done[ri] = true;
            }
        }
        let iso = &views[3];
        let concealed: Vec<(usize, Result<P, String>)> = rows
            .par_iter()
            .enumerate()
            .filter(|(ri, _)| !done[*ri])
            .map(|(ri, row)| {
                let found = row
                    .parts
                    .iter()
                    .find_map(|&k| projected_material(model, &iso.view, k))
                    .ok_or_else(|| format!("no balloon landing on {} at this pitch, use a finer --pitch", row.name));
                (ri, found)
            })
            .collect();
        for (ri, found) in concealed {
            per_view[3].push((ri, iso.at(found?), Layer::Hidden));
        }
        let mut bottom_reach = vec![0.0_f64; views.len()];
        for &vi in &on {
            bottom_reach[vi] = self.balloons(&views[vi], &per_view[vi], rows);
        }
        if std::env::var_os("INK_DRAW_TIMING").is_some() {
            eprintln!("  place_balloons ({} rows): {:.2?}", rows.len(), tb.elapsed());
        }
        Ok(bottom_reach)
    }

    /// The list stands on the title block, headed at its foot and read upward (ISO 7573).
    pub(super) fn parts_list(&mut self, list: PartsList, bottom: f64) {
        let x = self.frame.1[0] - TB_W;
        let top = bottom - list.height();
        let foot = bottom - BOM_ROW;
        let s = &mut self.sheet;
        s.rect([x, top], [x + TB_W, bottom], Layer::Border);
        let mut cx = x;
        for (name, w, _) in COLUMNS {
            if cx > x {
                s.line([cx, top], [cx, bottom], Layer::Dimension);
            }
            s.text([cx + 0.5 * w, foot + 3.4], 1.8, name, Anchor::Middle, Layer::Text);
            cx += w;
        }
        let mut y = foot;
        for (i, (height, cells)) in list.0.into_iter().enumerate() {
            s.line([x, y], [x + TB_W, y], if i == 0 { Layer::Border } else { Layer::Dimension });
            y -= height;
            let mut cx = x;
            for ((_, w, align), cell) in COLUMNS.into_iter().zip(cells) {
                let anchor = if align == Anchor::End && cell.is_dash() { Anchor::Middle } else { align };
                let tx = match anchor {
                    Anchor::Start => cx + 1.3,
                    Anchor::Middle => cx + 0.5 * w,
                    Anchor::End => cx + w - 1.3,
                };
                cell.print(s, tx, y + 0.5 * (height - cell.height()), anchor);
                cx += w;
            }
        }
        self.taken.push(([x, top], [x + TB_W, bottom]));
        self.no_cross.push(([x, top], [x + TB_W, bottom]));
    }

    /// Numbered balloons round a view, each with a leader to its part, none crossing: they sit
    /// on a box round the view in the order their parts lie round its middle, searching symmetrically
    /// for spots whose circle and leader clear dimensions, text, and other balloons, then a 2-opt
    /// pass removes any residual leader crossings. Returns how far below `v`'s bottom edge any
    /// placed balloon circle reaches.
    pub(super) fn balloons(&mut self, v: &Placed, targets: &[(usize, P, Layer)], rows: &[BomRow]) -> f64 {
        if targets.is_empty() {
            return 0.0;
        }
        let (v_lo, v_hi) = v.rect();
        let (lo, hi) = ([v_lo[0] - 11.0, v_lo[1] - 11.0], [v_hi[0] + 11.0, v_hi[1] + 11.0]);
        let mid = lerp(lo, hi, 0.5);
        let (w, h) = (hi[0] - lo[0], hi[1] - lo[1]);
        let round = 2.0 * (w + h);
        // A length round the box, from its top-left clockwise as seen, and back to a point.
        let on_box = |t: f64| -> P {
            let t = t.rem_euclid(round);
            if t < w {
                [lo[0] + t, lo[1]]
            } else if t < w + h {
                [hi[0], lo[1] + (t - w)]
            } else if t < 2.0 * w + h {
                [hi[0] - (t - w - h), hi[1]]
            } else {
                [lo[0], hi[1] - (t - 2.0 * w - h)]
            }
        };
        let along = |p: P| -> f64 {
            let d = sub(p, mid);
            // Where the ray from the middle through `p` leaves the box.
            let k = (0.5 * w / d[0].abs().max(1e-9)).min(0.5 * h / d[1].abs().max(1e-9));
            let q = add(mid, mul(d, k));
            if (q[1] - lo[1]).abs() < 1e-6 {
                q[0] - lo[0]
            } else if (q[0] - hi[0]).abs() < 1e-6 {
                w + (q[1] - lo[1])
            } else if (q[1] - hi[1]).abs() < 1e-6 {
                w + h + (hi[0] - q[0])
            } else {
                2.0 * w + h + (hi[1] - q[1])
            }
        };
        let mut spots: Vec<(f64, usize, P, Layer)> = targets.iter().map(|&(row, p, layer)| (along(p), row, p, layer)).collect();
        spots.sort_by(|a, b| a.0.total_cmp(&b.0));
        // Spread to at least 10.5 mm apart round the box (2.5 mm crisp air gap between Ø8 circles).
        let least = 10.5f64.min(round / spots.len() as f64);
        for _ in 0..200 {
            let mut moved = false;
            for i in 0..spots.len() {
                let j = (i + 1) % spots.len();
                if i == j {
                    break;
                }
                let gap = (spots[j].0 - spots[i].0).rem_euclid(round);
                if gap < least - 1e-9 {
                    let push = 0.5 * (least - gap);
                    spots[i].0 -= push;
                    spots[j].0 += push;
                    moved = true;
                }
            }
            if !moved {
                break;
            }
        }
        let mut placed: Vec<(P, usize, P, Layer)> = Vec::with_capacity(spots.len());
        let (flo, fhi) = self.frame;
        let half_steps = ((0.5 * round) / 2.0).ceil() as usize;
        // Clearance tiers: (circle_pad, check_text, check_dims_and_leaders, other_circle_clear).
        const TIERS: [(f64, bool, bool, f64); 4] = [(2.0, true, true, 4.8), (1.4, true, true, 4.5), (1.0, true, false, 4.3), (0.5, false, false, 0.0)];
        for (t0, row, target, layer) in spots {
            let spot_ok = |centre: P, pad: f64, check_text: bool, check_lines: bool, circle_clear: f64| -> bool {
                let b = ([centre[0] - 4.0, centre[1] - 4.0], [centre[0] + 4.0, centre[1] + 4.0]);
                let off = b.0[0] < flo[0] + 1.0 || b.1[0] > fhi[0] - 1.0 || b.0[1] < flo[1] + 1.0 || b.1[1] > fhi[1] - 1.0;
                if off || self.taken.iter().any(|x| overlap(*x, b, pad)) {
                    return false;
                }
                if placed.iter().any(|(oc, _, _, _)| dist(centre, *oc) < 8.0 + pad) {
                    return false;
                }
                if check_text || check_lines || circle_clear > 0.0 {
                    let from = add(centre, mul(unit(sub(target, centre)), 4.0));
                    if check_text && self.no_cross.iter().any(|x| segment_hits_box(from, target, *x, 0.4)) {
                        return false;
                    }
                    if check_lines
                        && (self.dim_lines.iter().any(|&(c, d)| segments_cross(from, target, c, d)) || self.leaders.iter().any(|&(c, d)| segments_cross(from, target, c, d)))
                    {
                        return false;
                    }
                    if circle_clear > 0.0 && placed.iter().any(|&(oc, _, _, _)| Prim::Line { a: from, b: target }.distance(oc) < circle_clear) {
                        return false;
                    }
                }
                true
            };
            // Search symmetrically outward from `t0` (`0, +2, -2, +4, -4, ...`) so balloons stay
            // close to their natural radial direction instead of drifting around corners.
            let centre = TIERS
                .into_iter()
                .find_map(|(pad, check_text, check_lines, circle_clear)| {
                    (0..=half_steps)
                        .flat_map(|k| if k == 0 { [0.0, 0.0] } else { [2.0 * k as f64, -2.0 * k as f64] })
                        .enumerate()
                        .filter(|&(idx, _)| idx != 1)
                        .map(|(_, dt)| on_box(t0 + dt))
                        .find(|&c| spot_ok(c, pad, check_text, check_lines, circle_clear))
                })
                .unwrap_or_else(|| on_box(t0));
            let bx = ([centre[0] - 4.0, centre[1] - 4.0], [centre[0] + 4.0, centre[1] + 4.0]);
            self.taken.push(bx);
            self.no_cross.push(bx);
            placed.push((centre, row, target, layer));
        }
        // 2-opt uncrossing: swapping any two crossing balloon leaders strictly shortens their
        // total length (triangle inequality), so this converges to zero crossings.
        let n = placed.len();
        for _ in 0..n * n {
            let mut swapped = false;
            for i in 0..n {
                for j in i + 1..n {
                    if segments_cross(placed[i].0, placed[i].2, placed[j].0, placed[j].2) {
                        let tmp = (placed[i].1, placed[i].2, placed[i].3);
                        (placed[i].1, placed[i].2, placed[i].3) = (placed[j].1, placed[j].2, placed[j].3);
                        (placed[j].1, placed[j].2, placed[j].3) = tmp;
                        swapped = true;
                    }
                }
            }
            if !swapped {
                break;
            }
        }
        let mut bottom_reach = 0.0_f64;
        for (centre, row, target, leader) in placed {
            let from = add(centre, mul(unit(sub(target, centre)), 4.0));
            self.sheet.stroke(Prim::Circle { c: centre, r: 4.0 }, Layer::Dimension);
            self.sheet.text([centre[0], centre[1] + 1.75], 3.5, rows[row].item.to_string(), Anchor::Middle, Layer::Dimension);
            self.sheet.line(from, target, leader);
            self.sheet.dot(target, 0.6, Layer::Dimension);
            self.take_line(from, target);
            self.leaders.push((from, target));
            if centre[1] + 4.0 > v_hi[1] {
                bottom_reach = bottom_reach.max(centre[1] + 4.0 - v_hi[1]);
            }
        }
        bottom_reach
    }
}

/// For each part seen in a view, the seen ray furthest from anything else: where a balloon's
/// leader lands. A two-pass chamfer distance over the view's rays.
fn landings(v: &View) -> Vec<(u16, P, f64)> {
    let (nx, ny, seen) = (v.scan.nx, v.scan.ny, &v.scan.seen);
    let [dx, dy] = v.scan.pitch;
    let diagonal = dx.hypot(dy);
    let mut d = vec![f64::INFINITY; nx * ny];
    let other = |i: usize, j: usize, k: usize| seen[j * nx + i] != seen[k];
    for j in 0..ny {
        for i in 0..nx {
            let k = j * nx + i;
            if seen[k] == NONE {
                d[k] = 0.0;
                continue;
            }
            let edge = i == 0 || j == 0 || i + 1 == nx || j + 1 == ny;
            let mut best: f64 = if edge { dx.min(dy) } else { f64::INFINITY };
            for (di, dj, w) in [(-1i64, 0i64, dx), (0, -1, dy), (-1, -1, diagonal), (1, -1, diagonal)] {
                let (a, b) = (i as i64 + di, j as i64 + dj);
                if a < 0 || b < 0 || a >= nx as i64 {
                    continue;
                }
                let (a, b) = (a as usize, b as usize);
                best = best.min(if other(a, b, k) { w } else { d[b * nx + a] + w });
            }
            d[k] = best;
        }
    }
    for j in (0..ny).rev() {
        for i in (0..nx).rev() {
            let k = j * nx + i;
            if seen[k] == NONE {
                continue;
            }
            for (di, dj, w) in [(1i64, 0i64, dx), (0, 1, dy), (1, 1, diagonal), (-1, 1, diagonal)] {
                let (a, b) = (i as i64 + di, j as i64 + dj);
                if a < 0 || a >= nx as i64 || b >= ny as i64 {
                    continue;
                }
                let (a, b) = (a as usize, b as usize);
                d[k] = d[k].min(if other(a, b, k) { w } else { d[b * nx + a] + w });
            }
        }
    }
    let mut best: Vec<(u16, P, f64)> = Vec::new();
    for j in 0..ny {
        for i in 0..nx {
            let (part, far) = (seen[j * nx + i], d[j * nx + i]);
            if part == NONE {
                continue;
            }
            match best.iter_mut().find(|b| b.0 == part) {
                Some(b) if far > b.2 => *b = (part, v.scan.node(i, j), far),
                Some(_) => {}
                None => best.push((part, v.scan.node(i, j), far)),
            }
        }
    }
    best
}

/// Project just this instance through the housing. Choose a ray through the
/// thickest material span, never the box centre (which can be a bore).
fn projected_material(model: &Model, view: &View, k: usize) -> Option<P> {
    let part = &model.parts[k];
    let (lo, hi, _) = view.cam.window(part.lo, part.hi);
    let tracer = crate::trace::Tracer::of(model, view.cam, (lo, hi), 8.0 * view.h, None, false, Some(&[k as u16]));
    let [w, h] = sub(hi, lo);
    let nx = (w / view.h).ceil().max(5.0) as usize;
    let ny = (h / view.h).ceil().max(5.0) as usize;
    use std::sync::atomic::{AtomicU64, Ordering};
    // Positive span lengths have the same ordering as their bits. A stale
    // maximum only costs extra rays. Ties must still use the row/column order.
    let longest = AtomicU64::new(0);
    (0..ny)
        .into_par_iter()
        .filter_map(|j| {
            let mut best: Option<(f64, usize, usize, P)> = None;
            for i in 0..nx {
                let p = add(lo, [(i as f64 + 0.5) * w / nx as f64, (j as f64 + 0.5) * h / ny as f64]);
                if let Some(thick) = tracer.thickness(k as u16, p, f64::from_bits(longest.load(Ordering::Relaxed)))
                    && best.is_none_or(|(bt, _, _, _)| thick > bt)
                {
                    longest.fetch_max(thick.to_bits(), Ordering::Relaxed);
                    best = Some((thick, j, i, p));
                }
            }
            best
        })
        .reduce_with(|a, b| match a.0.total_cmp(&b.0) {
            std::cmp::Ordering::Greater => a,
            std::cmp::Ordering::Less => b,
            std::cmp::Ordering::Equal => {
                if (a.1, a.2) <= (b.1, b.2) {
                    a
                } else {
                    b
                }
            }
        })
        .map(|(_, _, _, p)| p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sheet::{Item, Sheet};

    #[test]
    fn bom_cells_keep_the_entire_specification_inside_the_column() {
        for (raw, room) in [
            ("ALUMINUM-6061", 50.0),
            ("NEOPRENE WITH FIBERGLASS CORDS", 35.0),
            ("VERY LONG MULTI-CLAUSE COMPOSITE MATERIAL DESCRIPTION THAT CANNOT FIT", 24.0),
            ("STÄHLE-ÄÖÜ-0123456789012345678901234567890123456789", 24.0),
        ] {
            let mut sheet = Sheet::named("a3").unwrap();
            CellText::fit(raw, room, 2.5).print(&mut sheet, 0.0, 0.0, Anchor::Start);
            assert_eq!(sheet.texts().collect::<String>().replace(' ', ""), raw.replace(' ', ""));
            for item in sheet.items {
                let Item::Text { text: line, h, .. } = item else { unreachable!() };
                assert!(h == 2.5 || h == 1.8);
                assert!(text::width(&line, h) <= room, "{line} exceeds {room} mm");
            }
        }
    }
}
