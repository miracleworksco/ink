use std::collections::HashMap;

use ink_viewport::{CameraPose, SlicePlane};

use crate::forces::{self, ForceView};

use super::AppCore;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliceAxis {
    X,
    Y,
    Z,
}

impl SliceAxis {
    pub const ALL: [SliceAxis; 3] = [SliceAxis::X, SliceAxis::Y, SliceAxis::Z];

    pub fn index(self) -> usize {
        match self {
            SliceAxis::X => 0,
            SliceAxis::Y => 1,
            SliceAxis::Z => 2,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SliceAxis::X => "X",
            SliceAxis::Y => "Y",
            SliceAxis::Z => "Z",
        }
    }

    pub fn default_normal(self) -> [f64; 3] {
        match self {
            SliceAxis::X => [-1.0, 0.0, 0.0],
            SliceAxis::Y => [0.0, 1.0, 0.0],
            SliceAxis::Z => [0.0, 0.0, -1.0],
        }
    }

    pub fn from_normal(n: [f64; 3]) -> Option<(SliceAxis, f64)> {
        for axis in Self::ALL {
            let i = axis.index();
            let rest_zero = (0..3).filter(|&k| k != i).all(|k| n[k] == 0.0);
            if rest_zero && n[i].abs() == 1.0 {
                return Some((axis, n[i].signum()));
            }
        }
        None
    }
}

pub fn normalized_slice_t(lo: f64, hi: f64, offset: f64) -> f32 {
    let span = hi - lo;
    if !lo.is_finite() || !hi.is_finite() || !offset.is_finite() || span <= 0.0 {
        return 0.5;
    }
    ((offset - lo) / span).clamp(0.0, 1.0) as f32
}

pub fn slice_offset_from_t(lo: f64, hi: f64, t: f32) -> f64 {
    lo + f64::from(t.clamp(0.0, 1.0)) * (hi - lo)
}

impl AppCore {
    pub fn set_forces(&mut self, on: bool) {
        if self.forces.on() != on {
            self.forces.at(self.force_moment(), self.state.playing);
            self.forces.set_on(on);
            self.draw_arrows();
            self.dirty = true;
        }
    }

    pub(super) fn force_moment(&self) -> Option<f64> {
        let (lo, hi) = self.state.assembly.time_span;
        (lo.is_finite() && hi.is_finite() && hi > lo).then(|| if self.state.time.is_finite() { self.state.time.clamp(lo, hi) } else { lo })
    }

    pub(crate) fn sync_forces(&mut self) {
        self.forces.at(self.force_moment(), self.state.playing);
        self.draw_arrows();
    }

    pub(super) fn draw_arrows(&mut self) -> bool {
        let arrows = forces::arrows_3d(self.force_arrows(), self.state.assembly.bounds);
        // Compare forces as well as shafts: normalized shafts can match while labels differ.
        if arrows == self.arrows_drawn && self.force_arrows() == self.forces_drawn.as_slice() {
            return false;
        }
        if arrows != self.arrows_drawn {
            self.backend.set_arrows(&arrows);
        }
        self.arrows_drawn = arrows;
        self.forces_drawn = self.force_arrows().to_vec();
        self.arrows_gen = self.arrows_gen.wrapping_add(1);
        self.bump_scene();
        true
    }

    pub fn toggle_forces(&mut self) {
        self.set_forces(!self.forces.on());
    }

    pub fn next_force_study(&mut self) {
        self.forces.next_study();
        self.draw_arrows();
        self.dirty = true;
    }

    pub fn force_arrows(&self) -> &[ink_agent::viewer_mcp::ForceArrowInfo] {
        if !self.model_shown() {
            return &[];
        }
        self.forces.arrows(self.state.assembly.sources)
    }

    pub fn force_overlay(&self) -> Option<ink_agent::viewer_mcp::ForceOverlay> {
        self.forces.overlay(self.state.assembly.sources)
    }

    pub(crate) fn force_labels(
        arrows: &[ink_agent::viewer_mcp::ForceArrowInfo],
        bounds: Option<([f32; 3], [f32; 3])>,
        camera: Option<CameraPose>,
        size: (u32, u32),
    ) -> Vec<forces::ScreenArrow> {
        match camera {
            Some(camera) if !arrows.is_empty() => ForceView { arrows: arrows.to_vec(), camera, bounds }.project((size.0 as f32, size.1 as f32)),
            _ => Vec::new(),
        }
    }

    pub fn force_view(&self) -> Option<ForceView> {
        if self.forces_drawn.is_empty() {
            return None;
        }
        Some(ForceView { arrows: self.forces_drawn.clone(), camera: self.backend.camera()?, bounds: self.state.assembly.bounds })
    }

    pub fn colored_part_count(&self) -> usize {
        self.part_colors.len()
    }

    pub fn part_color_swatches(&self) -> Vec<[f32; 3]> {
        let mut out: Vec<[f32; 3]> = Vec::new();
        for &(_, rgb) in &self.part_colors {
            if out.iter().all(|c| (c[0] - rgb[0]).abs() + (c[1] - rgb[1]).abs() + (c[2] - rgb[2]).abs() > 0.03) {
                out.push(rgb);
                if out.len() >= 4 {
                    break;
                }
            }
        }
        out
    }

    pub fn set_part_colors(&mut self, colors: Vec<(String, [f32; 3])>) {
        let mut dedup: Vec<(String, [f32; 3])> = Vec::new();
        let mut idx_by_id: HashMap<String, usize> = HashMap::new();
        for (id, rgb) in colors {
            if !rgb.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)) {
                continue;
            }
            if self.state.assembly.part(&id).is_none() {
                continue;
            }
            if let Some(&i) = idx_by_id.get(&id) {
                dedup[i].1 = rgb;
            } else {
                idx_by_id.insert(id.clone(), dedup.len());
                dedup.push((id, rgb));
            }
        }
        self.part_colors_from_checks = false;
        if self.part_colors != dedup {
            self.part_colors = dedup;
            self.backend.set_part_colors(&self.part_colors);
            self.bump_scene();
        }
    }

    pub fn clear_part_colors(&mut self) {
        self.part_colors_from_checks = false;
        if !self.part_colors.is_empty() {
            self.part_colors.clear();
            self.backend.set_part_colors(&[]);
            self.bump_scene();
        }
    }

    pub fn checks_match_model(&self) -> bool {
        !self.save_failed
            && matches!(
                (self.state.assembly.sources, self.check_sources),
                (Some(model), Some(check)) if model == check
            )
    }

    fn check_colors_in_scope(&self) -> Vec<(String, [f32; 3])> {
        use crate::state::{CheckSource, CheckStatus};
        if !self.checks_match_model() {
            return Vec::new();
        }
        let rank = |st: CheckStatus| match st {
            CheckStatus::Pass => Some(1u8),
            CheckStatus::Warn => Some(2u8),
            CheckStatus::Fail => Some(3u8),
            CheckStatus::Running => None,
        };
        let mut by_part: HashMap<String, CheckStatus> = HashMap::new();
        for c in self.state.checks_in_scope() {
            if c.source != CheckSource::Model {
                continue;
            }
            let (Some(new_rank), Some(part_name)) = (rank(c.status), c.part.as_deref()) else {
                continue;
            };
            let Some(found) = self.state.assembly.find_target(part_name, &c.target) else {
                continue;
            };
            for id in found.ids {
                if !self.state.assembly.part(&id).is_some_and(|p| self.state.in_scope(&p.subsystem)) {
                    continue;
                }
                let replace = by_part.get(&id).is_none_or(|&prev| rank(prev).unwrap_or(0) < new_rank);
                if replace {
                    by_part.insert(id, c.status);
                }
            }
        }
        if by_part.is_empty() {
            return Vec::new();
        }
        let rgb = |st: CheckStatus| match st {
            CheckStatus::Pass => [0.18, 0.72, 0.42],
            CheckStatus::Warn => [0.92, 0.66, 0.18],
            CheckStatus::Fail => [0.88, 0.25, 0.25],
            CheckStatus::Running => [0.5, 0.5, 0.5],
        };
        self.state.assembly.parts.iter().filter_map(|p| by_part.get(&p.id).map(|&st| (p.id.clone(), rgb(st)))).collect()
    }

    pub fn can_color_checks_on_3d(&self) -> bool {
        !self.check_colors_in_scope().is_empty()
    }

    pub fn color_checks_on_3d(&mut self) -> usize {
        let colors = self.check_colors_in_scope();
        let n = colors.len();
        if n == 0 {
            return 0;
        }
        self.set_part_colors(colors);
        self.part_colors_from_checks = true;
        n
    }

    pub fn slice_plane(&self) -> Option<SlicePlane> {
        self.backend.slice_plane()
    }

    pub fn set_slice_plane(&mut self, plane: Option<SlicePlane>) {
        if self.backend.slice_plane() != plane {
            self.clear_markup_strokes();
        }
        self.backend.set_slice_plane(plane);
        self.bump_scene();
    }

    pub fn slice_axis(&self) -> Option<SliceAxis> {
        self.slice_plane().and_then(|p| SliceAxis::from_normal(p.normal).map(|(a, _)| a))
    }

    pub fn slice_span(&self, axis: SliceAxis) -> (f64, f64) {
        let i = axis.index();
        if let Some((lo, hi)) = self.state.assembly.bounds {
            let (a, b) = (f64::from(lo[i]), f64::from(hi[i]));
            if a.is_finite() && b.is_finite() && b > a {
                return (a, b);
            }
        }
        (-100.0, 100.0)
    }

    pub fn slice_slider_range(&self) -> Option<((f64, f64), f64)> {
        let plane = self.slice_plane()?;
        let (axis, _) = SliceAxis::from_normal(plane.normal)?;
        let offset = plane.origin[axis.index()];
        let (lo, hi) = self.slice_span(axis);
        Some(((lo.min(offset), hi.max(offset)), offset))
    }

    fn model_center(&self) -> [f64; 3] {
        self.state.assembly.bounds.map(|(lo, hi)| std::array::from_fn(|k| 0.5 * (f64::from(lo[k]) + f64::from(hi[k])))).unwrap_or([0.0; 3])
    }

    pub fn toggle_slice(&mut self) {
        if self.slice_plane().is_some() {
            self.set_slice_plane(None);
        } else if self.model_shown() {
            self.set_slice_axis(SliceAxis::X);
        }
    }

    pub fn set_slice_axis(&mut self, axis: SliceAxis) {
        if !self.model_shown() {
            return;
        }
        self.set_slice_plane(Some(SlicePlane { origin: self.model_center(), normal: axis.default_normal() }));
    }

    pub fn set_slice_offset(&mut self, offset: f64) {
        if !offset.is_finite() {
            return;
        }
        let Some(plane) = self.slice_plane() else { return };
        let Some((axis, _)) = SliceAxis::from_normal(plane.normal) else { return };
        let mut origin = plane.origin;
        origin[axis.index()] = offset;
        self.set_slice_plane(Some(SlicePlane { origin, normal: plane.normal }));
    }

    pub fn flip_slice(&mut self) {
        let Some(mut plane) = self.slice_plane() else { return };
        plane.normal = plane.normal.map(|v| -v);
        self.set_slice_plane(Some(plane));
    }

    pub fn real_look(&self) -> bool {
        self.backend.real_look()
    }

    pub fn toggle_real_look(&mut self) {
        let next = !self.backend.real_look();
        self.backend.set_real_look(next);
        self.dirty = true;
    }
}
