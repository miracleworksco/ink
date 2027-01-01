//! Manufacturing intent between geometry and machine motion. A path is an ordered
//! group with shared provenance. Route hints describe the geometry planner's safe
//! corridor, never an instruction to move from a fictitious nozzle position.
mod cooling;
mod lower;
mod schedule;
mod wipe;
pub(crate) use cooling::Cooling;
pub(crate) mod kinematics;

use crate::profile::bead_cross_section_area_mm2;
use crate::{
    LayerPlan, PathRole, PrintPlan, ToolPath,
    program::{Instruction, ScarfPhase},
};
pub(crate) use lower::Job;
pub(crate) use schedule::schedule;

pub type Point = [f64; 3];

#[derive(Clone, Debug, PartialEq)]
pub enum Geometry {
    Line3(Point, Point),
    ArcXY {
        from: Point,
        to: Point,
        center: [f64; 2],
        ccw: bool,
    },
    Polyline3(Box<[Point]>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Section {
    Fused {
        width: f64,
        height: f64,
    },
    Suspended {
        diameter: f64,
    },
    /// Piecewise constant sample of a varying width/height profile.
    Variable {
        width: f64,
        height: f64,
    },
    /// A vertical wedge swept in XY. The partner covers the same interval.
    ComplementaryRamp {
        pair: usize,
        full_area: f64,
        width: f64,
        fraction: [f64; 2],
    },
}

impl Section {
    pub fn area(self) -> f64 {
        match self {
            Self::Suspended { diameter } => std::f64::consts::FRAC_PI_4 * diameter * diameter,
            Self::Fused { width, height } | Self::Variable { width, height } => {
                bead_cross_section_area_mm2(width, height)
            }
            Self::ComplementaryRamp {
                full_area,
                fraction: [a, b],
                ..
            } => full_area * (0.5 * (a + b)),
        }
    }
    pub fn width(self) -> f64 {
        match self {
            Self::Suspended { diameter } => diameter,
            Self::Fused { width, .. }
            | Self::Variable { width, .. }
            | Self::ComplementaryRamp { width, .. } => width,
        }
    }
    pub(crate) fn planar(role: PathRole, width: f64, height: f64) -> Self {
        match role {
            PathRole::Bridge => Self::Suspended { diameter: width },
            PathRole::ThinWall => Self::Variable { width, height },
            _ => Self::Fused { width, height },
        }
    }
}

pub(crate) fn planar_area(role: PathRole, width: f64, height: f64, bridge_ratio: f64) -> f64 {
    Section::planar(role, width, height).area()
        * if role == PathRole::Bridge {
            bridge_ratio
        } else {
            1.
        }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProcessConstraints {
    pub speed_mm_s: f64,
    pub overhang_band: Option<u8>,
    pub fan_min: u8,
    pub flow_ratio: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backing {
    Bed,
    Layer(usize),
    Anchors,
    Leveling,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feature {
    Planar(PathRole),
    Leveling,
    Finish,
    Tower,
    Purge,
    Custom,
    Reinforcement,
}

#[derive(Clone, Copy, Debug)]
pub struct Source {
    pub region: usize,
    pub tool: usize,
    pub material: usize,
    pub feature: Feature,
    pub backing: Backing,
}

#[derive(Clone, Debug)]
pub struct Operation {
    pub source: Source,
    pub geometry: Geometry,
    pub section: Section,
    pub process: ProcessConstraints,
}

impl Operation {
    /// Cut a straight strand in its local parameter space. Both children inherit
    /// the same process limits, including when traversed in reverse.
    pub fn split_line(&self, t: f64) -> Option<[Self; 2]> {
        let Geometry::Line3(a, b) = self.geometry else {
            return None;
        };
        if !(0. < t && t < 1.) {
            return None;
        }
        let p = std::array::from_fn(|i| a[i] + t * (b[i] - a[i]));
        let mut left = self.clone();
        let mut right = self.clone();
        left.geometry = Geometry::Line3(a, p);
        right.geometry = Geometry::Line3(p, b);
        if let (
            Section::ComplementaryRamp { fraction: l, .. },
            Section::ComplementaryRamp { fraction: r, .. },
        ) = (&mut left.section, &mut right.section)
        {
            l[1] = l[0] + t * (l[1] - l[0]);
            r[0] = l[1];
        }
        Some([left, right])
    }
    pub fn reverse(&mut self) {
        match &mut self.geometry {
            Geometry::Line3(a, b) => std::mem::swap(a, b),
            Geometry::ArcXY { from, to, ccw, .. } => {
                std::mem::swap(from, to);
                *ccw = !*ccw;
            }
            Geometry::Polyline3(points) => points.reverse(),
        }
        if let Section::ComplementaryRamp { fraction, .. } = &mut self.section {
            fraction.reverse();
        }
    }
}

pub(crate) enum Event<'a> {
    Layer(&'a LayerPlan),
    Path(&'a ToolPath),
    Route {
        from: [f64; 2],
        to: [f64; 2],
        speed: f64,
        retract: bool,
    },
    Deposit(Operation),
    Arm(&'a ToolPath),
    Scarf(ScarfPhase),
    Skin(&'a crate::nonplanar::NonPlanarSkin),
    /// Lift, then optionally transfer to the next planar deposition.
    EndSkin(Option<Point>),
    Insert(usize, &'a crate::intent::Window),
    Curve(Operation),
    Cross {
        start: Point,
        clearance: f64,
    },
    Wipe(&'a [Point]),
    Switch {
        slot: usize,
        independent: bool,
    },
    Retract,
    /// Additional E motion between the travel retract and the parked hotend depth.
    ParkDelta(f64),
    Lift(f64),
    CrossTower([f64; 2]),
    RestoreFan,
    Control(Instruction),
}

pub(crate) fn xyz([x, y]: [f64; 2], z: f64) -> Point {
    [x, y, z]
}
