//! Canonical, resolved shape construction IR (serializable to JSON for STEP, drawings, CAM).
//!
//! All lengths are in millimetres (`"mm"`), angles in degrees (except `CablePiece::Arc` /
//! `CablePiece::Helix` `sweep_rad`, which are in radians), and fields follow the Ink sign
//! convention (`< 0` inside, `0` on the surface, `> 0` outside).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Current schema version emitted in [`DocConstruction::schema_version`].
pub const CONSTRUCTION_SCHEMA_VERSION: u32 = 1;

/// Exact 4x4 homogeneous transform matrix in row-major order:
/// `[[r00, r01, r02, tx], [r10, r11, r12, ty], [r20, r21, r22, tz], [0, 0, 0, 1]]`.
/// Maps local point `p` to world point `R * p + t`.
pub type Mat4 = [[f64; 4]; 4];

/// Identity 4x4 transform matrix.
pub const fn mat4_identity() -> Mat4 {
    [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]]
}

/// Coordinate axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    X,
    Y,
    Z,
}

/// Boolean kind for fillet / chamfer edge operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlendBoolean {
    Union,
    Intersect,
}

/// One vertex of a 2D polygon profile (matching Ink's `(polygon (vec (vec x y [bulge [round]]) ...))`).
///
/// `bulge = tan(sweep / 4)` makes the edge from this vertex to the next a circular arc
/// (positive counter-clockwise); `round > 0` rounds the corner at this vertex to radius `round`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PolygonVertex {
    pub x: f64,
    pub y: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub bulge: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub round: f64,
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// Draft specification on a 2D polygon profile over `[z0, z1]`.
///
/// `vertices` define the cross-section at `z = z_ref` (default `0.0`). Each edge wall leans
/// outward by `angles_deg[i]` (degrees, in `(-90, 90)`) as `z` increases from `z_ref`, solved
/// over `z in [z0, z1]` and held straight (constant cross-section) beyond `[z0, z1]`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PolygonDraft {
    pub angles_deg: Vec<f64>,
    pub z0: f64,
    pub z1: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub z_ref: f64,
}

/// End-edge bevel or round treatment on an extrusion along `Axis::Z`.
///
/// - `TopRound` / `TopChamfer` modify only the `end` (`z1`) edge; `start` (`z0`) stays sharp.
/// - `ChamferEnds` independently bevels `start` (`z0`) by `start` and `end` (`z1`) by `end`
///   (`<= 0` disables that end's bevel).
/// - Sizes are true millimetres only when the profile field is a true signed distance (`|∇profile| == 1`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExtrudeEndTreatment {
    TopRound { radius: f64 },
    TopChamfer { size: f64 },
    ChamferEnds { start: f64, end: f64 },
}

/// Sweep cross-section / generator kind.
///
/// - `Profile`: sweeps a 2D `Profile2D` along rotation-minimizing frames (`path-rmf`) with mitred
///   joints and flat ends (continuous on closed loops).
/// - `Tube`: solid circular rod of `radius` with **hemispherical round ends**.
/// - `Pipe`: hollow circular tube of `outer_radius` and `wall` thickness with **flat cut ends**
///   (continuous on closed loops).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SweepKind {
    Profile,
    Tube { radius: f64 },
    Pipe { outer_radius: f64, wall: f64 },
}

/// One analytic piece along a routed cable centerline (exact line, circular arc, or helix fold).
/// `sweep_rad` is in radians (right-handed about `axis`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CablePiece {
    Line { start: [f64; 3], end: [f64; 3] },
    Arc { center: [f64; 3], axis: [f64; 3], radius: f64, start_dir: [f64; 3], sweep_rad: f64 },
    Helix { center: [f64; 3], axis: [f64; 3], radius: f64, start_dir: [f64; 3], sweep_rad: f64, climb: f64 },
}

/// Cross-section of a routed cable.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CableSection {
    Round {
        radius: f64,
    },
    Ribbon {
        width: f64,
        thickness: f64,
        initial_row: [f64; 3],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        end_row: Option<[f64; 3]>,
        folded: bool,
    },
}

/// Resolved 2D profile tree used by `Extrude`, `Revolve`, `Loft`, `Sweep`, and `InfinitePrism`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Profile2D {
    /// Axis-aligned rectangle of full sizes `(width, height)` centered on `(0, 0)`. Exact SDF.
    Rect { width: f64, height: f64 },
    /// Circle of `radius` centered on `(0, 0)`. Exact SDF.
    Circle { radius: f64 },
    /// Rectangle of outer sizes `(width, height)` with corners rounded to `radius`
    /// (`rect(width - 2*r, height - 2*r) - r`). Exact SDF.
    RoundedRect { width: f64, height: f64, radius: f64 },
    /// Annulus between `inner_radius` and `outer_radius` centered on `(0, 0)`. Exact SDF.
    Ring { inner_radius: f64, outer_radius: f64 },
    /// Regular hexagon of width `across_flats` centered on `(0, 0)`, flats facing `+-x` and
    /// corners on the `y` axis. Exact SDF.
    Hexagon { across_flats: f64 },
    /// Stadium slot centered on `(0, 0)`, total width `width` along `y` (end radius `width / 2`)
    /// and total end-to-end length `length` along `x` (`length >= width`). Exact SDF.
    Slot { width: f64, length: f64 },
    /// Closed 2D polygon of straight and circular-arc edges, optionally drafted along `z`.
    Polygon {
        vertices: Vec<PolygonVertex>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        draft: Option<PolygonDraft>,
    },
    /// Linear 2D half-plane `normal · (x, y) - offset` (`< 0` inside). `normal` need not be unit.
    HalfPlane { normal: [f64; 2], offset: f64 },
    /// 2D slab `max(lo - coord, coord - hi)` spanning `[lo, hi]` along `axis` (`X` or `Y`).
    Slab { axis: Axis, lo: f64, hi: f64 },
    /// 2D translation by `offset = [dx, dy]` (`child(x - dx, y - dy)`).
    Translate { child: Box<Profile2D>, offset: [f64; 2] },
    /// 2D counter-clockwise rotation about the origin by `angle_deg` degrees.
    Rotate { child: Box<Profile2D>, angle_deg: f64 },
    /// Uniform 2D scale about the origin: `|factor| * child(p / factor)`.
    /// Negative `factor` also reflects through the origin.
    Scale { child: Box<Profile2D>, factor: f64 },
    /// Reflection across the coordinate plane perpendicular to `axis` (`X` negates `x`, `Y` negates `y`).
    Mirror { child: Box<Profile2D>, axis: Axis },
    /// Invertible 2D affine transform mapping local point `p` to `M * p` (evaluated as `child(M^-1 p)`
    /// without rescaling field magnitude).
    Transform2d { child: Box<Profile2D>, matrix: [[f64; 3]; 3] },
    /// **Positive-half mirror** (`child(|x|, y)` for `X`, `child(x, |y|)` for `Y`): keeps the
    /// `coord >= 0` half of `child` and reflects it onto `coord < 0`, discarding whatever `child`
    /// had on the negative side.
    Symmetric { child: Box<Profile2D>, axis: Axis },
    /// Exact CSG union (`min` of all children).
    Union { children: Vec<Profile2D> },
    /// CSG intersection: `max` when `euclidean == false`, or Euclidean `emax` (`sqrt(sum(c_i^2))`
    /// where multiple children are positive) when `euclidean == true`.
    Intersect {
        children: Vec<Profile2D>,
        #[serde(default, skip_serializing_if = "is_false")]
        euclidean: bool,
    },
    /// Exact CSG subtraction `max(base, -tools[0], -tools[1], ...)`.
    Subtract { base: Box<Profile2D>, tools: Vec<Profile2D> },
    /// Polynomial smooth union (`smooth-union a b radius`, Quilez quadratic blend over `radius`).
    SmoothUnion { a: Box<Profile2D>, b: Box<Profile2D>, radius: f64 },
    /// Polynomial smooth intersection (`smooth-intersect a b radius`).
    SmoothIntersect { a: Box<Profile2D>, b: Box<Profile2D>, radius: f64 },
    /// Polynomial smooth subtraction (`smooth-subtract a b radius`).
    SmoothSubtract { a: Box<Profile2D>, b: Box<Profile2D>, radius: f64 },
    /// Rolling-ball 2D corner fillet (`fillet-union` / `fillet-intersect`) of `radius` and opening
    /// `angle_deg`, optionally restricted to `cap < 0`. Reduces to sharp boolean when `radius <= 0`.
    /// `radius` is true millimetres only when `a` and `b` are true signed distances (`|∇f| == 1`).
    Fillet {
        boolean: BlendBoolean,
        a: Box<Profile2D>,
        b: Box<Profile2D>,
        radius: f64,
        angle_deg: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cap: Option<Box<Profile2D>>,
    },
    /// 45-degree 2D corner chamfer (`chamfer-union` / `chamfer-intersect`) of leg `radius`,
    /// optionally restricted to `cap < 0`. Reduces to sharp boolean when `radius <= 0`.
    /// `radius` is true millimetres only when `a` and `b` are true signed distances (`|∇f| == 1`).
    Chamfer {
        boolean: BlendBoolean,
        a: Box<Profile2D>,
        b: Box<Profile2D>,
        radius: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cap: Option<Box<Profile2D>>,
    },
    /// True geometric Euclidean offset `(offset-shape child radius)` in mm (`radius > 0` grows
    /// with rounded exterior corners; `radius < 0` shrinks with rounded interior corners).
    /// Recorded only when the kernel proves `child`'s distance is exact.
    Offset { child: Box<Profile2D>, radius: f64 },
    /// Algebraic SDF value shift `child(p) + delta` (from `(- child r)` with `delta = -r`, or
    /// `(+ child d)` with `delta = +d`). Keeps sharp corners of `max`-based shapes and shifts the
    /// surface by `-delta / |∇child|` (not a rounded Minkowski offset unless `child` is exact).
    FieldShift { child: Box<Profile2D>, delta: f64 },
    /// Approximate morphological opening by a disc of `radius` (grid-redistanced; optional explicit `cell`).
    Opening {
        child: Box<Profile2D>,
        radius: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cell: Option<f64>,
    },
    /// Explicit user `(tag name child [opaque])` annotation.
    Tag {
        name: String,
        #[serde(default, skip_serializing_if = "is_false")]
        opaque: bool,
        child: Box<Profile2D>,
    },
    /// Explicit fallback for arbitrary custom 2D math fields or non-recordable operations.
    /// `node_id` is the exact graph `NodeId` in `Doc::g` when present in the compiled graph.
    OpaqueField {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node_id: Option<u32>,
        reason: String,
    },
}

impl Profile2D {
    pub fn is_opaque(&self) -> bool {
        matches!(self, Self::OpaqueField { .. })
    }

    pub fn contains_opaque(&self) -> bool {
        let mut stack = vec![self];
        while let Some(node) = stack.pop() {
            match node {
                Self::OpaqueField { .. } => return true,
                Self::Rect { .. }
                | Self::Circle { .. }
                | Self::RoundedRect { .. }
                | Self::Ring { .. }
                | Self::Hexagon { .. }
                | Self::Slot { .. }
                | Self::Polygon { .. }
                | Self::HalfPlane { .. }
                | Self::Slab { .. } => {}
                Self::Translate { child, .. }
                | Self::Rotate { child, .. }
                | Self::Scale { child, .. }
                | Self::Mirror { child, .. }
                | Self::Transform2d { child, .. }
                | Self::Symmetric { child, .. }
                | Self::Offset { child, .. }
                | Self::FieldShift { child, .. }
                | Self::Opening { child, .. }
                | Self::Tag { child, .. } => stack.push(child),
                Self::Union { children } | Self::Intersect { children, .. } => stack.extend(children.iter()),
                Self::Subtract { base, tools } => {
                    stack.push(base);
                    stack.extend(tools.iter());
                }
                Self::SmoothUnion { a, b, .. } | Self::SmoothIntersect { a, b, .. } | Self::SmoothSubtract { a, b, .. } => {
                    stack.push(a);
                    stack.push(b);
                }
                Self::Fillet { a, b, cap, .. } | Self::Chamfer { a, b, cap, .. } => {
                    stack.push(a);
                    stack.push(b);
                    if let Some(c) = cap {
                        stack.push(c);
                    }
                }
            }
        }
        false
    }
}

/// A bounded plane/cone expression, or a standard feature whose field has
/// no v1 primitive. Kept on the original graph leaf so older v1 readers
/// still see an opaque field and can fall back without losing geometry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnalyticField {
    Constant(f64),
    PositiveInfinity,
    Coordinate(Axis),
    Radius(Axis),
    Neg(Box<Self>),
    Abs(Box<Self>),
    Scale(f64, Box<Self>),
    Divide(Box<Self>, f64),
    VaryingRect { width: Box<Self>, height: Box<Self> },
    Add(Box<Self>, Box<Self>),
    Sub(Box<Self>, Box<Self>),
    Min(Box<Self>, Box<Self>),
    Max(Box<Self>, Box<Self>),
    CornerFillet { u: Box<Self>, v: Box<Self>, radius: f64 },
    ThreadIso { diameter: f64, pitch: f64, file: String },
}

/// Resolved 3D shape construction node with exact evaluated parameters and transforms.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ShapeNode {
    // --- Primitives ---
    /// Axis-aligned box of full sizes `[sx, sy, sz]` centered at `center` (origin when omitted). Exact SDF.
    Box {
        size: [f64; 3],
        #[serde(default, skip_serializing_if = "is_zero_vec3")]
        center: [f64; 3],
    },
    /// Box of outer sizes `[sx, sy, sz]` centered on the origin with all edges and corners rounded
    /// to `radius` (`box(sx - 2*r, sy - 2*r, sz - 2*r) - r`). Exact SDF.
    RoundedBox { size: [f64; 3], radius: f64 },
    /// Cylinder along `axis` **centered on the origin**, spanning `[-height/2, +height/2]` with
    /// radius `radius` (unlike `Capsule`, which starts at `0`). Exact SDF.
    Cylinder { axis: Axis, radius: f64, height: f64 },
    /// Sphere of `radius` centered on the origin. Exact SDF.
    Sphere { radius: f64 },
    /// Cone or frustum along `axis` from `z0` (radius `r0`) to `z1` (radius `r1`), with `z0 < z1`. Exact SDF.
    Cone { axis: Axis, r0: f64, r1: f64, z0: f64, z1: f64 },
    /// Torus centered on the origin in the plane perpendicular to `axis`.
    /// Exact for `major_radius >= minor_radius`.
    Torus { axis: Axis, major_radius: f64, minor_radius: f64 },
    /// Capsule along `axis` starting at **`(0, 0, 0)`** and running to `height` along `axis`
    /// (**NOT centered**; `height` may be negative), with hemispherical end caps of `radius`
    /// extending beyond `[min(0, height), max(0, height)]`. Exact SDF.
    Capsule { axis: Axis, height: f64, radius: f64 },
    /// Linear half-space `normal · p - offset` (`< 0` inside). `normal` need not be unit;
    /// distance is exact only when `|normal| == 1`.
    HalfSpace { normal: [f64; 3], offset: f64 },
    /// Axis-aligned slab `max(lo - coord, coord - hi)` spanning `[lo, hi]` along `axis` (`lo <= hi`).
    Slab { axis: Axis, lo: f64, hi: f64 },
    /// Extrusion of a 2D `profile(u, v)` along `axis` over `[start, end]` (`start < end`).
    ///
    /// Uses Ink's cyclic right-handed axis mapping (`std.ink`):
    /// - `Axis::Z`: profile `(x, y)` -> world `(x, y)`, extrude along world `z`.
    /// - `Axis::X`: profile `(x, y)` -> world `(y, z)`, extrude along world `x`.
    /// - `Axis::Y`: profile `(x, y)` -> world **`(z, x)`**, extrude along world `y`
    ///   (profile width `x` maps to world `z`; profile height `y` maps to world `x`).
    Extrude {
        profile: Profile2D,
        axis: Axis,
        start: f64,
        end: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        end_treatment: Option<ExtrudeEndTreatment>,
    },
    /// Unbounded Z-prism of a 2D `profile(x, y)` used directly in 3D (e.g. bare `(circle-2d r)`
    /// or drafted `(polygon pts angles z0 z1)`, which is straight beyond `[z0, z1]` and uncapped).
    InfinitePrism { profile: Profile2D },
    /// Surface of revolution turning `profile(r, y)` around `axis` (`Axis::Z`): profile `x` is
    /// radial distance `r = sqrt(x^2 + y^2) >= 0`, profile `y` is axial height `z`. Terms active
    /// only for `x < 0` are dropped.
    Revolve { profile: Profile2D, axis: Axis },
    /// **Field-blended** loft between `profile0` at `z0` and `profile1` at `z1` (`z0 < z1`):
    /// `max(blend(profile0, profile1, clamp((z - z0) / (z1 - z0), 0, 1)), slab-z(z0, z1))`.
    /// Interpolates SDF values directly in place without centroid transport (not an exact distance).
    Loft { profile0: Profile2D, profile1: Profile2D, z0: f64, z1: f64 },
    /// Polyline sweep (`sweep`, `tube`, or `pipe`); see [`SweepKind`] for end-cap and framing rules.
    Sweep {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<Profile2D>,
        path: Vec<[f64; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        up: Option<[f64; 3]>,
        section_kind: SweepKind,
    },
    /// Analytic routed cable (`routed-wire`, `ribbon-sweep`, `folded-sweep`) made of tangent
    /// `Line`, `Arc`, and `Helix` centerline pieces with a `Round` or `Ribbon` cross-section.
    RoutedCable { pieces: Vec<CablePiece>, section: CableSection },

    // --- Transforms ---
    /// Translation by `offset = [dx, dy, dz]` (`child(p - offset)`).
    Translate { child: Box<ShapeNode>, offset: [f64; 3] },
    /// Right-handed rotation by `angle_deg` degrees about coordinate `axis` through the origin.
    Rotate { child: Box<ShapeNode>, axis: Axis, angle_deg: f64 },
    /// Uniform scale by `factor` about the origin: `|factor| * child(p / factor)`.
    /// Preserves exact Euclidean distance. Negative `factor` also reflects through the origin.
    Scale { child: Box<ShapeNode>, factor: f64 },
    /// Reflection across the coordinate plane perpendicular to `axis` through the origin.
    Mirror { child: Box<ShapeNode>, axis: Axis },
    /// Invertible 3D affine/rigid transform mapping local point `p` to `matrix * p`, evaluated as
    /// `child(matrix^-1 * p)`. Exact distance when `matrix` is rigid (`R^T R = I`); for non-rigid
    /// affine warps, preserves the exact zero level set and sign without rescaling field magnitude.
    Transform4x4 { child: Box<ShapeNode>, matrix: Mat4 },
    /// **Positive-half mirror** (`warp child (abs x) y z` etc.): keeps the half-space `coord >= 0`
    /// and reflects it onto `coord < 0`, replacing whatever `child` had on the negative side.
    Symmetric { child: Box<ShapeNode>, axis: Axis },
    /// **Cell-clipped** finite linear pattern of `count` copies (`i = 0..count`) at `i * step`:
    /// each query point maps to its single nearest copy index `i` along `step` (Voronoi slab
    /// clipping — matches explicit union only when each copy stays inside its cell or is symmetric).
    RepeatLinear { child: Box<ShapeNode>, count: usize, step: [f64; 3] },
    /// **Wedge-clipped** polar pattern of `count` copies around the Z axis (`360 / count` deg):
    /// each query point folds into the wedge `[-180/count, +180/count]` around `+X`. Geometry of
    /// `child` extending outside its wedge is clipped.
    RepeatPolar { child: Box<ShapeNode>, count: usize },

    // --- Booleans & modifiers ---
    /// Exact CSG union (`min` of all children).
    Union { children: Vec<ShapeNode> },
    /// CSG intersection: `max` when `euclidean == false`, or Euclidean `emax` (`sqrt(sum(c_i^2))`
    /// where multiple children are positive) when `euclidean == true`.
    Intersect {
        children: Vec<ShapeNode>,
        #[serde(default, skip_serializing_if = "is_false")]
        euclidean: bool,
    },
    /// Exact CSG subtraction `max(base, -tools[0], -tools[1], ...)`.
    Subtract { base: Box<ShapeNode>, tools: Vec<ShapeNode> },
    /// Polynomial smooth union (`smooth-union a b radius`, Quilez quadratic blend over `radius`).
    SmoothUnion { a: Box<ShapeNode>, b: Box<ShapeNode>, radius: f64 },
    /// Polynomial smooth intersection (`smooth-intersect a b radius`).
    SmoothIntersect { a: Box<ShapeNode>, b: Box<ShapeNode>, radius: f64 },
    /// Polynomial smooth subtraction (`smooth-subtract a b radius`).
    SmoothSubtract { a: Box<ShapeNode>, b: Box<ShapeNode>, radius: f64 },
    /// True geometric Euclidean offset `(offset-shape child radius)` in mm (`radius > 0` grows
    /// with rounded exterior corners; `radius < 0` shrinks with rounded interior corners).
    /// Recorded only when the kernel proves `child`'s distance is exact.
    Offset { child: Box<ShapeNode>, radius: f64 },
    /// Algebraic SDF value shift `child(p) + delta` (from `(- child r)` with `delta = -r`, or
    /// `(+ child d)` with `delta = +d`). Keeps sharp corners of `max`-based shapes and shifts the
    /// surface by `-delta / |∇child|` (not a rounded Minkowski offset unless `child` is exact).
    FieldShift { child: Box<ShapeNode>, delta: f64 },
    /// Hollow wall of `thickness` **centered on `child`'s surface**:
    /// `max(offset-shape(child, thickness/2), -offset-shape(child, -thickness/2))`, extending
    /// `thickness/2` outward and `thickness/2` inward. Recorded only when the kernel proves
    /// both inner offsets of `child` are exact signed distances.
    Shell { child: Box<ShapeNode>, thickness: f64 },
    /// Rolling-ball fillet (`fillet-union` / `fillet-intersect`) of `radius` and corner opening
    /// `angle_deg`, optionally restricted to `cap < 0`. Reduces to sharp boolean when `radius <= 0`.
    /// `radius` is true millimetres only when `a` and `b` are true signed distances (`|∇f| == 1`).
    Fillet {
        boolean: BlendBoolean,
        a: Box<ShapeNode>,
        b: Box<ShapeNode>,
        radius: f64,
        angle_deg: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cap: Option<Box<ShapeNode>>,
    },
    /// 45-degree bevel chamfer (`chamfer-union` / `chamfer-intersect`) of leg `radius`, optionally
    /// restricted to `cap < 0`. Reduces to sharp boolean when `radius <= 0`.
    /// `radius` is true millimetres only when `a` and `b` are true signed distances (`|∇f| == 1`).
    Chamfer {
        boolean: BlendBoolean,
        a: Box<ShapeNode>,
        b: Box<ShapeNode>,
        radius: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cap: Option<Box<ShapeNode>>,
    },
    /// Approximate morphological opening by a ball of `radius` (grid-redistanced; optional explicit `cell`).
    Opening {
        child: Box<ShapeNode>,
        radius: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cell: Option<f64>,
    },
    /// Exact field negation `-child(p)` (inside/outside complement).
    Complement { child: Box<ShapeNode> },
    /// Explicit user `(tag name child [opaque])` annotation.
    Tag {
        name: String,
        #[serde(default, skip_serializing_if = "is_false")]
        opaque: bool,
        child: Box<ShapeNode>,
    },

    /// Explicit fallback for arbitrary custom math fields, STL/grid bakes, nonlinear warps,
    /// space-varying parameters, or degenerate geometry. `node_id` is the exact graph `NodeId`
    /// in `Doc::g` when present in the compiled graph.
    OpaqueField {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node_id: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        analytic: Option<Box<AnalyticField>>,
        reason: String,
    },
}

fn is_zero_vec3(v: &[f64; 3]) -> bool {
    *v == [0.0, 0.0, 0.0]
}

impl ShapeNode {
    pub fn is_opaque(&self) -> bool {
        matches!(self, Self::OpaqueField { .. })
    }

    pub fn contains_opaque(&self) -> bool {
        let mut stack = vec![self];
        while let Some(node) = stack.pop() {
            match node {
                Self::OpaqueField { .. } => return true,
                Self::Box { .. }
                | Self::RoundedBox { .. }
                | Self::Cylinder { .. }
                | Self::Sphere { .. }
                | Self::Cone { .. }
                | Self::Torus { .. }
                | Self::Capsule { .. }
                | Self::HalfSpace { .. }
                | Self::Slab { .. }
                | Self::RoutedCable { .. } => {}
                Self::Extrude { profile, .. } | Self::InfinitePrism { profile } | Self::Revolve { profile, .. } => {
                    if profile.contains_opaque() {
                        return true;
                    }
                }
                Self::Loft { profile0, profile1, .. } => {
                    if profile0.contains_opaque() || profile1.contains_opaque() {
                        return true;
                    }
                }
                Self::Sweep { profile, .. } => {
                    if profile.as_ref().is_some_and(Profile2D::contains_opaque) {
                        return true;
                    }
                }
                Self::Translate { child, .. }
                | Self::Rotate { child, .. }
                | Self::Scale { child, .. }
                | Self::Mirror { child, .. }
                | Self::Transform4x4 { child, .. }
                | Self::Symmetric { child, .. }
                | Self::RepeatLinear { child, .. }
                | Self::RepeatPolar { child, .. }
                | Self::Offset { child, .. }
                | Self::FieldShift { child, .. }
                | Self::Shell { child, .. }
                | Self::Opening { child, .. }
                | Self::Complement { child }
                | Self::Tag { child, .. } => stack.push(child),
                Self::Union { children } | Self::Intersect { children, .. } => stack.extend(children.iter()),
                Self::Subtract { base, tools } => {
                    stack.push(base);
                    stack.extend(tools.iter());
                }
                Self::SmoothUnion { a, b, .. } | Self::SmoothIntersect { a, b, .. } | Self::SmoothSubtract { a, b, .. } => {
                    stack.push(a);
                    stack.push(b);
                }
                Self::Fillet { a, b, cap, .. } | Self::Chamfer { a, b, cap, .. } => {
                    stack.push(a);
                    stack.push(b);
                    if let Some(c) = cap {
                        stack.push(c);
                    }
                }
            }
        }
        false
    }

    pub fn has_tag(&self, target: &str) -> bool {
        let mut stack = vec![self];
        while let Some(node) = stack.pop() {
            match node {
                Self::Tag { name, child, .. } => {
                    if name == target {
                        return true;
                    }
                    stack.push(child);
                }
                Self::Translate { child, .. }
                | Self::Rotate { child, .. }
                | Self::Scale { child, .. }
                | Self::Mirror { child, .. }
                | Self::Transform4x4 { child, .. }
                | Self::Symmetric { child, .. }
                | Self::RepeatLinear { child, .. }
                | Self::RepeatPolar { child, .. }
                | Self::Offset { child, .. }
                | Self::FieldShift { child, .. }
                | Self::Shell { child, .. }
                | Self::Opening { child, .. }
                | Self::Complement { child } => stack.push(child),
                Self::Union { children } | Self::Intersect { children, .. } => stack.extend(children.iter()),
                Self::Subtract { base, tools } => {
                    stack.push(base);
                    stack.extend(tools.iter());
                }
                Self::SmoothUnion { a, b, .. } | Self::SmoothIntersect { a, b, .. } | Self::SmoothSubtract { a, b, .. } => {
                    stack.push(a);
                    stack.push(b);
                }
                Self::Fillet { a, b, cap, .. } | Self::Chamfer { a, b, cap, .. } => {
                    stack.push(a);
                    stack.push(b);
                    if let Some(c) = cap {
                        stack.push(c);
                    }
                }
                _ => {}
            }
        }
        false
    }

    /// True iff this tree actually contains a `ShapeNode::RoutedCable` leaf
    /// (a raw `(tag "routed-cable" ...)` on a non-cable shape does not count).
    pub fn has_routed_cable(&self) -> bool {
        let mut stack = vec![self];
        while let Some(node) = stack.pop() {
            match node {
                Self::RoutedCable { .. } => return true,
                Self::Translate { child, .. }
                | Self::Rotate { child, .. }
                | Self::Scale { child, .. }
                | Self::Mirror { child, .. }
                | Self::Transform4x4 { child, .. }
                | Self::Symmetric { child, .. }
                | Self::RepeatLinear { child, .. }
                | Self::RepeatPolar { child, .. }
                | Self::Offset { child, .. }
                | Self::FieldShift { child, .. }
                | Self::Shell { child, .. }
                | Self::Opening { child, .. }
                | Self::Complement { child }
                | Self::Tag { child, .. } => stack.push(child),
                Self::Union { children } | Self::Intersect { children, .. } => stack.extend(children.iter()),
                Self::Subtract { base, tools } => {
                    stack.push(base);
                    stack.extend(tools.iter());
                }
                Self::SmoothUnion { a, b, .. } | Self::SmoothIntersect { a, b, .. } | Self::SmoothSubtract { a, b, .. } => {
                    stack.push(a);
                    stack.push(b);
                }
                Self::Fillet { a, b, cap, .. } | Self::Chamfer { a, b, cap, .. } => {
                    stack.push(a);
                    stack.push(b);
                    if let Some(c) = cap {
                        stack.push(c);
                    }
                }
                _ => {}
            }
        }
        false
    }
}

/// Named local frame on a body or assembly.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrameConstruction {
    pub name: String,
    pub local: Mat4,
}

/// Named frame on a placed instance, carrying both local and world matrices.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlacedFrameConstruction {
    pub name: String,
    pub local: Mat4,
    pub world: Mat4,
}

/// Parsed ISO metric thread details from `(attr threads ...)`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MetricThreadInfo {
    pub major_mm: f64,
    pub pitch_mm: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub thru: bool,
}

/// Resolved thread annotation anchored to a body's named frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThreadAnnotation {
    pub frame: String,
    pub pattern: String,
    pub spec: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metric: Option<MetricThreadInfo>,
}

/// Resolved material metadata for a body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaterialInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub density: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<serde_json::Value>,
}

/// A specialized body argument. Angle units matter even inside a vector.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum BodyArgument {
    Number(f64, bool),
    Vector(Vec<BodyArgument>),
    /// A closed arithmetic function of its parameters alone.
    Lambda(Vec<String>, String),
    Unsupported,
    Data(serde_json::Value),
}

/// Resolved construction record for one `body` definition.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BodyConstruction {
    /// Arguments of a specialized definition at this pose, including any nested angles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<Vec<BodyArgument>>,
    /// Timing belt in its own plane, [route, width, tooth shift, belt profile] in mm.
    /// Route is ["route", start, circles, end], ["held", circles] or ["loop", circles, teeth].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub belt: Option<serde_json::Value>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<String>,
    pub file: String,
    pub shape: ShapeNode,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frames: Vec<FrameConstruction>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub threads: Vec<ThreadAnnotation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threads_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<MaterialInfo>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attrs: BTreeMap<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_routed_cable: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub folded_sheet: bool,
}

/// Resolved placed instance in an assembly at the evaluated `(ctx, t)`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InstanceConstruction {
    pub path: String,
    pub body: String,
    pub transform: Mat4,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frames: Vec<PlacedFrameConstruction>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub threads: Vec<ThreadAnnotation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threads_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<MaterialInfo>,
}

/// One direct child instance inside an assembly definition.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AssemblyChildConstruction {
    pub name: String,
    pub child: String,
    pub transform: Mat4,
}

/// Resolved assembly metadata.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AssemblyConstruction {
    /// This assembly is the geometry generated for a wiring or harness clause.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub harness: bool,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<String>,
    pub file: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frames: Vec<FrameConstruction>,
    pub children: Vec<AssemblyChildConstruction>,
}

/// Complete resolved construction record for a document (or target) at a pose `(ctx, t)`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DocConstruction {
    /// Values assigned on imports, for labels distinguishing variants of the same product.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub assignments: BTreeMap<String, serde_json::Value>,
    /// Import and data paths as requested beside the source, mapped to Ink's chosen file.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub imports: BTreeMap<std::path::PathBuf, std::path::PathBuf>,
    pub schema_version: u32,
    pub units: String,
    pub pose_s: f64,
    /// Physical Ink sources for consumers verifying a thread substitution,
    /// including intermediate imports, family templates and JSON data.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub thread_sources: Vec<String>,
    pub bodies: Vec<BodyConstruction>,
    pub instances: Vec<InstanceConstruction>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assemblies: Vec<AssemblyConstruction>,
    /// An undefined dimension yields an opaque body. A placement can
    /// still have a finite matrix under the field's value rules. Consumers
    /// must check these diagnostics before using the resolved geometry.
    /// Emit even the empty list so consumers can distinguish a clean
    /// result from older records that omitted scalar diagnostics.
    #[serde(default)]
    pub warnings: Vec<String>,
}

impl DocConstruction {
    pub fn body(&self, name: &str) -> Option<&BodyConstruction> {
        self.bodies.iter().find(|b| b.name == name)
    }

    pub fn instance(&self, path: &str) -> Option<&InstanceConstruction> {
        self.instances.iter().find(|i| i.path == path)
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(self).expect("DocConstruction serializes cleanly")
    }

    pub fn to_json_pretty(&self) -> String {
        serde_json::to_string_pretty(self).expect("DocConstruction serializes cleanly")
    }
}
