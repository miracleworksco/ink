//! A whole drawing: the views of a model laid out in first or third angle on a sheet at a standard scale,
//! dimensioned, its holes called out, sectioned and detailed, with a title block, and for an
//! assembly a parts list and balloons.
//!
//! Centre marks (two strokes through a circle's centre, reaching past it by a paper overshoot),
//! centre lines extended past the points they join, leaders that meet what they mark square on
//! and off its ends, and datum triangles follow SolidCraft's `feature-drawing`
//! (`drawing_centre_mark`, `paper_gaps::extend`, `gdt_leader`, `leader`; MIT OR Apache-2.0),
//! rewritten for this sheet (README.md).

use crate::features::{HalfBore, Hole, Pocket, Slot, group_holes, group_pockets_at, group_slots_at, hole_rounds, individual_holes, off_axis_holes_at, tapped};
use crate::geom::*;
use crate::model::{Model, PartKind};
use crate::section::Section;
use crate::sheet::{Anchor, Sheet};
use crate::text::number;
use crate::trace::Camera;
use crate::view::View;
use ink_core::V3;
use layout::layout;
use views::through_widest_hole;

mod bends;
mod callouts;
mod dims;
mod extras;
mod fits;
mod furniture;
mod hole_table;
mod layout;
mod marks;
mod notes;
mod parts;
mod threads;
mod views;

pub(crate) use threads::cut_across;
pub use threads::{Cutout, DrawError, NearestHole, ThreadBore, Uncalled, UnmatchedThread, UnmatchedThreads};

pub use bends::Bend;
pub use extras::Undimensioned;
pub use fits::{Fit, Precision, fitted};
pub use hole_table::HoleTableEntry;
pub use parts::bom;
pub(crate) use parts::bom_structure;

/// Where a section cuts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cut {
    /// Square to x, through the widest hole (the model's middle where it has none).
    Auto,
    None,
    /// Square to x at this x.
    At(f64),
    /// Square to the model's axis `axis` (0 x, 1 y, 2 z), at `at` along it.
    Plane {
        axis: usize,
        at: f64,
    },
}

impl Cut {
    /// The plane square to `axis` (0 x, 1 y, 2 z) at `at` along it.
    pub fn plane(axis: usize, at: f64) -> Cut {
        Cut::Plane { axis, at }
    }

    /// The model's axis the plane is square to: x, but for a plane named square to y or z.
    pub fn resolved_axis(&self) -> usize {
        match self {
            Cut::Plane { axis, .. } => *axis,
            _ => 0,
        }
    }
}

/// Which side of the front view each other view goes (ISO 5456-2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Projection {
    /// Each view on the far side of the front view from where it is seen: from above, below it;
    /// from the right, left of it.
    First,
    /// Each view on the side it is seen from: from above, above; from the right, right.
    #[default]
    Third,
}

impl Projection {
    pub fn name(self) -> &'static str {
        match self {
            Projection::First => "first",
            Projection::Third => "third",
        }
    }
}

/// How a section square to an axis is seen: its camera, looking the way the
/// cutting plane's arrows point, and which two of the model's sizes its picture spans.
fn section_camera(axis: usize, size: V3) -> (Camera, P) {
    match axis {
        0 => (Camera::RIGHT, [size[1], size[2]]),
        1 => (Camera::FRONT, [size[0], size[2]]),
        _ => (Camera::TOP, [size[0], size[1]]),
    }
}

/// A geometric tolerance to letter on a view: a feature control frame with its leader.
#[derive(Clone, Debug)]
pub struct Gdt {
    /// `front`, `top` or `right`.
    pub view: String,
    /// A point of the view, in its millimetres, on or near the edge the frame marks.
    pub at: P,
    /// The characteristic's name: `flatness`, `perpendicularity`, `parallelism`, `position`,
    /// `roundness` (or `circularity`), `coaxiality` (on a cylindrical rim, zone diameter in mm).
    pub characteristic: String,
    pub tolerance: String,
    pub datums: Vec<String>,
}

/// A datum feature to letter on a view: a boxed letter on a filled triangle.
#[derive(Clone, Debug)]
pub struct Datum {
    pub view: String,
    pub at: P,
    pub letter: String,
}

#[derive(Clone, Debug)]
pub struct Revision {
    pub id: String,
    pub date: String,
    pub change: String,
}

#[derive(Clone, Debug)]
pub struct Options {
    /// `a4` .. `a1`, `ansi-b` .. `ansi-d`; A3 for a part and A2 for an assembly where none.
    pub sheet: Option<String>,
    /// Draw hidden edges in the orthographic views; a part's are drawn and an assembly's not,
    /// where none.
    pub hidden: Option<bool>,
    pub projection: Projection,
    pub section: Cut,
    pub detail: bool,
    pub title: Option<String>,
    /// The drawing's scale (0.5 for 1:2); the largest standard one that fits where none.
    pub scale: Option<f64>,
    /// How far apart rays are on paper, mm.
    pub pitch: f64,
    /// The notes the sheet carries after its own.
    pub notes: Vec<String>,
    /// Fits and tolerances lettered after the figures they are for.
    pub fits: Vec<Fit>,
    /// The title block's general tolerance; the least the model states where none.
    pub tolerance: Option<String>,
    pub date: Option<String>,
    /// In issue order. An explicit issue date takes precedence over the last revision's.
    pub revisions: Vec<Revision>,
    pub drawn_by: Option<String>,
    /// Who the drawing belongs to, who approved it, and the number it is known by (ISO 7200): never
    /// guessed, but for the number, which is the model's file's name where none.
    pub owner: Option<String>,
    pub approved_by: Option<String>,
    pub number: Option<String>,
    /// Decimal figures lettered with a comma, as ISO 129-1 has them, not a point.
    pub decimal_comma: bool,
    /// Thread designations for holes at model points (`M3\u{d7}0.5 - 6H`): geometry alone does
    /// not say a hole is tapped.
    pub threads: Vec<(V3, String)>,
    /// Thread designations for the holes at frames' mouths (`bk-*`, `M6\u{d7}1 - 6H`): a
    /// thread modelled as a helix is no circle, and the frame at its mouth names it.
    pub frame_threads: Vec<(String, String)>,
    /// Draw the simplified metric thread envelopes prepared by Model::load_for_drawing.
    pub simplify_threads: bool,
    pub gdt: Vec<Gdt>,
    pub datums: Vec<Datum>,
    /// Opt-in ASME Y14.5 hole coordinate table (`TAG | X | Y | SIZE`) with datum tags (`A1, A2...`)
    /// and marked `(0, 0)` datum origin on the primary hole view.
    pub hole_table: bool,
    /// Multi-sheet numbering `(sheet, total)` printed in the title block (`SHEET k OF N`).
    pub sheet_number: Option<(usize, usize)>,
}

impl Options {
    pub fn issue_date(&self) -> Option<&str> {
        self.date.as_deref().or_else(|| self.revisions.last().map(|r| r.date.as_str()))
    }

    /// Refused before anything is traced: marks that contradict one another or name what is not there.
    pub(crate) fn check(&self) -> Result<(), String> {
        let mut ids = std::collections::HashSet::new();
        for r in &self.revisions {
            if [&r.id, &r.date, &r.change].iter().any(|v| v.trim().is_empty() || crate::text::unlettered(v).is_some()) {
                return Err("--revision needs a printable ID, date and description".into());
            }
            if !ids.insert(r.id.to_uppercase()) {
                return Err(format!("--revision: duplicate revision {}", r.id));
            }
        }
        fits::check(&self.fits)?;
        callouts::marks_stand(&self.gdt, &self.datums)
    }
}

impl Default for Options {
    fn default() -> Options {
        Options {
            sheet: None,
            hidden: None,
            projection: Projection::Third,
            section: Cut::Auto,
            detail: true,
            title: None,
            scale: None,
            pitch: 0.12,
            notes: Vec::new(),
            fits: Vec::new(),
            tolerance: None,
            date: None,
            revisions: Vec::new(),
            drawn_by: None,
            owner: None,
            approved_by: None,
            number: None,
            decimal_comma: false,
            threads: Vec::new(),
            frame_threads: Vec::new(),
            simplify_threads: false,
            gdt: Vec::new(),
            datums: Vec::new(),
            hole_table: false,
            sheet_number: None,
        }
    }
}

/// A view on the sheet.
pub struct Placed {
    pub name: String,
    pub scale: f64,
    /// Where the view's own origin lies on the sheet.
    pub origin: P,
    pub view: View,
}

impl Placed {
    /// A view placed with its picture box's top left corner at sheet point `at`.
    fn new(name: &str, view: View, scale: f64, at: P) -> Placed {
        let origin = [at[0] - scale * view.lo[0], at[1] + scale * view.hi[1]];
        Placed { name: name.into(), scale, origin, view }
    }

    /// A point of the view on the sheet.
    pub fn at(&self, p: P) -> P {
        [self.origin[0] + self.scale * p[0], self.origin[1] - self.scale * p[1]]
    }

    /// The sheet's box of the view's picture box.
    pub fn rect(&self) -> (P, P) {
        let (a, b) = (self.at([self.view.lo[0], self.view.hi[1]]), self.at([self.view.hi[0], self.view.lo[1]]));
        (a, b)
    }
}

#[derive(Clone, Debug)]
pub struct BomRow {
    pub item: usize,
    pub name: String,
    /// Zero for a reference row, which identifies geometry without ordering it.
    pub qty: usize,
    pub material: Option<String>,
    /// Grams.
    pub unit_mass: Option<f64>,
    pub unit_mass_bounds: Option<(f64, f64)>,
    /// The model's parts it counts.
    pub parts: Vec<usize>,
}

impl BomRow {
    pub fn is_reference(&self) -> bool {
        self.qty == 0
    }
}

pub struct SectionInfo {
    /// The model's axis the cutting plane is square to: 0 x, 1 y, 2 z.
    pub axis: usize,
    /// Where along that axis the cutting plane is.
    pub at: f64,
    /// Each part's cut area, mm^2.
    pub area: Vec<f64>,
}

pub struct DetailInfo {
    /// The view it magnifies, its centre and radius there (model mm), and its own scale.
    pub of: String,
    pub centre: P,
    pub radius: f64,
    pub scale: f64,
    /// Parenthesized reference callout, where there is room for one.
    pub reference: Option<String>,
    /// The reference as printed, including any independent bore or thread limits.
    pub shop_reference: Option<String>,
}

pub struct Drawing {
    pub sheet: Sheet,
    pub scale: f64,
    /// `front`, `top`, `right`, `iso`, then `section` and `detail` where drawn.
    pub views: Vec<Placed>,
    /// Hole callouts with the view each is lettered on.
    pub holes: Vec<(String, Hole)>,
    /// ASME Y14.5 hole coordinate table entries when `Options::hole_table` is enabled.
    pub hole_table: Vec<HoleTableEntry>,
    /// Obround/stadium slot callouts with the view each is lettered on.
    pub slots: Vec<(String, Slot)>,
    /// Interior prismatic pocket callouts with the view each is lettered on.
    pub pockets: Vec<(String, Pocket)>,
    /// A split housing's half bores (and the seats between their shoulders), each with the view
    /// that looks along it.
    pub half_bores: Vec<(String, HalfBore)>,
    /// The holes nothing calls out, at a frame or a thread's helix: no circle was traced round
    /// them and no thread is named.
    pub uncalled: Vec<Uncalled>,
    /// The bores a keyway, slot or flats break, drawn but not called out (`Cutout`): told, but
    /// no reason the sheet does not pass.
    pub cutouts: Vec<threads::Cutout>,
    /// The openings at an edge and the bosses it does not size and place whole.
    pub undimensioned: Vec<Undimensioned>,
    /// The threads lettered on a bore modelled at their nominal diameter, each with its hole:
    /// the bore stands for the thread, so the sheet shows no tap drill a thread can be cut in.
    pub nominal_threads: Vec<String>,
    pub bom: Vec<BomRow>,
    pub bends: Vec<Bend>,
    /// The press brake plan for those bends, where they have forming rows.
    pub brake: Option<crate::model::Brake>,
    pub section: Option<SectionInfo>,
    pub detail: Option<DetailInfo>,
    /// The overall sizes dimensioned: width (x), depth (y), height (z).
    pub size: V3,
    /// How much smaller than `size` the model may be along each axis (`Model::loose`): an
    /// overall size loose by more than half its lettering's last place is lettered `MAX`.
    pub size_loose: V3,
    pub title: String,
    pub sheet_number: Option<(usize, usize)>,
}

/// The scales a drawing is made at (ISO 5455).
pub const SCALES: [f64; 13] = [50.0, 20.0, 10.0, 5.0, 2.0, 1.0, 0.5, 0.2, 0.1, 0.05, 0.02, 0.01, 0.005];

pub fn scale_label(s: f64) -> String {
    if s >= 1.0 { format!("{}:1", number(s, 2)) } else { format!("1:{}", number(1.0 / s, 2)) }
}

const TB_W: f64 = 180.0;
const TB_H: f64 = 40.0;
const BOM_ROW: f64 = 5.0;
const GX: f64 = 30.0;
const GY: f64 = 28.0;
/// Letter heights: dimensions and notes, view names, the title.
const H_DIM: f64 = 2.5;
const H_NAME: f64 = 3.5;

fn overlap(a: (P, P), b: (P, P), pad: f64) -> bool {
    a.0[0] < b.1[0] + pad && b.0[0] < a.1[0] + pad && a.0[1] < b.1[1] + pad && b.0[1] < a.1[1] + pad
}

fn mass_text(g: f64, (lo, hi): (f64, f64)) -> String {
    if g >= 1000.0 { format!("{} KG", bounded(g / 1000.0, (lo / 1000.0, hi / 1000.0))) } else { format!("{} G", bounded(g, (lo, hi))) }
}

/// Use the same relative precision for a part and a row of copies.
/// Keep three figures where possible, never beyond the leading place
/// of the error. Give a fourth or fifth only for correspondingly finer bounds.
pub(crate) fn bounded(v: f64, (lo, hi): (f64, f64)) -> String {
    if v <= 0.0 {
        return "0".into();
    }
    let error = (v - lo).max(hi - v);
    let figures = if error > 0.0 { ((v / error).log10().floor() as i32).clamp(3, 5) } else { 5 };
    let place = (v.log10().floor() as i32 + 1 - figures).max(error.log10().floor() as i32);
    if place <= 0 {
        return number(v, (-place) as usize);
    }
    let step = 10f64.powi(place);
    number((v / step).round() * step, 0)
}

/// A note in lines no wider than `room` where its words allow, those after its first set in under it.
fn wrapped(note: &str, h: f64, room: f64) -> Vec<String> {
    let mut lines = Vec::new();
    let mut words = note.split_whitespace();
    // Its number and its first word stay together.
    let mut line = [words.next(), words.next()].into_iter().flatten().collect::<Vec<_>>().join(" ");
    for word in words {
        let longer = format!("{line} {word}");
        if crate::text::width(&longer, h) > room {
            lines.push(std::mem::replace(&mut line, format!("   {word}")));
        } else {
            line = longer;
        }
    }
    lines.push(line);
    lines
}

/// The box round the segment from `a` to `b`, `pad` wider all round.
fn segment_box(a: P, b: P, pad: f64) -> (P, P) {
    ([a[0].min(b[0]) - pad, a[1].min(b[1]) - pad], [a[0].max(b[0]) + pad, a[1].max(b[1]) + pad])
}

/// How far sheet point `p` is inside a box from its nearest edge.
fn edge_dist((lo, hi): (P, P), p: P) -> f64 {
    (p[0] - lo[0]).min(hi[0] - p[0]).min(p[1] - lo[1]).min(hi[1] - p[1])
}

#[derive(Clone)]
struct Composer {
    figure_height: f64,
    sheet: Sheet,
    taken: Vec<(P, P)>,
    /// Text boxes and framed blocks that leader lines must not cut across.
    no_cross: Vec<(P, P)>,
    /// Holes' rims on the sheet (centre, radius): a leader keeps clear of every one but the
    /// hole it marks where it can, so it is never read as pointing at another.
    rims: Vec<(P, f64)>,
    /// Leaders drawn so far, which a new leader keeps from crossing where it can.
    leaders: Vec<(P, P)>,
    /// Dimension and ordinate extension segments, which callout leaders prefer not to cross.
    dim_lines: Vec<(P, P)>,
    /// Arrowed dimension lines, which `Clear::Strict` also keeps leaders from crossing.
    arrow_dim_lines: Vec<(P, P)>,
    frame: (P, P),
    /// `Options::fits`.
    precision: Precision,
    /// `Options::decimal_comma`.
    comma: bool,
    assembly: bool,
}

impl Composer {
    /// A view's name `below` it, clear of anything placed: there, else nearer its edge between its
    /// dimensions, else to a side, else above it. A view stands by where it is (ISO 128-3), so one
    /// with no clear room is left without a name rather than named over something.
    fn name_under(&mut self, v: &Placed, name: &str, below: f64) {
        let (lo, hi) = v.rect();
        let (mid, half) = (0.5 * (lo[0] + hi[0]), 0.5 * (hi[0] - lo[0]));
        let at = |dx: f64, y: f64| [mid + dx, y];
        let under = [0.0, 2.0, -2.0, 4.5].map(|dy| at(0.0, hi[1] + below + dy));
        let across: Vec<f64> = (1..=(half / 2.0).ceil() as usize).flat_map(|k| [2.0 * k as f64, -2.0 * k as f64]).collect();
        let downs = || (3..=(below / 2.0) as usize).rev().map(|k| 2.0 * k as f64);
        let nearer = downs().map(|down| (0.0, down)).chain(downs().flat_map(|down| across.iter().map(move |dx| (*dx, down))));
        let aside = [12.0, -12.0, 22.0, -22.0].into_iter().flat_map(|dx| [0.0, 2.0, -2.0, 4.5].map(|dy| at(dx, hi[1] + below + dy)));
        let above = [3.0, 6.0, 10.0, 15.0].map(|up| at(0.0, lo[1] - up));
        let spots: Vec<P> = under.into_iter().chain(nearer.map(|(dx, down)| at(dx, hi[1] + down))).chain(aside).chain(above).collect();
        // Well clear first, so it never reads as part of what is beside it.
        let clear = |pad: f64| spots.iter().copied().find(|&p| self.fits(Sheet::text_box(p, H_NAME, name, Anchor::Middle), pad));
        if let Some(spot) = clear(3.0).or_else(|| clear(0.8)) {
            self.label(spot, H_NAME, name, Anchor::Middle);
        }
    }

    /// A cut's or a detail's letters immediately above it (ISO 128-3).
    fn name_above(&mut self, v: &Placed, name: &str) {
        let (lo, hi) = v.rect();
        self.label([0.5 * (lo[0] + hi[0]), lo[1] - 3.0], H_NAME, name, Anchor::Middle);
    }

    /// A line of figures as this sheet writes its decimals.
    fn figures(&self, line: &str) -> String {
        if self.comma { crate::text::decimal_commas(line) } else { line.to_string() }
    }
}

impl Drawing {
    /// The drawing of `model`; refused where a thread `opts` names names no hole (`DrawError`).
    /// When `opts.hole_table` is enabled on a part with dense hole patterns and no `--sheet` size
    /// was explicitly forced, automatically promotes the sheet (`a3 -> a2 -> a1`) if the hole
    /// table or its datum tags need more paper room.
    pub fn new(model: &Model, opts: &Options, file: &str) -> Result<Drawing, DrawError> {
        Self::new_with_measure_mode(model, opts, file, false)
    }

    /// As `new`, optionally deferring eager measurement of fabricated assembly parts that are
    /// concurrently measured by their own part sheets in a multi-sheet package.
    pub(crate) fn new_with_measure_mode(model: &Model, opts: &Options, file: &str, defer_fabricated_measure: bool) -> Result<Drawing, DrawError> {
        if opts.hole_table && !model.is_assembly() && opts.sheet.is_none() {
            let mut last_err = None;
            for size in [None, Some("a2"), Some("a1")] {
                let mut try_opts = opts.clone();
                if let Some(s) = size {
                    try_opts.sheet = Some(s.to_string());
                }
                match Self::build(model, &try_opts, file, defer_fabricated_measure) {
                    Ok(d) => return Ok(d),
                    Err(DrawError::Model(msg))
                        if msg.contains("No room for the hole table") || msg.contains("No room for hole table tag") || msg.contains("No room for the bend table") =>
                    {
                        last_err = Some(DrawError::Model(msg));
                    }
                    Err(e) => return Err(e),
                }
            }
            return Err(last_err.unwrap());
        }
        Self::build(model, opts, file, defer_fabricated_measure)
    }

    fn build(model: &Model, opts: &Options, file: &str, defer_fabricated_measure: bool) -> Result<Drawing, DrawError> {
        opts.check().map_err(DrawError::Input)?;
        let assembly = model.is_assembly();
        // The tapped holes named by the frames at their mouths: frames the part has none of are
        // refused before anything is traced.
        let mut taps = threads::named_taps(model, &opts.frame_threads, assembly)?;
        let size = model.size();
        let precision = Precision::new(&opts.fits, model.extent()).map_err(DrawError::Input)?;
        // An overall size as lettered: a bound, where the model's box was not found on the solid.
        let overall = |k: usize| {
            let limit = if precision.near(false, size[k]) { precision.tol } else { 0.005 };
            if model.loose[k] > limit {
                let (upper, _) = ink_kernel::query::round_bound(size[k], model.loose[k], 2);
                format!("{} MAX", number(upper, 2))
            } else {
                fitted(&opts.fits, &precision.size(size[k]))
            }
        };
        let mut sheet = Sheet::named(opts.sheet.as_deref().unwrap_or(if assembly { "a2" } else { "a3" })).ok_or("no such sheet: a4, a3, a2, a1, ansi-b, ansi-c or ansi-d")?;
        let hidden = opts.hidden.unwrap_or(!assembly);
        let display = if opts.simplify_threads { crate::thread_display::Display::new(model) } else { None };
        let default_title = match &model.target {
            Some(t) if t != "root" && !t.eq_ignore_ascii_case(&model.name) => format!("{} - {t}", model.name),
            _ => model.name.clone(),
        };
        let mut title = opts.title.clone().unwrap_or(default_title).to_uppercase();
        if model.reference_only() {
            title.push_str(" (REFERENCE ONLY)");
        }
        if !assembly && model.parts[0].mirror {
            title.push_str(" (MIRROR IMAGE)");
        }

        // Reserve wrapped identities before choosing a scale. Measurements still run alongside tracing.
        let block = |scale| furniture::TitleBlock::new(model, &title, opts, file, sheet.size, scale);
        let list_height = if assembly { parts::PartsList::new(&bom_structure(model), opts.decimal_comma).height() } else { 0.0 };
        let reserved = block(None).height() + list_height;
        let bom_h = reserved - TB_H;
        let frame = sheet.frame();
        if reserved > frame.1[1] - frame.0[1] {
            return Err(format!("the title block and parts list do not fit sheet {}: name a larger sheet", sheet.size).into());
        }
        // The notes' column, beside the title block, and how much of the sheet's foot those known
        // now take: they are set in it before the views are.
        let room = {
            let (lo, hi) = sheet.frame();
            hi[0] - TB_W - lo[0] - 6.0
        };
        let first = [
            format!("1. DIMENSIONS IN MM. {}-ANGLE PROJECTION.", opts.projection.name().to_uppercase()),
            if display.is_some() { "2. SIMPLIFIED THREADS. ISOMETRIC AS MODELLED." } else { "2. TRACED FROM THE EXACT INK MODEL. NO MESH." }.to_string(),
            match (hidden, assembly) {
                (true, _) => "3. TANGENT EDGES SHOWN AS THIN LINES.",
                (false, true) => "3. THIN TANGENT LINES. HIDDEN EDGES NOT SHOWN.",
                (false, false) => "3. HIDDEN EDGES SHOWN ONLY WHERE CALLED OUT.",
            }
            .to_string(),
        ];
        // Lettered 2.5 where the sheet's own notes fit at that, else 1.8.
        let h_note = if first.iter().all(|n| crate::text::width(n, H_DIM) <= room) { H_DIM } else { 1.8 };
        let asked: Vec<String> = opts.notes.iter().flat_map(|n| wrapped(&format!("0. {n}"), h_note, room)).collect();
        if let Some(wide) = asked.iter().find(|n| crate::text::width(n, h_note) > room) {
            return Err(DrawError::Input(format!("--note: '{}' has a word too long for the notes on sheet {}: shorten it, or name a larger sheet", wide.trim(), sheet.size)));
        }
        let widest = asked.iter().map(|n| crate::text::width(n, h_note)).fold(144.0, f64::max).min(room.max(144.0));
        let notes_box =
            [widest + 6.0, (4.0 * (asked.len() + 4 + usize::from(assembly) + usize::from(opts.hole_table) + usize::from(!model.bends.is_empty())) as f64 + 1.0).max(17.0)];
        let notes_box = if asked.is_empty() { [150.0, 17.0] } else { notes_box };
        let iso_cam = Camera::iso();
        let (ia, ib, _) = iso_cam.window(model.lo, model.hi);
        let mut axis = opts.section.resolved_axis();
        if axis > 2 {
            return Err(format!("no axis {axis} for a section: 0 (x), 1 (y) or 2 (z)").into());
        }
        let middle = |k: usize| 0.5 * (model.lo[k] + model.hi[k]);
        // An exploded assembly often has the gap between two parts at mid-X.
        // Prefer a longitudinal cut through both when it fits the chosen sheet.
        if assembly && opts.section == Cut::Auto {
            let hits = |k: usize| model.parts.iter().any(|p| p.lo[k] < middle(k) && middle(k) < p.hi[k]);
            if !hits(0)
                && hits(1)
                && layout(&sheet, opts.projection, size, sub(ib, ia), Some(section_camera(1, size).1), bom_h, notes_box, opts.scale, true).is_some_and(|l| l.section.is_some())
            {
                axis = 1;
            }
        }
        let (mut section_cam, mut section_size) = section_camera(axis, size);
        let sectioned = (opts.section != Cut::None).then_some(section_size);
        let mut lay = layout(&sheet, opts.projection, size, sub(ib, ia), sectioned, bom_h, notes_box, opts.scale, assembly)
            .ok_or_else(|| format!("the views do not fit sheet {}{}: name a larger sheet", sheet.size, opts.scale.map_or(String::new(), |s| format!(" at {}", scale_label(s)))))?;
        let s = lay.s;
        let h = opts.pitch / s;
        // The section's plane, where it is known before the views are: named, or an assembly's
        // (whose holes are not read) through the model's middle. A part's cuts through its widest
        // hole, which its views find.
        let mut plane = match opts.section {
            Cut::At(x) => Some(x),
            Cut::Plane { at, .. } => Some(at),
            Cut::Auto if assembly => Some(middle(axis)),
            _ => None,
        };
        let cut_at = |cam: Camera, ax: usize, x: f64| Section::draw(model, display.as_ref(), cam, ax, x, h, 3.0 / s);
        // An assembly fills a grid of rays and builds a tile tree per part in each
        // view. Release those before starting the next view. Trace the section
        // first so a costly cut can overlap the parts' measurements.
        // A part's hidden edges are traced whether they are drawn or not: its holes are read from them.
        let ortho = |name: &str, cam: Camera, at: P| {
            let view = match &display {
                Some(d) if assembly => d.ortho(cam, hidden, h),
                _ => View::new(model, cam, None, hidden || !assembly, h, None, !assembly),
            };
            Placed::new(name, view, s, at)
        };
        let iso = |s_iso: f64, at: P| Placed::new("iso", View::new(model, iso_cam, None, false, opts.pitch / s_iso, None, false), s_iso, at);
        let t_views = std::time::Instant::now();
        let timing = std::env::var_os("INK_DRAW_TIMING").is_some();
        let front = || ortho("front", Camera::FRONT, lay.front);
        let top = || ortho("top", Camera::TOP, lay.top);
        let right = || ortho("right", Camera::RIGHT, lay.right);
        let initial_iso = || iso(lay.s_iso, lay.iso);
        let section = || plane.filter(|_| lay.section.is_some()).map(|x| cut_at(section_cam, axis, x));
        let measure = || {
            let tm = std::time::Instant::now();
            if assembly && defer_fabricated_measure {
                model.measure_matching(|p| p.kind != PartKind::Fabricated);
            } else {
                model.measure();
            }
            if timing {
                eprintln!("  measure ({} parts, asm={assembly}): {:.2?}", model.parts.len(), tm.elapsed());
            }
        };
        let (((front, top), (right, iso_view)), (mut early, ())) = if assembly {
            let ((early, views), ()) = rayon::join(|| (section(), ((front(), top()), (right(), initial_iso()))), measure);
            (views, (early, ()))
        } else {
            // A single part seen edge on can leave most workers idle.
            rayon::join(|| rayon::join(|| rayon::join(front, top), || rayon::join(right, initial_iso)), || rayon::join(section, measure))
        };
        if timing {
            eprintln!("  views+measure ({title}): {:.2?}", t_views.elapsed());
        }
        let mut views = vec![front, top, right, iso_view];
        if opts.section == Cut::Auto && assembly && early.as_ref().is_some_and(|cut| cut.area.iter().all(|&a| a == 0.)) {
            // Even a part's own box may enclose air. Use the projection we
            // already traced to find a plane that goes through material.
            let scan = &views[if axis == 0 { 0 } else { 2 }].view.scan;
            let mut counts = vec![0usize; scan.nx];
            for row in scan.seen.chunks(scan.nx) {
                for (n, &part) in counts.iter_mut().zip(row) {
                    *n += usize::from(part != crate::edges::NONE);
                }
            }
            if let Some((i, _)) = counts.iter().enumerate().filter(|&(_, &n)| n > 0).max_by_key(|&(i, &n)| (n, std::cmp::Reverse(i.abs_diff(scan.nx / 2)))) {
                let x = scan.node(i, 0)[0];
                plane = Some(x);
                early = Some(cut_at(section_cam, axis, x));
            }
        }
        let rows = bom(model);

        // Holes, slots, and interior pockets: one list per orthographic view, with caller thread
        // designations, tapped holes named by their frames, and off-axis (angled) holes. Read
        // before anything is lettered: a thread that names no hole refuses the drawing, and the
        // notes say what is not called out.
        let ext = model.extent();
        let mut bores = Vec::new();
        let mut called: Vec<(String, Hole)> = Vec::new();
        let mut called_slots: Vec<(String, Slot)> = Vec::new();
        let mut called_pockets: Vec<(String, Pocket)> = Vec::new();
        let mut off_axis_centres: Vec<([f64; 3], [f64; 3], f64)> = Vec::new();
        // Every called hole's axis in model space, for a thread that names none.
        let mut axes: Vec<threads::Axis> = Vec::new();
        // The frames at holes nothing calls out.
        let mut uncalled: Vec<Uncalled> = Vec::new();
        // The bores a keyway, slot or flats break, which nothing calls out either.
        let mut cutouts: Vec<threads::Cutout> = Vec::new();
        // Every thread's helix a view looks along, whose own arcs are no radii.
        let mut thread_helices: Vec<(String, crate::features::Helix)> = Vec::new();
        if !assembly {
            let mut multiple = false;
            let mut by_view = Vec::new();
            if precision.fits.iter().any(|f| !f.diameter) {
                for v in &mut views[..3] {
                    v.view.measure_pockets(&precision, ext);
                }
            }
            for v in &views[..3] {
                // Each thread named at a model point, as this view sees it: where, and how deep.
                let threads: Vec<(P, f64, String)> = opts
                    .threads
                    .iter()
                    .map(|(at, thread)| {
                        let (p, t) = v.view.cam.project(*at);
                        (p, t, thread.to_uppercase())
                    })
                    .collect();
                let rounds = hole_rounds(&v.view.rounds, ext);
                // Threads modelled as helices that no frame marks: named at a point, or told.
                let helices = crate::features::helices(model, &v.view, ext);
                let (named, unnamed) = threads::unframed_helices(model, &v.name, &v.view.cam, ext, &helices, &opts.threads, &mut taps);
                let mut found = individual_holes(&rounds, ext, &threads, &tapped(model, &v.view.cam, ext, &taps), &precision);
                threads::named(&mut found, &named);
                let (slots, pockets) = (group_slots_at(&v.view.slots, &precision), group_pockets_at(&v.view.pockets, &precision));
                uncalled.extend(threads::uncalled(model, &v.name, &v.view.cam, ext, &taps, &found, &slots, &pockets));
                uncalled.extend(threads::unnamed_helices(unnamed, &v.view.cam, ext, &found));
                let broken = threads::broken(&v.name, &v.view, ext, &found, &slots, &pockets, &helices, &uncalled);
                uncalled.extend(broken);
                cutouts.extend(threads::cutouts(&v.name, &v.view, ext, &found, &slots, &pockets, &helices, &uncalled));
                thread_helices.extend(helices.into_iter().map(|helix| (v.name.clone(), helix)));
                for hole in &found {
                    let ends = |p: P| (v.view.cam.point(p, hole.span.0), v.view.cam.point(p, hole.span.1));
                    axes.extend(hole.at.iter().map(|p| ends(*p)).map(|(a, b)| threads::Axis::of(&v.name, hole, a, b)));
                }
                multiple |= crate::features::walls::locate(model, &v.view, &mut found, false);
                by_view.push((v, found, rounds));
                called_slots.extend(slots.into_iter().map(|slot| (v.name.clone(), slot)));
                called_pockets.extend(pockets.into_iter().map(|pocket| (v.name.clone(), pocket)));
            }
            // One datum convention for every view of a folded part, including
            // an exposed web. Ordinary plates need no additional notation.
            for (v, mut found, rounds) in by_view {
                if !multiple {
                    for h in &mut found {
                        h.wall = None;
                    }
                }
                called.extend(group_holes(&found, &rounds, ext).into_iter().map(|hole| (v.name.clone(), hole)));
                bores.push(found);
            }
            let ortho: Vec<(&str, &View)> = views[..3].iter().map(|v| (v.name.as_str(), &v.view)).collect();
            for oh in off_axis_holes_at(model, &ortho, h, &opts.threads, &taps, &precision) {
                axes.extend(oh.axes_3d.iter().map(|(a, b, _)| threads::Axis::of(&oh.view, &oh.hole, *a, *b)));
                off_axis_centres.extend(oh.axes_3d);
                called.push((oh.view, oh.hole));
            }
            threads::angled_uncalled(model, &taps, &axes, ext, &mut uncalled);
        }
        // A split housing's half bores, by the view that looks along each; and of them the seats
        // between two shoulders, hidden from both ends, which only a section along them shows.
        let half_bores: Vec<(String, HalfBore)> =
            if assembly { Vec::new() } else { views[..3].iter().flat_map(|v| v.view.half_bores.iter().map(|h| (v.name.clone(), *h))).collect() };
        let seats: Vec<(String, HalfBore)> = half_bores.iter().filter(|(_, h)| !h.near && !h.far).cloned().collect();
        threads::every_thread_named(&opts.threads, &called, &axes, &uncalled, assembly)?;
        threads::every_tap_called(&taps, &called)?;
        let mouth = |name: &str, p: P, depth: f64| views.iter().find(|v| v.name == name).map_or([p[0], p[1], depth], |v| v.view.cam.point(p, depth));
        threads::every_thread_fits(&mut called, &taps, mouth)?;
        let nominal_threads = threads::nominal_bores(&called, &taps, mouth);

        // When `Cut::Auto` sees that a part's strictly widest bore/gallery runs along X (`right`
        // view), switch to a longitudinal Y-section (`axis = 1`) through that gallery whenever it
        // fits on the sheet at the exact same drawing scale `s`, reusing the already-traced views.
        if !assembly && opts.section == Cut::Auto && lay.section.is_some() {
            let mid3 = [0.5 * (model.lo[0] + model.hi[0]), 0.5 * (model.lo[1] + model.hi[1]), 0.5 * (model.lo[2] + model.hi[2])];
            let (auto_axis, auto_at) = views::auto_section_plane(&called, &seats, mid3);
            if auto_axis == 1 {
                let (cam_y, size_y) = section_camera(1, size);
                if let Some(lay_y) = layout(&sheet, opts.projection, size, sub(ib, ia), Some(size_y), bom_h, notes_box, Some(s), assembly) {
                    let iso_changed = (lay_y.s_iso - lay.s_iso).abs() > 1e-9;
                    axis = 1;
                    section_cam = cam_y;
                    section_size = size_y;
                    plane = Some(auto_at);
                    lay = lay_y;
                    for (v, at) in views[..3].iter_mut().zip([lay.front, lay.top, lay.right]) {
                        v.origin = [at[0] - v.scale * v.view.lo[0], at[1] + v.scale * v.view.hi[1]];
                    }
                    if iso_changed {
                        views[3] = iso(lay.s_iso, lay.iso);
                    } else {
                        let v = &mut views[3];
                        v.origin = [lay.iso[0] - v.scale * v.view.lo[0], lay.iso[1] + v.scale * v.view.hi[1]];
                    }
                }
            }
        }

        // When `--hole-table` is requested on a part, assign ASME Y14.5 tags (`A1, A2, B1...`)
        // to every axial hole on the primary hole view and replace its ordinate/leader clutter
        // with the datum origin `(0, 0)`, clean hole tags, and a `TAG | X | Y | SIZE` table.
        let (hole_table_view, hole_table) = if opts.hole_table && !assembly { hole_table::build_hole_table(&views, &called, &opts.fits) } else { (None, Vec::new()) };
        let is_tabled = |view_name: &str, h: &Hole| hole_table_view.as_deref() == Some(view_name) && h.axis.is_none();
        let non_tabled_holes: Vec<(String, Hole)> = called.iter().filter(|(vn, h)| !is_tabled(vn, h)).cloned().collect();

        // Behind the part, retain only the edges called out. Use the same
        // feature boxes for simplified threads so a leader never points at air.
        let keep_called = |v: &Placed| {
            let tol = 1e-4 * ext;
            let discs = called.iter().filter(|(name, _)| *name == v.name).flat_map(|(_, h)| h.at.iter().map(|p| (*p, [1.0, 0.0], [0.5 * h.max_diameter(); 2])));
            let slots = v.view.slots.iter().map(|sl| (sl.centre(), unit(sub(sl.c2, sl.c1)), [0.5 * dist(sl.c1, sl.c2) + sl.r, sl.r]));
            let pockets = v.view.pockets.iter().map(|pk| (pk.centre, pk.u, [0.5 * pk.length, 0.5 * pk.width]));
            let halves = v.view.half_bores.iter().map(|b| (b.c, [1.0, 0.0], [b.r; 2]));
            let notches = v.view.notches.iter().map(|n| (n.centre(), n.across(), [0.5 * n.width, 0.5 * n.depth()]));
            let boxes: Vec<(P, P, P)> = discs.chain(slots).chain(pockets).chain(halves).chain(notches).collect();
            let within = move |p: P| boxes.iter().position(|(c, u, half)| dot(sub(p, *c), *u).abs() <= half[0] + tol && dot(sub(p, *c), perp(*u)).abs() <= half[1] + tol);
            let pitch = v.view.h;
            move |c: &crate::fit::Curve| c.visible || c.prim.sampled(pitch).into_iter().chain(c.prim.ends().into_iter().flat_map(|(a, b)| [a, b])).all(|p| within(p).is_some())
        };
        if !hidden && !assembly {
            for v in &mut views[..3] {
                v.view.curves.retain(keep_called(v));
            }
        }

        let title_block = block(Some(s));
        sheet.items.clear();
        let mut c = Composer {
            figure_height: H_DIM,
            sheet,
            taken: Vec::new(),
            no_cross: Vec::new(),
            rims: Vec::new(),
            leaders: Vec::new(),
            dim_lines: Vec::new(),
            arrow_dim_lines: Vec::new(),
            frame,
            precision: precision.clone(),
            comma: opts.decimal_comma,
            assembly,
        };
        c.border();
        let title_height = title_block.height();
        let list = assembly.then(|| parts::PartsList::new(&rows, opts.decimal_comma));
        if title_height + list.as_ref().map_or(0.0, parts::PartsList::height) > reserved {
            return Err("measured figures need more room than the title block or parts list allows".into());
        }
        c.title_block(title_block, opts);
        if let Some(list) = list {
            c.parts_list(list, frame.1[1] - title_height);
        }
        // The views' own boxes are taken; their margins are where notes go.
        for v in &views {
            c.taken.push(v.rect());
        }
        if let Some(at) = lay.section {
            c.taken.push((at, [at[0] + section_size[0] * s, at[1] + section_size[1] * s]));
        }
        let mut notes: Vec<String> = std::iter::once("NOTES:".to_string()).chain(first).collect();
        // A hole left off is said so on the sheet itself, which is what a shop reads.
        let fits = |note: String, short: String| if crate::text::width(&note, h_note) > room { short } else { note };
        let n = uncalled.iter().filter(|u| !u.broken).count();
        if n > 0 {
            let note = format!(
                "{}. {n} HOLE{} NOT CALLED OUT: NO CIRCLE WAS TRACED ROUND {} AND NO THREAD IS NAMED.",
                notes.len(),
                if n == 1 { " IS" } else { "S ARE" },
                if n == 1 { "IT" } else { "THEM" }
            );
            notes.push(fits(note, format!("{}. {n} HOLE{} NOT CALLED OUT. NO CIRCLE OR NAMED THREAD.", notes.len(), if n == 1 { "" } else { "S" })));
        }
        let n = uncalled.len() - n;
        if n > 0 {
            let note =
                format!("{}. {n} HOLE{} NOT CALLED OUT: {} INTO ANOTHER HOLE.", notes.len(), if n == 1 { " IS" } else { "S ARE" }, if n == 1 { "IT BREAKS" } else { "THEY BREAK" });
            notes.push(fits(note, format!("{}. {n} HOLE{} BREAKING INTO ANOTHER NOT CALLED OUT.", notes.len(), if n == 1 { "" } else { "S" })));
        }
        let n: usize = views[..3].iter().map(|v| v.view.interrupted.len()).sum();
        if n > 0 {
            notes.push(format!("{}. {n} BORE WALL{} INTERRUPTED BELOW THE RIM.", notes.len(), if n == 1 { " IS" } else { "S ARE" }));
        }
        let steps = cutouts.iter().filter(|c| c.step).count();
        if steps > 0 {
            notes.push(format!("{}. {steps} BORE STEP{} BROKEN BY AN EDGE OR SLOT. NOT IN HOLE CALLOUT.", notes.len(), if steps == 1 { "" } else { "S" }));
        }
        let n = cutouts.len() - steps;
        if n > 0 {
            let note =
                format!("{}. {n} BORE{} BROKEN BY A KEYWAY, SLOT, EDGE OR FLAT {} NOT CALLED OUT.", notes.len(), if n == 1 { "" } else { "S" }, if n == 1 { "IS" } else { "ARE" });
            notes.push(fits(note, format!("{}. {n} NOTCHED OR FLATTED BORE{} NOT CALLED OUT.", notes.len(), if n == 1 { "" } else { "S" })));
        }
        let mut bend_positions = Vec::new();
        let mut bends = Vec::new();
        if !model.bends.is_empty() {
            let top = &views[1];
            let z = 0.5 * (model.lo[2] + model.hi[2]);
            let fit = crate::fit::FitTol { exact: 2e-7 * model.extent(), h };
            for (i, mark) in model.bends.iter().enumerate() {
                let marks: Vec<_> = if let Some((angle, radius)) = mark.forming {
                    let spans = bends::spans(model, mark, z)?;
                    let start = sub(spans[0].0, top.view.lo);
                    let end = sub(spans.last().unwrap().1, top.view.lo);
                    let planned = model.brake.as_ref().and_then(|p| p.steps.iter().position(|s| s.bend == i + 1).map(|n| (n + 1, p.steps[n].to_string())));
                    let (step, tool) = planned.unzip();
                    bends.push(Bend { start, end, angle, radius, step, tool });
                    spans.into_iter().map(|(a, b)| (vec![a, b], vec![Prim::Line { a, b }])).collect()
                } else {
                    let (marks, unresolved) = ink_kernel::query::slice_mark(&mark.line, &mark.region, &model.ctx, 2, z, model.lo, model.hi, h);
                    if !unresolved.is_empty() || marks.is_empty() {
                        return Err("Cannot trace a bend mark. Select the flat pattern in XY and check the mark region and drawing pitch.".into());
                    }
                    marks
                        .into_iter()
                        .map(|m| {
                            let prims = crate::fit::fit_chain(&m.pts, m.closed, &fit);
                            (m.pts, prims)
                        })
                        .collect()
                };
                for (pts, prims) in marks {
                    // Only a whole, straight, axis-aligned mark has one offset from a datum.
                    if let [Prim::Line { a, b }] = prims.as_slice() {
                        let axis = usize::from((a[0] - b[0]).abs() > (a[1] - b[1]).abs());
                        let pos = 0.5 * (a[axis] + b[axis]);
                        if pts.iter().all(|p| (p[axis] - pos).abs() <= fit.exact) {
                            bend_positions.push((axis, pos));
                        }
                    }
                    for prim in prims {
                        c.sheet.stroke(prim.to_sheet(top.scale, top.origin), crate::sheet::Layer::Bend);
                    }
                }
            }
            notes.push(format!("{}. DASHED BEND LINES (BL) FOR FORMING ONLY. DO NOT CUT.", notes.len()));
        }
        if assembly {
            notes.push(format!("{}. DASHED BALLOON LEADERS POINT TO CONCEALED PARTS.", notes.len()));
            if rows.iter().any(BomRow::is_reference) {
                notes.push(format!("{}. REF = REFERENCE ONLY. DO NOT MAKE OR ORDER.", notes.len()));
            }
        }
        if called.iter().any(|(_, h)| h.wall.is_some() && h.axis.is_none()) {
            notes.push(format!("{}. CUT ONLY LISTED SPANS FROM OUTSIDE FACE OF NAMED VIEW.", notes.len()));
        }
        if called.iter().any(|(_, h)| h.axis.is_some() && h.wall.is_some()) {
            notes.push(format!("{}. TILTED CUTS ALONG AXIS FROM FIRST FACE AT RIM ON NAMED SIDE.", notes.len()));
        }
        if called.iter().any(|(_, h)| h.wall.as_deref() == Some(Hole::HOLD)) {
            notes.push(format!("{}. HOLD MARKED CUTS UNTIL WALL LIMITS ARE VERIFIED.", notes.len()));
        }
        if !hole_table.is_empty() || notes::has_leader_coordinates(&non_tabled_holes) {
            notes.push(format!("{}. HOLE COORDINATES FROM LOWER-LEFT DATUM (0, 0) OF EACH VIEW.", notes.len()));
        }
        let numbered = notes.len();
        notes.extend(opts.notes.iter().zip(numbered..).map(|(note, i)| format!("{i}. {note}")));
        let notes: Vec<String> = notes.iter().flat_map(|n| wrapped(n, h_note, room)).collect();
        for (i, line) in notes.iter().rev().enumerate() {
            c.label([frame.0[0] + 3.0, frame.1[1] - 2.2 - 4.0 * i as f64], h_note, line, Anchor::Start);
        }
        // Room over the notes to say what is still not dimensioned at the end.
        let mut extras = if assembly { Vec::new() } else { extras::extras(&views[..3], &called, &precision, ext) };
        let hold = |n: usize| format!("HOLD: {n} FEATURE{} NOT FULLY DIMENSIONED.", if n == 1 { "" } else { "S" });
        let hold_at = [frame.0[0] + 3.0, frame.1[1] - 2.2 - 4.0 * notes.len() as f64];
        if !extras.is_empty() {
            let bx = Sheet::text_box(hold_at, h_note, &hold(extras.len()), Anchor::Start);
            c.taken.push(bx);
            c.no_cross.push(bx);
        }

        // On a part, feature recognition and callouts must still see the
        // helix, never a plain bore inferred from the display cylinder.
        let mut simplified = Vec::new();
        for v in &views {
            if !assembly
                && v.name != "iso"
                && let Some(d) = &display
            {
                let mut rendered = Placed::new(&v.name, d.ortho(v.view.cam, true, h), s, v.rect().0);
                if !hidden {
                    rendered.view.curves.retain(keep_called(v));
                }
                c.draw(&rendered, None);
                simplified.push((rendered.view.curves, rendered.view.tangents));
            } else {
                c.draw(v, None);
            }
        }
        let names = ["FRONT", "TOP", "RIGHT"];
        let iso_name = if lay.s_iso == s { "ISOMETRIC".to_string() } else { format!("ISOMETRIC ({})", scale_label(lay.s_iso)) };
        if !assembly {
            c.name_under(&views[3], &iso_name, 7.0);
        }

        // Overall height and depth from the model's exact box (overall width is placed after
        // hole positions for parts, so bottom-fallback ordinates on the front view never clash).
        let (flo, fhi) = views[0].rect();
        let overall_width = |c: &mut Composer, off: f64| c.dimension([flo[0], fhi[1]], fhi, [0.0, 1.0], off, &overall(0));
        if assembly {
            overall_width(&mut c, 15.0);
        }
        c.dimension(flo, [flo[0], fhi[1]], [-1.0, 0.0], 10.0, &overall(2));
        let (tlo, thi) = views[1].rect();
        c.dimension(tlo, [tlo[0], thi[1]], [-1.0, 0.0], 10.0, &overall(1));

        // The section (when not already traced with the four main views) and Detail B's magnified
        // view are independent once `called` is known: trace them concurrently.
        let detail_plan = if opts.detail && !assembly { views::select_detail(&views, &called, s) } else { None };
        let detail_pre_ok = detail_plan.as_ref().is_some_and(|dp| {
            let side = 2.0 * dp.radius * dp.ds;
            let region = ([frame.0[0] + 8.0, frame.0[1] + 8.0], [frame.1[0] - 8.0, frame.1[1] - 10.0]);
            layout::find_free([side, side + 8.0], &lay.taken, region, 7.0).is_some()
        });
        let section_x = lay.section.map(|_| plane.unwrap_or_else(|| through_widest_hole(&called, &seats, middle(0))));
        let (early_sec, pretraced_detail) = rayon::join(
            || match (section_x, early.take()) {
                (Some(_), Some(cut)) => Some(cut),
                (Some(x), None) => Some(cut_at(section_cam, axis, x)),
                _ => None,
            },
            || {
                if detail_pre_ok && let Some(dp) = &detail_plan {
                    let parent_cam = views[dp.parent_idx].view.cam;
                    Some(View::new(model, parent_cam, None, true, opts.pitch / dp.ds, Some(dp.window), false))
                } else {
                    None
                }
            },
        );
        let mut section = None;
        let mut given = Vec::new();
        let mut longer_row = false;
        if let (Some(at), Some(x), Some(cut)) = (lay.section, section_x, early_sec) {
            let (placed, info) = c.section_view(cut, axis, x, at, s);
            if assembly || axis != 0 {
                c.cutting_plane(&views, axis, x, None);
            }
            section = Some(info);
            views.push(placed);
        }

        // Centre marks where a round is seen along its axis, centre lines where from the side.
        // How far a pitch circle runs below each view's edge: its name goes under it.
        let pitch_below = if assembly { [0.0; 3] } else { c.centre_marks(&views, &non_tabled_holes, &called, &off_axis_centres, section.as_ref(), ext, s) };

        // Overall sizes: height on FRONT left, depth on TOP left. When FRONT has no holes of its
        // own, place overall width below FRONT right away (so bottom GD&T/datums nest around it);
        // when FRONT has holes, defer overall width until after `feature_positions` so bottom-fallback
        // ordinates on FRONT can claim the bottom edge and shift overall width cleanly to TOP.
        let front_has_holes = !assembly
            && (non_tabled_holes.iter().any(|(name, h)| name == "front" && h.axis.is_none())
                || called_slots.iter().any(|(name, _)| name == "front")
                || called_pockets.iter().any(|(name, _)| name == "front")
                || extras.iter().any(|e| e.view == 0 && e.place.is_some()));
        let mut bottom_reach = [0.0_f64; 3];
        if !front_has_holes && !assembly {
            overall_width(&mut c, 15.0);
            bottom_reach[0] = 17.0;
        }

        // An edge mark claims its requested spot first. An axis mark adds two
        // diameter dimensions: fit them around existing hole positions, never
        // in place of those positions. Keep both cutting-plane letters clear.
        let mark = |c: &mut Composer| -> Result<(), DrawError> {
            let kept = (c.taken.len(), c.no_cross.len());
            if let Some(sec) = section.as_ref().filter(|sec| sec.axis == 0) {
                let ends = Composer::front_section_ends(&views[0], sec.at).into_iter().flatten();
                c.taken.extend(ends.clone());
                c.no_cross.extend(ends);
            }
            let ends = c.taken.len() - kept.0;
            c.marks(model, &views, &rows, &called, opts)?;
            c.taken.drain(kept.0..kept.0 + ends);
            c.no_cross.drain(kept.1..kept.1 + ends);
            Ok(())
        };
        let needs_axis = |v: &Placed| opts.gdt.iter().any(|g| g.characteristic == "coaxiality" && g.view == v.name);
        let after_positions = !assembly && views.iter().any(needs_axis);
        if !after_positions {
            mark(&mut c)?;
        }

        if !assembly {
            // Reserve the FRONT top cutting-plane arrow spot while placing FRONT dimensions and
            // silhouette steps so neither ordinates nor step dims intrude into the `A` arrow.
            let front_top_cut = section.as_ref().filter(|sec| sec.axis == 0).map(|sec| {
                let idx = c.taken.len();
                c.taken.extend(Composer::front_section_ends(&views[0], sec.at)[0]);
                idx
            });

            // Positions, overall width and steps, with the places of the extras `put` among them.
            // `taken`: steps in a view's row too.
            type Step = (usize, f64, f64);
            type Taken = (usize, P, Step);
            let lay = |c: &mut Composer, mut bottom_reach: [f64; 3], put: &[&extras::Extra], taken: &[Taken]| -> Result<(Vec<Step>, [f64; 3], bool), DrawError> {
                // Where the holes are: each view's hole centres dimensioned from its left and bottom
                // edges, above it and right of it (falling back to below / left where the default side
                // has no clear room). Holes on a bolt circle are placed by its centre; the callout and
                // pitch circle say the rest.
                let mut hole_coords: [(Vec<f64>, Vec<f64>); 3] = Default::default();
                let mut ordinate_sides = [[false; 4]; 3];
                let mut front_bottom_is_ordinate = false;
                let mut lost = false;
                for vi in 0..3 {
                    let v = &views[vi];
                    let mut centres: Vec<P> = non_tabled_holes
                        .iter()
                        .filter(|(name, h)| *name == v.name && h.axis.is_none())
                        .flat_map(|(_, h)| match (h.bolt_circle, h.grid) {
                            (Some(bc), _) => vec![bc.centre],
                            (_, Some(grid)) => vec![grid.centre],
                            (None, None) => h.at.clone(),
                        })
                        .collect();
                    centres.extend(v.view.slots.iter().map(|sl| sl.centre()));
                    centres.extend(v.view.pockets.iter().filter(|pk| !pk.broken).map(|pk| pk.centre));
                    let bends = if vi == 1 { bend_positions.as_slice() } else { &[] };
                    centres.extend(put.iter().filter(|e| e.view == vi).filter_map(|e| e.place));
                    centres.extend(taken.iter().filter(|t| t.0 == vi).map(|t| t.1));
                    let placed_pos = c.feature_positions(v, &centres, bends, needs_axis(v));
                    lost |= placed_pos.lost;
                    if let Some(max_y) = placed_pos.bottom_max_y {
                        bottom_reach[vi] = bottom_reach[vi].max(max_y - v.rect().1[1]);
                    }
                    if vi == 0 {
                        front_bottom_is_ordinate = placed_pos.bottom_is_ordinate;
                    }
                    ordinate_sides[vi] = placed_pos.ordinate_sides;
                    hole_coords[vi] = (placed_pos.x_coords, placed_pos.y_coords);
                    for e in put.iter().filter(|e| e.view == vi) {
                        hole_coords[vi].0.extend(e.walls(0));
                        hole_coords[vi].1.extend(e.walls(1));
                    }
                }

                if front_has_holes {
                    let width_val = overall(0);
                    let front_off = if front_bottom_is_ordinate || bottom_reach[0] > 0.0 { (bottom_reach[0] + 6.5).max(15.0) } else { 15.0 };
                    let alt_spots = [
                        (1usize, tlo, [thi[0], tlo[1]], [0.0, -1.0], 8.0),
                        (1, tlo, [thi[0], tlo[1]], [0.0, -1.0], 10.0),
                        (1, [tlo[0], thi[1]], thi, [0.0, 1.0], (bottom_reach[1] + 6.5).max(8.0)),
                        (0, flo, [fhi[0], flo[1]], [0.0, -1.0], 8.0),
                    ];
                    let try_alts = |c: &mut Composer, bottom_reach: &mut [f64; 3]| {
                        alt_spots
                            .into_iter()
                            .find_map(|(vi, a, b, dir, off)| {
                                c.try_dimension(a, b, dir, off, &width_val).map(|bx| {
                                    if dir[1] > 0.0 {
                                        bottom_reach[vi] = bottom_reach[vi].max(bx.1[1] - views[vi].rect().1[1]);
                                    }
                                })
                            })
                            .is_some()
                    };
                    // Above the top view where the front's bottom holds ordinates; else try below the
                    // front first (clean stacked baseline dims), shifting to top if an extension line
                    // would cross a short baseline figure.
                    let width_placed = if front_bottom_is_ordinate {
                        try_alts(c, &mut bottom_reach)
                    } else if let Some(bx) = c.try_dimension([flo[0], fhi[1]], fhi, [0.0, 1.0], front_off, &width_val) {
                        bottom_reach[0] = bottom_reach[0].max(bx.1[1] - fhi[1]);
                        true
                    } else {
                        try_alts(c, &mut bottom_reach)
                    };
                    if !width_placed {
                        overall_width(c, front_off);
                        bottom_reach[0] = bottom_reach[0].max(front_off + 2.0);
                    }
                }

                if after_positions {
                    mark(c)?;
                }

                // Steps, shoulders, and cylindrical boss diameters.
                let given = c.dimension_steps(&views[..3], &hole_coords, &ordinate_sides, &mut bottom_reach, ext);
                Ok((given, bottom_reach, lost))
            };
            // First without the extras, then with as many as cost nothing: no room for another position, no
            // smaller figures, and no step's dimension that they do not give themselves. A row that takes
            // a step's side takes the step in. Those the silhouette places are left to it, unless a row of
            // all of them is what fits.
            let shown = dims::step_places(&views[..3], ext);
            let all: Vec<usize> = (0..extras.len()).filter(|&i| extras[i].place.is_some()).collect();
            let hidden: Vec<usize> = all.iter().copied().filter(|&i| !extras[i].stepped(&shown)).collect();
            let mut start = (c.clone(), bottom_reach);
            (given, bottom_reach, _) = lay(&mut c, start.1, &[], &[])?;
            // Give A an extra capital of air when a dimension runs just above
            // it. Keep the compact layout if moving that dimension would cost
            // another one, e.g. a shoulder stacked above a boss diameter.
            if let Some(idx) = front_top_cut {
                let mut letter = c.taken[idx + 1];
                letter.0[1] -= H_NAME + 1.0;
                if c.taken[start.0.taken.len()..].iter().any(|b| overlap(letter, *b, 1.0)) {
                    let mut spaced = start.0.clone();
                    spaced.taken[idx + 1] = letter;
                    if let Ok((steps, reach, false)) = lay(&mut spaced, start.1, &[], &[])
                        && steps == given
                        && spaced.figure_height >= c.figure_height
                        && spaced.sheet.texts().eq(c.sheet.texts())
                    {
                        start.0.taken[idx + 1] = letter;
                        (c, bottom_reach) = (spaced, reach);
                    }
                }
            }
            let fewer = (1..=hidden.len()).rev().map(|n| (hidden[..n].to_vec(), false));
            let mut placed = Vec::new();
            for (put, whole) in [(hidden.clone(), true), (all.clone(), true)].into_iter().chain(fewer) {
                let among: Vec<&extras::Extra> = put.iter().map(|&i| &extras[i]).collect();
                let missed = |steps: &[Step]| -> Vec<Step> {
                    let there = |g: &Step| steps.iter().any(|s| s.0 == g.0 && (s.2 - g.2).abs() <= 0.02) || among.iter().any(|e| e.covers(g.0, g.2));
                    given.iter().filter(|g| !there(g)).copied().collect()
                };
                let mut with = start.0.clone();
                let (mut steps, mut reach, mut lost) = lay(&mut with, start.1, &among, &[])?;
                let taken: Vec<Taken> = missed(&steps)
                    .into_iter()
                    .filter_map(|g| {
                        among.iter().find_map(|e| {
                            let (view, (x, y)) = (&views[e.view].view, dims::view_axes(&views[e.view].name)?);
                            let at = if x == g.0 { [g.2, view.lo[1]] } else { [view.lo[0], g.2] };
                            (x == g.0 || y == g.0).then_some((e.view, at, g))
                        })
                    })
                    .collect();
                if !taken.is_empty() {
                    with = start.0.clone();
                    (steps, reach, lost) = lay(&mut with, start.1, &among, &taken)?;
                    steps.extend(taken.iter().map(|t| t.2));
                }
                if !lost && missed(&steps).is_empty() && with.figure_height >= c.figure_height && (!whole || all.iter().all(|i| put.contains(i) || extras[*i].is_placed(&steps))) {
                    (c, given, bottom_reach, placed) = (with, steps, reach, put);
                    break;
                }
            }
            longer_row = !placed.is_empty();
            for i in all {
                if !placed.contains(&i) {
                    let hidden = hidden.contains(&i);
                    let e = &mut extras[i];
                    if hidden { e.lacks("position", extras::NO_ROOM) } else { e.given(&given) }
                }
            }

            // Cutting-plane line & arrows on FRONT (axis == 0), placed after FRONT dimensions so
            // bottom-fallback ordinates are never blocked and the bottom arrow steps cleanly below.
            if let Some(idx) = front_top_cut {
                c.taken.drain(idx..idx + 2);
            }
            if let Some(sec) = section.as_ref().filter(|sec| sec.axis == 0) {
                c.cutting_plane(&views, 0, sec.at, Some(&mut bottom_reach[0]));
            }

            // View labels, placed cleanly under any bottom dimensions.
            let reach: Vec<f64> = (0..3).map(|i| bottom_reach[i].max(pitch_below[i])).collect();
            let front_below = if reach[0] > 17.5 { reach[0] + 6.5 } else { 25.0 };
            let below = |r: f64| if r > 0.0 { r + 5.5 } else { 7.0 };
            for (i, below) in [front_below, below(reach[1]), below(reach[2])].into_iter().enumerate() {
                c.name_under(&views[i], names[i], below);
            }

            // Clocked bolt circle angular dimensions: placed before hole callouts so leaders route
            // cleanly around the angle figure.
            c.bolt_circle_angles(&views, &non_tabled_holes, ext, s);
        }

        // When a hole table is active, place the datum origin `(0, 0)`, hole table, and bend table
        // BEFORE the optional detail view so primary shop tables always get first pick of free
        // sheet space. Then place Detail B, and finally place the hole tags so tags steer cleanly
        // around both the tables and the Detail B crop circle / letter.
        let tables_start = c.sheet.items.len();
        let mut bend_table_drawn = false;
        if let Some(ht_view_name) = hole_table_view.as_deref()
            && !hole_table.is_empty()
        {
            let ht_v = views.iter().find(|v| v.name == ht_view_name).unwrap();
            c.datum_origin(ht_v);
            c.place_hole_table(ht_view_name, &hole_table)?;
            c.bend_table(&bends, model.brake.as_ref())?;
            bend_table_drawn = true;
        }

        let tables = tables_start..c.sheet.items.len();
        // Let the dimensions claim their margins first. The detail can move
        // elsewhere, but a hole row has only two edges it can use.
        let detail = if opts.detail && !assembly { c.detail(model, &views, detail_plan, pretraced_detail, opts, hidden, s) } else { None };

        if let Some(ht_view_name) = hole_table_view.as_deref()
            && !hole_table.is_empty()
        {
            let ht_v = views.iter().find(|v| v.name == ht_view_name).unwrap();
            let all_view_holes: Vec<(P, f64)> = called
                .iter()
                .filter(|(vn, h)| vn == ht_view_name && h.axis.is_none())
                .flat_map(|(_, h)| {
                    let d = h.mouth_diameter();
                    h.at.iter().map(move |&p| (p, d))
                })
                .collect();
            c.place_hole_tags(ht_v, &hole_table, &all_view_holes, s)?;
        }

        // Hole, slot and pocket callouts (excluding holes already tabulated in the hole table), and the
        // section's own dimensions: first where a longer row of positions moves the callouts, which
        // have more places to go.
        let section_dims = |c: &mut Composer| {
            if let Some(sec) = views.iter().find(|v| v.name == "section" && !assembly) {
                c.dimension_section_depths(sec, &views[..3], &bores, ext);
                c.dimension_half_bore_seats(sec, &views[..3], ext);
                c.dimension_section_walls(model, sec, &views[..3], &bores, &given, ext);
                c.section_bore_references(sec, &views[..3], &bores, ext);
            }
        };
        let callouts = |c: &mut Composer| c.feature_callouts(&views, &non_tabled_holes, &called, &called_slots, &called_pockets, s);
        let mut first = c.clone();
        if longer_row && {
            section_dims(&mut first);
            callouts(&mut first).is_ok()
        } {
            c = first;
        } else {
            callouts(&mut c)?;
            section_dims(&mut c);
        }

        if !assembly {
            // Radii/fillets, chamfers, and general angles on part views, placed after hole/slot/pocket
            // callouts so primary features keep their nearest spots and nothing overlaps.
            c.dimension_radii_and_chamfers(model, &views[..3], &called, &taps, &uncalled, &thread_helices, ext);
        } else {
            // Balloons: each row of the parts list points at its part where it is best seen,
            // then every assembly view label sits cleanly below its dimensions and bottom balloons.
            let balloon_below = c.place_balloons(model, &views, &rows)?;
            let label_below = |vi: usize, min_off: f64| {
                let b = balloon_below.get(vi).copied().unwrap_or(0.0);
                if b > 0.0 { min_off.max(b + 5.5) } else { min_off }
            };
            c.name_under(&views[0], names[0], label_below(0, 25.0));
            c.name_under(&views[1], names[1], label_below(1, 7.0));
            c.name_under(&views[2], names[2], label_below(2, 7.0));
            c.name_under(&views[3], &iso_name, label_below(3, 7.0));
        }

        if !bend_table_drawn {
            c.bend_table(&bends, model.brake.as_ref())?;
        }
        let detail = detail.map(|(placed, mut info, hole)| {
            info.shop_reference = c.detail_reference(&placed, &info, hole);
            info.reference = info.shop_reference.as_ref().map(|_| format!("({})", hole.spec().join(") / (")));
            views.push(placed);
            info
        });
        c.extra_callouts(&views, &mut extras);
        let undimensioned = extras::undimensioned(&views, extras);
        if !undimensioned.is_empty() {
            c.sheet.text(hold_at, h_note, hold(undimensioned.iter().map(|u| u.count).sum()), Anchor::Start, crate::sheet::Layer::Text);
        }
        // Only a dimension or a table cell can carry a fit. A title or note
        // quoting a missing assignment is no evidence it reached the drawing.
        if !opts.fits.is_empty() {
            let lettered = c.sheet.items.iter().enumerate().filter_map(|(i, item)| match item {
                crate::sheet::Item::Text { text, layer: crate::sheet::Layer::Dimension, .. } => Some(text.clone()),
                crate::sheet::Item::Text { text, .. } if tables.contains(&i) => Some(if opts.decimal_comma { crate::text::decimal_points(text) } else { text.clone() }),
                _ => None,
            });
            if let Some(error) = precision.unresolved.get() {
                return Err(DrawError::Input(error.clone()));
            }
            fits::all_lettered(&precision, lettered).map_err(DrawError::Input)?;
        }
        c.centring_marks();
        // Lay out at full size. If a dense ordinate run or bend schedule needed
        // the smaller standard size, use it for every dimension (ISO 129-1 §4.1.7).
        // Keep the centreline on the leader and stay inside the reserved box.
        for (i, item) in c.sheet.items.iter_mut().enumerate() {
            if let crate::sheet::Item::Text { text, layer, at, h, angle, .. } = item
                && (*layer == crate::sheet::Layer::Dimension || tables.contains(&i))
            {
                if opts.decimal_comma && *layer == crate::sheet::Layer::Dimension {
                    *text = crate::text::decimal_commas(text);
                }
                if *h == H_DIM && c.figure_height < H_DIM {
                    at[usize::from(*angle == 0.0)] -= 0.5 * (H_DIM - c.figure_height);
                    *h = c.figure_height;
                }
            }
        }
        // Recognition is complete. Return the strokes that reached the sheet.
        for (v, (curves, tangents)) in views.iter_mut().zip(simplified) {
            (v.view.curves, v.view.tangents) = (curves, tangents);
        }
        Ok(Drawing {
            sheet: c.sheet,
            scale: s,
            views,
            holes: called,
            hole_table,
            slots: called_slots,
            pockets: called_pockets,
            half_bores,
            uncalled,
            cutouts,
            undimensioned,
            nominal_threads,
            bom: rows,
            bends,
            brake: model.brake.clone(),
            section,
            detail,
            size,
            size_loose: model.loose,
            title,
            sheet_number: opts.sheet_number,
        })
    }

    pub fn view(&self, name: &str) -> Option<&Placed> {
        self.views.iter().find(|v| v.name == name)
    }

    pub fn to_svg(&self) -> String {
        self.sheet.to_svg(&self.title)
    }

    pub fn to_dxf(&self) -> Result<String, String> {
        self.sheet.to_dxf(self.scale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_are_lettered_as_ratios() {
        assert_eq!(scale_label(1.0), "1:1");
        assert_eq!(scale_label(2.0), "2:1");
        assert_eq!(scale_label(0.5), "1:2");
        assert_eq!(scale_label(0.2), "1:5");
    }

    #[test]
    fn estimates_print_only_supported_digits_without_a_shop_tolerance() {
        assert_eq!(bounded(922011.0, (916278.0, 928690.0)), "922000");
        assert_eq!(mass_text(643.7, (643.2, 644.3)), "644 G");
        assert_eq!(mass_text(3008.0, (2994.0, 3023.0)), "3.01 KG");
        assert_eq!(mass_text(5.1234, (5.1234, 5.1234)), "5.1234 G");
        assert_eq!(mass_text(0.25525, (0.2551, 0.2554)), "0.255 G");
        assert_eq!(mass_text(1.021, (1.0204, 1.0216)), "1.02 G");
        assert_eq!(bounded(123456.0, (123455.9, 123456.1)), "123460");
    }

    #[test]
    fn a_first_angle_layout_puts_each_view_across_the_front_from_where_it_is_seen() {
        let sheet = Sheet::named("a3").unwrap();
        // Beside the right view, and stacked under it where the row is too long.
        for (size, sec) in [([90.0, 60.0, 30.0], [60.0, 30.0]), ([170.0, 60.0, 30.0], [60.0, 30.0])] {
            let lay = layout(&sheet, Projection::First, size, [90.0, 60.0], Some(sec), 0.0, [150.0, 17.0], Some(1.0), false).unwrap();
            // Seen from above, below the front view on its x; seen from the right, left of it on its y.
            assert_eq!((lay.top[0], lay.right[1]), (lay.front[0], lay.front[1]));
            assert!(lay.top[1] > lay.front[1] + size[2] && lay.right[0] + size[1] < lay.front[0]);
            // The section's row or column runs on from the right view's.
            let at = lay.section.unwrap();
            assert!(at[0] + sec[0] < lay.right[0] || (at[0] == lay.right[0] && at[1] > lay.right[1] + size[2]), "{at:?}");
            for (i, a) in lay.taken.iter().enumerate() {
                assert!(a.0[0] >= 0.0 && a.0[1] >= 0.0 && a.1[0] <= sheet.w && a.1[1] <= sheet.h, "{a:?}");
                assert!(lay.taken[i + 1..].iter().all(|b| !overlap(*a, *b, 0.0)), "{size:?} {a:?}");
            }
        }
    }

    /// The filing margin is no reason for a smaller scale.
    #[test]
    fn a_part_that_just_fits_keeps_its_scale() {
        let sheet = Sheet::named("a3").unwrap();
        for (size, s) in [([140.0, 90.0, 70.0], 1.0), ([70.0, 45.0, 35.0], 2.0)] {
            let (a, b, _) = Camera::iso().window([0.0; 3], size);
            let lay = layout(&sheet, Projection::Third, size, sub(b, a), Some([size[1], size[2]]), 0.0, [150.0, 17.0], None, false).unwrap();
            assert_eq!(lay.s, s, "{size:?}");
        }
    }

    #[test]
    fn the_layout_is_third_angle_and_nothing_overlaps() {
        let sheet = Sheet::named("a3").unwrap();
        let lay = layout(&sheet, Projection::Third, [90.0, 60.0, 30.0], [122.0, 90.0], Some([60.0, 30.0]), 0.0, [150.0, 17.0], None, false).unwrap();
        assert_eq!(lay.s, 1.0);
        // Top above front on the same x; right beside front on the same y; the section beyond.
        assert_eq!(lay.top[0], lay.front[0]);
        assert!(lay.top[1] + 60.0 < lay.front[1]);
        assert_eq!(lay.right[1], lay.front[1]);
        assert!(lay.right[0] > lay.front[0] + 90.0);
        assert!(lay.section.unwrap()[0] > lay.right[0] + 60.0);
        for (i, a) in lay.taken.iter().enumerate() {
            assert!(a.0[0] >= 0.0 && a.1[0] <= sheet.w && a.1[1] <= sheet.h, "{a:?}");
            for b in &lay.taken[i + 1..] {
                assert!(!overlap(*a, *b, 0.0), "{a:?} over {b:?}");
            }
        }
        // A part too big for the sheet at 1:1 is drawn smaller; one too big at any scale is refused.
        assert_eq!(layout(&sheet, Projection::Third, [400.0, 300.0, 200.0], [500.0, 400.0], Some([300.0, 200.0]), 0.0, [150.0, 17.0], None, false).unwrap().s, 0.2);
        assert!(layout(&sheet, Projection::Third, [400.0, 300.0, 200.0], [500.0, 400.0], Some([300.0, 200.0]), 0.0, [150.0, 17.0], Some(1.0), false).is_none());
        // A section square to z spans the model's width and depth: wider than one square to x.
        let lay = layout(&sheet, Projection::Third, [90.0, 60.0, 30.0], [122.0, 90.0], Some([90.0, 60.0]), 0.0, [150.0, 17.0], None, false).unwrap();
        let sec = lay.section.unwrap();
        for (i, a) in lay.taken.iter().enumerate() {
            for b in &lay.taken[i + 1..] {
                assert!(!overlap(*a, *b, 0.0), "{a:?} over {b:?}");
            }
        }
        assert!(lay.taken.iter().any(|t| t.0[0] <= sec[0] && t.1[0] >= sec[0] + 90.0 && t.0[1] <= sec[1] && t.1[1] >= sec[1] + 60.0), "the section's box is taken whole");
    }
}
