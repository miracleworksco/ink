//! The tools the author actually used. A construction is a source of candidates,
//! not evidence that a cut reached the stock or that a thread is still exposed.
use super::{AnalyticField as Field, Axis, Profile2D, ShapeNode};
use ink_core::{V3, v3::dot};
use ink_kernel::rigid::Rigid;

/// A feature in its own right-handed model coordinates, placed by `at`.
/// The local Z direction is the tool axis, with `span` along it.
#[derive(Clone, Debug)]
pub struct Feature {
    pub name: Option<String>,
    pub at: Rigid,
    pub span: [f64; 2],
    pub kind: FeatureKind,
    /// The complete cutter is subtracted. No subsequent union can fill it
    /// back in, and no intersection trims the tool itself.
    pub full_cut: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum FeatureKind {
    Bore {
        diameter: f64,
    },
    Recess {
        size: [f64; 2],
        radius: f64,
    },
    /// The standard helix, before any field shift. The sign of the shift
    /// follows the field: subtracting clearance makes a larger void.
    Thread {
        node: u32,
        internal: bool,
        diameter: f64,
        minor: f64,
        pitch: f64,
        shift: f64,
    },
}

fn index(axis: Axis) -> usize {
    match axis {
        Axis::X => 0,
        Axis::Y => 1,
        Axis::Z => 2,
    }
}

fn axial(mut at: Rigid, axis: Axis) -> Rigid {
    for row in &mut at.r {
        row.rotate_left((index(axis) + 1) % 3);
    }
    at
}

fn untagged(mut node: &ShapeNode) -> &ShapeNode {
    while let ShapeNode::Tag { child, .. } = node {
        node = child;
    }
    node
}

/// Limits from a slab, or its two half-spaces as used to trim a helix.
/// Do not infer a thread length from the whole body's extent.
fn z_limits(children: &[ShapeNode]) -> [f64; 2] {
    let (mut low, mut high) = (f64::NEG_INFINITY, f64::INFINITY);
    for child in children {
        match untagged(child) {
            ShapeNode::Slab { axis: Axis::Z, lo, hi } => {
                low = low.max(*lo);
                high = high.min(*hi);
            }
            ShapeNode::OpaqueField { analytic: Some(value), .. } => {
                if let Field::Sub(a, b) = value.as_ref() {
                    match (a.as_ref(), b.as_ref()) {
                        (Field::Constant(z), Field::Coordinate(Axis::Z)) => low = low.max(*z),
                        (Field::Coordinate(Axis::Z), Field::Constant(z)) => high = high.min(*z),
                        _ => {}
                    }
                }
            }
            ShapeNode::HalfSpace { normal: [0., 0., z], offset } if *z > 0. => high = high.min(offset / z),
            ShapeNode::HalfSpace { normal: [0., 0., z], offset } if *z < 0. => low = low.max(offset / z),
            _ => {}
        }
    }
    [low, high]
}

impl ShapeNode {
    /// Visit canonical cuts and metric threads in placed coordinates. Skip
    /// arbitrary warps, scales and patterns rather than reporting a tool at
    /// its untransformed position or assigning a thread by bore diameter.
    pub fn features(&self, placement: Rigid) -> Vec<Feature> {
        use ShapeNode::*;
        let unbounded = [f64::NEG_INFINITY, f64::INFINITY];
        let mut found = Vec::new();
        let mut todo = vec![(self, placement, false, None, unbounded, true)];
        while let Some((node, mut at, cut, name, span, whole)) = todo.pop() {
            let mut emit = |at, span, kind| found.push(Feature { name: name.map(str::to_owned), at, span, kind, full_cut: cut && whole });
            match node {
                Tag { child, name, .. } => todo.push((child, at, cut, Some(name.as_str()), span, whole)),
                Translate { child, offset } => {
                    at.t = at.apply(*offset);
                    todo.push((child, at, cut, name, unbounded, whole));
                }
                Rotate { child, axis, angle_deg } => {
                    let (sin, cos) = match angle_deg.rem_euclid(360.) {
                        0. => (0., 1.),
                        90. => (1., 0.),
                        180. => (0., -1.),
                        270. => (-1., 0.),
                        _ => angle_deg.to_radians().sin_cos(),
                    };
                    let (u, v) = ((index(*axis) + 1) % 3, (index(*axis) + 2) % 3);
                    for row in &mut at.r {
                        (row[u], row[v]) = (cos * row[u] + sin * row[v], cos * row[v] - sin * row[u]);
                    }
                    todo.push((child, at, cut, name, unbounded, whole));
                }
                Mirror { child, axis } => {
                    for row in &mut at.r {
                        row[index(*axis)] *= -1.;
                    }
                    todo.push((child, at, cut, name, unbounded, whole));
                }
                Transform4x4 { child, matrix } => {
                    let col = |j: usize| [matrix[0][j], matrix[1][j], matrix[2][j]];
                    if (0..3).all(|i| (0..3).all(|j| (dot(col(i), col(j)) - f64::from(i == j)).abs() < 1e-10)) {
                        at.t = at.apply(col(3));
                        at.r = at.r.map(|r| std::array::from_fn(|j| dot(r, col(j))));
                        todo.push((child, at, cut, name, unbounded, whole));
                    }
                }
                Union { children } => todo.extend(children.iter().rev().map(|c| (c, at, cut, name, unbounded, whole && cut))),
                Intersect { children, .. } => {
                    let limits = z_limits(children);
                    todo.extend(children.iter().rev().map(|c| (c, at, cut, name, limits, whole && !cut)));
                }
                Subtract { base, tools } => {
                    todo.extend(tools.iter().rev().map(|c| (c, at, !cut, name, unbounded, whole && !cut)));
                    todo.push((base, at, cut, name, unbounded, whole && !cut));
                }
                Complement { child } => todo.push((child, at, !cut, name, span, whole)),
                Cylinder { axis, radius, height } if cut => emit(axial(at, *axis), [-height / 2., height / 2.], FeatureKind::Bore { diameter: radius * 2. }),
                Extrude { axis, profile, start, end, end_treatment: None } if cut => {
                    let kind = match profile {
                        Profile2D::Circle { radius } => FeatureKind::Bore { diameter: radius * 2. },
                        Profile2D::Slot { length, width } => FeatureKind::Recess { size: [*length, *width], radius: width / 2. },
                        Profile2D::Rect { width, height } => FeatureKind::Recess { size: [*width, *height], radius: 0. },
                        Profile2D::RoundedRect { width, height, radius } => FeatureKind::Recess { size: [*width, *height], radius: *radius },
                        _ => continue,
                    };
                    emit(axial(at, *axis), [*start, *end], kind);
                }
                Box { size, center } if cut => {
                    at.t = at.apply(*center);
                    emit(at, [-size[2] / 2., size[2] / 2.], FeatureKind::Recess { size: [size[0], size[1]], radius: 0. });
                }
                FieldShift { .. } | OpaqueField { .. } => {
                    let (leaf, shift) = match node {
                        FieldShift { child, delta } => (untagged(child), *delta),
                        _ => (node, 0.),
                    };
                    if let OpaqueField { node_id: Some(id), analytic: Some(field), .. } = leaf
                        && let Field::ThreadIso { diameter, pitch, .. } = field.as_ref()
                        && *pitch > 0.
                        && *diameter > 0.
                        && span[1] > span[0]
                    {
                        // The flats of std.ink's thread-iso before any field shift.
                        let minor = diameter - 2. * 0.5412659 * pitch;
                        emit(at, span, FeatureKind::Thread { node: *id, internal: cut, diameter: *diameter, minor, pitch: *pitch, shift });
                    }
                }
                _ => {}
            }
        }
        found
    }
}

impl Feature {
    /// Look for opposite phases of a real helix in the finished part. A
    /// construction alone may be buried inside a union or cut away entirely.
    /// This is a feature hint, never evidence of thread fit or tolerance class.
    pub fn exposed_thread(&self, tape: &ink_core::tape::Tape, ctx: &ink_core::eval::Ctx, span: [f64; 2]) -> bool {
        let FeatureKind::Thread { internal, diameter, minor, pitch, shift, .. } = self.kind else { return false };
        let (small, large) = (minor * 0.5 - shift, diameter * 0.5 - shift);
        let available = span[1] - span[0] - pitch / 2.;
        if small <= 0. || available <= 0. {
            return false;
        }
        // At one angle, the minor and major flats follow one another half
        // a pitch apart. Checking both excludes a stationary flat on a shaft.
        // Sweep a turn within each window so an integral number of pitches
        // cannot put all the probes in the same slot.
        let sweep = available.min(pitch);
        let sign = if internal { -1. } else { 1. };
        let delta = pitch * 1e-5;
        [0.5, 0., 1.].into_iter().any(|window| {
            let base = span[0] + (available - sweep) * window;
            (0..8).any(|i| {
                let z = base + sweep * (i as f64 + 0.5) / 8.;
                let (sin, cos) = (std::f64::consts::TAU * z / pitch).sin_cos();
                let wall = |height, radius| {
                    let field = |r: f64| sign * ink_core::eval::eval_point(tape, ctx, self.at.apply([r * cos, r * sin, height]));
                    field(radius - delta) < 0. && field(radius + delta) > 0.
                };
                wall(z, small) && wall(z + pitch / 2., large)
            })
        })
    }

    pub fn cardinal_axis(&self) -> Option<usize> {
        match self.axis().map(f64::abs) {
            [1., 0., 0.] => Some(0),
            [0., 1., 0.] => Some(1),
            [0., 0., 1.] => Some(2),
            _ => None,
        }
    }

    pub fn axis(&self) -> V3 {
        self.at.r.map(|r| r[2])
    }

    /// The tool's span clipped to the stock's enclosing box, in tool coordinates.
    pub fn clipped_span(&self, lo: V3, hi: V3) -> Option<[f64; 2]> {
        let mut span = self.span;
        let axis = self.axis();
        let (mut a, mut b) = (0., 0.);
        for i in 0..3 {
            let (p, q) = ((lo[i] - self.at.t[i]) * axis[i], (hi[i] - self.at.t[i]) * axis[i]);
            a += p.min(q);
            b += p.max(q);
        }
        span[0] = span[0].max(a);
        span[1] = span[1].min(b);
        (span[0] < span[1]).then_some(span)
    }
}
