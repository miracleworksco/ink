use crate::load::{LoadError, ModelInfo};
use crate::shapes::March;
use crate::viewer::draw::InstanceMode;
use crate::viewer::nav::{self as nv, Pose};
use crate::viewer::view::{self, Look, PASSES};
use std::collections::HashMap;

/// Places are physical pixels of the target, from its top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Input {
    Cursor {
        x: f64,
        y: f64,
    },
    /// Orbit about the surface under the cursor, or pan; released within a few pixels it is a click.
    Press(Drag),
    Release,
    CancelClick,
    /// Wheel notches; towards the model is positive.
    Wheel(f64),
    Pinch(f64),
    Fit,
    Home,
    Resize {
        width: u32,
        height: u32,
    },
    Dpi(f64),
    /// Best-case share of the target's pixels each way, in (0, 1].
    RenderScale(f64),
    Look(LookMode),
    /// CAD mouse cap deflection in -1..1: x right, y toward the user, z down, tilt, roll, twist.
    SpaceMouse([f64; 6]),
    /// 3Dconnexion numbering: 2 fit, 3-8 views, 11-12 iso, 27 lock rotation.
    SpaceMouseButton(u32),
    /// None toggles.
    Play(Option<bool>),
    Time(f64),
    /// None toggles. Never waits: a march's shaders are made off-thread.
    March(Option<March>),
    Unselect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drag {
    Orbit,
    Pan,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LookMode {
    #[default]
    Real,
    /// Real at rest; Draft while the eye moves.
    DraftWhileMoving,
    /// Looks and floor, without clear walls or shadow.
    Draft,
    /// A lamp at the eye and a tint per part.
    Plain,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameInfo {
    /// GPU time where believable, else wall time.
    pub ms: f64,
    pub gpu_ms: Option<f64>,
    pub wall_ms: f64,
    pub width: u32,
    pub height: u32,
    pub share: f64,
    pub look: Look,
    pub moving: bool,
    /// Index in the resting sum: 0 while moving or for previews, 1 for the first full resting frame.
    pub sample: u32,
    pub complete: bool,
    /// Pixels whose surface is unsure.
    pub unsure: u32,
    pub time: Option<f64>,
    pub march: Option<March>,
    /// GPU submissions the picture took, and the longest of them, ms: a driver resets the device
    /// where one runs for seconds.
    pub submissions: u32,
    pub longest_ms: f64,
    /// GPU time of each of `PASSES`, ms.
    pub passes: [f64; PASSES.len()],
}

impl FrameInfo {
    pub(super) fn of(f: &view::Frame) -> FrameInfo {
        FrameInfo {
            ms: f.ms(),
            gpu_ms: f.gpu_ms,
            wall_ms: f.wall_ms,
            width: f.w,
            height: f.h,
            share: f.share,
            look: f.look,
            moving: f.moving,
            sample: f.sample,
            complete: f.unfinished == 0,
            unsure: f.unsure[0],
            time: f.moment.map(|m| m.1),
            march: f.march,
            submissions: f.submissions,
            longest_ms: f.longest_ms,
            passes: f.passes,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FrameSubmission {
    /// Queued: present now, collect timings with `Viewport::poll_frame`.
    Submitted,
    /// Target untouched: keep showing the previous picture.
    Pending,
    Ready(Option<FrameInfo>),
}

/// Millimetres, z up, angles in degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraPose {
    pub target: [f64; 3],
    /// The eye sits at (cos pitch cos yaw, cos pitch sin yaw, sin pitch) from the target; -90 is the front.
    pub yaw: f64,
    /// Within ±89.5: straight up or down leaves "right" undefined.
    pub pitch: f64,
    pub distance: f64,
    /// Vertical field of view, in `[FOV_MIN, FOV_MAX]` degrees.
    pub fov: f64,
}

impl CameraPose {
    pub const FOV_MIN: f64 = 1e-3;
    pub const FOV_MAX: f64 = 179.0;

    pub fn forward(&self) -> [f64; 3] {
        Pose { eye: [0.0; 3], yaw: self.yaw, pitch: self.pitch }.axes().2
    }

    pub fn eye(&self) -> [f64; 3] {
        nv::sub(self.target, nv::mul(self.forward(), self.distance))
    }

    pub(super) fn scale(&self) -> f64 {
        (0.5 * self.fov.clamp(Self::FOV_MIN, Self::FOV_MAX)).to_radians().tan()
    }

    /// From `eye` toward `target`; None where they meet or `fov` is outside `[FOV_MIN, FOV_MAX]`.
    /// Straight up or down tips to ±89.5 about the target, with the front's yaw.
    pub fn look_at(eye: [f64; 3], target: [f64; 3], fov: f64) -> Option<CameraPose> {
        let d = nv::sub(eye, target);
        let distance = nv::len(d);
        let flat = d[0].hypot(d[1]);
        if !(distance > 0.0 && distance.is_finite() && (Self::FOV_MIN..=Self::FOV_MAX).contains(&fov)) {
            return None;
        }
        let yaw = if flat > 1e-9 * distance { d[1].atan2(d[0]).to_degrees() } else { -90.0 };
        let pitch = d[2].atan2(flat).to_degrees().clamp(-nv::STEEPEST, nv::STEEPEST);
        Some(CameraPose { target, yaw, pitch, distance, fov })
    }

    pub(super) fn of(eye: [f64; 3], yaw: f64, pitch: f64, distance: f64, scale: f64) -> CameraPose {
        let f = Pose { eye, yaw, pitch }.axes().2;
        CameraPose { target: nv::add(eye, nv::mul(f, distance)), yaw, pitch, distance, fov: 2.0 * scale.atan().to_degrees() }
    }
}

/// The front looks along +y.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ViewPreset {
    Iso,
    Front,
    Back,
    Left,
    Right,
    Top,
    Bottom,
}

impl ViewPreset {
    pub const ALL: [ViewPreset; 7] = [ViewPreset::Iso, ViewPreset::Front, ViewPreset::Back, ViewPreset::Left, ViewPreset::Right, ViewPreset::Top, ViewPreset::Bottom];

    pub fn angles(self) -> (f64, f64) {
        match self {
            ViewPreset::Iso => (-55.0, 30.0),
            ViewPreset::Front => (-90.0, 0.0),
            ViewPreset::Back => (90.0, 0.0),
            ViewPreset::Left => (180.0, 0.0),
            ViewPreset::Right => (0.0, 0.0),
            ViewPreset::Top => (-90.0, 88.8),
            ViewPreset::Bottom => (-90.0, -88.8),
        }
    }
}

/// `path` is `query` or under it: `root/left` holds `root/left/tip`, not `root/leftover`; `""` holds all.
pub fn path_matches(path: &str, query: &str) -> bool {
    let q = query.trim_end_matches('/');
    q.is_empty() || path.strip_prefix(q).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Keeps `dot(p - origin, normal) >= 0`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SlicePlane {
    pub origin: [f64; 3],
    /// Any length; zero or non-finite cuts nothing.
    pub normal: [f64; 3],
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Shown {
    All,
    Prefix(String),
    Modes(HashMap<String, InstanceMode>),
    InitialModes(Vec<InstanceMode>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A save was seen; the model shown stays until it is read.
    Reloading,
    Reloaded(ModelInfo),
    /// The same revision with more of its bodies fitted, or its loose wires settled: all of it once `ModelInfo::whole`.
    Refined(ModelInfo),
    /// The last model that opened is still shown.
    ReloadFailed(LoadError),
    Loaded(ModelInfo),
    LoadFailed(LoadError),
}

/// RGBA8, rows top first.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub(super) fn say_once(said: &mut Vec<String>, out: &mut Vec<String>, notes: Vec<String>, fresh: bool) {
    if fresh {
        said.clear();
    }
    for n in notes {
        if !said.contains(&n) {
            out.push(n.clone());
            said.push(n);
        }
    }
}

pub(super) fn dpi(d: f64) -> Option<f64> {
    (d.is_finite() && d > 0.0).then(|| d.clamp(0.25, 16.0))
}

pub(super) fn render_scale(s: f64) -> Option<f64> {
    s.is_finite().then(|| s.clamp(1e-3, 1.0))
}
