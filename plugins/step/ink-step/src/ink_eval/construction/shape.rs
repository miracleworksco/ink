//! The supported v1 ShapeNode and Profile2D vocabulary. Both dimensions share the
//! same operations and the same SolidCore builders. An unknown node invalidates
//! the whole body, even in a tool, a cap, or a seemingly redundant union branch.

use super::*;
use serde::Deserialize;

#[derive(Deserialize, PartialEq)]
struct Vertex {
    x: f64,
    y: f64,
    #[serde(default)]
    bulge: f64,
    #[serde(default)]
    round: f64,
}

#[derive(Deserialize, PartialEq)]
struct Draft {
    angles_deg: Vec<f64>,
    z0: f64,
    z1: f64,
    #[serde(default)]
    z_ref: f64,
}

#[derive(Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum End {
    TopRound { radius: f64 },
    TopChamfer { size: f64 },
    ChamferEnds { start: f64, end: f64 },
}

#[derive(Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Section {
    Tube { radius: f64 },
    Pipe { outer_radius: f64, wall: f64 },
    Profile,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Boolean {
    Union,
    Intersect,
}

// Optional exact field on an otherwise opaque v1 leaf. Lower arithmetic
// into plane/cone atoms before taking any zero set. For example, clipping
// a negative constant out of max(x, -1) before adding 2 moves a face.
#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Analytic {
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
    ThreadIso { diameter: f64, pitch: f64, file: PathBuf },
}

impl Analytic {
    fn field(&self) -> Option<Field> {
        use Analytic::*;
        let axis = |a: Axis| Val::Linear(LinearExpr { a: a.unit(), c: 0. });
        let f = match self {
            Constant(k) => Field::of(&num(*k))?,
            Coordinate(a) => Field::of(&axis(*a))?,
            Radius(a) => {
                let [u, v] = match a {
                    Axis::X => [Axis::Y, Axis::Z],
                    Axis::Y => [Axis::Z, Axis::X],
                    Axis::Z => [Axis::X, Axis::Y],
                };
                Field::of(&eval_len2(vec![axis(u), axis(v)]).ok()?)?
            }
            Neg(a) => a.field()?.scale(-1.),
            Abs(a) => {
                let a = a.field()?;
                Field::Max(vec![a.clone(), a.scale(-1.)])
            }
            Scale(k, a) => a.field()?.scale(*k),
            Divide(a, k) if *k != 0. && k.recip().is_finite() => a.field()?.scale(k.recip()),
            Add(a, b) => Field::add(a.field()?, b.field()?)?,
            Sub(a, b) => Field::add(a.field()?, b.field()?.scale(-1.))?,
            Min(a, b) => Field::Min(vec![a.field()?, b.field()?]),
            Max(a, b) => Field::Max(vec![a.field()?, b.field()?]),
            _ => return None,
        };
        // A shifted circle whose radius was consumed cannot supply
        // distances to a later sum. Preserve the source diagnostic.
        if matches!(self, Add(..) | Sub(..)) && matches!(&f, Field::Atom(a) if a.rho > 0. && a.lin.a == [0.; 3] && circle_consumed(-a.lin.c / a.rho)) {
            return None;
        }
        // A vanishing coefficient must not be rounded away by the cone
        // adapter, especially before a second scale or an axial shift.
        fn supported(f: &Field) -> bool {
            match f {
                Field::Atom(a) => a.lin.c.is_finite() && a.lin.a.into_iter().chain([a.rho]).all(|k| k.is_finite() && (k == 0. || k.abs() > 1e-12)),
                Field::Max(v) | Field::Min(v) => v.iter().all(supported),
                Field::Placed(f, _) => supported(f),
                Field::Outline { .. } => true,
            }
        }
        (f.atom_count() <= crate::region::MAX_ATOMS && supported(&f)).then_some(f)
    }

    fn build(&self, ev: &mut InkEvaluator) -> Option<Val> {
        match self {
            Self::PositiveInfinity => Some(num(f64::INFINITY)),
            // emax and max agree at zero only. Accept affine dimensions
            // here and never claim the resulting region is a distance.
            Self::VaryingRect { width, height } => crate::region::tapered_rect(Some(&width.field()?.into_val()), Some(&height.field()?.into_val())),
            Self::ThreadIso { diameter, pitch, file } => {
                if !matches!(ev.thread_mode.as_str(), "tap-drill" | "nominal") {
                    return None;
                }
                let file = file.canonicalize().ok()?;
                ev.eval_primitive("thread-iso", vec![num(*diameter), num(*pitch)], &file).ok()
            }
            Self::CornerFillet { u, v, radius } => corner_fillet(&[u.field()?.into_val(), v.field()?.into_val(), num(*radius)])?.ok(),
            _ => Some(self.field()?.into_val()),
        }
    }
}

type Child = Box<Node>;

#[derive(Deserialize, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Node {
    OpaqueField {
        analytic: Box<Analytic>,
    },
    Box {
        size: [f64; 3],
        #[serde(default)]
        center: [f64; 3],
    },
    RoundedBox {
        size: [f64; 3],
        radius: f64,
    },
    Cylinder {
        axis: Axis,
        radius: f64,
        height: f64,
    },
    Sphere {
        radius: f64,
    },
    Cone {
        axis: Axis,
        r0: f64,
        r1: f64,
        z0: f64,
        z1: f64,
    },
    Torus {
        axis: Axis,
        major_radius: f64,
        minor_radius: f64,
    },
    Capsule {
        axis: Axis,
        height: f64,
        radius: f64,
    },
    Slab {
        axis: Axis,
        lo: f64,
        hi: f64,
    },
    HalfSpace {
        normal: [f64; 3],
        offset: f64,
    },
    HalfPlane {
        normal: [f64; 2],
        offset: f64,
    },
    Circle {
        radius: f64,
    },
    Rect {
        width: f64,
        height: f64,
    },
    RoundedRect {
        width: f64,
        height: f64,
        radius: f64,
    },
    Ring {
        inner_radius: f64,
        outer_radius: f64,
    },
    Hexagon {
        across_flats: f64,
    },
    Slot {
        length: f64,
        width: f64,
    },
    Polygon {
        vertices: Vec<Vertex>,
        draft: Option<Draft>,
    },
    InfinitePrism {
        profile: Child,
    },
    Extrude {
        profile: Child,
        axis: Axis,
        start: f64,
        end: f64,
        end_treatment: Option<End>,
    },
    Revolve {
        profile: Child,
        axis: Axis,
    },
    Loft {
        profile0: Child,
        profile1: Child,
        z0: f64,
        z1: f64,
    },
    Sweep {
        section_kind: Section,
        path: Vec<[f64; 3]>,
        profile: Option<Child>,
        up: Option<[f64; 3]>,
    },
    RoutedCable {
        pieces: Vec<wire::CablePiece>,
        section: wire::CableSection,
    },
    Translate {
        child: Child,
        offset: Vec<f64>,
    },
    Rotate {
        child: Child,
        axis: Option<Axis>,
        angle_deg: f64,
    },
    Scale {
        child: Child,
        factor: f64,
    },
    Mirror {
        child: Child,
        axis: Axis,
    },
    Transform4x4 {
        child: Child,
        matrix: Mat4,
    },
    Transform2d {
        child: Child,
        matrix: [[f64; 3]; 3],
    },
    Symmetric {
        child: Child,
        axis: Axis,
    },
    RepeatLinear {
        child: Child,
        count: usize,
        step: [f64; 3],
    },
    RepeatPolar {
        child: Child,
        count: usize,
    },
    Tag {
        child: Child,
    },
    Union {
        children: Vec<Node>,
    },
    Intersect {
        children: Vec<Node>,
        #[serde(default)]
        euclidean: bool,
    },
    Subtract {
        base: Child,
        tools: Vec<Node>,
    },
    Complement {
        child: Child,
    },
    Offset {
        child: Child,
        radius: f64,
    },
    FieldShift {
        child: Child,
        delta: f64,
    },
    Shell {
        child: Child,
        thickness: f64,
    },
    Fillet {
        boolean: Boolean,
        a: Child,
        b: Child,
        radius: f64,
        angle_deg: f64,
        cap: Option<Child>,
    },
    Chamfer {
        boolean: Boolean,
        a: Child,
        b: Child,
        radius: f64,
        cap: Option<Child>,
    },
}

fn num(x: f64) -> Val {
    Val::Num(x, false)
}
fn vector(v: [f64; 3]) -> Val {
    Val::Vec(v.map(num).into())
}

pub(super) fn build(ev: &mut InkEvaluator, shape: JsonVal) -> Option<Val> {
    // Decode before allocating any B-reps. Unknown fields, openings, smooth CSG,
    // and future operations need the source-aware adapters.
    let tree: Node = serde_json::from_value(shape).ok()?;
    tree.build(ev, 0.)
}

impl Node {
    // Only use a geometric setback or raw field shift where the field metric
    // is known. In particular, a max and an emax agree at zero but can have
    // different positive levels. A plain polygon can have mitred corners.
    fn distance(&self) -> bool {
        use Node::*;
        match self {
            Box { .. }
            | RoundedBox { .. }
            | Sphere { .. }
            | Cylinder { .. }
            | Capsule { .. }
            | Cone { .. }
            | Slab { .. }
            | Rect { .. }
            | RoundedRect { .. }
            | Ring { .. }
            | Circle { .. }
            | Slot { .. }
            | Hexagon { .. } => true,
            OpaqueField { analytic } => matches!(**analytic, Analytic::Coordinate(_)) || matches!(**analytic, Analytic::Neg(ref a) if matches!(**a, Analytic::Coordinate(_))),
            Torus { major_radius, minor_radius, .. } => major_radius >= minor_radius,
            HalfSpace { normal, .. } => (norm3(*normal) - 1.).abs() < 1e-12,
            HalfPlane { normal: [x, y], .. } => (x.hypot(*y) - 1.).abs() < 1e-12,
            Translate { child, .. }
            | Rotate { child, .. }
            | Mirror { child, .. }
            | Scale { child, .. }
            | Tag { child, .. }
            | InfinitePrism { profile: child }
            | Extrude { profile: child, end_treatment: None, .. } => child.distance(),
            _ => false,
        }
    }

    // Below zero, both max and emax are the intersection of the
    // inset operands. A rigid map preserves those levels. Keep raw
    // polygon shifts on the same checked adapter as source replay.
    fn raw_inset(&self) -> bool {
        match self {
            Self::Tag { child, .. } | Self::Transform4x4 { child, .. } | Self::InfinitePrism { profile: child } => child.raw_inset(),
            Self::Intersect { children, .. } => children.iter().all(Self::raw_inset),
            Self::Polygon { draft: None, .. } | Self::Slab { .. } => true,
            _ => false,
        }
    }

    fn placement(&self) -> Option<(&Node, Mat4)> {
        match self {
            Self::Translate { child, offset } => {
                let (x, y, z) = match offset.as_slice() {
                    [x, y] => (*x, *y, 0.),
                    [x, y, z] => (*x, *y, *z),
                    _ => return None,
                };
                Some((child, ops::mat_translate(x, y, z)))
            }
            Self::Rotate { child, axis, angle_deg } => Some((child, ops::mat_rotate_axis(axis.unwrap_or(Axis::Z).unit(), *angle_deg).ok()?)),
            _ => None,
        }
    }

    fn build(&self, ev: &mut InkEvaluator, level: f64) -> Option<Val> {
        use Node::*;
        // Only concrete geometry calls reach eval_primitive. No source parsing,
        // name lookup, std closures, or language evaluation on this path.
        let primitive = |ev: &mut InkEvaluator, name: &str, args: Vec<Val>| {
            let v = if level == 0. { ev.eval_primitive(name, args, Path::new("")).ok()? } else { ev.level_leaf(name, &args, level).ok()?? };
            (!matches!(v, Val::Opaque(_))).then_some(v)
        };
        let place = |v, m: &Mat4| transform_val(v, m).ok();
        let orient = |v, axis: &Axis| match axis {
            Axis::Z => Some(v),
            Axis::X => place(v, &ops::mat_rotate_axis([0., 1., 0.], 90.).ok()?),
            Axis::Y => place(v, &ops::mat_rotate_axis([1., 0., 0.], -90.).ok()?),
        };
        match self {
            OpaqueField { analytic } if level == 0. => analytic.build(ev),
            Box { size, center: [x, y, z] } => {
                let v = primitive(ev, "box", size.map(num).into())?;
                if [*x, *y, *z] == [0.; 3] { Some(v) } else { place(v, &ops::mat_translate(*x, *y, *z)) }
            }
            RoundedBox { size: [x, y, z], radius: r } => primitive(ev, "rounded-box", vec![num(*x), num(*y), num(*z), num(*r)]),
            Cylinder { axis, radius, height } => primitive(ev, ["cylinder-x", "cylinder-y", "cylinder-z"][*axis as usize], vec![num(*radius), num(*height)]),
            Sphere { radius } => primitive(ev, "sphere", vec![num(*radius)]),
            Cone { axis, r0, r1, z0, z1 } => orient(primitive(ev, "cone-z", vec![num(*r0), num(*r1), num(*z0), num(*z1)])?, axis),
            Capsule { axis, height, radius } => orient(primitive(ev, "capsule-z", vec![num(*height), num(*radius)])?, axis),
            Torus { axis, major_radius, minor_radius } => orient(primitive(ev, "torus-z", vec![num(*major_radius), num(*minor_radius)])?, axis),
            Slab { axis, lo, hi } => primitive(ev, ["slab-x", "slab-y", "slab-z"][*axis as usize], vec![num(*lo), num(*hi)]),
            HalfSpace { normal, offset } => Some(Val::HalfSpace(HalfSpaceVal { normal: *normal, offset: offset + level })),
            // v1 drops |nz| <= 1e-12 when projecting a half-space to a
            // profile. For a scaled plane this can lose an entire cap tilt.
            // Retain source validation for non-unit half-planes.
            HalfPlane { normal: [x, y], offset } if self.distance() => Some(Val::HalfSpace(HalfSpaceVal { normal: [*x, *y, 0.], offset: offset + level })),
            Circle { radius } => primitive(ev, "circle-2d", vec![num(*radius)]),
            Rect { width, height } => primitive(ev, "rect-2d", vec![num(*width), num(*height)]),
            RoundedRect { width, height, radius } => primitive(ev, "rounded-rect-2d", vec![num(*width), num(*height), num(*radius)]),
            Slot { length, width } => primitive(ev, "rounded-rect-2d", vec![num(*length), num(*width), num(*width / 2.)]),
            Hexagon { across_flats } => primitive(ev, "hexagon-2d", vec![num(*across_flats)]),
            Ring { inner_radius, outer_radius } => primitive(ev, "ring-2d", vec![num(*inner_radius), num(*outer_radius)]),
            Polygon { vertices, draft: None } if level <= 0. => primitive(ev, "polygon", vec![points(vertices)]),
            InfinitePrism { profile } | Tag { child: profile } => profile.build(ev, level),
            Extrude { profile, axis, start, end, end_treatment } => {
                let kind = ["extrude-x", "extrude-y", "extrude-z"][*axis as usize];
                if level != 0. {
                    if end_treatment.is_some() || !profile.distance() || end - start + 2. * level <= 0. {
                        return None;
                    }
                    let v =
                        offset_extrusion(kind, *start, *end, level, |at| profile.build(ev, at).ok_or_else(|| EvalError::Runtime("unsupported extrusion profile".into()))).ok()?;
                    return matches!(v, Val::Solid(_)).then_some(v);
                }
                // A drafted polygon is uncapped and constant beyond its draft
                // interval. Only build a finite draft when the caps bound it.
                let p = if let Polygon { vertices, draft: Some(d) } = profile.as_ref() {
                    if *start < d.z0 || *end > d.z1 || d.angles_deg.len() != vertices.len() {
                        return None;
                    }
                    let angles = Val::Vec(d.angles_deg.iter().copied().map(num).collect());
                    let v = primitive(ev, "polygon", vec![points(vertices), angles, num(d.z0 - d.z_ref), num(d.z1 - d.z_ref)])?;
                    place(v, &ops::mat_translate(0., 0., d.z_ref))?
                } else {
                    profile.build(ev, 0.)?
                };
                let mut args = vec![p, num(*start), num(*end)];
                if end_treatment.is_some() && (*axis != Axis::Z || !profile.distance()) {
                    return None;
                }
                let kind = match end_treatment {
                    None => kind,
                    Some(End::TopRound { radius }) => {
                        args.push(num(*radius));
                        "extrude-z-round"
                    }
                    Some(End::TopChamfer { size }) => {
                        args.push(num(*size));
                        "extrude-z-chamfer"
                    }
                    Some(End::ChamferEnds { start, end }) => {
                        args.extend([num(*start), num(*end)]);
                        "extrude-z-chamfer-ends"
                    }
                };
                primitive(ev, kind, args)
            }
            Revolve { axis, profile } if level == 0. => {
                let p = profile.build(ev, 0.)?;
                orient(primitive(ev, "revolve-z", vec![p])?, axis)
            }
            Loft { profile0, profile1, z0, z1 } if level == 0. => {
                let args = vec![profile0.build(ev, 0.)?, profile1.build(ev, 0.)?, num(*z0), num(*z1)];
                primitive(ev, "loft-z", args)
            }
            Sweep { section_kind, path, profile, up } if level == 0. => {
                let pts = Val::Vec(path.iter().copied().map(vector).collect());
                match section_kind {
                    Section::Tube { radius } => paths::tube(&[pts, num(*radius)]).ok(),
                    Section::Pipe { outer_radius, wall } => paths::pipe(&[pts, num(*outer_radius), num(*wall)]).ok(),
                    Section::Profile => paths::sweep(&[profile.as_ref()?.build(ev, 0.)?, pts, vector((*up)?)]).ok(),
                }
            }
            RoutedCable { pieces, section } if level == 0. => wire::from_construction(pieces, section, ev.freeform),
            Translate { .. } | Rotate { .. } => {
                let (child, matrix) = self.placement()?;
                place(child.build(ev, level)?, &matrix)
            }
            Mirror { child, axis } => place(child.build(ev, level)?, &ops::mat_mirror_axis(*axis as usize).ok()?),
            Scale { child, factor } if *factor != 0. => place(child.build(ev, level / factor.abs())?, &ops::mat_scale(*factor).ok()?),
            Transform4x4 { child, matrix } => place(child.build(ev, level)?, &rigid(matrix)?),
            Transform2d { child, matrix: [[a, b, x], [c, d, y], [0., 0., 1.]] } => {
                place(child.build(ev, level)?, &rigid(&[[*a, *b, 0., *x], [*c, *d, 0., *y], [0., 0., 1., 0.], [0., 0., 0., 1.]])?)
            }
            Symmetric { child, axis } => symmetric_val(child.build(ev, level)?, *axis as usize).ok(),
            RepeatLinear { child, count, step } if level == 0. => {
                let v = child.build(ev, 0.)?;
                primitive(ev, "repeat-linear", vec![v, num(*count as f64), vector(*step)])
            }
            RepeatPolar { child, count } if level == 0. => {
                let v = child.build(ev, 0.)?;
                primitive(ev, "repeat-polar", vec![v, num(*count as f64)])
            }
            Union { children } if level == 0. => {
                // v1 expands pattern-linear/polar as consecutive placements.
                // Build a repeated child once. Keep every placement and the
                // original boolean order, including the untransformed copy.
                let mut args = Vec::with_capacity(children.len());
                let mut rest = children.as_slice();
                while let Some((first, tail)) = rest.split_first() {
                    rest = tail;
                    let Some((child, matrix)) = first.placement() else {
                        args.push(first.build(ev, 0.)?);
                        continue;
                    };
                    let prototype = child.build(ev, 0.)?;
                    let mut last = matrix;
                    while let Some((next, tail)) = rest.split_first()
                        && let Some((same, matrix)) = next.placement()
                        && same == child
                    {
                        args.push(place(prototype.clone(), &last)?);
                        last = matrix;
                        rest = tail;
                    }
                    args.push(place(prototype, &last)?);
                }
                eval_min(args).ok()
            }
            Intersect { children, euclidean } if level == 0. || (level < 0. && self.raw_inset()) => {
                let args = children.iter().map(|c| c.build(ev, level)).collect::<Option<_>>()?;
                if *euclidean { eval_max_inner(args) } else { eval_max(args) }.ok()
            }
            Subtract { base, tools } if level == 0. => {
                let mut args = vec![base.build(ev, 0.)?];
                for tool in tools {
                    args.push(tool.build(ev, 0.)?)
                }
                eval_subtract(args).ok()
            }
            Complement { child } => eval_neg(vec![child.build(ev, -level)?]).ok(),
            Offset { child, radius } => Some(tag_offset(child.build(ev, level + radius)?, "offset-shape")),
            FieldShift { child, delta } if level == 0. && matches!(child.as_ref(), OpaqueField { analytic } if matches!(**analytic, Analytic::ThreadIso { .. })) => {
                eval_sub(vec![child.build(ev, 0.)?, num(-delta)]).ok()
            }
            FieldShift { child, delta } if child.distance() || (level == 0. && *delta > 0. && child.raw_inset()) => child.build(ev, level - delta),
            Shell { child, thickness } if level == 0. && *thickness > 0. => {
                let half = thickness / 2.;
                let wall = eval_subtract(vec![child.build(ev, half)?, child.build(ev, -half)?]).ok()?;
                Some(tag_offset(wall, "shell"))
            }
            Fillet { boolean, a, b, radius, cap, .. } | Chamfer { boolean, a, b, radius, cap } if level == 0. => {
                // A bevelled body is no distance at its rim, and one everywhere a blend well inside the rim
                // reads. Source replay blends such bodies too: certification says whether the setback was true.
                if *radius > 0. && !ev.certified && !(a.distance() && b.distance()) {
                    return None;
                }
                let mut args = vec![a.build(ev, 0.)?, b.build(ev, 0.)?];
                let union = matches!(boolean, Boolean::Union);
                if *radius <= 0. {
                    return if union { eval_min(args) } else { eval_max(args) }.ok();
                }
                args.push(num(*radius));
                let name = if let Fillet { angle_deg, .. } = self {
                    if *angle_deg != 90. {
                        return None;
                    }
                    args.push(num(*angle_deg));
                    if union { "fillet-union" } else { "fillet-intersect" }
                } else if union {
                    "chamfer-union"
                } else {
                    "chamfer-intersect"
                };
                if let Some(c) = cap {
                    args.push(c.build(ev, 0.)?)
                }
                primitive(ev, name, args)
            }
            _ => None,
        }
    }
}

fn points(vertices: &[Vertex]) -> Val {
    Val::Vec(vertices.iter().map(|v| Val::Vec(vec![num(v.x), num(v.y), num(v.bulge), num(v.round)])).collect())
}
