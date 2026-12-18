//! The 3D view behind the app: the trait the core drives ([`ViewportBackend`]) and its GPU
//! implementation over `ink_viewport` ([`InkViewportBackend`]).

use std::path::{Path, PathBuf};

use ink_viewport::{CameraPose, SlicePlane, ViewPreset};

use crate::assembly::Assembly;

mod cad;
mod ink;
mod instances;
mod picture;

pub use ink::InkViewportBackend;
pub use picture::{Captured, Png, Rgba};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pointer {
    Down { x: f32, y: f32, pan: bool },
    Move { x: f32, y: f32 },
    Up,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    pub part_id: String,
    pub point: [f32; 3],
}

#[derive(Clone, Debug, PartialEq)]
pub enum ViewEvent {
    Reloading,
    Loaded(Assembly),
    Reloaded(Assembly),
    Refined(Assembly),
    Failed { message: String, kept: bool },
}

pub trait ViewportBackend {
    fn load_file(&mut self, path: &Path);
    fn file(&self) -> Option<PathBuf>;
    fn render_to(&mut self, target: &wgpu::TextureView, size: (u32, u32)) -> Result<bool, String>;
    fn pointer(&mut self, p: Pointer);
    fn zoom(&mut self, notches: f32);
    fn home(&mut self);
    fn camera(&self) -> Option<CameraPose>;
    fn fly_camera(&mut self, pose: CameraPose);
    fn focus_part(&mut self, query: &str) -> bool;
    fn frame_parts(&mut self, paths: &[String]) -> bool;
    fn set_view_preset(&mut self, preset: ViewPreset);
    fn pick(&mut self, x: f32, y: f32) -> Option<Pick>;
    fn set_time(&mut self, t: f64);
    fn set_focus_subsystem(&mut self, subsystem: Option<&str>);
    fn set_selection(&mut self, part_ids: &[String]);
    fn set_solo(&mut self, part_ids: Option<&[String]>);
    fn set_part_colors(&mut self, colors: &[(String, [f32; 3])]);
    fn set_arrows(&mut self, arrows: &[ink_viewport::Arrow]);
    fn set_sim_overlays(&mut self, _overlays: Vec<ink_viewport::SimOverlay>) {}
    fn focus_witness(&mut self, _overlay_id: &str, _witness_id: &str) -> Option<CameraPose> {
        None
    }
    fn set_slice_plane(&mut self, plane: Option<SlicePlane>);
    fn slice_plane(&self) -> Option<SlicePlane>;
    fn set_real_look(&mut self, real: bool);
    fn real_look(&self) -> bool;
    fn size(&self) -> (u32, u32);
    fn snapshot(&mut self) -> Result<Rgba, String>;
    fn start_snapshot(&mut self) -> Result<(), String>;
    fn poll_snapshot(&mut self) -> Option<Result<Captured, String>>;
    fn cancel_snapshot(&mut self);
    fn update(&mut self, dt: f64) -> Vec<ViewEvent>;
    fn wants_frame(&self) -> bool;
    fn frame_pending(&self) -> bool;
    fn notices(&self) -> Vec<String>;
    fn set_scale_factor(&mut self, _scale_factor: f32) {}
    /// Feeds the SpaceMouse to the view; whether it moved the camera.
    fn cad_mouse(&mut self, focused: bool) -> bool;
}
