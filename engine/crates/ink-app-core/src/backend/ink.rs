use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ink_viewport::{CameraPose, Drag, Event, FrameSubmission, Gpu, Input, InstanceMode, LookMode, OpenOptions, SharedGpu, SlicePlane, ViewPreset, Viewport};

use super::cad::{self, CadState};
use super::instances::{build_instance_colors, build_instance_modes, framing, selected_instance_ids};
use super::{Captured, Pick, Pointer, Rgba, ViewEvent, ViewportBackend};
use crate::assembly::{self, Assembly, path_of};

fn scale(scale_factor: f32) -> (f64, f64) {
    let dpi = (scale_factor as f64).max(1.0);
    (dpi, if dpi > 1.25 { 0.5 } else { 1.0 })
}

const SNAPSHOT_PICTURES: u32 = 4;
const REFINING_NOTICE_AFTER: Duration = Duration::from_millis(400);
const MAX_WARNINGS: usize = 4;

fn is_info_warning(msg: &str) -> bool {
    msg.starts_with("the formulas made shader code in ") || msg.contains(" march's shaders made in ") || msg.contains(" march asked for at ")
}

fn push_warning(warnings: &mut Vec<String>, msg: String) {
    if is_info_warning(&msg) || warnings.iter().any(|w| w == &msg) {
        return;
    }
    if warnings.len() >= MAX_WARNINGS {
        warnings.remove(0);
    }
    warnings.push(msg);
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or("")
}

pub struct InkViewportBackend {
    vp: Viewport,
    parts: Vec<String>,
    part_instances: Vec<u32>,
    part_subsystems: Vec<String>,
    focus: Option<String>,
    selected: Vec<String>,
    solo: Option<Vec<String>>,
    part_colors: Vec<(String, [f32; 3])>,
    failed: Option<String>,
    poll_error: Option<String>,
    warnings: Vec<String>,
    refining_since: Option<Instant>,
    cad_id: u64,
    cad: CadState,
}

impl InkViewportBackend {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, adapter: Option<wgpu::Adapter>, format: wgpu::TextureFormat, scale_factor: f32) -> InkViewportBackend {
        let gpu = Gpu::from_shared(SharedGpu { device: device.clone(), queue: queue.clone(), adapter, info: None, pipeline_cache: None });
        let (dpi, render_scale) = scale(scale_factor);
        let mut vp = Viewport::new(Arc::new(gpu), format, (800, 600), render_scale);
        vp.input(Input::Dpi(dpi));
        vp.input(Input::Look(LookMode::DraftWhileMoving));
        vp.set_overlay(false);
        InkViewportBackend {
            vp,
            parts: Vec::new(),
            part_instances: Vec::new(),
            part_subsystems: Vec::new(),
            focus: None,
            selected: Vec::new(),
            solo: None,
            part_colors: Vec::new(),
            failed: None,
            poll_error: None,
            warnings: Vec::new(),
            refining_since: None,
            cad_id: cad::next_id(),
            cad: CadState::new(),
        }
    }

    /// Forgets what the user set on the parts of the model before (solo, selection, colours).
    fn forget_part_state(&mut self) {
        self.solo = None;
        self.selected.clear();
        self.part_colors.clear();
    }

    fn need_model(&self) -> Result<(), String> {
        match self.vp.model() {
            Some(_) => Ok(()),
            None => Err(self.failed.clone().unwrap_or_else(|| "no model is shown yet".into())),
        }
    }

    fn assembly(&mut self) -> Assembly {
        let file = self.vp.file().map(Path::to_path_buf).unwrap_or_default();
        let (mut a, instances) = match self.vp.model() {
            Some(m) if !m.parts.is_empty() => {
                let placed: Vec<assembly::PlacedPart> = m
                    .parts
                    .iter()
                    .map(|p| assembly::PlacedPart {
                        path: p.path.clone(),
                        body: p.body,
                        body_name: (!p.body_name.is_empty()).then(|| p.body_name.clone()),
                        def_key: (!p.def_key.is_empty()).then(|| p.def_key.clone()),
                        local_size: p.local_size,
                        material: p.material.clone(),
                        density_kg_m3: p.density_kg_m3,
                        lo: p.lo,
                        hi: p.hi,
                        color: p.color,
                        catalog: p.catalog.clone(),
                        frames: p.frames.clone(),
                        placed_on: p.placed_on.clone(),
                        product: p.product.clone(),
                    })
                    .collect();
                let instances: Vec<u32> = m.parts.iter().map(|p| p.instance).collect();
                let mut a = assembly::from_parts(&file, &placed, self.vp.time_span());
                a.set_undrawn(&m.undrawn);
                (a, instances)
            }
            _ => (assembly::from_labels(&file, &[], self.vp.time_span()), Vec::new()),
        };
        a.sources = self.vp.model().map(|m| m.sources).filter(|&s| s != 0);
        a.what = self.vp.model().map(|m| m.what.clone()).unwrap_or_default();
        a.studies = self.vp.model().map(|m| m.studies.clone()).unwrap_or_default();
        self.parts = a.parts.iter().map(|p| p.id.clone()).collect();
        self.part_instances = instances;
        self.part_subsystems = a.parts.iter().map(|p| p.subsystem.clone()).collect();
        if let Some(solo) = &mut self.solo {
            let have: HashSet<&str> = self.parts.iter().map(String::as_str).collect();
            solo.retain(|id| have.contains(id.as_str()));
            if solo.is_empty() {
                self.solo = None;
            }
        }
        self.apply_focus();
        self.apply_selection();
        self.apply_colors();
        a
    }

    fn apply_selection(&mut self) {
        let selected = selected_instance_ids(&self.selected, &self.parts, &self.part_instances);
        self.vp.set_selected_instances(&selected);
    }

    fn apply_colors(&mut self) {
        let colors = build_instance_colors(&self.part_colors, &self.parts, &self.part_instances);
        self.vp.set_instance_colors(&colors);
    }

    fn unframe(&mut self) {
        if self.vp.focus().is_some() {
            self.vp.reset_visibility();
            self.apply_focus();
        }
    }

    fn frame_subsystem(&mut self, id: &str) -> bool {
        let members: Vec<&str> = self.parts.iter().zip(&self.part_subsystems).filter(|(_, s)| *s == id).map(|(p, _)| p.as_str()).collect();
        if members.is_empty() {
            return false;
        }
        if let Some(prefix) = assembly::path_prefix(members.iter().copied(), id)
            && members.iter().all(|m| ink_viewport::path_matches(path_of(m), &prefix))
        {
            return self.vp.focus_part(&prefix);
        }
        let paths: Vec<String> = members.iter().map(|m| path_of(m).to_owned()).collect();
        self.frame_box(&paths)
    }

    fn frame_box(&mut self, paths: &[String]) -> bool {
        let mut bounds: Option<([f32; 3], [f32; 3])> = None;
        for m in paths {
            if let Some((lo, hi)) = self.vp.bounds_of(m) {
                let (l, h) = bounds.unwrap_or((lo, hi));
                bounds = Some((std::array::from_fn(|k| l[k].min(lo[k])), std::array::from_fn(|k| h[k].max(hi[k]))));
            }
        }
        let (Some((lo, hi)), Some(eye)) = (bounds, self.vp.camera()) else { return false };
        self.vp.fly_camera(framing(eye, lo, hi));
        true
    }

    /// Solo ghosts all but its parts; otherwise a focused subsystem ghosts the rest.
    fn apply_focus(&mut self) {
        let solid: Vec<bool> = match (&self.solo, &self.focus) {
            (Some(solo), _) if !self.parts.is_empty() => self.parts.iter().map(|id| solo.contains(id)).collect(),
            (_, None) => return self.vp.reset_visibility(),
            (_, Some(sub)) if self.part_subsystems.is_empty() => return self.vp.set_focus_prefix(Some(sub)),
            (_, Some(sub)) => self.part_subsystems.iter().map(|s| s == sub).collect(),
        };
        let modes: Vec<InstanceMode> = solid.into_iter().map(|on| if on { InstanceMode::Solid } else { InstanceMode::Ghost }).collect();
        let by_instance = build_instance_modes(&modes, &self.part_instances, InstanceMode::Ghost);
        self.vp.set_instance_modes(&by_instance);
    }

    /// Draws a frame: `Ok(false)` while the GPU is still at it.
    fn draw(&mut self, target: &wgpu::TextureView, (w, h): (u32, u32)) -> Result<bool, String> {
        if let Some(e) = self.poll_error.take() {
            return Err(e);
        }
        if self.vp.size() != (w, h) {
            self.vp.input(Input::Resize { width: w, height: h });
        }
        self.vp.poll_frame()?;
        Ok(!matches!(self.vp.submit_frame(target)?, FrameSubmission::Pending))
    }
}

impl ViewportBackend for InkViewportBackend {
    fn load_file(&mut self, path: &Path) {
        self.failed = None;
        self.forget_part_state();
        self.warnings.clear();
        self.refining_since = None;
        self.vp.load_ink_in_background(path, OpenOptions::default());
    }

    fn file(&self) -> Option<PathBuf> {
        self.vp.file().map(Path::to_path_buf)
    }

    fn render_to(&mut self, target: &wgpu::TextureView, size: (u32, u32)) -> Result<bool, String> {
        let drawn = self.draw(target, size);
        match drawn {
            Ok(false) => _ = self.refining_since.get_or_insert_with(Instant::now),
            _ => self.refining_since = None,
        }
        drawn
    }

    fn pointer(&mut self, p: Pointer) {
        match p {
            Pointer::Down { x, y, pan } => {
                self.vp.input(Input::Cursor { x: x as f64, y: y as f64 });
                self.vp.input(Input::Press(if pan { Drag::Pan } else { Drag::Orbit }));
            }
            Pointer::Move { x, y } => self.vp.input(Input::Cursor { x: x as f64, y: y as f64 }),
            Pointer::Up => {
                self.vp.input(Input::CancelClick);
                self.vp.input(Input::Release);
            }
        }
    }

    fn zoom(&mut self, notches: f32) {
        self.vp.input(Input::Wheel(notches as f64));
    }

    fn home(&mut self) {
        self.unframe();
        self.vp.input(Input::Home);
    }

    fn camera(&self) -> Option<CameraPose> {
        self.vp.camera()
    }

    fn fly_camera(&mut self, pose: CameraPose) {
        self.vp.fly_camera(pose);
    }

    fn focus_part(&mut self, query: &str) -> bool {
        self.vp.focus_part(query) || self.frame_subsystem(query)
    }

    fn frame_parts(&mut self, paths: &[String]) -> bool {
        self.frame_box(paths)
    }

    fn set_view_preset(&mut self, preset: ViewPreset) {
        self.vp.set_view_preset(preset);
    }

    fn pick(&mut self, x: f32, y: f32) -> Option<Pick> {
        let p = self.vp.pick(x as f64, y as f64)?;
        let part_id = self.part_instances.iter().position(|&inst| inst == p.instance).and_then(|i| self.parts.get(i)).cloned().unwrap_or(p.part);
        Some(Pick { part_id, point: p.at.map(|v| v as f32) })
    }

    fn set_time(&mut self, t: f64) {
        if self.vp.time_span().is_some() {
            self.vp.set_time(t);
        }
    }

    fn set_focus_subsystem(&mut self, subsystem: Option<&str>) {
        self.focus = subsystem.map(str::to_owned);
        self.apply_focus();
    }

    fn set_selection(&mut self, part_ids: &[String]) {
        self.selected = part_ids.to_vec();
        if part_ids.is_empty() {
            self.vp.input(Input::Unselect);
            self.unframe();
        }
        self.apply_selection();
    }

    fn set_solo(&mut self, part_ids: Option<&[String]>) {
        self.solo = part_ids.map(<[String]>::to_vec);
        self.apply_focus();
    }

    fn set_part_colors(&mut self, colors: &[(String, [f32; 3])]) {
        self.part_colors = colors.to_vec();
        self.apply_colors();
    }

    fn set_arrows(&mut self, arrows: &[ink_viewport::Arrow]) {
        self.vp.set_arrows(arrows);
    }

    fn set_sim_overlays(&mut self, overlays: Vec<ink_viewport::SimOverlay>) {
        self.vp.set_sim_overlays(overlays);
    }

    fn focus_witness(&mut self, overlay_id: &str, witness_id: &str) -> Option<CameraPose> {
        self.vp.focus_witness(overlay_id, witness_id)
    }

    fn set_slice_plane(&mut self, plane: Option<SlicePlane>) {
        self.vp.set_slice_plane(plane);
    }

    fn slice_plane(&self) -> Option<SlicePlane> {
        self.vp.slice_plane()
    }

    fn set_real_look(&mut self, real: bool) {
        self.vp.input(Input::Look(if real { LookMode::DraftWhileMoving } else { LookMode::Draft }));
    }

    fn real_look(&self) -> bool {
        matches!(self.vp.look(), LookMode::Real | LookMode::DraftWhileMoving)
    }

    fn size(&self) -> (u32, u32) {
        self.vp.size()
    }

    fn snapshot(&mut self) -> Result<Rgba, String> {
        self.need_model()?;
        self.vp.cancel_snapshot();
        Ok(self.vp.snapshot(SNAPSHOT_PICTURES)?.0.into())
    }

    fn start_snapshot(&mut self) -> Result<(), String> {
        self.need_model()?;
        self.vp.start_snapshot(SNAPSHOT_PICTURES)
    }

    fn poll_snapshot(&mut self) -> Option<Result<Captured, String>> {
        let Some(shot) = self.vp.poll_snapshot() else {
            return (!self.vp.snapshot_pending()).then(|| Err("the snapshot was stopped: none is under way".into()));
        };
        Some(shot.map(|(img, _)| Captured { rgba: img.into(), camera: self.vp.camera() }))
    }

    fn cancel_snapshot(&mut self) {
        self.vp.cancel_snapshot();
    }

    fn update(&mut self, dt: f64) -> Vec<ViewEvent> {
        self.vp.tick(dt);
        if let Err(e) = self.vp.poll_frame() {
            self.poll_error = Some(e);
            self.refining_since = None;
        }
        if !self.vp.frame_pending() && !self.vp.wants_frame() {
            self.refining_since = None;
        }
        let mut out = Vec::new();
        while let Some(e) = self.vp.poll_watch() {
            out.push(match e {
                Event::Reloading => {
                    self.warnings.clear();
                    ViewEvent::Reloading
                }
                Event::Loaded(_) => {
                    self.failed = None;
                    self.forget_part_state();
                    self.cad.reset();
                    ViewEvent::Loaded(self.assembly())
                }
                Event::Reloaded(_) => {
                    // Normal reloads preserve Viewport Nav state; only recovery from failed open resets it.
                    if self.failed.take().is_some() {
                        self.cad.reset();
                    }
                    ViewEvent::Reloaded(self.assembly())
                }
                Event::Refined(_) => ViewEvent::Refined(self.assembly()),
                Event::ReloadFailed(e) => ViewEvent::Failed { message: e.message, kept: true },
                Event::LoadFailed(e) => {
                    self.parts.clear();
                    self.part_instances.clear();
                    self.part_subsystems.clear();
                    self.forget_part_state();
                    self.cad.reset();
                    self.failed = Some(e.message.clone());
                    ViewEvent::Failed { message: e.message, kept: false }
                }
            });
        }
        for w in self.vp.take_warnings() {
            push_warning(&mut self.warnings, w);
        }
        out
    }

    fn wants_frame(&self) -> bool {
        self.vp.frame_pending() || self.vp.wants_frame() || self.vp.busy() || self.poll_error.is_some()
    }

    fn frame_pending(&self) -> bool {
        self.vp.frame_pending() || self.vp.snapshot_pending()
    }

    fn notices(&self) -> Vec<String> {
        let mut n = Vec::new();
        if self.vp.busy() {
            n.push(format!("Opening {}…", self.vp.file().map(|f| f.display().to_string()).unwrap_or_default()));
        } else if self.vp.refining() {
            n.push("Fitting analytic surfaces…".into());
        } else if self.refining_since.is_some_and(|t| t.elapsed() >= REFINING_NOTICE_AFTER) {
            n.push("Refining…".into());
        }
        if let Some(e) = &self.failed {
            n.push(format!("Would not open: {}", first_line(e)));
        } else if let Some(e) = self.vp.last_error() {
            n.push(format!("The last save would not open; showing the last that did: {}", first_line(e)));
        }
        n.extend(self.warnings.iter().map(|w| first_line(w).to_string()));
        n
    }

    fn set_scale_factor(&mut self, scale_factor: f32) {
        let (dpi, render_scale) = scale(scale_factor);
        self.vp.input(Input::Dpi(dpi));
        self.vp.input(Input::RenderScale(render_scale));
    }

    fn cad_mouse(&mut self, focused: bool) -> bool {
        let (axes, buttons) = cad::poll(self.cad_id, focused);
        if self.vp.model().is_none() {
            // Viewport::input drops SpaceMouse events when no model is open; keep cad reset so a held cap resumes on load.
            self.cad.reset();
            return false;
        }
        self.cad.apply(axes, &buttons, |ev| self.vp.input(ev))
    }
}

impl Drop for InkViewportBackend {
    fn drop(&mut self) {
        cad::release(self.cad_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warnings_filter_shader_timings_and_keep_recent_failures_bounded() {
        let mut w = Vec::new();
        push_warning(&mut w, "the formulas made shader code in 4.12 s, drawn with from now (at 10.000 s)".into());
        push_warning(&mut w, "the proving march's shaders made in 1.20 s (at 12.000 s)".into());
        push_warning(&mut w, "the proving march asked for at 8.000 s: its 4 shaders being made".into());
        assert!(w.is_empty(), "shader timing lines stay out of the HUD: {w:?}");
        for i in 0..6 {
            push_warning(&mut w, format!("picking a surface failed: err {i}"));
        }
        push_warning(&mut w, "picking a surface failed: err 5".into());
        assert_eq!(w.len(), MAX_WARNINGS);
        assert_eq!(w.first().map(String::as_str), Some("picking a surface failed: err 2"));
        assert_eq!(w.last().map(String::as_str), Some("picking a surface failed: err 5"));
    }
}
