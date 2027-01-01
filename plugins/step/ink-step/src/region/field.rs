//! Exact symbolic cone/plane fields (`Affine`, `Field`) and polar/tapered helpers.

use crate::brep_ops::{self as ops, Mat4};
use crate::ink_eval::{ClipItem, ConvexLinearExpr, EvalError, HalfSpaceVal, LinearExpr, Profile2D, Refusal, SlabVal, Val, level, profile_2d_bounds};

use super::{Cone, Region};

pub(super) const EPS: f64 = 1e-12;

/// The most atoms a field holds.
pub const MAX_ATOMS: usize = 64;

/// `rho · |(x, y) - c| + lin(p)`.
#[derive(Clone, Debug, PartialEq)]
pub struct Affine {
    pub rho: f64,
    pub c: [f64; 2],
    pub lin: LinearExpr,
}

/// A 2D outline whose Ink field is one distance across its corners, not a max of atoms.
#[derive(Clone, Debug, PartialEq)]
pub enum Outline {
    /// `rect-2d` / `rounded-rect-2d` about `c`: half sizes and corner radius.
    RoundedRect { c: [f64; 2], half: [f64; 2], r: f64 },
    /// The distance to a ray less `r`: a slot open along `dir`.
    HalfStadium { origin: [f64; 2], dir: [f64; 2], r: f64 },
}

impl Outline {
    fn at(&self, p: [f64; 2]) -> f64 {
        match self {
            Outline::RoundedRect { c, half, r } => {
                let q: [f64; 2] = std::array::from_fn(|k| (p[k] - c[k]).abs() - (half[k] - r));
                q[0].max(0.0).hypot(q[1].max(0.0)) + q[0].max(q[1]).min(0.0) - r
            }
            Outline::HalfStadium { origin, dir, r } => {
                let d = [p[0] - origin[0], p[1] - origin[1]];
                (d[1] * dir[0] - d[0] * dir[1]).hypot((d[0] * dir[0] + d[1] * dir[1]).min(0.0)) - r
            }
        }
    }

    /// The region `self(x, y) + az z + c <= 0`: planes along its straight walls, and cones about
    /// its corners' centres.
    fn sloped(&self, az: f64, k: f64) -> Result<Region, String> {
        let plane = |normal, offset| Region::Clip(ClipItem::HalfSpace(HalfSpaceVal { normal, offset }));
        // |t| + az z + k <= half
        let wall = |t: LinearExpr, half: f64| Region::Clip(ClipItem::Convex(ConvexLinearExpr { abs_terms: vec![(1.0, t)], linear: LinearExpr { a: [0.0, 0.0, az], c: k - half } }));
        let cone = |c: [f64; 2], r: f64| Region::Cone(Cone { thread: None, c, w: 1.0, az, k: k - r });
        Ok(match self {
            Outline::RoundedRect { c, half, r } if az == 0.0 => {
                let half = half.map(|h| h - k);
                if half[0].min(half[1]) <= EPS {
                    return Err("nothing is left of the outline".into());
                }
                let r = (r - k).max(0.0);
                let regions = if r > 0.0 { ops::rounded_rect_2d(2.0 * half[0], 2.0 * half[1], r) } else { ops::rect_2d(2.0 * half[0], 2.0 * half[1]) }?;
                let regions = ops::transform_regions(&regions, |p| cad_values::Vec2::new(p.x + c[0], p.y + c[1]), 0.0, false);
                Region::Profile(Profile2D { regions, exact: (true, true), provenance: vec!["rounded-rect-2d".into()], ..Default::default() })
            }
            Outline::RoundedRect { c, half, r } => {
                let axis = |k: usize| {
                    let mut t = LinearExpr { a: [0.0; 3], c: -c[k] };
                    t.a[k] = 1.0;
                    t
                };
                let inner = half.map(|h| h - r);
                let mut terms = vec![wall(axis(0), half[0]), wall(axis(1), half[1])];
                for sx in [-1.0, 1.0] {
                    for sy in [-1.0, 1.0] {
                        terms.push(Region::Min(vec![
                            plane([sx, 0.0, 0.0], inner[0] + sx * c[0]),
                            plane([0.0, sy, 0.0], inner[1] + sy * c[1]),
                            cone([c[0] + sx * inner[0], c[1] + sy * inner[1]], *r),
                        ]));
                    }
                }
                Region::Max(terms)
            }
            Outline::HalfStadium { r, .. } if az == 0.0 && r - k <= EPS => return Err("nothing is left of the outline".into()),
            Outline::HalfStadium { origin, dir, r } if az == 0.0 => Region::HalfStadium { origin: *origin, dir: *dir, r: r - k },
            Outline::HalfStadium { origin: [ox, oy], dir: [dx, dy], r } => Region::Max(vec![
                wall(LinearExpr { a: [-dy, *dx, 0.0], c: dy * ox - dx * oy }, *r),
                Region::Min(vec![plane([-dx, -dy, 0.0], -(dx * ox + dy * oy)), cone([*ox, *oy], *r)]),
            ]),
        })
    }
}

/// A field that is a max / min tree of [`Affine`] atoms and outlines.
#[derive(Clone, Debug, PartialEq)]
pub enum Field {
    Atom(Affine),
    /// `w · of(x, y) + az · z + c`.
    Outline {
        w: f64,
        of: Outline,
        az: f64,
        c: f64,
    },
    Max(Vec<Field>),
    Min(Vec<Field>),
    /// A field in a rigid frame's coordinates (`world = local · frame`): a profile turned out of
    /// the xy plane by `warp` (a bore along y), its cones about the frame's z.
    Placed(Box<Field>, Mat4),
}

/// Whether `m` is a rigid map (rotation, reflection, translation).
pub(super) fn rigid(m: &Mat4) -> bool {
    (0..3).all(|i| (0..3).all(|j| ((0..3).map(|k| m[i][k] * m[j][k]).sum::<f64>() - if i == j { 1.0 } else { 0.0 }).abs() <= 1e-9))
}

pub(crate) fn refuse(op: &str, why: impl Into<String>) -> Val {
    Val::Opaque(Refusal::new(op, "class-2-unbounded-region", why, "Bound the shape with a slab or a solid, or export mesh via `ink mesh`."))
}

impl Field {
    pub fn radial(c: [f64; 2]) -> Self {
        Field::Atom(Affine { rho: 1.0, c, lin: LinearExpr { a: [0.0; 3], c: 0.0 } })
    }

    pub fn outline(of: Outline) -> Self {
        Field::Outline { w: 1.0, of, az: 0.0, c: 0.0 }
    }

    fn constant(c: f64) -> Field {
        Field::Atom(Affine { rho: 0.0, c: [0.0; 2], lin: LinearExpr { a: [0.0; 3], c } })
    }

    /// The field a value is, where it is one of these: a number, a linear field, `(len2 x y)`
    /// about a point, an exact circle profile (`circle-2d`, the distance to its rim), or a field.
    pub fn of(v: &Val) -> Option<Field> {
        match v {
            Val::Num(c, _) => Some(Field::constant(*c)),
            Val::Linear(l) => Some(Field::Atom(Affine { rho: 0.0, c: [0.0; 2], lin: l.clone() })),
            Val::DistCircle2D { cx, cy } => Some(Field::radial([*cx, *cy])),
            Val::DistRay2D { origin, dir } => Some(Field::outline(Outline::HalfStadium { origin: *origin, dir: *dir, r: 0.0 })),
            Val::Clamped(cl) => {
                let mut t = LinearExpr { a: [0.0; 3], c: 0.0 };
                t.a[cl.axis] = 1.0;
                let t = Field::Atom(Affine { rho: 0.0, c: [0.0; 2], lin: t });
                Some(Field::Min(vec![Field::Max(vec![t, Field::constant(cl.lo)]), Field::constant(cl.hi)]))
            }
            Val::Profile(p) => Field::of_profile(p),
            Val::Field(f) => Some(f.clone()),
            // sum w_i |t_i| + lin is the max over the 2^k signs of sum ±w_i t_i + lin.
            Val::Convex(cv) if cv.abs_terms.len() <= 4 => {
                let k = cv.abs_terms.len();
                Some(Field::Max(
                    (0..1usize << k)
                        .map(|mask| {
                            let mut lin = cv.linear.clone();
                            for (bit, (w, t)) in cv.abs_terms.iter().enumerate() {
                                let sg = if (mask >> bit) & 1 == 0 { *w } else { -*w };
                                for j in 0..3 {
                                    lin.a[j] += sg * t.a[j];
                                }
                                lin.c += sg * t.c;
                            }
                            Field::Atom(Affine { rho: 0.0, c: [0.0; 2], lin })
                        })
                        .collect(),
                ))
            }
            Val::PlacedProfile { profile, frame } => {
                let inner = Field::of(&Val::Profile(profile.clone()))?;
                Some(Field::Placed(Box::new(inner), *frame))
            }
            // A complement's field is the field negated (`neg` of a bore, inside a bevel).
            Val::Neg(inner) => Some(Field::of(inner)?.scale(-1.0)),
            // Planes as written: a half-space `n . p - d`, a slab `max(lo - t, t - hi)`.
            Val::HalfSpace(h) => Some(Field::Atom(half_space_atom(h))),
            Val::Slab(sl) => Some(slab_field(sl)),
            Val::Clip(items) => Some(Field::Max(
                items
                    .iter()
                    .map(|c| match c {
                        ClipItem::HalfSpace(h) => Some(Field::Atom(half_space_atom(h))),
                        ClipItem::Slab(sl) => Some(slab_field(sl)),
                        ClipItem::Convex(cv) => Field::of(&Val::Convex(cv.clone())),
                    })
                    .collect::<Option<_>>()?,
            )),
            _ => None,
        }
    }

    /// A profile's field, where known: the one it carries for its regions, or a round one's.
    pub fn of_profile(p: &Profile2D) -> Option<Field> {
        if p.deferred_blend.is_some() || p.thread_base.is_some() {
            return None;
        }
        if let Some(f) = p.field.as_ref().filter(|f| f.1 == p.regions) {
            return Some(f.0.clone());
        }
        match p.radial {
            Some(crate::class2::Radial::Circle { c, r }) if p.exact == (true, true) => Some(Field::Atom(Affine { rho: 1.0, c, lin: LinearExpr { a: [0.0; 3], c: -r } })),
            _ => None,
        }
    }

    /// The field moved by the rigid map `m` (`world = local · m`): its atoms moved where `m`
    /// keeps the vertical (a turn about z, a move, a mirror), else the field placed in `m`.
    /// `None` for a map that scales or shears (the field would be no distance).
    pub fn placed(self, m: &Mat4) -> Option<Field> {
        if !rigid(m) {
            return None;
        }
        if let Field::Placed(f, inner) = self {
            return Some(Field::Placed(f, ops::mat_mul(&inner, m)));
        }
        let vertical = m[0][2].abs() <= EPS && m[1][2].abs() <= EPS && (m[2][2].abs() - 1.0).abs() <= EPS;
        if !vertical {
            return Some(Field::Placed(Box::new(self), *m));
        }
        // Atoms moved; a field holding a placed part is placed whole instead.
        let whole = self.clone();
        let moved = self.map_atoms(&|a: Affine| {
            let c = [a.c[0] * m[0][0] + a.c[1] * m[1][0] + m[3][0], a.c[0] * m[0][1] + a.c[1] * m[1][1] + m[3][1]];
            let mut lin = LinearExpr { a: [0.0; 3], c: a.lin.c };
            for j in 0..3 {
                lin.a[j] = (0..3).map(|i| a.lin.a[i] * m[i][j]).sum();
            }
            lin.c -= (0..3).map(|j| lin.a[j] * m[3][j]).sum::<f64>();
            Some(Affine { rho: a.rho, c, lin })
        });
        Some(moved.unwrap_or_else(|| Field::Placed(Box::new(whole), *m)))
    }

    /// The field in `frame`'s coordinates, where it holds no cone (a cone's axis is world z).
    fn localized(self, frame: &Mat4) -> Option<Field> {
        self.map_atoms(&|a: Affine| {
            if a.rho.abs() > EPS {
                return None;
            }
            let mut lin = LinearExpr { a: [0.0; 3], c: a.lin.c };
            for i in 0..3 {
                lin.a[i] = (0..3).map(|j| a.lin.a[j] * frame[i][j]).sum();
            }
            lin.c += (0..3).map(|j| a.lin.a[j] * frame[3][j]).sum::<f64>();
            Some(Affine { rho: 0.0, c: [0.0; 2], lin })
        })
    }

    fn map_atoms(self, f: &impl Fn(Affine) -> Option<Affine>) -> Option<Field> {
        Some(match self {
            Field::Atom(a) => Field::Atom(f(a)?),
            Field::Max(fs) => Field::Max(fs.into_iter().map(|x| x.map_atoms(f)).collect::<Option<_>>()?),
            Field::Min(fs) => Field::Min(fs.into_iter().map(|x| x.map_atoms(f)).collect::<Option<_>>()?),
            // Atoms of a placed field are in its frame: a map in world terms does not apply. Nor
            // does a map of atoms to an outline.
            Field::Placed(..) | Field::Outline { .. } => return None,
        })
    }

    pub fn atom_count(&self) -> usize {
        match self {
            Field::Atom(_) => 1,
            Field::Max(fs) | Field::Min(fs) => fs.iter().map(Field::atom_count).sum(),
            Field::Placed(f, _) => f.atom_count(),
            Field::Outline { .. } => 4,
        }
    }

    pub fn has_outline(&self) -> bool {
        match self {
            Field::Atom(_) => false,
            Field::Outline { .. } => true,
            Field::Max(fs) | Field::Min(fs) => fs.iter().any(Field::has_outline),
            Field::Placed(f, _) => f.has_outline(),
        }
    }

    /// Whether it reads x and y alone, in its own axes.
    pub fn is_planar(&self) -> bool {
        match self {
            Field::Atom(a) => a.lin.a[2] == 0.0,
            Field::Outline { az, .. } => *az == 0.0,
            Field::Max(fs) | Field::Min(fs) => fs.iter().all(Field::is_planar),
            Field::Placed(..) => false,
        }
    }

    /// Ink's value at `(x, y)` of a planar field (NaN of any other).
    pub fn at(&self, p: [f64; 2]) -> f64 {
        match self {
            Field::Atom(a) => a.rho * (p[0] - a.c[0]).hypot(p[1] - a.c[1]) + a.lin.a[0] * p[0] + a.lin.a[1] * p[1] + a.lin.c,
            Field::Outline { w, of, c, .. } => w * of.at(p) + c,
            Field::Max(v) => v.iter().map(|g| g.at(p)).fold(f64::NEG_INFINITY, f64::max),
            Field::Min(v) => v.iter().map(|g| g.at(p)).fold(f64::INFINITY, f64::min),
            Field::Placed(..) => f64::NAN,
        }
    }

    /// The most it changes a mm across x and y.
    pub fn lipschitz(&self) -> f64 {
        match self {
            Field::Atom(a) => a.rho.abs() + a.lin.a[0].hypot(a.lin.a[1]),
            Field::Outline { w, .. } => w.abs(),
            Field::Max(v) | Field::Min(v) => v.iter().map(Field::lipschitz).fold(0.0, f64::max),
            Field::Placed(..) => f64::INFINITY,
        }
    }

    /// `a + b`: addition distributes over max and min. `None` when two atoms read the distance
    /// to different axes, or the sum would hold more than [`MAX_ATOMS`] atoms (a field this
    /// big is no chamfer or countersink).
    pub fn add(a: Field, b: Field) -> Option<Field> {
        if a.atom_count().saturating_mul(b.atom_count()) > MAX_ATOMS {
            return None;
        }
        Field::add_unchecked(a, b)
    }

    fn add_unchecked(a: Field, b: Field) -> Option<Field> {
        match (a, b) {
            (Field::Placed(x, f), Field::Placed(y, g)) => {
                if (0..4).all(|i| (0..4).all(|j| (f[i][j] - g[i][j]).abs() <= 1e-9)) {
                    Some(Field::Placed(Box::new(Field::add_unchecked(*x, *y)?), f))
                } else {
                    None
                }
            }
            (Field::Placed(x, f), other) | (other, Field::Placed(x, f)) => {
                let local = other.localized(&f)?;
                Some(Field::Placed(Box::new(Field::add_unchecked(*x, local)?), f))
            }
            (Field::Max(xs), other) | (other @ (Field::Atom(_) | Field::Outline { .. }), Field::Max(xs)) => {
                Some(Field::Max(xs.into_iter().map(|x| Field::add_unchecked(x, other.clone())).collect::<Option<_>>()?))
            }
            (Field::Min(xs), other) | (other, Field::Min(xs)) => Some(Field::Min(xs.into_iter().map(|x| Field::add_unchecked(x, other.clone())).collect::<Option<_>>()?)),
            (Field::Atom(x), Field::Atom(y)) => {
                let (rho, c) = match (x.rho.abs() > EPS, y.rho.abs() > EPS) {
                    (true, true) if (x.c[0] - y.c[0]).abs() > 1e-12 || (x.c[1] - y.c[1]).abs() > 1e-12 => {
                        return None;
                    }
                    (true, _) => (x.rho + y.rho, x.c),
                    (false, _) => (x.rho + y.rho, y.c),
                };
                Some(Field::Atom(Affine { rho, c, lin: LinearExpr { a: std::array::from_fn(|k| x.lin.a[k] + y.lin.a[k]), c: x.lin.c + y.lin.c } }))
            }
            // An outline's wall leans with a term in z alone: planes and cones still.
            (Field::Outline { w, of, az, c }, Field::Atom(x)) | (Field::Atom(x), Field::Outline { w, of, az, c }) => {
                (x.rho.abs() <= EPS && x.lin.a[..2] == [0.0; 2]).then(|| Field::Outline { w, of, az: az + x.lin.a[2], c: c + x.lin.c })
            }
            (Field::Outline { .. }, Field::Outline { .. }) => None,
        }
    }

    /// `s · f`: a negative factor swaps max and min.
    pub fn scale(self, s: f64) -> Field {
        let atom = |a: Affine| Affine { rho: a.rho * s, c: a.c, lin: LinearExpr { a: [a.lin.a[0] * s, a.lin.a[1] * s, a.lin.a[2] * s], c: a.lin.c * s } };
        match self {
            Field::Atom(a) => Field::Atom(atom(a)),
            Field::Max(fs) => {
                let fs = fs.into_iter().map(|f| f.scale(s)).collect();
                if s >= 0.0 { Field::Max(fs) } else { Field::Min(fs) }
            }
            Field::Min(fs) => {
                let fs = fs.into_iter().map(|f| f.scale(s)).collect();
                if s >= 0.0 { Field::Min(fs) } else { Field::Max(fs) }
            }
            Field::Placed(f, m) => Field::Placed(Box::new(f.scale(s)), m),
            Field::Outline { w, of, az, c } => Field::Outline { w: w * s, of, az: az * s, c: c * s },
        }
    }

    /// The value: a number or linear field where it is one, else the field.
    pub fn into_val(self) -> Val {
        match self {
            Field::Atom(a) if a.rho.abs() <= EPS => {
                if a.lin.a == [0.0; 3] {
                    Val::Num(a.lin.c, false)
                } else {
                    Val::Linear(a.lin)
                }
            }
            f => Val::Field(f),
        }
    }

    /// The regions of `fs` less the constants `skip` passes over; a constant it does not
    /// (one that makes the whole everything or nothing) is no region.
    fn regions_but(fs: &[Field], skip: impl Fn(f64) -> bool) -> Result<Vec<Region>, String> {
        let constant = |f: &Field| match f {
            Field::Atom(a) if a.rho.abs() <= EPS && a.lin.a == [0.0; 3] => Some(a.lin.c),
            _ => None,
        };
        let rs: Vec<Region> = fs.iter().filter(|f| !constant(f).is_some_and(&skip)).map(Field::region).collect::<Result<_, _>>()?;
        if rs.is_empty() {
            return Err("a constant field is no region".into());
        }
        Ok(rs)
    }

    /// The region `f <= level`.
    pub fn region(&self) -> Result<Region, String> {
        Ok(match self {
            Field::Atom(a) => {
                let lin = LinearExpr { a: a.lin.a, c: a.lin.c - level() };
                if a.rho.abs() <= EPS {
                    Region::from_clip(ClipItem::HalfSpace(HalfSpaceVal { normal: lin.a, offset: -lin.c }))?
                } else {
                    if lin.a[0].abs() > EPS || lin.a[1].abs() > EPS {
                        return Err("a cone whose field leans in x or y (an oblique cone) is not built".into());
                    }
                    let cone = Cone { thread: None, c: a.c, w: a.rho, az: lin.a[2], k: lin.c };
                    if a.rho > 0.0 { Region::Cone(cone) } else { Region::Neg(Box::new(Region::Cone(Cone { thread: None, c: a.c, w: -a.rho, az: -lin.a[2], k: -lin.c }))) }
                }
            }
            Field::Max(fs) => Region::Max(Field::regions_but(fs, |c| c < level())?),
            Field::Min(fs) => Region::Min(Field::regions_but(fs, |c| c > level())?),
            Field::Placed(f, m) => Region::Placed(Box::new(f.region()?), *m),
            Field::Outline { w, .. } if w.abs() <= EPS => return Err("a constant field is no region".into()),
            Field::Outline { w, of, az, c } => {
                let r = of.sloped(az / w, (c - level()) / w)?;
                if *w > 0.0 { r } else { Region::Neg(Box::new(r)) }
            }
        })
    }
}

fn half_space_atom(h: &HalfSpaceVal) -> Affine {
    Affine { rho: 0.0, c: [0.0; 2], lin: LinearExpr { a: h.normal, c: -h.offset } }
}

fn slab_field(sl: &SlabVal) -> Field {
    let mut lo = LinearExpr { a: [0.0; 3], c: sl.lo };
    lo.a[sl.axis] = -1.0;
    let mut hi = LinearExpr { a: [0.0; 3], c: -sl.hi };
    hi.a[sl.axis] = 1.0;
    let atom = |lin| Field::Atom(Affine { rho: 0.0, c: [0.0; 2], lin });
    Field::Max(vec![atom(lo), atom(hi)])
}

/// `(max c f ...)` of a number and cone / plane fields (a flange's bevel `(max 0 (- z c))`,
/// which starts at z = c): a field, since a number is no region. `None` where it is not that.
pub fn max_with_constant(args: &[Val]) -> Option<Val> {
    if level() != 0.0 || !args.iter().any(|a| matches!(a, Val::Num(..))) {
        return None;
    }
    let fs: Vec<Field> = args.iter().map(Field::of).collect::<Option<_>>()?;
    (fs.iter().map(Field::atom_count).sum::<usize>() <= MAX_ATOMS).then(|| Field::Max(fs).into_val())
}

/// `(rect-2d sx sy)` with sizes linear in space (a recess whose arms taper in z): Ink's field
/// `emax(|x| - sx/2, |y| - sy/2)` is negative exactly where `|x| <= sx/2` and `|y| <= sy/2`,
/// two pairs of planes, so its region is exact. `None` unless a size is linear and the other a
/// number or linear; a refusal off level 0 (its offset rounds, it does not shift the planes).
pub fn tapered_rect(sx: Option<&Val>, sy: Option<&Val>) -> Option<Val> {
    let lin = |v: Option<&Val>| match v {
        Some(Val::Num(c, _)) => Some(LinearExpr { a: [0.0; 3], c: *c }),
        Some(Val::Linear(l)) => Some(l.clone()),
        _ => None,
    };
    if !matches!(sx, Some(Val::Linear(_))) && !matches!(sy, Some(Val::Linear(_))) {
        return None;
    }
    let (lx, ly) = (lin(sx)?, lin(sy)?);
    if level() != 0.0 {
        return Some(refuse("rect-2d", "an offset of a rect-2d whose sizes vary in space is not replayed"));
    }
    let within = |axis: usize, size: LinearExpr| {
        let mut t = LinearExpr { a: [0.0; 3], c: 0.0 };
        t.a[axis] = 1.0;
        Region::Clip(ClipItem::Convex(ConvexLinearExpr { abs_terms: vec![(1.0, t)], linear: LinearExpr { a: size.a.map(|v| -0.5 * v), c: -0.5 * size.c } }))
    };
    Some(Val::Region(Region::Max(vec![within(0, lx), within(1, ly)])))
}

/// The planes `n · p <= 0` bounding copy `i`'s wedge of `n`, within 180/n degrees of its own
/// direction (`repeat-polar`), from exact angles so that neighbours share each plane bit for bit.
fn wedge_planes(n: usize, i: usize) -> Vec<[f64; 3]> {
    let edge = |k: f64| (std::f64::consts::PI * k / n as f64).sin_cos();
    let ((sl, cl), (sh, ch)) = (edge(2.0 * i as f64 - 1.0), edge(2.0 * i as f64 + 1.0));
    if n == 2 { vec![[sl, -cl, 0.0]] } else { vec![[sl, -cl, 0.0], [-sh, ch, 0.0]] }
}

/// A closed solid bounded only by surfaces of revolution about Z is
/// unchanged by the fold. Cutting and rejoining its conics creates seams.
fn axial(body: &solidcore_ops::Body) -> bool {
    use solidcore_record::brep::Surface;
    let Ok((record, _)) = body.to_record() else { return false };
    // SolidCore builds cap axes from points on the rim. A horizontal cap
    // can have a residual z component even on a primitive cylinder.
    let horizontal = |v: &[f64; 3]| v[2].abs() <= EPS * v[0].hypot(v[1]);
    record.faces.iter().all(|face| match &face.surface {
        Surface::Plane { u_axis, v_axis, .. } => horizontal(u_axis) && horizontal(v_axis),
        Surface::PlaneThrough { origin, u_point, v_point } => u_point[2] == origin[2] && v_point[2] == origin[2],
        Surface::Cylinder { frame, .. } | Surface::Cone { frame, .. } | Surface::Torus { frame, .. } => {
            frame.origin[..2] == [0.0; 2] && frame.x_axis[2] == 0.0 && frame.y_axis[2] == 0.0
        }
        Surface::Sphere { frame, .. } => frame.origin[..2] == [0.0; 2],
        Surface::BallPatch { center, .. } => center[..2] == [0.0; 2],
        _ => false,
    })
}

/// Whether `repeat-polar` copies a shape whole: it fits in the first wedge or is axial.
pub fn within_wedge(val: &Val, n: usize) -> bool {
    if n < 2 {
        return true;
    }
    let planes = wedge_planes(n, 0);
    let inside =
        |lo: [f64; 2], hi: [f64; 2]| [[lo[0], lo[1]], [lo[0], hi[1]], [hi[0], lo[1]], [hi[0], hi[1]]].iter().all(|p| planes.iter().all(|n| n[0] * p[0] + n[1] * p[1] <= 1e-9));
    match val {
        Val::Profile(p) => profile_2d_bounds(&p.regions).is_some_and(|(lo, hi)| inside(lo, hi)),
        Val::Solid(s) => s.bodies.iter().all(|body| body.bounds().is_ok_and(|(lo, hi)| inside([lo[0], lo[1]], [hi[0], hi[1]])) || axial(body)),
        Val::Opaque(_) => true,
        _ => false,
    }
}

/// `repeat-polar`'s copies (turned) as Ink draws them: each only in its own wedge, unlike
/// `pattern-polar`'s whole copies, so teeth that reach into their neighbours' wedges (a
/// serrated washer's) are cut where Ink cuts them, by two planes through the axis (a 2D cut of
/// a profile, a clip of a solid or of planes).
pub fn polar_pieces(copies: Vec<Val>) -> Result<Vec<Val>, EvalError> {
    let n = copies.len();
    let mut out = Vec::with_capacity(n);
    for (i, c) in copies.into_iter().enumerate() {
        let mut args = vec![c];
        args.extend(wedge_planes(n, i).into_iter().map(|normal| Val::HalfSpace(HalfSpaceVal { normal, offset: 0.0 })));
        out.push(crate::ink_eval::eval_max(args)?);
    }
    Ok(out)
}
