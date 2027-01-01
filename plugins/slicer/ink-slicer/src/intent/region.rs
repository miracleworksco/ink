//! Recipe geometry. Coordinates are translated once, by the *print's* offset.
//! A bounding box can disprove contact. Only the field can prove clearance
//! inside that box, including between the endpoints of a move.
use super::*;
use crate::SdfField;
use std::{path::Path, sync::Arc};

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Region {
    Box(Volume),
    Sdf(Shape),
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Shape {
    Body {
        #[schemars(length(min = 1))]
        name: String,
    },
    SdfExpr {
        #[schemars(length(min = 1))]
        expr: String,
    },
    Cylinder {
        center: [f64; 2],
        #[schemars(extend("exclusiveMinimum"=0))]
        radius: f64,
        z: [f64; 2],
    },
    /// Union of balls swept along a 3D polyline.
    Tube {
        #[schemars(length(min = 2))]
        points: Vec<Point>,
        #[schemars(extend("exclusiveMinimum"=0))]
        radius: f64,
    },
    /// A planar round-ended slot extruded through a Z interval.
    Slot {
        #[schemars(length(min = 2))]
        points: Vec<[f64; 2]>,
        #[schemars(extend("exclusiveMinimum"=0))]
        radius: f64,
        z: [f64; 2],
    },
    Union {
        a: Box<Region>,
        b: Box<Region>,
    },
    Intersect {
        a: Box<Region>,
        b: Box<Region>,
    },
    Subtract {
        a: Box<Region>,
        b: Box<Region>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Direction {
    Constant([f64; 2]),
    Tangent(Spine),
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Spine {
    #[schemars(length(min = 2))]
    pub spine: Vec<[f64; 2]>,
    #[serde(default)]
    pub offset_mm: f64,
    pub spacing_mm: Option<f64>,
}

fn valid_points<const N: usize>(points: &[[f64; N]]) -> bool {
    points.len() >= 2
        && points.iter().flatten().all(|x| x.is_finite())
        && points.windows(2).all(|ab| ab[0] != ab[1])
}

impl Direction {
    pub(super) fn valid(&self) -> bool {
        match self {
            Self::Constant([x, y]) => x.hypot(*y).is_finite() && x.hypot(*y) > 0.,
            Self::Tangent(s) => {
                valid_points(&s.spine)
                    && s.offset_mm.is_finite()
                    && s.spacing_mm.is_none_or(|v| v.is_finite() && v > 0.)
            }
        }
    }
}

#[derive(Clone, Default)]
pub struct Bodies(pub(super) BTreeMap<String, Arc<SdfField>>);
impl std::fmt::Debug for Bodies {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.0.keys()).finish()
    }
}

impl Recipe {
    pub fn bind_ink_file(
        &mut self,
        path: &Path,
        target: Option<&str>,
        params: &[crate::sdf::Param],
    ) -> Result<()> {
        if self.regions.values().any(Region::needs_body) {
            self.bind(crate::sdf::load_ink_file(path, params)?.0, target, params)?;
        }
        Ok(())
    }
    pub fn bind_ink_str(
        &mut self,
        src: &str,
        name: &str,
        base: &Path,
        target: Option<&str>,
    ) -> Result<()> {
        self.bind(crate::sdf::load_ink_str(src, name, base)?, target, &[])
    }
    fn bind(
        &mut self,
        mut doc: ink_lang::Doc,
        target: Option<&str>,
        params: &[crate::sdf::Param],
    ) -> Result<()> {
        self.bodies.0.clear();
        let items = match target {
            Some(t) => doc.items(t),
            None => doc.default_items(),
        }
        .map_err(SlicerError::InkLoad)?;
        let mut view = doc
            .pose(params, 0.)
            .map_err(SlicerError::InkLoad)?
            .view(doc);
        let mut names = std::collections::BTreeSet::new();
        for r in self.regions.values() {
            r.names(&mut names)
        }
        for name in names {
            let mut found = items.iter().filter(|it| {
                it.label == name
                    || it.label.rsplit('/').next() == Some(name)
                    || it.instance.as_ref().is_some_and(|(body, _)| body == name)
            });
            let Some(it) = found.next() else {
                return Err(invalid(format!("unknown placed body {name}")));
            };
            if found.next().is_some() {
                return Err(invalid(format!(
                    "ambiguous body {name}, use its full instance path"
                )));
            }
            view.all_available(vec![it.clone()], |_| Vec::new())
                .map_err(|e| SlicerError::InkLoad(e.message))?;
            let node = view.doc.placed_field(it);
            let reach = view.reach(node);
            if !reach.whole {
                return Err(invalid("unbounded body region"));
            }
            let tape = view.clipped(node);
            let (lo, hi, _) = ink_kernel::query::bounds(&tape, &view.ctx, reach.lo, reach.hi)
                .ok_or_else(|| invalid("empty body region"))?;
            self.bodies.0.insert(
                name.into(),
                Arc::new(SdfField::from_tape(name, tape, view.ctx.clone(), lo, hi)?),
            );
        }
        self.validate()
    }

    pub(super) fn masks(&self, offset: Point) -> Result<Masks> {
        self.regions
            .iter()
            .map(|(name, r)| Ok((name.clone(), r.resolve(&self.bodies, offset)?)))
            .collect()
    }
}
pub(super) type Masks = BTreeMap<String, Mask>;

#[derive(Clone)]
pub struct Mask {
    pub(super) bounds: Volume,
    node: Arc<Node>,
}
impl std::fmt::Debug for Mask {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mask")
            .field("bounds", &self.bounds)
            .finish_non_exhaustive()
    }
}
impl PartialEq for Mask {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.node, &other.node)
    }
}
enum Node {
    Box,
    Ink(Arc<SdfField>, Point),
    Tube(Vec<Point>, f64, bool),
    Union(Mask, Mask),
    Intersect(Mask, Mask),
    Subtract(Mask, Mask),
}

impl Region {
    fn names<'a>(&'a self, out: &mut std::collections::BTreeSet<&'a str>) {
        use Shape::*;
        if let Self::Sdf(s) = self {
            match s {
                Body { name } => {
                    out.insert(name);
                }
                Union { a, b } | Intersect { a, b } | Subtract { a, b } => {
                    a.names(out);
                    b.names(out)
                }
                _ => {}
            }
        }
    }
    pub(super) fn needs_body(&self) -> bool {
        let mut names = std::collections::BTreeSet::new();
        self.names(&mut names);
        !names.is_empty()
    }
    pub(super) fn resolve(&self, bodies: &Bodies, d: Point) -> Result<Mask> {
        use Shape::*;
        let add = |p: Point| std::array::from_fn(|i| p[i] + d[i]);
        let ink = |f: Arc<SdfField>| {
            let (min, max) = f.bed_bounds();
            let delta = std::array::from_fn(|i| d[i] - f.bed_offset()[i]);
            (Volume { min, max }.translated(delta), Node::Ink(f, delta))
        };
        let tube = |mut pts: Vec<Point>, r: f64, z: Option<[f64; 2]>| -> Result<_> {
            if !r.is_finite() || r <= 0. || pts.iter().flatten().any(|x| !x.is_finite()) {
                return Err(invalid("invalid radius or points"));
            }
            for p in &mut pts {
                *p = add(*p)
            }
            let mut bounds = Volume {
                min: std::array::from_fn(|i| {
                    pts.iter().map(|p| p[i]).fold(f64::INFINITY, f64::min) - r
                }),
                max: std::array::from_fn(|i| {
                    pts.iter().map(|p| p[i]).fold(f64::NEG_INFINITY, f64::max) + r
                }),
            };
            if let Some([lo, hi]) = z {
                bounds.min[2] = lo + d[2];
                bounds.max[2] = hi + d[2]
            }
            Ok((bounds, Node::Tube(pts, r, z.is_some())))
        };
        let (bounds, node) = match self {
            Self::Box(v) => (v.translated(d), Node::Box),
            Self::Sdf(s) => match s {
                Body { name } => ink(bodies
                    .0
                    .get(name)
                    .ok_or_else(|| invalid(format!("bind placed body {name} before planning")))?
                    .clone()),
                SdfExpr { expr } => {
                    // Keep user text inside one expression, never a top-level import or definition.
                    let mut depth = 0i32;
                    for c in expr.chars() {
                        match c {
                            '(' => depth += 1,
                            ')' => depth -= 1,
                            '"' | ';' => {
                                return Err(invalid("expected one numeric Ink expression"));
                            }
                            _ => {}
                        }
                        if depth < 0 {
                            return Err(invalid("unbalanced Ink expression"));
                        }
                    }
                    if depth != 0 {
                        return Err(invalid("unbalanced Ink expression"));
                    }
                    let src = format!("(import \"std\") (body region (shape {expr}))");
                    ink(Arc::new(SdfField::from_ink_str(
                        &src,
                        "region.ink",
                        Path::new("."),
                        None,
                    )?))
                }
                Cylinder {
                    center: [x, y],
                    radius,
                    z,
                } => tube(vec![[*x, *y, 0.]], *radius, Some(*z))?,
                Tube { points, radius } if valid_points(points) => {
                    tube(points.clone(), *radius, None)?
                }
                Slot { points, radius, z } if valid_points(points) => tube(
                    points.iter().map(|&[x, y]| [x, y, 0.]).collect(),
                    *radius,
                    Some(*z),
                )?,
                Tube { .. } | Slot { .. } => return Err(invalid("invalid polyline")),
                Union { a, b } | Intersect { a, b } | Subtract { a, b } => {
                    let (a, b) = (a.resolve(bodies, d)?, b.resolve(bodies, d)?);
                    match s {
                        Union { .. } => (a.bounds.union(b.bounds), Node::Union(a, b)),
                        Intersect { .. } => {
                            (a.bounds.intersection(b.bounds), Node::Intersect(a, b))
                        }
                        _ => (a.bounds, Node::Subtract(a, b)),
                    }
                }
            },
        };
        if !bounds.valid() {
            return Err(invalid("empty or non-finite region"));
        }
        Ok(Mask {
            bounds,
            node: Arc::new(node),
        })
    }
}

impl Volume {
    pub(super) fn intersection(self, b: Self) -> Self {
        Self {
            min: std::array::from_fn(|i| self.min[i].max(b.min[i])),
            max: std::array::from_fn(|i| self.max[i].min(b.max[i])),
        }
    }
    fn union(self, b: Self) -> Self {
        Self {
            min: std::array::from_fn(|i| self.min[i].min(b.min[i])),
            max: std::array::from_fn(|i| self.max[i].max(b.max[i])),
        }
    }
    /// Subdivide only unresolved cells. At the output resolution, uncertainty
    /// counts as contact, never as clearance.
    pub(super) fn certify(self, test: impl Fn(Self) -> Option<bool>) -> bool {
        let mut stack = vec![self];
        for _ in 0..1_000_000 {
            let Some(mut b) = stack.pop() else {
                return true;
            };
            match test(b) {
                Some(true) => continue,
                Some(false) => return false,
                None => {}
            }
            let len = |i: usize| b.max[i] - b.min[i];
            let k = (0..3).max_by(|&i, &j| len(i).total_cmp(&len(j))).unwrap();
            if len(k) <= 0.0001 {
                return false;
            }
            let mut right = b;
            b.max[k] = b.min[k] + len(k) * 0.5;
            right.min[k] = b.max[k];
            stack.extend([right, b]);
        }
        false
    }
}

fn segment_distance(p: Point, a: Point, b: Point) -> f64 {
    let dot = |x: Point, y: Point| (0..3).map(|i| x[i] * y[i]).sum::<f64>();
    let v = std::array::from_fn(|i| b[i] - a[i]);
    let w = std::array::from_fn(|i| p[i] - a[i]);
    let t = if a == b {
        0.
    } else {
        (dot(v, w) / dot(v, v)).clamp(0., 1.)
    };
    (0..3)
        .map(|i| (w[i] - t * v[i]).powi(2))
        .sum::<f64>()
        .sqrt()
}

impl Mask {
    pub(super) fn is_box(&self) -> bool {
        matches!(*self.node, Node::Box)
    }
    pub(super) fn interval(&self, b: Volume) -> [f64; 2] {
        self.offset_interval(b, 0.)
    }
    // Offset XY boundaries on prismatic regions, keeping the layer interval
    // fixed. A 3D field uses its own signed level sets.
    fn offset_interval(&self, b: Volume, inset: f64) -> [f64; 2] {
        let slab = |i: usize| {
            let offset = if i == 2 { 0. } else { inset };
            [
                (self.bounds.min[i] - b.max[i]).max(b.min[i] - self.bounds.max[i]) + offset,
                (self.bounds.min[i] - b.min[i]).max(b.max[i] - self.bounds.max[i]) + offset,
            ]
        };
        let max = |a: [f64; 2], b: [f64; 2]| [a[0].max(b[0]), a[1].max(b[1])];
        match self.node.as_ref() {
            Node::Box => max(max(slab(0), slab(1)), slab(2)),
            Node::Ink(f, d) => {
                let local = |p: Point| std::array::from_fn(|i| p[i] - d[i]);
                if b.min == b.max {
                    return [f.eval(local(b.min)) + inset; 2];
                }
                let v = f.eval_interval_box(local(b.min), local(b.max));
                [v.lo + inset, v.hi + inset]
            }
            Node::Tube(pts, r, flat) => {
                let mut p = std::array::from_fn(|i| (b.min[i] + b.max[i]) * 0.5);
                let n = if *flat {
                    p[2] = pts[0][2];
                    2
                } else {
                    3
                };
                let pad = (0..n)
                    .map(|i| (b.max[i] - b.min[i]).powi(2))
                    .sum::<f64>()
                    .sqrt()
                    * 0.5;
                let dist = if pts.len() == 1 {
                    segment_distance(p, pts[0], pts[0])
                } else {
                    pts.windows(2)
                        .map(|ab| segment_distance(p, ab[0], ab[1]))
                        .fold(f64::INFINITY, f64::min)
                } - r
                    + inset;
                let iv = [dist - pad, dist + pad];
                if *flat { max(iv, slab(2)) } else { iv }
            }
            Node::Union(a, c) => {
                let [l, h] = a.offset_interval(b, inset);
                let [x, y] = c.offset_interval(b, inset);
                [l.min(x), h.min(y)]
            }
            Node::Intersect(a, c) => max(a.offset_interval(b, inset), c.offset_interval(b, inset)),
            Node::Subtract(a, c) => {
                let [l, h] = c.offset_interval(b, -inset);
                max(a.offset_interval(b, inset), [-h, -l])
            }
        }
    }
    pub(crate) fn contains(&self, p: Point) -> bool {
        self.interval(Volume { min: p, max: p })[1] <= 0.
    }
    pub(super) fn overlaps(&self, other: &Self) -> bool {
        if !self.bounds.overlaps(other.bounds) {
            return false;
        }
        if self.is_box() && other.is_box() {
            return true;
        }
        !self.bounds.intersection(other.bounds).certify(|b| {
            let [l, h] = self.interval(b);
            let [x, y] = other.interval(b);
            if l >= 0. || x >= 0. {
                Some(true)
            } else if h < 0. && y < 0. {
                Some(false)
            } else {
                None
            }
        })
    }
}

impl Mask {
    pub(crate) fn on_surface(&self, p: Point) -> bool {
        // The surface scanner returns the midpoint of a 1e-11 mm root bracket.
        let mut low = p;
        low[2] -= 1e-11;
        self.contains(p) || self.contains(low)
    }

    /// Connected portions of a chord, cut at every field crossing, including
    /// holes with both endpoints inside. Refine to below a G-code coordinate.
    pub(super) fn spans(&self, a: Point, b: Point, inset: f64) -> Result<Vec<[f64; 2]>> {
        let mut bounds = self.bounds;
        if self.is_box() {
            for k in 0..2 {
                bounds.min[k] += inset;
                bounds.max[k] -= inset
            }
            if !bounds.valid() {
                return Err(invalid("interlock narrower than two nozzles"));
            }
            return Ok(scene::clip(a, b, bounds)
                .filter(|[l, h]| l < h)
                .into_iter()
                .collect());
        }
        let Some([l, h]) = scene::clip(a, b, bounds) else {
            return Ok(vec![]);
        };
        let at = |t: f64| std::array::from_fn(|i| a[i] + t * (b[i] - a[i]));
        let mut out: Vec<[f64; 2]> = vec![];
        let mut stack = vec![(l, h)];
        let mut fuel = 100_000;
        while let Some((l, h)) = stack.pop() {
            fuel -= 1;
            if fuel == 0 {
                return Err(invalid("unresolved region boundary along chord"));
            }
            let (x, y): (Point, Point) = (at(l), at(h));
            let cell = Volume {
                min: std::array::from_fn(|i| x[i].min(y[i])),
                max: std::array::from_fn(|i| x[i].max(y[i])),
            };
            let [lo, hi] = self.offset_interval(cell, inset);
            if lo > 0. || h <= l {
                continue;
            }
            if hi > 0. {
                if (0..3).any(|i| cell.max[i] - cell.min[i] > 0.00001) {
                    let m = (l + h) * 0.5;
                    stack.extend([(m, h), (l, m)]);
                    continue;
                }
                let p = at((l + h) * 0.5);
                if self.offset_interval(Volume { min: p, max: p }, inset)[1] > 0. {
                    continue;
                }
            }
            if let Some(prev) = out.last_mut()
                && prev[1] == l
            {
                prev[1] = h
            } else {
                out.push([l, h])
            }
        }
        Ok(out)
    }
}
