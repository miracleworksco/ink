//! The viewer: a model, the eye on it, and the frames drawn of it, paced to the time they cost.

use crate::lit::{Parallel, Slot};
use crate::overlay::SimOverlay;
use crate::viewer::arrows::{Arrow, Arrows};
use crate::viewer::draw::{Clock, Gpu, Model, PendingBand, PictureDraw, WORK};
use crate::viewer::nav::{Hold, Lens, Nav, Pose, dot};
use crate::viewer::readout::Readout;
use crate::viewer::shade::{Axes, Keep, Shade};
use crate::viewer::sim_overlay::SimOverlayPass;
use std::sync::Arc;
use std::time::Instant;

mod flight;
mod input;
mod pace;
mod render;
pub use input::{Button, Input, Picked, button};
use pace::{Ceiling, MOVING_MS, REST_S, SAMPLES, STILL_MS};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Look {
    Plain,
    Draft,
    #[default]
    Real,
}

impl Look {
    pub fn name(self) -> &'static str {
        match self {
            Look::Plain => "plain",
            Look::Draft => "draft",
            Look::Real => "real",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moving {
    Draft,
    Always,
    Real,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Frame {
    pub gpu_ms: Option<f64>,
    pub wall_ms: f64,
    pub look_ms: Option<f64>,
    pub all_ms: f64,
    pub w: u32,
    pub h: u32,
    /// Of the window's pixels each way, as its cost had it. (Its solid parts' may be more, `w`, and its ghosts' less: `film`.)
    pub share: f64,
    /// How much coarser its ghosts were traced than `w` and `h`, a logarithm.
    pub film: u32,
    pub look: Look,
    pub moving: bool,
    pub sample: u32,
    pub passes: [f64; PASSES.len()],
    pub moment: Option<(usize, f64)>,
    pub submissions: u32,
    pub longest_ms: f64,
    pub rounds: u32,
    pub unfinished: u32,
    pub unsure: [u32; 2],
    pub deferred: u32,
    pub march: Option<crate::shapes::March>,
    pub proving: u32,
    pub clock_s: f64,
    pub prep: Option<(u32, u32)>,
}
/// (The floor is its own submission, before the picture's, and not in the picture's time.)
/// `PASSES`' clear walls and ghosts.
const SHEETS: usize = 2;
pub const PASSES: [&str; 8] = ["eye", "formulas", "sheets", "lamp", "ao", "shade", "show", "floor"];
impl Frame {
    pub fn ms(&self) -> f64 {
        self.gpu_ms.unwrap_or(self.wall_ms)
    }

    fn add_passes<'a>(&mut self, each: impl IntoIterator<Item = &'a (&'static str, f64)>) {
        for (name, ms) in each {
            // (The moving-frame guesses made for the eye's pass: lit/pre.rs, counted as its.)
            let name = match *name {
                "seed" => "eye",
                n if n.contains("formula") => "formulas",
                n => n,
            };
            if let Some(k) = PASSES.iter().position(|p| *p == name) {
                self.passes[k] += ms;
            }
        }
    }
}

type Show = (Axes, f64, (f64, f64), Option<f32>, Keep);

struct PendingFrame {
    read: crate::readback::Pending,
    frame: Frame,
    start: Instant,
    sized_by: Option<f64>,
    deferred: bool,
    missed: bool,
    owner: Owner,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Owner {
    Live,
    Snapshot,
    Dropped,
}

struct Picture {
    frame: Frame,
    show: Show,
    drawn: Drawn,
    began: Instant,
    again: bool,
    progressive: bool,
}

struct RestingFrame {
    picture: Picture,
    draw: PictureDraw,
    pending: Option<PendingBand>,
}

impl RestingFrame {
    fn finish_band(&mut self, gpu: &Gpu, clock: &mut Clock, model: &Model, wait: bool) -> Result<(), String> {
        let Some(band) = &self.pending else { return Ok(()) };
        let ready = if wait { Some(band.read.wait(&gpu.device)) } else { band.read.poll(&gpu.device) };
        if let Some(ready) = ready {
            let (bytes, at) = ready?;
            model.finish_band(gpu, clock, &mut self.draw, self.pending.take().unwrap(), &bytes, at)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Drawn {
    pose: Pose,
    lens: Lens,
    w: u32,
    h: u32,
    share: f64,
    look: Look,
    moving: bool,
}

/// Where each placed body was (draw.rs `Model::placements`).
type Placed = Vec<[f32; 12]>;

pub struct Viewer {
    pub gpu: Arc<Gpu>,
    pub(crate) model: Option<Model>,
    pub name: String,
    pub loading: bool,
    shaders_before: u32,
    pub lit: bool,
    pub moving_look: Moving,
    pub moving_ms: f64,
    step: f64,
    rest: f64,
    rested: Option<Pose>,
    shade: Shade,
    arrows: Arrows,
    explicit_arrows: Vec<Arrow>,
    sim_overlays: SimOverlayPass,
    readout: Readout,
    clock: Clock,
    pending_frame: Option<PendingFrame>,
    resting_frame: Option<RestingFrame>,
    cancelled_band: Option<crate::readback::Pending>,
    completed_live: Option<Result<Frame, String>>,
    snapshot_drawn: Option<Result<Frame, String>>,
    snapshot_nowait: bool,
    pub(crate) in_snapshot: bool,
    pub(crate) snapshot_accumulating: bool,
    pub(crate) warnings: Vec<String>,
    pub nav: Option<Nav>,
    pub size: (u32, u32),
    pub scale: f64,
    dpi: f64,
    drawn: Option<Drawn>,
    full_ms: Option<f64>,
    per_look: Option<f64>,
    moving_was: Option<(f64, f64, f64)>,
    moving_missed: bool,
    /// What a moving picture takes before the GPU has it, ms: placing a thousand bodies, mostly.
    cpu_ms: f64,
    /// And what the floor's map takes the GPU before them, where parts move.
    floor_ms: f64,
    ceiling: Ceiling,
    leapt: bool,
    /// Moving pictures' ghosts are traced coarser than their solid parts, as they are most of the cost; and the next one's are not, once.
    filling: bool,
    unfilled: bool,
    sought: bool,
    /// Ticks' time since a moment was last asked for, while a slider may be dragging it.
    asked: Option<f64>,
    /// Moments are asked for one after another: what is seen moves, as in play.
    sliding: bool,
    look_was: Option<f64>,
    since_look: u32,
    sized_by: Option<f64>,
    dirty: bool,
    zoom_from: (f64, f64),
    pub last: Option<Frame>,
    said_ms: Option<(f64, Instant)>,
    pub picked: Option<Picked>,
    click_from: Option<(f64, f64)>,
    pick_readout: Readout,
    /// The window picture kept: its eye, lens and look, and where the bodies were (a model whose parts move).
    kept: Option<(Pose, Lens, Look, Option<Placed>)>,
    coarse: u32,
    samples: u32,
    pub samples_most: u32,
    rest_samples: u32,
    pub ao: bool,
    pub studio: crate::lit::studio::StudioPreset,
    pub moving_share_most: f64,
    pub playing: bool,
    pub time: f64,
    pub work: u64,
    pub still_ms: f64,
    born: Instant,
    show_was: Option<(Axes, f64, Option<f32>)>,
    said_prep: Option<(u32, u32)>,
    reshow: bool,
    pub stale: Option<String>,
    /// It is not the model itself yet, and why: said beside its name.
    pub provisional: Option<&'static str>,
    /// It has strands, whose shape is an estimate: and whether that is of a pose before this one.
    pub(crate) estimated: Option<bool>,
    pub overlay: bool,
    said_gpu_loss: bool,
    pub slice: Option<([f64; 3], [f64; 3])>,
}

impl Viewer {
    pub fn new(gpu: Arc<Gpu>, format: wgpu::TextureFormat, size: (u32, u32), scale: f64) -> Viewer {
        let (device, queue) = (&gpu.device, &gpu.queue);
        let (shade, readout, pick_readout, arrows, sim_overlays, clock) = (Slot::new(), Slot::new(), Slot::new(), Slot::new(), Slot::new(), Slot::new());
        let mut passes = Parallel::new();
        passes.push(|| shade.set(Shade::new(device, format)));
        passes.push(|| arrows.set(Arrows::new(device, queue, format)));
        passes.push(|| sim_overlays.set(SimOverlayPass::new(device, queue, format)));
        passes.push(|| readout.set(Readout::new(device, format, 0)));
        passes.push(|| pick_readout.set(Readout::new(device, format, 1)));
        passes.push(|| clock.set(Clock::new(&gpu)));
        // A host's device may be lost: refuse here rather than take wgpu's panic.
        if let Err(e) = passes.run(device) {
            gpu.check_loss_after_failure();
            assert!(gpu.loss().is_some(), "making the viewer's passes: {e}");
        }
        let (shade, readout, pick_readout, arrows, sim_overlays, clock) = (shade.take(), readout.take(), pick_readout.take(), arrows.take(), sim_overlays.take(), clock.take());
        Viewer {
            gpu,
            model: None,
            name: String::new(),
            loading: true,
            shaders_before: 0,
            lit: true,
            moving_look: Moving::Real,
            moving_ms: MOVING_MS,
            step: 1.0,
            rest: 0.0,
            rested: None,
            shade,
            arrows,
            explicit_arrows: Vec::new(),
            sim_overlays,
            readout,
            clock,
            pending_frame: None,
            resting_frame: None,
            cancelled_band: None,
            completed_live: None,
            snapshot_drawn: None,
            snapshot_nowait: false,
            in_snapshot: false,
            snapshot_accumulating: false,
            warnings: Vec::new(),
            nav: None,
            size,
            scale,
            dpi: 1.0,
            drawn: None,
            full_ms: None,
            per_look: None,
            moving_was: None,
            moving_missed: false,
            cpu_ms: 0.0,
            floor_ms: 0.0,
            ceiling: None,
            leapt: true,
            filling: false,
            unfilled: false,
            sought: false,
            asked: None,
            sliding: false,
            look_was: None,
            since_look: 0,
            sized_by: None,
            dirty: true,
            zoom_from: (0.0, 0.0),
            last: None,
            said_ms: None,
            picked: None,
            click_from: None,
            pick_readout,
            kept: None,
            coarse: 0,
            samples: 0,
            samples_most: SAMPLES,
            rest_samples: SAMPLES,
            ao: true,
            studio: crate::lit::studio::StudioPreset::Lightbox,
            moving_share_most: 1.0,
            playing: false,
            time: 0.0,
            work: WORK,
            still_ms: STILL_MS,
            born: Instant::now(),
            show_was: None,
            said_prep: None,
            reshow: false,
            stale: None,
            provisional: None,
            estimated: None,
            overlay: true,
            said_gpu_loss: false,
            slice: None,
        }
    }

    pub fn full(&self) -> (u32, u32) {
        let f = |n: u32| ((n as f64 * self.scale).round() as u32).max(1);
        (f(self.size.0), f(self.size.1))
    }

    pub(crate) fn window_bytes(&self) -> u64 {
        self.shade.history_bytes() + self.arrows.bytes() + self.sim_overlays.bytes()
    }

    pub fn loaded(&mut self, mut model: Model) {
        self.cancel_resting();
        self.sought = false;
        self.stop_sliding();
        model.set_slice(self.slice);
        let (lo, hi) = model.bounds();
        let mut nav = Nav::new(lo.map(f64::from), hi.map(f64::from), self.size.0 as f64, self.size.1 as f64);
        nav.dpi = self.dpi;
        self.nav = Some(nav);
        self.time = model.span().map_or(0.0, |s| s.0);
        model.set_studio(&self.gpu, self.studio);
        self.model = Some(model);
        self.drawn = None;
        self.loading = false;
        self.stale = None;
        self.show_was = None;
        self.reshow = false;
        self.said_ms = None;
        (self.dirty, self.leapt) = (true, true);
    }

    pub fn reloaded(&mut self, mut model: Model) {
        self.cancel_resting();
        self.sought = false;
        self.stop_sliding();
        model.set_slice(self.slice);
        let (lo, hi) = model.bounds();
        match &mut self.nav {
            Some(nav) => nav.bounds(lo.map(f64::from), hi.map(f64::from)),
            None => return self.loaded(model),
        }
        if let Some(was) = &self.model {
            model.lamp_yaw = was.lamp_yaw;
        }
        let span = model.span();
        self.time = span.map_or(0.0, |(t0, t1, _)| self.time.clamp(t0, t1));
        self.playing &= span.is_some();
        self.kept = None;
        self.unbind_passes();
        model.set_studio(&self.gpu, self.studio);
        self.model = Some(model);
        self.show_was = None;
        (self.drawn, self.full_ms, self.per_look, self.rested, self.ceiling) = (None, None, None, None, None);
        self.step = 1.0;
        self.stale = None;
        (self.picked, self.click_from) = (None, None);
        self.reshow = false;
        self.said_ms = None;
        (self.dirty, self.leapt) = (true, true);
    }

    pub fn refined(&mut self, model: Model) {
        let picked = (self.picked.take(), self.click_from.take());
        self.reloaded(model);
        (self.picked, self.click_from) = picked;
    }

    /// Where there is no model to look at meanwhile, that is said, and not what was wrong with the last one.
    pub(crate) fn reading_again(&mut self) {
        if self.model.is_none() {
            (self.loading, self.dirty) = (true, true);
        }
    }

    pub fn reload_failed(&mut self, why: String) {
        self.stale = Some(why);
        self.reshow = true;
        self.dirty |= self.show_was.is_none();
    }

    pub fn march(&self) -> Option<crate::shapes::March> {
        let m = self.model.as_ref()?;
        m.passes.wanted().or(m.passes.march())
    }

    pub fn unload(&mut self, name: &str) {
        self.cancel_resting();
        self.sought = false;
        self.stop_sliding();
        self.model = None;
        self.show_was = None;
        self.kept = None;
        self.unbind_passes();
        (self.nav, self.drawn, self.full_ms, self.per_look, self.rested, self.last, self.ceiling) = (None, None, None, None, None, None, None);
        self.step = 1.0;
        if let Err(why) = self.finish_pending(true).and_then(|_| self.gpu.try_wait()) {
            self.clock.finish_read(&self.gpu, &[], 0.0);
            self.warnings.push(format!("unloading the model failed to wait for the GPU: {why}"));
        }
        self.name = name.to_string();
        self.stale = None;
        (self.picked, self.click_from) = (None, None);
        self.loading = true;
        self.shaders_before = crate::lit::SHADERS_MADE.load(std::sync::atomic::Ordering::Relaxed);
        self.said_ms = None;
        (self.dirty, self.leapt) = (true, true);
    }

    pub(crate) fn take_warnings(&mut self) -> Vec<String> {
        if !self.said_gpu_loss
            && let Some(why) = self.gpu.loss()
        {
            self.warnings.push(why.to_owned());
            self.said_gpu_loss = true;
        }
        if let Some(m) = self.model.as_mut() {
            self.warnings.extend(m.passes.take_notes());
        }
        self.warnings.extend(self.gpu.take_notices());
        self.warnings.extend(self.clock.warning.take());
        std::mem::take(&mut self.warnings)
    }

    pub fn set_modes(&mut self, modes: &[crate::viewer::draw::InstanceMode]) -> bool {
        let Some(m) = self.model.as_mut() else { return false };
        if !m.set_modes(&self.gpu, modes) {
            return false;
        }
        self.model_appearance_changed();
        true
    }

    pub(crate) fn set_instance_colors(&mut self, colors: &[Option<[f32; 3]>]) {
        if self.model.as_mut().is_some_and(|model| model.set_colors(&self.gpu, colors)) && self.look(false) != Look::Plain {
            self.model_appearance_changed();
        }
    }

    fn model_appearance_changed(&mut self) {
        self.cancel_resting();
        (self.dirty, self.leapt) = (true, true);
    }

    pub(crate) fn set_selected_instances(&mut self, instances: &[u32]) {
        let passes = self.model.as_ref().map(|model| &model.passes);
        // (All of a belt, whichever of its pieces is given.)
        let all: Vec<u32> = match &self.model {
            Some(m) if m.piece_of.iter().any(Option::is_some) => {
                let whole: std::collections::HashSet<u32> = instances.iter().map(|&i| m.whole(i)).collect();
                (0..m.piece_of.len() as u32).filter(|&i| whole.contains(&m.whole(i))).collect()
            }
            _ => instances.to_vec(),
        };
        self.shade.set_selected(&self.gpu.device, &self.gpu.queue, passes, &all);
        self.reshow |= self.can_show_again();
    }

    pub(crate) fn set_arrows(&mut self, arrows: &[Arrow]) {
        self.explicit_arrows = arrows.to_vec();
        self.sync_combined_arrows();
    }

    pub(crate) fn arrows(&self) -> &[Arrow] {
        &self.explicit_arrows
    }

    pub(crate) fn set_sim_overlay_part_paths(&mut self, paths: Vec<String>) {
        self.sim_overlays.set_part_paths(paths);
    }

    pub(crate) fn set_rods(&mut self, slots: &[usize], rods: crate::strands::Rods) {
        if let Some(m) = &mut self.model {
            let was = m.bounds();
            m.set_rods(slots, rods);
            let now = m.bounds();
            self.dirty = true;
            if let Some(nav) = self.nav.as_mut().filter(|_| now != was) {
                let (w, h) = (nav.lens.w, nav.lens.h);
                let home = |(lo, hi): ([f32; 3], [f32; 3])| Nav::new(lo.map(f64::from), hi.map(f64::from), w, h);
                // (Not moved since it opened: the view it opens with, of all of it.)
                if nav.pose == home(was).pose {
                    let all = home(now);
                    (nav.pose, nav.about) = (all.pose, all.about);
                    self.leapt = true;
                }
                nav.bounds(now.0.map(f64::from), now.1.map(f64::from));
            }
            // (Moved by hand, as a moment asked for is.)
            self.come_to();
        }
    }

    pub(crate) fn set_sim_overlays(&mut self, overlays: Vec<SimOverlay>) {
        if self.sim_overlays.set_overlays(overlays) {
            self.sync_sim_overlays();
            self.sync_combined_arrows();
            self.reshow |= self.can_show_again();
        }
    }

    pub(crate) fn sim_overlays(&self) -> &[SimOverlay] {
        self.sim_overlays.overlays()
    }

    pub(crate) fn set_focused_witness(&mut self, focused: Option<(String, String)>) {
        if self.sim_overlays.set_focused_witness(focused) {
            self.sync_sim_overlays();
            self.reshow |= self.can_show_again();
        }
    }

    fn sync_sim_overlays(&mut self) {
        if let Some(model) = &self.model {
            self.sim_overlays.sync_and_bind(&self.gpu.device, &self.gpu.queue, &model.passes.cam, &model.passes.light, &model.passes.gbuf, &model.passes.veil, false);
        }
    }

    /// Forget the passes' bindings to the model's buffers (a model replaced or gone).
    fn unbind_passes(&mut self) {
        self.shade.unbind();
        self.arrows.unbind();
        self.sim_overlays.unbind();
    }

    fn sync_combined_arrows(&mut self) {
        let mut combined = self.explicit_arrows.clone();
        combined.extend_from_slice(self.sim_overlays.vectors());
        if self.arrows.set(&combined) {
            self.reshow |= self.can_show_again();
        }
    }

    pub fn set_slice(&mut self, slice: Option<([f64; 3], [f64; 3])>) {
        if self.slice == slice
            || self.slice.zip(slice).is_some_and(|((old_origin, old_normal), (origin, normal))| {
                let tol = 8.0 * f64::EPSILON;
                let scale = (0..3).map(|k| (old_origin[k] * old_normal[k]).abs().max((origin[k] * normal[k]).abs())).fold(0.0, f64::max);
                let offset = dot(origin, normal) - dot(old_origin, old_normal);
                (0..3).all(|k| (normal[k] - old_normal[k]).abs() <= tol) && offset.abs() <= tol * scale
            })
        {
            return;
        }
        self.slice = slice;
        if let Some(m) = self.model.as_mut() {
            m.set_slice(slice);
        }
        self.cancel_resting();
        self.kept = None;
        (self.dirty, self.leapt) = (true, true);
    }

    pub fn place_now(&mut self) {
        let gpu = self.gpu.clone();
        if let Some(m) = self.model.as_mut()
            && (m.rods_moved() | m.at_time(&gpu, self.time, true).is_some_and(|k| k.2))
        {
            (self.dirty, self.leapt) = (true, true);
        }
    }

    pub fn speeding(&self) -> bool {
        self.model.as_ref().is_some_and(|m| m.passes.speeding())
    }

    pub(crate) fn start_speed_up(&mut self) {
        if let Some(model) = &mut self.model {
            model.start_speed_up(&self.gpu);
        }
    }

    pub fn poll(&mut self) {
        if self.in_snapshot || self.snapshot_accumulating {
            return;
        }
        let _within = self.gpu.keeper.enter();
        if let Some(m) = self.model.as_mut()
            && let Some(p) = m.passes.poll(&self.gpu.device, false)
        {
            self.gpu.save_pipelines();
            if p.faster {
                self.warnings.push(format!("the formulas made shader code in {:.2} s, drawn with from now (at {:.3} s)", p.seconds, self.born.elapsed().as_secs_f64()));
            } else {
                self.warnings.push(format!("the {} march's shaders made in {:.2} s (at {:.3} s)", p.march.name(), p.seconds, self.born.elapsed().as_secs_f64()));
            }
            if p.switched {
                m.make_moving(&self.gpu);
                self.cancel_resting();
                if !(p.faster && self.samples > 0 && self.rested()) {
                    (self.dirty, self.leapt) = (true, true);
                }
            }
        }
        if let Some(m) = self.model.as_mut() {
            self.warnings.extend(m.passes.take_notes());
            if m.passes.settle_film() {
                self.gpu.save_pipelines();
                self.model_appearance_changed();
            }
        }
    }

    /// Its ghosts' formulas are drawn as a film till what marches them is made.
    pub(crate) fn films(&self) -> bool {
        self.model.as_ref().is_some_and(|m| m.passes.films())
    }

    /// It is made, and the picture shown is still the film's (`poll` begins another).
    fn film_over(&self) -> bool {
        self.model.as_ref().is_some_and(|m| m.passes.film_over())
    }

    /// Whether a picture begun now would be exact, waiting till it is where asked to.
    pub(crate) fn exact(&self, wait: bool) -> bool {
        let Some(m) = &self.model else { return true };
        if wait {
            let _within = self.gpu.keeper.enter();
            m.passes.make_march();
        }
        !m.passes.films()
    }

    pub fn preparing(&self) -> Option<(crate::shapes::March, u32, u32)> {
        self.model.as_ref().and_then(|m| m.passes.preparing())
    }

    pub fn wants_corner(&self) -> bool {
        self.gpu.loss().is_none()
            && self.can_show_again()
            && !self.wants_draw()
            && (self.reshow || self.sim_overlays.wants_animation() || (self.overlay && self.preparing().map(|(_, n, of)| (n, of)) != self.said_prep))
    }

    fn can_show_again(&self) -> bool {
        self.last.is_some() && self.show_was.is_some()
    }

    pub fn rested(&self) -> bool {
        !self.moving() && self.nav.as_ref().is_some_and(|n| self.drawn.is_some_and(|d| !d.moving && d.pose == n.pose && d.look == self.look(false) && d.share == 1.0))
    }

    pub fn moving(&self) -> bool {
        self.sliding || self.nav.as_ref().is_some_and(|n| n.moving())
    }

    /// In play, or dragged by a slider: its moments follow on each other.
    fn runs(&self) -> bool {
        self.playing || self.sliding
    }

    /// Something else is to be seen, not by play. A tick since the last says that a hand drags it there, and not that a host asks
    /// for this and that moment.
    fn come_to(&mut self) {
        self.sliding |= !self.playing && self.asked.is_some_and(|s| s > 0.0);
        self.sought |= !self.runs();
        self.asked = Some(0.0);
    }

    /// What is drawn next is a picture of one moment.
    pub(crate) fn stop_sliding(&mut self) {
        self.dirty |= self.sliding;
        (self.asked, self.sliding) = (None, false);
    }

    pub fn still(&self) -> bool {
        !self.runs() && self.nav.as_ref().is_none_or(|n| !n.gliding() && (n.hold == Hold::Nothing || self.rest >= REST_S))
    }

    pub fn wants_frame(&self) -> bool {
        self.gpu.loss().is_none() && (self.wants_draw() || self.film_over() || (self.reshow && self.can_show_again()))
    }

    pub(crate) fn wants_draw(&self) -> bool {
        self.resting_frame.is_some()
            || self.dirty
            || self.plays()
            || (self.still()
                && self.drawn.is_some_and(|d| d.share < 1.0 || d.look != self.look(false) || (d.look != Look::Plain && (d.moving || self.samples < self.rest_samples))))
    }

    pub(crate) fn set_overlay(&mut self, on: bool) {
        if self.overlay != on {
            self.overlay = on;
            self.reshow = true;
            self.dirty |= self.show_was.is_none();
        }
    }

    pub fn set_ao(&mut self, on: bool) {
        if self.ao != on {
            self.cancel_resting();
            self.ao = on;
            self.samples = 0;
            self.dirty = true;
        }
    }

    pub fn set_studio(&mut self, preset: crate::lit::studio::StudioPreset) {
        if self.studio != preset {
            self.cancel_resting();
            self.studio = preset;
            self.kept = None;
            if let Some(m) = &mut self.model {
                m.set_studio(&self.gpu, preset);
            }
            self.samples = 0;
            self.dirty = true;
        }
    }

    pub fn aim_lamp(&mut self, yaw: Option<f64>) {
        if self.model.as_ref().is_none_or(|m| m.lamp_yaw == yaw) {
            return;
        }
        self.cancel_resting();
        if let Some(m) = &mut self.model {
            m.lamp_yaw = yaw;
            self.dirty = true;
        }
    }

    pub fn plays(&self) -> bool {
        self.playing && self.model.as_ref().is_some_and(|m| m.span().is_some())
    }

    pub fn wants_redraw(&self) -> bool {
        self.gpu.loss().is_none() && (self.wants_frame() || self.moving())
    }

    pub fn look(&self, moving: bool) -> Look {
        match (self.lit, self.moving_look == Moving::Always || moving && self.moving_look == Moving::Draft) {
            (false, _) => Look::Plain,
            (true, true) => Look::Draft,
            (true, false) => Look::Real,
        }
    }
}

#[cfg(test)]
mod tests;
