use ink_viewport::{CameraPose, ViewPreset};

use crate::assembly;
use crate::backend::Pointer;
use crate::markup::{MarkupHit, MarkupTool};
use crate::state::{BomLine, MassStatus, ViewChange};

use super::{AppCore, CLICK_SLOP, Drag};

impl AppCore {
    pub fn send(&mut self, text: &str) {
        if let Some(mut request) = self.state.send(text) {
            self.markup.cancel_current();
            self.stroke_frame = None;
            if self.markup.has_strokes() {
                if !self.view_in_sync() {
                    self.state.note("Ink", "Could not capture the 3D markup snapshot while the view is updating; sent your message without it.");
                } else {
                    match self.capture_markup_snapshot() {
                        Ok(markup_id) => {
                            request.markup_id = Some(markup_id);
                            request.markup = self.markup.context_summary(markup_id);
                        }
                        Err(e) => {
                            self.state.note("Ink", format!("Could not capture the 3D markup snapshot ({e}); sent your message without it."));
                        }
                    }
                }
            }
            self.markup.active = false;
            if !self.state.agent_busy() {
                self.cancelling = false;
            }
            self.agent.send(request);
        }
    }

    pub fn cancelling(&self) -> bool {
        self.cancelling && self.state.agent_busy()
    }

    pub fn cancel_agent(&mut self) {
        if self.state.agent_busy() && !self.cancelling {
            self.cancelling = true;
            self.agent.cancel();
            self.dirty = true;
        }
    }

    pub fn pointer(&mut self, p: Pointer) {
        self.backend.pointer(p);
        self.bump_scene();
    }

    pub fn press(&mut self, x: f32, y: f32, pan: bool, clicks: bool) {
        if self.drag.is_some() {
            self.release();
        }
        self.pointer(Pointer::Down { x, y, pan });
        self.drag = Some(Drag { start: (x, y), at: (x, y), moved: false, clicks });
    }

    pub fn drag_to(&mut self, x: f32, y: f32) {
        let Some(d) = self.drag.as_mut() else { return };
        d.at = (x, y);
        if !d.moved && (x - d.start.0).hypot(y - d.start.1) > CLICK_SLOP {
            d.moved = true;
            self.view = None;
            self.clear_markup_strokes();
        }
        self.pointer(Pointer::Move { x, y });
    }

    pub fn release(&mut self) -> bool {
        let Some(d) = self.drag.take() else { return false };
        self.pointer(Pointer::Up);
        if d.clicks && !d.moved {
            self.click(d.at.0, d.at.1);
        }
        true
    }

    pub fn zoom(&mut self, x: f32, y: f32, notches: f32) {
        self.backend.pointer(Pointer::Move { x, y });
        self.backend.zoom(notches);
        self.camera_moved(None);
    }

    pub fn toggle_markup_mode(&mut self) {
        if self.markup.active {
            self.markup.cancel_current();
            self.markup.active = false;
        } else if self.model_shown() {
            self.release();
            self.markup.active = true;
        }
    }

    pub fn set_markup_tool(&mut self, tool: MarkupTool) {
        self.markup.tool = tool;
        if self.model_shown() {
            self.release();
            self.markup.active = true;
        }
    }

    pub fn markup_press(&mut self, x: f32, y: f32, size: (u32, u32)) {
        if !self.view_in_sync() {
            return;
        }
        if self.drag.is_some() {
            self.release();
        }
        if self.markup.begin(x, y, size) {
            self.stroke_frame = Some((self.presented_gen, size));
            if self.markup_camera.is_none() {
                self.markup_camera = self.backend.camera();
            }
        }
    }

    pub fn markup_drag(&mut self, x: f32, y: f32, size: (u32, u32)) {
        self.markup.extend(x, y, size);
    }

    pub fn markup_release(&mut self, size: (u32, u32)) -> bool {
        let can_pick = self.view_in_sync() && self.stroke_frame.take() == Some((self.presented_gen, size));
        let backend = self.backend.as_mut();
        let state = &self.state;
        let solo = self.solo.as_deref();
        let committed = self.markup.finish(size, |px, py| {
            if !can_pick {
                return None;
            }
            let pick = backend.pick(px, py)?;
            let part = state.assembly.part(&pick.part_id)?;
            if !state.in_scope(&part.subsystem) {
                return None;
            }
            if let Some(solo_ids) = solo
                && !solo_ids.iter().any(|id| id == &part.id)
            {
                return None;
            }
            Some(MarkupHit { part_id: part.id.clone(), name: part.name.clone(), subsystem: part.subsystem.clone(), point: pick.point })
        });
        if committed {
            self.markup_camera.get_or_insert_with(|| self.backend.camera().unwrap_or(CameraPose { target: [0.0; 3], yaw: 0.0, pitch: 0.0, distance: 1.0, fov: 30.0 }));
        } else if !self.markup.has_strokes() {
            self.markup_camera = None;
        }
        committed
    }

    pub fn undo_markup(&mut self) -> bool {
        self.stroke_frame = None;
        let changed = self.markup.undo();
        if !self.markup.has_strokes() && !self.markup.is_drawing() {
            self.markup_camera = None;
        }
        changed
    }

    pub fn clear_markup_strokes(&mut self) {
        self.stroke_frame = None;
        self.markup.clear_strokes();
        self.markup_camera = None;
    }

    pub fn clear_markup(&mut self) {
        self.stroke_frame = None;
        self.markup.clear_all();
        self.markup_camera = None;
    }

    pub fn click(&mut self, x: f32, y: f32) {
        let change = match self.backend.pick(x, y) {
            Some(p) => self.state.select(Some(&p.part_id), Some(p.point)),
            None => self.state.select(None, None),
        };
        self.apply_choice(change);
    }

    pub fn select(&mut self, part_id: Option<&str>) {
        let change = self.state.select(part_id, None);
        self.apply_choice(change);
    }

    fn apply_choice(&mut self, change: ViewChange) {
        if self.solo.is_some() {
            if change.selection == Some(None) {
                self.set_solo(None);
            } else if change.focus.is_some() {
                let a = &self.state.assembly;
                let kept: Vec<String> = self.solo.iter().flatten().filter(|id| a.part(id).is_some_and(|p| self.state.in_scope(&p.subsystem))).cloned().collect();
                if self.solo.as_ref() != Some(&kept) {
                    self.set_solo((!kept.is_empty()).then_some(kept));
                }
            }
        }
        self.apply_view(change);
    }

    pub fn selected_line(&self) -> Option<&BomLine> {
        let sel = self.state.selection.as_ref()?;
        self.state.bom().iter().find(|l| l.part_ids.contains(&sel.part_id))
    }

    pub fn choose_line(&mut self, line: usize) {
        let Some(l) = self.state.bom().get(line) else { return };
        let at = self.state.selection.as_ref().and_then(|s| l.units.iter().position(|u| u.contains(&s.part_id)));
        let first = |u: &Vec<String>| u.iter().find(|id| self.state.assembly.part(id).is_some_and(|p| self.state.in_scope(&p.subsystem))).unwrap_or(&u[0]).clone();
        let next = match at {
            Some(k) if k + 1 < l.units.len() => first(&l.units[k + 1]),
            _ => first(&l.units[0]),
        };
        self.select(Some(&next));
    }

    pub fn frame_selected(&mut self) {
        let Some(sel) = self.state.selection.as_ref() else { return };
        let unit = self.state.selected_unit();
        if unit.is_empty() {
            let path = assembly::path_of(&sel.part_id).to_owned();
            self.frame_part(&path);
        } else {
            self.frame_parts(&unit);
        }
    }

    pub fn frame_parts(&mut self, ids: &[String]) -> bool {
        if let Some(path) = self.state.assembly.frame_path(ids) {
            return self.frame_part(&path);
        }
        let paths: Vec<String> = ids.iter().filter_map(|id| self.state.assembly.part(id)).map(|p| p.path.clone()).collect();
        let framed = self.backend.frame_parts(&paths);
        if framed {
            self.camera_moved(None);
        } else {
            self.bump_scene();
        }
        framed
    }

    pub fn toggle_solo_selected(&mut self) {
        let Some(sel) = self.state.selection.as_ref() else { return };
        let ids = self.selected_line().map_or_else(|| vec![sel.part_id.clone()], |l| l.part_ids.clone());
        self.toggle_solo(ids);
    }

    pub fn toggle_solo(&mut self, ids: Vec<String>) {
        let next = (self.solo.as_ref() != Some(&ids)).then_some(ids);
        self.set_solo(next);
    }

    pub fn drop_selection(&mut self) {
        self.set_solo(None);
        self.select(None);
    }

    pub fn show_part(&mut self, name: &str) -> bool {
        let Some(found) = self.state.assembly.find(name) else { return false };
        self.show_found(found)
    }

    pub fn show_check_witness(&mut self, sources: u128, t: Option<f64>, pair: Option<&[String; 2]>) -> bool {
        if !self.checks_match_model() || self.state.assembly.sources != Some(sources) {
            return false;
        }
        if let Some(t) = t {
            if !self.state.assembly.playback_span().is_some_and(|[lo, hi]| (lo..=hi).contains(&t)) {
                return false;
            }
            self.scrub(t);
        }
        let exact = pair.filter(|pair| pair.iter().all(|id| self.state.assembly.part(id).is_some_and(|p| p.path == *id)));
        exact.is_some_and(|ids| self.frame_parts(ids)) || t.is_some()
    }

    pub fn show_check_part(&mut self, name: &str, target: &crate::state::CheckTarget) -> bool {
        self.state.assembly.find_target(name, target).is_some_and(|f| self.show_found(f))
    }

    fn show_found(&mut self, found: assembly::Found) -> bool {
        let product = found.ids.len() > 1 && found.ids.first().is_some_and(|id| self.state.assembly.unit(id) == found.ids);
        let framed = if product { self.frame_parts(&found.ids) } else { self.frame_part(&found.path) };
        if !framed {
            return false;
        }
        if let [one] = found.ids.as_slice()
            && self.state.selection.as_ref().is_none_or(|s| s.part_id != *one)
        {
            let one = one.clone();
            self.select(Some(&one));
        }
        true
    }

    pub fn focus(&mut self, subsystem: Option<&str>) {
        let before = self.state.scope.clone();
        let change = self.state.focus(subsystem);
        if self.state.scope != before {
            self.clear_markup_strokes();
        }
        self.apply_choice(change);
    }

    pub fn let_go(&mut self) {
        if self.markup.active {
            self.markup.cancel_current();
            self.markup.active = false;
            return;
        }
        if self.markup.has_strokes() {
            self.clear_markup_strokes();
            return;
        }
        let had = self.state.selection.is_some() || self.solo.is_some();
        self.set_solo(None);
        if had {
            let change = self.state.select(None, None);
            self.apply_choice(change);
        } else if self.state.scope != crate::state::Scope::Project {
            let change = self.state.focus(None);
            self.apply_choice(change);
        } else if self.slice_plane().is_some() {
            self.set_slice_plane(None);
        } else if !self.part_colors.is_empty() {
            self.clear_part_colors();
        } else if self.forces.on() {
            self.set_forces(false);
        }
    }

    pub fn scrub(&mut self, t: f64) {
        let was_playing = self.state.playing;
        let before = self.state.time;
        self.state.playing = false;
        let change = self.state.set_time(t);
        let moved_time = (self.state.time - before).abs() > 0.0;
        if moved_time {
            self.clear_markup_strokes();
        }
        self.apply_view(change);
        let (lo, hi) = self.state.assembly.time_span;
        if hi > lo && (moved_time || (was_playing && self.state.mass_status == MassStatus::Moving)) {
            self.weigh_current();
        }
        self.sync_forces();
    }

    pub fn toggle_play(&mut self) {
        let was_playing = self.state.playing;
        if let Some(change) = self.state.toggle_play() {
            self.clear_markup_strokes();
            self.apply_view(change);
        }
        if self.state.playing && !was_playing {
            self.pause_masses_for_motion();
        } else if !self.state.playing && was_playing {
            self.weigh_current();
        }
        self.sync_forces();
    }

    pub fn fit(&mut self) {
        self.backend.home();
        self.camera_moved(Some(ViewPreset::Iso));
    }

    pub fn view_preset(&mut self, preset: ViewPreset) {
        self.backend.set_view_preset(preset);
        self.camera_moved(Some(preset));
    }

    pub fn frame_part(&mut self, path: &str) -> bool {
        let framed = self.backend.focus_part(path);
        if framed {
            self.camera_moved(None);
        } else {
            self.bump_scene();
        }
        framed
    }

    pub(super) fn camera_moved(&mut self, view: Option<ViewPreset>) {
        self.view = view;
        self.clear_markup_strokes();
        self.bump_scene();
    }

    pub fn set_solo(&mut self, parts: Option<Vec<String>>) {
        if self.solo != parts {
            self.clear_markup_strokes();
        }
        self.backend.set_solo(parts.as_deref());
        self.solo = parts;
        self.bump_scene();
    }
}
