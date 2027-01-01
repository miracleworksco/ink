mod buffers;
mod compile;
mod dispatch;
mod eye_update;
pub(crate) mod ground;
pub mod looks;
pub mod pre;
mod prep;
pub mod shots;
pub mod studio;
#[cfg(test)]
mod tests;

pub use buffers::fits;
pub use compile::{formula_pass, formula_texts, interp_only, interpreted};

use crate::frame;
use crate::shapes::{self, Cross};
use compile::{Formula, LazyPass, Pass, Sheets, SplitSheets, Walk};
pub(crate) use compile::{Parallel, Slot};
pub(crate) use prep::Workers;
use prep::{Prep, Speed};

/// A first allocation or a large jump fits exactly. A small step leaves room for the next ones.
pub(crate) fn grow(held: u64, need: u64) -> u64 {
    if need > held { need.max(held + held / 16) } else { held }
}

pub const PASS_NAMES: [&str; 12] =
    ["eye", "sheets", "lamp", "shade", "eye formula", "lamp formula", "formula march", "formula proof", "formula walk", "formula between", "ao", "seed"];
const AO_PASS: usize = 10;
const F_MARCH: usize = 6;
const F_PROOF: usize = 7;
const F_WALK: usize = 8;
const F_BETWEEN: usize = 9;
pub const FRAME_PASSES: usize = 4;
/// The formula rounds in a moving picture (matches rest `formula_rounds` so belt fly-through
/// views and formula-part shadows never tear or drop mid-motion), at most: `RoundsUsed`.
const MOVING_ROUNDS: u32 = 8;

/// The formula rounds a moving picture drawn in one submission runs, the eye's and the lamp's: the most any of the last
/// `ROUNDS_SEEN` such pictures took, and one to spare. A round with nothing left to do costs the GPU nothing and the processor
/// what any does: it is some thirty dispatches of a printer's, and sixteen of them took an M4 5 ms to write down, for 7 ms of drawing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RoundsUsed {
    most: [u32; 2],
    /// The most taken since `most` was last let down, in so many pictures.
    seen: [u32; 2],
    pictures: u32,
}
const ROUNDS_SEEN: u32 = 30;

impl RoundsUsed {
    pub(crate) const ALL: RoundsUsed = RoundsUsed { most: [MOVING_ROUNDS; 2], seen: [0; 2], pictures: 0 };

    /// The picture that ran these took `used`, one more than it ran where rays were still on their way: whether it was cut short.
    pub(crate) fn short(self, used: [u32; 2]) -> bool {
        (0..2).any(|k| self.most[k] < MOVING_ROUNDS && used[k] > self.most[k])
    }

    pub(crate) fn after(self, used: [u32; 2]) -> RoundsUsed {
        if self.short(used) {
            return RoundsUsed::ALL;
        }
        let spare = |n: u32| (n + 1).min(MOVING_ROUNDS);
        let seen = [0, 1].map(|k| self.seen[k].max(used[k]));
        if self.pictures + 1 >= ROUNDS_SEEN {
            return RoundsUsed { most: seen.map(spare), seen: [0; 2], pictures: 0 };
        }
        RoundsUsed { most: [0, 1].map(|k| self.most[k].max(spare(used[k]))), seen, pictures: self.pictures + 1 }
    }
}
/// A moving picture's eye among a walk's passes (`walk_passes`): its rays in singles (`FAST_F32`).
const MOVING_EYE: usize = 3;

pub const GBUF_BYTES: u64 = size_of::<frame::Seen>() as u64;
pub const VEIL_BYTES: u64 = 32;
pub const IMAGE_BYTES: u64 = 4;
pub const SUM_BYTES: u64 = 16;
pub const LEFT_BYTES: u64 = 4 * 80;

pub const FORMULA_SLOTS: u64 = 65535 * 64;
pub const FORMULA_CARRIED: u64 = 1 << 19;
/// Driver memory grows with each pipeline compiled at once (a 1,155-body robot on an RTX 3080: four took it from 5.6 to 13.2 GB).
pub const PREP_THREADS: usize = 2;

/// Makes the shaders that models of still, fitted bodies are drawn with before there is a model, by making small ones
/// ready to draw. A driver new to them takes most of a second, as long as a small model's whole open. Whoever wants
/// one that is on its way waits for it (`frame::pipelines`).
///
/// A painted one's are a guess, made only where they are `new` to the driver: kept from before they take no time once a
/// model wants them, and those it does not want hold up to 214 MB of an RTX 3080 for as long as the viewer is open.
pub(crate) fn make_ahead(device: &wgpu::Device, queue: &wgpu::Queue, closed: &std::sync::atomic::AtomicBool, new: bool) -> Result<(), String> {
    use crate::ink_open;
    let make = |attrs: &str, wide: bool, sheets: bool| {
        let text = format!("(import \"std\")\n(body ahead (shape (box 1 1 1)) {attrs})");
        let doc = ink_open::ink::load_str(&text, "ahead.ink", std::path::Path::new(".")).map_err(|e| e.message)?;
        let (mut scene, tables, _) = ink_open::open_doc(doc, std::path::Path::new("ahead.ink"), &Default::default())?.scene()?;
        (scene.interp_text.wide, scene.interp_text.paint_wide) = (wide, wide);
        let passes = Passes::new_for(device, queue, &scene, &tables, 64, false, shapes::March::Sampling)?;
        if sheets && !closed.load(std::sync::atomic::Ordering::Relaxed) {
            passes.make_sheets();
        }
        Ok(())
    };
    // What every model wants, then side by side what clear and painted ones do: with a label or two, and a printer's worth.
    make("", false, false)?;
    if closed.load(std::sync::atomic::Ordering::Relaxed) {
        return Ok(());
    }
    let keeping = frame::keeping_here();
    let one = &|attrs: &str, wide| {
        let _within = keeping.enter();
        crate::readback::gpu_errors(device, || make(attrs, wide, true))
    };
    let clear = "(attr transmission (select x 0 0.7))";
    let grained = format!("{clear} (attr grain \"brushed\")");
    std::thread::scope(|s| {
        let each = [("", false), (clear, false), (grained.as_str(), true)].into_iter().take(if new { 3 } else { 1 });
        let each: Vec<_> = each.map(|(attrs, wide)| s.spawn(move || one(attrs, wide))).collect();
        each.into_iter().try_for_each(|t| t.join().unwrap_or_else(|_| Err("a box was not made ready".into())))
    })
}

pub static SHADERS_MADE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub static PIPELINES_MADE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The words of `left` past its counts, for a picture of `pixels`: a word a pixel left for the next
/// round, up from `LEFT_BYTES`, one for each the clear walls' pass leaves to its second where there
/// is one (`split`: sheets.wgsl `left_at`), and one for each tile of 8 x 8 pixels the eye's pass lists for the
/// clear walls', down from the end (eye.wgsl; a picture one pixel wide has a tile every 8 pixels), so
/// that the two never meet.
const fn left_words(pixels: u64, split: bool) -> u64 {
    pixels * (1 + split as u64) + pixels.div_ceil(8)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Set {
    Rows { from: u32, rows: u32 },
    Listed { from: u32, n: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ladder {
    pub first: u32,
    pub more: [u32; 4],
    pub pool: u32,
    pub shares: u32,
}
impl Ladder {
    pub const NONE: Ladder = Ladder { first: u32::MAX, more: [0; 4], pool: 0, shares: 1 };
    pub const TAIL: u64 = 64;
    pub(crate) const AO_RAY: u64 = 64;

    pub fn most(&self, pixels: u64) -> u64 {
        pixels * Self::TAIL + self.pool as u64
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    All,
    Trace,
    Shade,
}

pub(crate) const ROUND_GBUF_READY: u32 = 0x1000_0000;
pub(crate) const ROUND_DEFER_SHADE: u32 = 0x2000_0000;

#[derive(Clone, Copy, Debug, Default)]
pub struct Counts {
    pub left: u32,
    pub beyond: u32,
    pub unsure: [u32; 2],
    pub deferred: u32,
    pub proving: u32,
    pub charged: u64,
    pub shade_deferred: bool,
    /// The formula rounds a moving picture's eye and lamp took, where they were counted (`Passes::counts_rounds`).
    pub rounds: [u32; 2],
    /// Pixels the clear walls' pass left to its second (`SheetsOf::Left`).
    pub sheets_left: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Prepared {
    pub march: shapes::March,
    pub seconds: f64,
    pub switched: bool,
    pub faster: bool,
}

pub struct Passes {
    device: wgpu::Device,
    pub cam: wgpu::Buffer,
    pub light: wgpu::Buffer,
    tables: wgpu::Buffer,
    geo: wgpu::Buffer,
    geo_hi: wgpu::Texture,
    geo_hi_view: wgpu::TextureView,
    geo_hi_bytes: u64,
    moment_pad_lo: [u32; 3],
    moment_pad_hi: [u32; 3],
    lay: wgpu::Buffer,
    layout: frame::Meta,
    inst: wgpu::Buffer,
    eye_update: Option<eye_update::EyeUpdate>,
    /// Eye used to upload the viewer model's instances since the last change of placement.
    model_eye: std::cell::Cell<Option<[f64; 3]>>,
    pub gbuf: wgpu::Buffer,
    pub veil: wgpu::Buffer,
    pub image: wgpu::Buffer,
    pub round: wgpu::Buffer,
    pub todo: wgpu::Buffer,
    pub left: wgpu::Buffer,
    walk: Vec<(Cross, Walk)>,
    sheets: Vec<(Cross, Pass)>,
    sheet_texts: Option<std::sync::Arc<Sheets>>,
    /// Where the walk's clear walls' pass marches the model's formulas and no clear body is drawn
    /// from one: the pass with a clear part's paint alone, or nothing (a 1,155-body robot's: one register
    /// for the interpreter's 248, its clear walls 4.8 ms for 3.5 on an RTX 3080 at 1600x1000).
    /// Drawn while no ghost is drawn from formulas either (`sheet_formulas`).
    lean_sheets: Option<Pass>,
    /// By instance, where `lean_sheets` is: whether its body is drawn from formulas (a fitted
    /// body's refused boxes, a part's windows).
    from_formulas: Vec<bool>,
    /// Where some clear or ghosted body is or may be drawn from formulas, and they are sampled.
    split: Option<SplitSheets>,
    /// Gives a moving picture's clear walls, traced a pixel in each block, to the rest (lit/veil_fill.wgsl): its groups' plan, and it.
    fill: [LazyPass; 4],
    /// The picture begun has them so (`set_coarse`): `round.spare.x`'s bits for it.
    coarse: std::cell::Cell<u32>,
    /// The picture begun runs so many formula rounds at most, and counts them (`set_rounds`).
    rounds: std::cell::Cell<Option<RoundsUsed>>,
    /// Some body is clear; and some instance is shown a ghost.
    clear: bool,
    ghosts: std::cell::Cell<bool>,
    /// The picture begun is drawn without them marched, as that is still being made (`set_view`).
    film: std::cell::Cell<bool>,
    /// Some clear or ghosted instance is in `from_formulas` (`set_irec`).
    sheet_formulas: std::cell::Cell<bool>,
    /// A moving picture's passes (`//M:`): the clear walls (`sheets_tiled`, in singles, fewer
    /// faces a body and kept), where they need no formula, and the lamp, a ray a 2x2 quad, which
    /// walks the solid bodies alone.
    sheets_fast: Option<LazyPass>,
    lamp_fast: LazyPass,
    /// Between the eye's pass and the clear walls' over a set of rows: the tiles to draw.
    plan_sheets: Pass,
    moving: std::cell::Cell<bool>,
    formula: Option<Formula>,
    flay: wgpu::Buffer,
    fmem: wgpu::Buffer,
    fspill: wgpu::Buffer,
    spill_wg: u32,
    fatom: wgpu::Buffer,
    fargs: wgpu::Buffer,
    parity: std::cell::Cell<u32>,
    round_flags: std::cell::Cell<u32>,
    lod_rad: std::cell::Cell<f32>,
    has_formulas: bool,
    changing: Option<String>,
    /// What every pass is compiled for (its `fast_f32` false: a moving picture's own passes add it).
    build: frame::Build,
    march_now: shapes::March,
    wanted: Option<shapes::March>,
    prep: Option<Prep>,
    prep_failed: Option<shapes::March>,
    notes: Vec<String>,
    speed: Option<Speed>,
    workers: Workers,
    first: std::cell::Cell<bool>,
    shade: [Pass; 2],
    studio: Option<studio::StudioEnv>,
    /// In the studio: the floor's ambient shade (ground.rs) and its rays' pass for this scene.
    ground: Option<(ground::GroundShade, Pass)>,
    ao: Vec<Pass>,
    unsure: LazyPass,
    /// The boxes drawn before the eye's pass, and a moving picture's guesses.
    pre: std::cell::RefCell<pre::Pre>,
    interp: bool,
    room: u64,
    peak_pixels: u64,
    checked: bool,
    pub roots: [u32; 2],
    pub robot_bytes: u64,
}

impl Drop for Passes {
    fn drop(&mut self) {
        self.workers.halt();
    }
}
