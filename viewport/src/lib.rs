//! Ink's 3D viewport: `.ink` models ray traced into a host's wgpu texture. No window, no event loop.
//!
//! ```no_run
//! use ink_viewport::{Gpu, Input, Viewport};
//! use std::sync::Arc;
//! # fn host(device: wgpu::Device, queue: wgpu::Queue, adapter: wgpu::Adapter, view: &wgpu::TextureView) -> Result<(), Box<dyn std::error::Error>> {
//! let gpu = Arc::new(Gpu::from_shared(ink_viewport::SharedGpu { device, queue, adapter: Some(adapter), info: None, pipeline_cache: None }));
//! let mut vp = Viewport::new(gpu, wgpu::TextureFormat::Bgra8UnormSrgb, (1600, 1000), 1.0);
//! vp.load_ink("part.ink".as_ref())?;
//! vp.input(Input::Cursor { x: 800.0, y: 500.0 });
//! vp.poll_watch();
//! vp.tick(1.0 / 60.0);
//! if vp.wants_frame() {
//!     vp.render_to(view)?;
//! }
//! # Ok(()) }
//! ```
//!
//! Needs no 64-bit atomics, so it runs on any Vulkan, Metal or DX12 GPU wgpu supports (Apple M1 included).

#[doc(hidden)]
pub mod blend;
#[doc(hidden)]
pub mod bundle;
#[doc(hidden)]
pub mod compiled;
#[doc(hidden)]
pub mod fit;
#[doc(hidden)]
pub mod frame;
#[doc(hidden)]
pub mod grids;
#[doc(hidden)]
pub mod ink_open;
#[doc(hidden)]
pub mod interp;
#[doc(hidden)]
pub mod lit;
#[doc(hidden)]
pub mod motion;
pub mod overlay;
#[doc(hidden)]
pub mod paint;
#[doc(hidden)]
pub mod readback;
#[doc(hidden)]
pub mod scene;
#[doc(hidden)]
pub mod shapes;
pub mod sim_bridge;

mod load;
pub mod memory;
mod repeat;
pub mod strands;
pub mod train;
#[doc(hidden)]
pub mod viewer;
mod viewport;

pub use lit::studio::StudioPreset;
pub use load::{LoadError, ModelInfo, Opening, PartInfo, Stage, give_way};
pub use memory::Memory;
pub use overlay::{
    Colormap, FocusTarget, OverlaySummary, PolylineOverlay, ScalarFieldOverlay, ScalarSummary, ScalarVolume, SimOverlay, VectorOverlay, WitnessGeometry, WitnessOverlay,
    WitnessSeverity,
};
pub use shapes::March;
pub use viewer::arrows::Arrow;
pub use viewer::draw::{Gpu, InstanceMode, SharedGpu, instance_descriptor};
pub use viewer::view::{Look, PASSES, Picked};
pub use viewport::{CameraPose, Drag, Event, FrameInfo, FrameSubmission, Image, Input, LookMode, SlicePlane, SpaceMouse, ViewPreset, Viewport, path_matches};

pub type OpenOptions = ink_open::Options;

/// GPU-backed unit tests take this first: several Vulkan devices opened at once deadlock some drivers.
#[cfg(test)]
pub(crate) fn gpu_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}
