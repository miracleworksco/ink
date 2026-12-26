use super::{CameraPose, Shown, SlicePlane, ViewPreset, Viewport, path_matches};
use crate::load::ModelInfo;
use crate::overlay::{self, FocusTarget, SimOverlay};
use crate::viewer::arrows::Arrow;
use crate::viewer::draw::{InstanceMode, Model};
use crate::viewer::nav::{self as nv, Pose};
use crate::viewer::view::Picked;
use std::collections::{HashMap, HashSet};

impl Viewport {
    /// None before a model is shown.
    pub fn camera(&self) -> Option<CameraPose> {
        let n = self.v.nav.as_ref()?;
        let f = n.pose.axes().2;
        let ahead = |p: [f64; 3]| nv::dot(nv::sub(p, n.pose.eye), f);
        let d = [ahead(n.about), ahead(n.middle)].into_iter().find(|&d| d > 1e-6).unwrap_or(n.radius.max(1.0));
        Some(CameraPose::of(n.pose.eye, n.pose.yaw, n.pose.pitch, d, n.lens.scale))
    }

    /// Pitch is clamped to ±89.5. Nothing before a model is shown.
    pub fn set_camera(&mut self, pose: CameraPose) {
        self.put(pose, false);
    }

    /// Glides there over a quarter second of `tick`s.
    pub fn fly_camera(&mut self, pose: CameraPose) {
        self.put(pose, true);
    }

    fn put(&mut self, pose: CameraPose, fly: bool) {
        if !(pose.distance.is_finite() && pose.distance > 0.0 && pose.target.iter().chain([&pose.yaw, &pose.pitch, &pose.fov]).all(|v| v.is_finite())) {
            return;
        }
        self.v.put_eye(Pose { eye: pose.eye(), yaw: pose.yaw, pitch: pose.pitch }, pose.target, pose.scale(), fly);
    }

    /// Of the parts in focus, else the whole model.
    pub fn set_view_preset(&mut self, preset: ViewPreset) {
        let (yaw, pitch) = preset.angles();
        let bounds = self.focus.clone().and_then(|q| self.bounds_of(&q)).or_else(|| self.v.model.as_ref().map(|m| m.bounds()));
        if let Some(b) = bounds {
            self.frame(b, Some((yaw, pitch)));
        }
    }

    /// They become the parts in focus. False, and nothing done, where no drawn part matches.
    pub fn focus_part(&mut self, query: &str) -> bool {
        let Some(b) = self.bounds_of(query) else { return false };
        self.focus = Some(query.to_string());
        self.frame(b, None);
        true
    }

    pub fn focus(&self) -> Option<&str> {
        self.focus.as_deref()
    }

    /// At the time shown; None where no drawn part matches.
    pub fn bounds_of(&mut self, query: &str) -> Option<([f32; 3], [f32; 3])> {
        self.place_now();
        let m = self.v.model.as_ref()?;
        let mut out: Option<([f32; 3], [f32; 3])> = None;
        for (i, b) in m.instance_bounds().into_iter().enumerate() {
            let path = m.names.get(i).map_or("", String::as_str);
            if let (Some((lo, hi)), true) = (b, path_matches(path, query)) {
                let (l, h) = out.unwrap_or((lo, hi));
                out = Some((std::array::from_fn(|k| l[k].min(lo[k])), std::array::from_fn(|k| h[k].max(hi[k]))));
            }
        }
        out
    }

    /// The corners of a box round each part shown at `t`, turned as it is then, whatever moment is shown: its strands where the host
    /// waits for them.
    pub fn corners_at(&mut self, t: f64) -> Vec<[f64; 3]> {
        if self.strands_waited {
            self.follow_strands(t, None);
        }
        self.v.model.as_ref().map_or_else(Vec::new, |m| m.corners_at(t))
    }

    /// The box round its strands as they are drawn now, whatever the moment: nothing is waited for.
    #[doc(hidden)]
    pub fn rods_drawn(&self) -> Option<([f32; 3], [f32; 3])> {
        self.v.model.as_ref()?.rods_box()
    }

    /// How large the model is, with where its strands have been: what its floor and light are placed by.
    pub fn reach(&self) -> Option<([f32; 3], [f32; 3])> {
        self.v.model.as_ref().map(|m| m.bounds())
    }

    /// The model as large as `reach` from now on, for its floor to stay where it is while its strands move.
    pub fn reach_to(&mut self, reach: ([f32; 3], [f32; 3])) {
        if let Some(m) = &mut self.v.model {
            m.grow(reach);
        }
    }

    fn frame(&mut self, (lo, hi): ([f32; 3], [f32; 3]), angles: Option<(f64, f64)>) {
        let Some(n) = self.v.nav.as_ref() else { return };
        if !lo.iter().chain(&hi).all(|v| v.is_finite()) {
            return;
        }
        let lo_f = std::array::from_fn(|k| f64::from(lo[k].min(hi[k])));
        let hi_f = std::array::from_fn(|k| f64::from(lo[k].max(hi[k])));
        let middle = nv::mul(nv::add(lo_f, hi_f), 0.5);
        let radius = (0.5 * nv::len(nv::sub(hi_f, lo_f))).max(1.0);
        let (yaw, pitch) = angles.unwrap_or((n.pose.yaw, n.pose.pitch));
        if !(yaw.is_finite() && pitch.is_finite()) {
            return;
        }
        let to = Pose { eye: middle, yaw, pitch: pitch.clamp(-nv::STEEPEST, nv::STEEPEST) }.fitted(&n.lens, middle, radius);
        let scale = n.lens.scale;
        self.v.put_eye(to, middle, scale, true);
    }

    /// Parts under `prefix` solid and in focus, the rest ghosted; None: all solid. Kept through reloads.
    pub fn set_focus_prefix(&mut self, prefix: Option<&str>) {
        match prefix {
            Some(p) => (self.shown, self.focus) = (Shown::Prefix(p.to_string()), Some(p.to_string())),
            None => (self.shown, self.focus) = (Shown::All, None),
        }
        self.show();
    }

    /// Parts past its end are solid. Modes follow part paths through reloads.
    pub fn set_instance_modes(&mut self, modes: &[InstanceMode]) {
        self.shown = Shown::InitialModes(modes.to_vec());
        self.show();
    }

    /// sRGB colour per `PartInfo::instance`, shown matte-satin in lit looks; `None` keeps the material. Cleared by a new file.
    pub fn set_instance_colors(&mut self, colors: &[Option<[f32; 3]>]) {
        if self.v.model.is_some() {
            self.v.set_instance_colors(colors);
        } else {
            self.pending_colors = colors.to_vec();
        }
    }

    pub fn instance_colors(&self) -> Vec<Option<[f32; 3]>> {
        let (Some(info), Some(model)) = (&self.info, &self.v.model) else { return Vec::new() };
        let mut colors = model.colors().to_vec();
        colors.resize(info.parts.len(), None);
        colors
    }

    pub(super) fn restore_instance_colors(&mut self, model: &mut Model, info: &ModelInfo) {
        let colors = if let (Some(previous), Some(old_model)) = (&self.info, &self.v.model) {
            let colors = old_model.colors();
            if colors.is_empty() {
                return;
            }
            let by_path: HashMap<_, _> = previous.parts.iter().zip(colors).filter_map(|(p, color)| color.map(|c| (p.path.as_str(), c))).collect();
            info.parts.iter().map(|p| by_path.get(p.path.as_str()).copied()).collect()
        } else {
            std::mem::take(&mut self.pending_colors)
        };
        model.set_colors(&self.v.gpu, &colors);
    }

    /// Out-of-range indices are ignored; empty clears. Follows part paths through reloads.
    pub fn set_selected_instances(&mut self, instances: &[u32]) {
        let mut selected = instances.to_vec();
        if let Some(info) = &self.info {
            selected.retain(|&i| (i as usize) < info.parts.len());
        }
        selected.sort_unstable();
        selected.dedup();
        self.apply_selection(selected);
    }

    /// Replaces the arrows drawn. Non-finite or zero-length arrows are dropped. Kept through reloads; cleared by a new file.
    pub fn set_arrows(&mut self, arrows: &[Arrow]) {
        self.v.set_arrows(arrows);
    }

    pub fn arrows(&self) -> &[Arrow] {
        self.v.arrows()
    }

    /// Replaces active simulation / verification overlays (`SimOverlay`). Zero cost when empty.
    pub fn set_sim_overlays(&mut self, overlays: Vec<SimOverlay>) {
        if let Some(info) = &self.info {
            self.v.set_sim_overlay_part_paths(info.parts.iter().map(|p| p.path.clone()).collect());
        }
        self.v.set_sim_overlays(overlays);
    }

    /// Clears all active simulation / verification overlays.
    pub fn clear_sim_overlays(&mut self) {
        self.v.set_sim_overlays(Vec::new());
    }

    pub fn sim_overlays(&self) -> &[SimOverlay] {
        self.v.sim_overlays()
    }

    /// Highlights a specific witness and smoothly flies the camera to its `camera_focus` (or geometry center).
    pub fn focus_witness(&mut self, overlay_id: &str, witness_id: &str) -> Option<CameraPose> {
        let witness = self.v.sim_overlays().iter().find(|o| o.id == overlay_id).and_then(|o| o.witnesses.iter().find(|w| w.id == witness_id)).cloned()?;
        let focus = witness.camera_focus.unwrap_or(FocusTarget { target_mm: witness.geometry.center(), radius_mm: witness.radius_mm.max(1.0), direction: None });
        let model_r = self.info.as_ref().map_or(50.0, |i| {
            let d2: f64 = (0..3).map(|k| f64::from(i.hi[k] - i.lo[k]).powi(2)).sum();
            0.5 * d2.sqrt().max(1.0)
        });
        let pose = overlay::focus_camera_pose(&focus, self.camera(), model_r);
        self.v.set_focused_witness(Some((overlay_id.to_string(), witness_id.to_string())));
        self.fly_camera(pose);
        Some(pose)
    }

    pub fn selected_instances(&self) -> Vec<u32> {
        self.info.as_ref().map_or_else(Vec::new, |_| self.selection.clone())
    }

    pub(super) fn show_opened_model(&mut self, info: &ModelInfo) {
        let previous = self.info.replace(info.clone());
        self.v.provisional = info.provisional();
        self.v.set_sim_overlay_part_paths(info.parts.iter().map(|p| p.path.clone()).collect());
        if !self.selection.is_empty() {
            if let Some(previous) = previous {
                let paths: HashSet<&str> = self.selection.iter().map(|&i| previous.parts[i as usize].path.as_str()).collect();
                let selected = info.parts.iter().filter(|p| paths.contains(p.path.as_str())).map(|p| p.instance).collect();
                self.apply_selection(selected);
            } else {
                let selected = std::mem::take(&mut self.selection);
                self.set_selected_instances(&selected);
            }
        }
        self.show();
    }

    fn apply_selection(&mut self, selected: Vec<u32>) {
        if selected != self.selection {
            self.v.set_selected_instances(if self.info.is_some() { &selected } else { &[] });
            self.selection = selected;
        }
    }

    /// Solids cut through show their material on the plane; the floor is not cut. Kept through reloads.
    pub fn set_slice_plane(&mut self, plane: Option<SlicePlane>) {
        let cut = plane.and_then(|p| {
            if !p.normal.iter().chain(&p.origin).all(|v| v.is_finite()) {
                return None;
            }
            let max_abs = p.normal.map(f64::abs).into_iter().fold(0.0, f64::max);
            if max_abs == 0.0 {
                return None;
            }
            let scaled = p.normal.map(|v| v / max_abs);
            Some((p.origin, nv::mul(scaled, 1.0 / nv::len(scaled))))
        });
        self.v.set_slice(cut);
    }

    /// Its normal unit length.
    pub fn slice_plane(&self) -> Option<SlicePlane> {
        self.v.slice.map(|(origin, normal)| SlicePlane { origin, normal })
    }

    pub fn reset_visibility(&mut self) {
        self.set_focus_prefix(None);
    }

    pub fn instance_modes(&self) -> Vec<InstanceMode> {
        let (Some(info), Some(m)) = (&self.info, &self.v.model) else { return Vec::new() };
        info.parts.iter().map(|p| m.modes().get(p.instance as usize).copied().unwrap_or_default()).collect()
    }

    fn show(&mut self) {
        let Some(info) = &self.info else { return };
        let modes: Vec<_> = match &self.shown {
            Shown::All => Vec::new(),
            Shown::Modes(modes) => info.parts.iter().map(|p| modes.get(&p.path).copied().unwrap_or_default()).collect(),
            Shown::Prefix(prefix) => info.parts.iter().map(|p| if path_matches(&p.path, prefix) { InstanceMode::Solid } else { InstanceMode::Ghost }).collect(),
            Shown::InitialModes(modes) => {
                let modes = modes.clone();
                self.shown = Shown::Modes(info.parts.iter().zip(&modes).filter(|&(_, mode)| *mode != InstanceMode::Solid).map(|(part, &mode)| (part.path.clone(), mode)).collect());
                modes
            }
        };
        self.v.set_modes(&modes);
    }

    /// By the last picture drawn: the first solid part through any ghosts; None on sky or floor.
    pub fn pick(&mut self, x: f64, y: f64) -> Option<Picked> {
        let (at, sure, i) = self.v.under_part(x, y)?;
        let i = i.map(|i| self.v.model.as_ref().map_or(i, |m| m.whole(i)))?;
        let part = self.v.model.as_ref().and_then(|m| m.names.get(i as usize).cloned()).unwrap_or_else(|| format!("part {i}"));
        Some(Picked { part, instance: i, at, sure })
    }

    pub fn selected(&self) -> Option<&Picked> {
        self.v.picked.as_ref()
    }
}
