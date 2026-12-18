use std::collections::{HashMap, HashSet};
use std::time::Instant;

use ink_viewport::viewer::watch;

use crate::assembly::Assembly;
use crate::backend::ViewEvent;
use crate::live_agent::ViewerCall;
use crate::model_checks;
use crate::model_mass;
use crate::state::{AgentEvent, CheckSource, CheckStatus, MassStatus, ViewChange};

use super::{AppCore, LoadStatus};

impl AppCore {
    pub fn tick(&mut self, dt: f64) -> bool {
        let mut changed = false;
        let cam_before = self.backend.camera();
        // Feed CAD mouse before update(dt) so focus loss zeroes cap velocity on the same tick.
        let cad_active = self.backend.cad_mouse(self.window_active);
        let mut model_replaced = false;
        for e in self.backend.update(dt) {
            model_replaced |= matches!(e, ViewEvent::Loaded(_) | ViewEvent::Failed { kept: false, .. });
            self.on_view_event(e);
            changed = true;
        }
        if cad_active && !model_replaced && cam_before.is_some() {
            if self.backend.camera() != cam_before {
                self.camera_moved(None);
                changed = true;
            } else if self.view.take().is_some() {
                changed = true;
            }
        }
        if (self.markup.has_strokes() || self.markup.is_drawing()) && self.markup_camera != self.backend.camera() {
            self.clear_markup_strokes();
            changed = true;
        }
        changed |= self.serve_viewer();
        if self.backend.wants_frame() {
            self.dirty = true;
        }
        for e in self.agent.poll() {
            if let AgentEvent::MarkupReleased(id) = e {
                self.markup_store.unpin(id);
            }
            let ended_turn = matches!(e, AgentEvent::BotStatus { status: crate::state::BotStatus::Idle, .. });
            self.state.apply(e);
            if ended_turn {
                self.cancelling = false;
            }
            changed = true;
        }
        if self.cancelling && !self.state.agent_busy() {
            self.cancelling = false;
            changed = true;
        }
        if let Some((last, files)) = &mut self.case_watch
            && last.elapsed() >= watch::EVERY
        {
            *last = Instant::now();
            if files.poll() {
                let watching = self.case_watch.take();
                self.forget_checks();
                self.case_watch = watching;
                self.model_checks.start(self.state.assembly.file.clone());
                changed = true;
            }
        }
        if let Some(done) = self.model_checks.poll()
            && done.asked == self.state.assembly.file
        {
            self.check_sources = done.result.as_ref().ok().and_then(|r| r.sources);
            let mut checks = model_checks::results(&done.result, &self.state.assembly);
            if self.checks_match_model()
                && let Ok(run) = &done.result
            {
                let started = self.requirements.start_for(run, &self.state.assembly);
                checks.extend(model_checks::remaining(run, started));
            }
            self.state.set_model_checks(checks);
            changed = true;
        }
        if let Some((result, files)) = self.requirements.poll_for(&self.state.assembly)
            && self.checks_match_model()
        {
            if !files.is_empty() {
                self.case_watch = Some((Instant::now(), watch::Watch::new(files)));
            }
            // The worker returns the whole batch, including any unfinished checks.
            self.state.checks.retain(|c| c.source != CheckSource::Model || c.status != CheckStatus::Running);
            self.state.checks.extend(model_checks::results(&result, &self.state.assembly));
            changed = true;
        }
        self.forces.at(self.force_moment(), self.state.playing);
        if self.forces.poll(self.state.assembly.sources) {
            self.dirty = true;
            changed = true;
        }
        changed |= self.draw_arrows();
        let secs = self.forces.solving_for().map(|d| d.as_secs());
        if secs != self.forces_secs {
            self.forces_secs = secs;
            changed = true;
        }
        if let Some(done) = self.model_mass.poll()
            && !self.state.playing
            && model_mass::ask(&self.state.assembly, self.state.time).as_ref() == Some(&done.asked)
        {
            let (status, masses, unbounded) = match done.result {
                Ok(run) if self.state.assembly.sources.is_some_and(|m| run.sources != Some(m)) => {
                    let msg = if run.sources.is_none() {
                        "the ink CLI did not report a sources fingerprint; upgrade ink to verify integrated masses match the shown model"
                    } else {
                        "the files changed while they were weighed; they are weighed again once the view reads them"
                    };
                    (MassStatus::Failed(msg.into()), HashMap::new(), HashSet::new())
                }
                Ok(run) => {
                    let (masses, unbounded) = model_mass::part_masses(&run, &self.state.assembly);
                    (MassStatus::Done(done.asked.time), masses, unbounded)
                }
                Err(e) => (MassStatus::Failed(e), HashMap::new(), HashSet::new()),
            };
            self.state.set_masses(status, masses, unbounded);
            changed = true;
        }
        // Hold playback steady during in-flight snapshots so per-tick set_time cannot starve viewer_snapshot.
        if self.capture.is_none() {
            let was_playing = self.state.playing;
            if let Some(change) = self.state.advance(dt) {
                if change.time.is_some() {
                    self.clear_markup_strokes();
                }
                self.apply_view(change);
                if was_playing && !self.state.playing {
                    self.weigh_current();
                }
                self.sync_forces();
                changed = true;
            }
        }
        changed
    }

    pub fn serve_viewer(&mut self) -> bool {
        let mut any = self.poll_capture();
        while let Ok(call) = self.viewer_calls.try_recv() {
            self.viewer_queue.push_back((call, true));
        }
        any |= self.serve_queue();
        any
    }

    pub(crate) fn serve_queue(&mut self) -> bool {
        let mut any = false;
        while self.capture.is_none()
            && let Some((call, counted)) = self.viewer_queue.pop_front()
        {
            if call.abandoned() {
                self.abandoned += 1;
                continue;
            }
            if counted && !matches!(call, ViewerCall::Snapshot(..)) {
                *self.served.entry(call.name()).or_default() += 1;
            }
            self.answer_now(call, counted);
            self.dirty = true;
            any = true;
        }
        any
    }

    fn on_view_event(&mut self, e: ViewEvent) {
        let mut scene_changed = false;
        match e {
            ViewEvent::Reloading => {
                self.forget_checks();
                self.forces.forget();
            }
            ViewEvent::Loaded(a) => {
                if a.parts.is_empty() {
                    self.state.note("Ink", format!("{} opened, but has no parts to show.", a.file.display()));
                }
                self.loads += 1;
                self.load = LoadStatus::Shown;
                self.save_failed = false;
                self.arrows_drawn.clear();
                self.forces_drawn.clear();
                self.set_solo(None);
                self.clear_part_colors();
                self.set_slice_plane(None);
                self.clear_markup();
                self.view = None;
                self.forget_checks();
                self.model_checks.start(a.file.clone());
                self.state.playing = false;
                let change = self.state.set_assembly(a);
                self.forces.shown(&self.state.assembly.file.clone(), self.force_moment(), self.state.assembly.sources, self.state.assembly.studies.clone());
                self.forces.at(self.force_moment(), self.state.playing);
                let sync_selection = change.selection.is_none();
                self.apply_view(change);
                self.weigh_current();
                if sync_selection && self.state.selection.is_some() {
                    self.backend.set_selection(&self.state.selected_unit());
                }
                self.refresh_title();
                scene_changed = true;
            }
            ViewEvent::Reloaded(a) => {
                if a.parts.is_empty() {
                    self.state.note("Ink", format!("{} was saved with no parts to show.", a.file.display()));
                }
                self.reloads += 1;
                self.load = LoadStatus::Shown;
                self.clear_markup_strokes();
                if std::mem::take(&mut self.save_failed) {
                    self.state.note("Ink", "The save opens again: showing it.");
                }
                self.forget_checks();
                self.model_checks.start(a.file.clone());
                let same = a.sources.is_some() && a.sources == self.state.assembly.sources && a.file == self.state.assembly.file;
                let time_before = self.state.time;
                let moving_before = self.state.assembly.time_span.1 > self.state.assembly.time_span.0;
                self.show_again(a, true);
                self.forces.shown(&self.state.assembly.file.clone(), self.force_moment(), self.state.assembly.sources, self.state.assembly.studies.clone());
                self.forces.at(self.force_moment(), self.state.playing);
                let moving_now = self.state.assembly.time_span.1 > self.state.assembly.time_span.0;
                if self.state.playing {
                    self.pause_masses_for_motion();
                } else if !(same && self.state.time == time_before && moving_now == moving_before && matches!(self.state.mass_status, MassStatus::Weighing | MassStatus::Done(_))) {
                    self.weigh_current();
                }
                scene_changed = true;
            }
            // Refined is geometry-equivalent; keep scene_gen so visual markup stays unblocked.
            ViewEvent::Refined(a) => self.show_again(a, false),
            ViewEvent::Failed { message, kept } => {
                self.failed_loads += 1;
                self.save_failed |= kept;
                let first = message.lines().next().unwrap_or("").to_string();
                if kept {
                    self.state.note("Ink", format!("The last save would not open; still showing the last that did. {first}"));
                    self.forget_checks();
                    let file = self.state.assembly.file.clone();
                    if !file.as_os_str().is_empty() {
                        self.forces.shown(&file, self.force_moment(), None, self.state.assembly.studies.clone());
                        self.model_checks.start(file);
                    }
                } else {
                    self.load = LoadStatus::Failed(first.clone());
                    self.unshow(Assembly::empty());
                    self.state.note("Ink", format!("Would not open: {first}"));
                    scene_changed = true;
                }
            }
        }
        if scene_changed {
            self.bump_scene();
        } else {
            self.dirty = true;
        }
    }

    fn show_again(&mut self, a: Assembly, bump_scene: bool) {
        let saved_gen = self.scene_gen;
        let change = self.state.set_assembly(a);
        if let Some(solo) = &self.solo {
            let kept: Vec<String> = solo.iter().filter(|id| self.state.assembly.part(id).is_some()).cloned().collect();
            self.solo = (self.state.selection.is_some() && !kept.is_empty()).then_some(kept);
        }
        if self.part_colors_from_checks && !self.checks_match_model() {
            self.part_colors.clear();
            self.part_colors_from_checks = false;
        } else {
            self.part_colors.retain(|(id, _)| self.state.assembly.part(id).is_some());
        }
        let sync_selection = change.selection.is_none();
        self.apply_view(change);
        if sync_selection && self.state.selection.is_some() {
            self.backend.set_selection(&self.state.selected_unit());
        }
        self.backend.set_solo(self.solo.as_deref());
        self.backend.set_part_colors(&self.part_colors);
        if !bump_scene {
            self.scene_gen = saved_gen;
        }
        self.refresh_title();
    }

    pub(super) fn forget_checks(&mut self) {
        self.case_watch = None;
        self.model_checks.stop();
        self.requirements.stop();
        self.check_sources = None;
        self.state.set_model_checks(Vec::new());
        if self.part_colors_from_checks {
            self.clear_part_colors();
        }
    }

    pub(super) fn weigh_current(&mut self) {
        self.model_mass.stop();
        let status = model_mass::weigh(&mut self.model_mass, &self.state.assembly, self.state.time);
        self.state.set_masses(status, HashMap::new(), HashSet::new());
    }

    pub(super) fn pause_masses_for_motion(&mut self) {
        self.model_mass.stop();
        let status = match model_mass::ask(&self.state.assembly, self.state.time) {
            Some(_) if self.model_mass.enabled() => MassStatus::Moving,
            Some(_) => MassStatus::NoCli,
            None => MassStatus::Nothing,
        };
        self.state.set_masses(status, HashMap::new(), HashSet::new());
    }

    pub(super) fn forget_masses(&mut self) {
        self.model_mass.stop();
        self.state.set_masses(MassStatus::Nothing, HashMap::new(), HashSet::new());
    }

    pub(super) fn unshow(&mut self, a: Assembly) {
        self.forget_checks();
        self.forget_masses();
        self.forces.close();
        self.set_solo(None);
        self.clear_part_colors();
        self.set_slice_plane(None);
        self.clear_markup();
        self.view = None;
        self.save_failed = false;
        let change = self.state.set_assembly(a);
        self.apply_view(change);
        self.refresh_title();
    }

    pub fn apply_view(&mut self, change: ViewChange) {
        let selected = change.selection.as_ref().map(|s| s.as_deref().map(|id| self.state.assembly.unit(id)).unwrap_or_default());
        let b = self.backend.as_mut();
        if let Some(f) = &change.focus {
            b.set_focus_subsystem(f.as_deref());
        }
        if let Some(s) = &selected {
            b.set_selection(s);
        }
        if let Some(t) = change.time {
            b.set_time(t);
        }
        self.bump_scene();
    }

    fn refresh_title(&mut self) {
        let file = self.state.assembly.file.canonicalize().ok();
        self.catalog_index = file.and_then(|f| self.catalog.iter().position(|m| m.path.canonicalize().ok().as_ref() == Some(&f)));
        self.title = self.catalog_index.map_or_else(|| self.state.assembly.name.clone(), |i| self.catalog[i].name.clone());
    }

    pub fn model_title(&self) -> &str {
        &self.title
    }

    pub fn catalog_shown(&self) -> Option<usize> {
        self.catalog_index
    }
}
