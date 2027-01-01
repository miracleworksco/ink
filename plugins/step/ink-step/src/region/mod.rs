//! Exact symbolic fields and unbounded regions, built as B-rep only once something bounds them.
//!
//! Catalog parts write chamfers and countersinks as fields: `(* (sqrt 0.5) (+ (circle-2d r)
//! (- z k) c))` is `ρ + z - k + c` scaled, whose region `<= 0` is a cone about a vertical axis;
//! `(- (len2 x y) (+ a (* k (min z (- h z)))))` is the max of two such cones. A [`Field`] keeps
//! these as max / min trees of [`Affine`] atoms `w·ρ + a·p + c` (ρ the distance to a vertical
//! axis), closed under `+`, scaling, `min` and `max`, so their regions are exact.
//!
//! Their regions, and a 2D profile clipped by a half-space in z, are unbounded; a [`Region`]
//! keeps such pieces (with solids, profiles, clips, `min`, `max` and complements) as a tree
//! until its sound bounding box is finite, then builds it inside that box grown by a margin:
//! each unbounded leaf as its part inside the box, so the tree equals the region there, and
//! the region lies inside the box. Faces of the box never reach the result.

mod field;

use std::rc::Rc;

use solidcore_ops::Body;
use solidcore_ops::boolean::{self, BooleanOp};

use crate::brep_ops::{self as ops, Mat4};
use crate::ink_eval::{ClipItem, EvalError, Profile2D, SolidVal, Val, apply_clip_3d, extrude_profile, level, profile_2d_bounds};

pub(crate) use self::field::refuse;
pub use self::field::{Affine, Field, MAX_ATOMS, Outline, max_with_constant, polar_pieces, tapered_rect, within_wedge};
use self::field::{EPS, rigid};

/// The solid cone (or cylinder) `w·ρ + az·z + k <= 0`, `w > 0`, about the vertical axis at `c`.
#[derive(Clone, Debug, PartialEq)]
pub struct Cone {
    pub c: [f64; 2],
    pub w: f64,
    pub az: f64,
    pub k: f64,
    pub thread: Option<Box<crate::ink_eval::ThreadRecord>>,
}

impl Cone {
    /// Its radius at height `z` (negative where it is empty).
    fn radius(&self, z: f64) -> f64 {
        -(self.az * z + self.k) / self.w
    }

    /// The heights at which the point `rho` off its axis is `inside` it (or outside).
    fn beyond(&self, rho: f64, inside: bool) -> Bx {
        let z = -(self.w * rho + self.k) / self.az;
        let mut b = ALL;
        if (self.az > 0.0) == inside {
            b.1[2] = z
        } else {
            b.0[2] = z
        }
        b
    }
}

type Bx = ([f64; 3], [f64; 3]);

pub(crate) const MIN_SLAB_WIDTH: f64 = 1e-9;

const ALL: Bx = ([f64::NEG_INFINITY; 3], [f64::INFINITY; 3]);

fn meet(a: Bx, b: Bx) -> Bx {
    (std::array::from_fn(|k| a.0[k].max(b.0[k])), std::array::from_fn(|k| a.1[k].min(b.1[k])))
}

fn join(a: Bx, b: Bx) -> Bx {
    (std::array::from_fn(|k| a.0[k].min(b.0[k])), std::array::from_fn(|k| a.1[k].max(b.1[k])))
}

fn finite(b: &Bx) -> bool {
    b.0.iter().chain(&b.1).all(|v| v.is_finite())
}

/// A region kept symbolic until bounded.
#[derive(Clone, Debug, PartialEq)]
pub enum Region {
    Solid(SolidVal),
    /// A 2D profile: its prism along z.
    Profile(Profile2D),
    /// A profile repeated without end along x, y or both (std's `repeat-x` / `repeat-y`): one
    /// cell, cut to one period about zero along each repeated axis, and per axis its period and
    /// the centre of the cell it was cut from (`None`: not repeated along that axis).
    Periodic {
        cell: Profile2D,
        periods: [Option<(f64, f64)>; 2],
    },
    /// A 1D slab `[lo, hi]` repeated periodically along `axis` (0=x, 1=y, 2=z) with spacing
    /// `pitch` about `center` (e.g. `sbc-fin-row`, `hotend.ink` heatsink fins).
    PeriodicSlab {
        axis: usize,
        lo: f64,
        hi: f64,
        pitch: f64,
        center: f64,
    },
    /// Unbounded 2D half-stadium `{ hypot(perp, max(0, -along)) <= r }` extruded along z.
    HalfStadium {
        origin: [f64; 2],
        dir: [f64; 2],
        r: f64,
    },
    /// Half-infinite Z cylinder capped with a toroidal fillet shoulder (`collar-screw` head):
    /// `{ hypot(max(0, rho - r_flat), max(0, z_dir*(z - z_shoulder))) <= fillet }`.
    CappedCylZ {
        cx: f64,
        cy: f64,
        r_flat: f64,
        z_shoulder: f64,
        fillet: f64,
        z_dir: f64,
    },
    /// Freeform helical twist of a planar region about Z (`--freeform` `twist-z`).
    Twisted {
        profile: Box<Region>,
        deg_per_mm: f64,
    },
    Clip(ClipItem),
    Cone(Cone),
    Max(Vec<Region>),
    Min(Vec<Region>),
    /// The complement.
    Neg(Box<Region>),
    /// A region in a rigid frame's coordinates (`world = local · frame`).
    Placed(Box<Region>, Mat4),
}

/// Whether a frame's rotation maps each axis onto an axis (± a permutation).
fn axis_aligned(m: &Mat4) -> bool {
    (0..3).all(|i| (0..3).filter(|&j| m[i][j].abs() > EPS).count() == 1 && (0..3).any(|j| (m[i][j].abs() - 1.0).abs() <= 1e-12))
}

/// The box holding `b` (in `m`'s local coordinates) in world coordinates.
fn box_to_world(b: Bx, m: &Mat4) -> Bx {
    let mut out: Bx = ([0.0; 3], [0.0; 3]);
    if axis_aligned(m) {
        for j in 0..3 {
            let i = (0..3).find(|&i| m[i][j].abs() > EPS).unwrap_or(j);
            let (lo, hi) = if m[i][j] > 0.0 { (b.0[i], b.1[i]) } else { (-b.1[i], -b.0[i]) };
            out.0[j] = lo + m[3][j];
            out.1[j] = hi + m[3][j];
        }
        return out;
    }
    if !finite(&b) {
        return ALL;
    }
    out = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for c in 0..8 {
        let q = [if c & 1 == 0 { b.0[0] } else { b.1[0] }, if c & 2 == 0 { b.0[1] } else { b.1[1] }, if c & 4 == 0 { b.0[2] } else { b.1[2] }];
        let p = ops::apply_point(m, q);
        for j in 0..3 {
            out.0[j] = out.0[j].min(p[j]);
            out.1[j] = out.1[j].max(p[j]);
        }
    }
    out
}

/// The box holding world box `b` in `m`'s local coordinates.
fn box_to_local(b: Bx, m: &Mat4) -> Bx {
    // The inverse of a rigid frame: rotation transposed, translation -t·Rᵀ.
    let mut inv: Mat4 = [[0.0; 4]; 4];
    for i in 0..3 {
        for j in 0..3 {
            inv[i][j] = m[j][i];
        }
    }
    for j in 0..3 {
        inv[3][j] = -(0..3).map(|k| m[3][k] * m[j][k]).sum::<f64>();
    }
    inv[3][3] = 1.0;
    box_to_world(b, &inv)
}

impl Region {
    /// The region moved by the rigid map `m`; `None` for a map that scales or shears.
    pub fn placed(self, m: &Mat4) -> Option<Region> {
        if !rigid(m) {
            return None;
        }
        Some(match self {
            Region::Placed(r, inner) => Region::Placed(r, ops::mat_mul(&inner, m)),
            r => Region::Placed(Box::new(r), *m),
        })
    }

    /// Preserve the scale in field algebra. At the boundary to geometry,
    /// normalize every plane, including ones grouped by an inner max.
    fn from_clip(mut clip: ClipItem) -> Result<Region, String> {
        if let ClipItem::HalfSpace(h) = &mut clip {
            (h.normal, h.offset) = crate::math::unit_plane(h.normal, h.offset)?;
        }
        Ok(Region::Clip(clip))
    }

    /// The region a value is, where it is one these can build.
    pub fn of(v: Val) -> Result<Region, Val> {
        let clip = |c| Self::from_clip(c).map_err(|e| refuse("half-space", e));
        Ok(match v {
            Val::Solid(s) => Region::Solid(s),
            Val::Profile(p) => Region::Profile(p),
            Val::Slab(s) => Region::Clip(ClipItem::Slab(s)),
            Val::HalfSpace(h) => clip(ClipItem::HalfSpace(h))?,
            Val::Clip(cs) => Region::Max(cs.into_iter().map(clip).collect::<Result<_, _>>()?),
            Val::Region(r) => r,
            Val::Neg(inner) => Region::Neg(Box::new(Region::of(*inner)?)),
            Val::PlacedProfile { profile, frame } => Region::Placed(Box::new(Region::Profile(profile)), frame),
            Val::Opaque(r) => return Err(Val::Opaque(r)),
            v @ (Val::Linear(_) | Val::Convex(_) | Val::Field(_) | Val::DistCircle2D { .. }) => {
                let f = match &v {
                    Val::Convex(cv) => {
                        let mut cv = cv.clone();
                        cv.linear.c -= level();
                        return Ok(Region::Clip(ClipItem::Convex(cv)));
                    }
                    _ => Field::of(&v).ok_or_else(|| refuse("region", "not a field"))?,
                };
                f.region().map_err(|e| refuse("region", e))?
            }
            other => return Err(refuse("region", format!("{other:?} is not a region these build"))),
        })
    }

    /// A box holding the region (infinite where unknown).
    fn bounds(&self) -> Bx {
        self.bounds_in(ALL)
    }

    /// A box holding the part of the region inside `outer` (infinite where unknown). A max
    /// passes what each term bounds to the others, so a plane leaning on bounded axes bounds
    /// the rest: a tilted plate clipped by a ring is finite although neither is alone.
    fn bounds_in(&self, outer: Bx) -> Bx {
        match self {
            Region::Clip(ClipItem::HalfSpace(h)) => halfspaces_bound(&[(h.normal, h.offset)], outer),
            Region::Clip(ClipItem::Convex(cv)) => halfspaces_bound(&cv.halfspaces(), outer),
            Region::Min(rs) => rs.iter().map(|r| r.bounds_in(outer)).filter(|b| (0..3).all(|k| b.0[k] <= b.1[k])).reduce(join).map_or(outer, |b| meet(b, outer)),
            Region::Max(rs) => {
                // Plane clips bound together what none bounds alone: a strip turned off the axes
                // and the two planes capping its ends.
                let mut hs = Vec::new();
                let mut clips = 0;
                for r in rs {
                    match r {
                        Region::Clip(ClipItem::HalfSpace(h)) => hs.push((h.normal, h.offset)),
                        Region::Clip(ClipItem::Convex(cv)) => hs.extend(cv.halfspaces()),
                        _ => continue,
                    }
                    clips += 1;
                }
                let mut b = if clips > 1 { meet(outer, halfspaces_bound(&hs, outer)) } else { outer };
                for _ in 0..4 {
                    let before = b;
                    for r in rs {
                        b = meet(b, r.bounds_in(b));
                    }
                    if before == b {
                        break;
                    }
                }
                b
            }
            // w·ρ + az·z + k <= 0: past no height where even its axis is outside, and no wider
            // than at the heights it is held between.
            Region::Cone(c) if c.az.abs() > EPS => {
                let b = meet(outer, c.beyond(0.0, true));
                if b.0[2].is_finite() && b.1[2].is_finite() {
                    let rr = c.radius(b.0[2]).max(c.radius(b.1[2])).max(0.0);
                    meet(b, ([c.c[0] - rr, c.c[1] - rr, f64::NEG_INFINITY], [c.c[0] + rr, c.c[1] + rr, f64::INFINITY]))
                } else {
                    b
                }
            }
            // Outside a cone, held within a width: past the height its rim there is at.
            Region::Neg(r) if matches!(&**r, Region::Cone(c) if c.az.abs() > EPS) && (0..2).all(|k| outer.0[k].is_finite() && outer.1[k].is_finite()) => {
                let Region::Cone(c) = &**r else { unreachable!() };
                let far = |k: usize| (outer.0[k] - c.c[k]).abs().max((outer.1[k] - c.c[k]).abs());
                meet(outer, c.beyond(far(0).hypot(far(1)), false))
            }
            Region::Placed(r, m) => meet(box_to_world(r.bounds_in(box_to_local(outer, m)), m), outer),
            _ => meet(self.own_bounds(), outer),
        }
    }

    /// A box holding the region, from its own terms alone.
    fn own_bounds(&self) -> Bx {
        match self {
            Region::Solid(s) => s
                .bodies
                .iter()
                .fold(None, |acc: Option<Bx>, b| {
                    let bb = b.bounds().ok()?;
                    Some(acc.map_or(bb, |a| join(a, bb)))
                })
                .unwrap_or(ALL),
            Region::Profile(p) => match profile_2d_bounds(&p.regions) {
                Some((lo, hi)) => ([lo[0], lo[1], f64::NEG_INFINITY], [hi[0], hi[1], f64::INFINITY]),
                None => ALL,
            },
            // Bounded across a row, as its cell is; unbounded along it.
            Region::Periodic { cell, periods } => match profile_2d_bounds(&cell.regions) {
                Some((lo, hi)) => {
                    let mut b = ALL;
                    for k in (0..2).filter(|&k| periods[k].is_none()) {
                        (b.0[k], b.1[k]) = (lo[k], hi[k]);
                    }
                    b
                }
                None => ALL,
            },
            Region::HalfStadium { origin: [ox, oy], dir: [dx, dy], r } => {
                let mut b = ALL;
                if dx.abs() <= EPS && dy.abs() > 1.0 - EPS {
                    b.0[0] = ox - r;
                    b.1[0] = ox + r;
                    if *dy > 0.0 {
                        b.0[1] = oy - r;
                    } else {
                        b.1[1] = oy + r;
                    }
                } else if dy.abs() <= EPS && dx.abs() > 1.0 - EPS {
                    b.0[1] = oy - r;
                    b.1[1] = oy + r;
                    if *dx > 0.0 {
                        b.0[0] = ox - r;
                    } else {
                        b.1[0] = ox + r;
                    }
                }
                b
            }
            Region::CappedCylZ { cx, cy, r_flat, z_shoulder, fillet, z_dir } => {
                let r = r_flat + fillet;
                let (zlo, zhi) = if *z_dir > 0.0 { (f64::NEG_INFINITY, z_shoulder + fillet) } else { (z_shoulder - fillet, f64::INFINITY) };
                ([cx - r, cy - r, zlo], [cx + r, cy + r, zhi])
            }
            Region::Clip(ClipItem::Slab(s)) => {
                let mut b = ALL;
                b.0[s.axis] = s.lo;
                b.1[s.axis] = s.hi;
                b
            }
            Region::Cone(c) if c.az.abs() <= EPS => {
                let r = c.radius(0.0);
                ([c.c[0] - r, c.c[1] - r, f64::NEG_INFINITY], [c.c[0] + r, c.c[1] + r, f64::INFINITY])
            }
            _ => ALL,
        }
    }

    /// True when the region's bounding box is provably empty (e.g. an intersection
    /// of disjoint half-spaces or a copy outside its `repeat-linear` cell).
    pub(crate) fn is_empty(&self) -> bool {
        let b = self.bounds();
        (0..3).any(|k| b.0[k] > b.1[k] || (b.0[k].is_finite() && b.1[k].is_finite() && b.1[k] - b.0[k] <= 1e-12))
    }

    /// The region as a value: a solid once its box is finite, else kept as a region.
    pub fn into_val(self) -> Result<Val, EvalError> {
        if let Region::Solid(s) = self {
            return Ok(Val::Solid(s));
        }
        let b = self.bounds();
        if !finite(&b) {
            return Ok(Val::Region(self));
        }
        if (0..3).any(|k| b.0[k] > b.1[k]) {
            return Err(EvalError::Runtime("the shape is empty".into()));
        }
        let diag = (0..3).map(|k| (b.1[k] - b.0[k]).powi(2)).sum::<f64>().sqrt();
        let m = 1.0 + 0.05 * diag;
        let bx: Bx = (std::array::from_fn(|k| b.0[k] - m), std::array::from_fn(|k| b.1[k] + m));
        let mut provenance = Vec::new();
        let mut threads = Vec::new();
        self.collect(&mut provenance, &mut threads);
        let body = self.build(&bx)?.ok_or_else(|| EvalError::Runtime("the shape is empty".into()))?;
        let self_bounded = matches!(&self, Region::Max(rs) if rs.iter().any(|r| matches!(r, Region::Solid(_))));
        let body = if self_bounded { body } else { inter(body, make_box(&bx)?)?.ok_or_else(|| EvalError::Runtime("the shape is empty".into()))? };
        provenance.push("region".into());
        let prism = self.prism(&b).map(Rc::new);
        Ok(Val::Solid(SolidVal { prism, ..SolidVal::single(body, provenance, threads) }))
    }

    /// The prism a region is, where it is one profile cut only in z: its regions and z range.
    fn prism(&self, b: &Bx) -> Option<(Vec<cad_values::Region2>, f64, f64)> {
        let Region::Max(rs) = self else { return None };
        let mut profile = None;
        for r in rs {
            match r {
                Region::Profile(p) if profile.is_none() && p.deferred_blend.is_none() => profile = Some(p),
                Region::Clip(c) if axis_clip(c).is_some_and(|(k, ..)| k == 2) => {}
                _ => return None,
            }
        }
        Some((profile?.regions.clone(), b.0[2], b.1[2]))
    }

    pub(crate) fn collect(&self, prov: &mut Vec<String>, threads: &mut Vec<crate::ink_eval::ThreadRecord>) {
        match self {
            Region::Solid(s) => {
                prov.extend(s.provenance.iter().cloned());
                threads.extend(s.threads.iter().cloned());
            }
            Region::Profile(p) | Region::Periodic { cell: p, .. } => {
                prov.extend(p.provenance.iter().cloned());
                threads.extend(p.threads.iter().cloned());
            }
            Region::Cone(c) => {
                prov.push("cone".into());
                threads.extend(c.thread.as_deref().cloned());
            }
            Region::HalfStadium { .. } => prov.push("half-stadium".into()),
            Region::CappedCylZ { .. } => prov.push("capped-cyl-z".into()),
            Region::PeriodicSlab { .. } => prov.push("periodic-slab".into()),
            Region::Twisted { profile, .. } => {
                profile.collect(prov, threads);
                prov.push("freeform".into());
                prov.push("twist-z".into());
            }
            Region::Clip(_) => {}
            Region::Max(rs) | Region::Min(rs) => rs.iter().for_each(|r| r.collect(prov, threads)),
            Region::Neg(r) | Region::Placed(r, _) => r.collect(prov, threads),
        }
    }

    /// The region inside `bx` (`None` if empty there); outside it, anything.
    fn build(&self, bx: &Bx) -> Result<Option<Body>, EvalError> {
        match self {
            Region::Solid(s) => {
                let bodies = s.bodies.iter().map(|b| b.copy().map_err(|e| EvalError::Runtime(e.to_string()))).collect::<Result<Vec<_>, _>>()?;
                Ok(Some(if bodies.len() == 1 {
                    bodies.into_iter().next().unwrap()
                } else {
                    boolean::union_all(bodies).map_err(|e| EvalError::Runtime(format!("region union: {e}")))?
                }))
            }
            Region::Periodic { cell, periods } => {
                let regs = periodic_copies(cell, periods, [bx.0[0], bx.0[1]], [bx.1[0], bx.1[1]]).map_err(EvalError::Runtime)?;
                if regs.is_empty() {
                    return Ok(None);
                }
                ops::extrude_regions(&regs, 'z', bx.0[2], bx.1[2]).map(Some).map_err(EvalError::Runtime)
            }
            Region::PeriodicSlab { axis, lo, hi, pitch, center } => {
                let first = ((bx.0[*axis] - *center) / *pitch - 0.5).ceil();
                let last = ((bx.1[*axis] - *center) / *pitch + 0.5).floor();
                if !(first.is_finite() && last.is_finite()) || last - first + 1.0 > 4096.0 {
                    return Err(EvalError::Runtime("periodic slab requires at most 4096 cells".into()));
                }
                let mut boxes = Vec::new();
                let count = (last - first + 1.0).max(0.0) as usize;
                for i in 0..count {
                    let m = first + i as f64;
                    let a = (*center + m * *pitch + *lo).max(bx.0[*axis]);
                    let b = (*center + m * *pitch + *hi).min(bx.1[*axis]);
                    if b - a <= MIN_SLAB_WIDTH {
                        // Only the padded work box can trim a slab we ignore.
                        // Translation can round even a wider local cut down.
                        if a > bx.0[*axis] && b < bx.1[*axis] {
                            return Err(EvalError::Refused(crate::ink_eval::Refusal::new(
                                "warp",
                                "class-2-cell-repeat",
                                "The repeated cut is too thin after placement.",
                                "Use a wider cut or move the design closer to the origin.",
                            )));
                        }
                        continue;
                    }
                    let mut sb = *bx;
                    sb.0[*axis] = a;
                    sb.1[*axis] = b;
                    boxes.push(make_box(&sb)?);
                }
                if boxes.is_empty() {
                    return Ok(None);
                }
                if boxes.len() == 1 {
                    return Ok(boxes.into_iter().next());
                }
                boolean::union_all(boxes).map(Some).map_err(|e| EvalError::Runtime(format!("periodic slab union: {e}")))
            }
            Region::Twisted { profile, deg_per_mm } => build_twisted(profile, *deg_per_mm, bx),
            Region::HalfStadium { origin, dir, r } => {
                let regs = half_stadium_in_bounds(*origin, *dir, *r, [bx.0[0], bx.0[1]], [bx.1[0], bx.1[1]]).map_err(EvalError::Runtime)?;
                if regs.is_empty() {
                    return Ok(None);
                }
                ops::extrude_regions(&regs, 'z', bx.0[2], bx.1[2]).map(Some).map_err(EvalError::Runtime)
            }
            Region::CappedCylZ { cx, cy, r_flat, z_shoulder, fillet, z_dir } => {
                let (zlo, zhi) = if *z_dir > 0.0 { (bx.0[2], bx.1[2].min(z_shoulder + fillet)) } else { (bx.0[2].max(z_shoulder - fillet), bx.1[2]) };
                if zhi <= zlo + 1e-9 {
                    return Ok(None);
                }
                ops::prim_capped_cyl_z([*cx, *cy], *r_flat, *z_shoulder, *fillet, *z_dir, zlo, zhi).map(Some).map_err(EvalError::Runtime)
            }
            Region::Profile(p) => extrude_profile(p, 'z', bx.0[2], bx.1[2], None).map(Some),
            Region::Clip(c) if axis_clip(c).is_some() => {
                let (k, lo, hi) = axis_clip(c).unwrap_or((0, f64::NEG_INFINITY, f64::INFINITY));
                let mut b = *bx;
                b.0[k] = b.0[k].max(lo);
                b.1[k] = b.1[k].min(hi);
                if b.1[k] - b.0[k] <= 1e-12 {
                    return Ok(None);
                }
                make_box(&b).map(Some)
            }
            Region::Clip(c) => match apply_clip_3d(make_box(bx)?, c) {
                Ok(b) => Ok(Some(b)),
                Err(EvalError::Runtime(m)) if m.contains("empty") => Ok(None),
                Err(e) => Err(e),
            },
            Region::Cone(c) => cone_body(c, bx),
            Region::Max(rs) => {
                let own = self.bounds();
                let (zlo, zhi) = (own.0[2].max(bx.0[2]), own.1[2].min(bx.1[2]));
                if zhi - zlo <= 1e-12 {
                    return Ok(None);
                }
                if let Some(body) = build_prism_max(rs, bx, zlo, zhi)? {
                    return Ok(body);
                }
                let has_profile = rs.iter().any(|r| matches!(r, Region::Profile(_)));
                let mut built: Vec<Body> = Vec::new();
                let mut order: Vec<&Region> = Vec::new();
                for r in rs {
                    match r {
                        Region::Profile(p) => built.push(extrude_profile(p, 'z', zlo, zhi, None)?),
                        Region::Clip(c) if has_profile && axis_clip(c).is_some_and(|(k, ..)| k == 2) => {}
                        other => order.push(other),
                    }
                }
                order.sort_by_key(|r| match r {
                    Region::Solid(_) => 0,
                    Region::Profile(_) => 1,
                    Region::Neg(_) => 3,
                    _ => 2,
                });
                let mut acc: Option<Body> = None;
                for b in built {
                    acc = match acc {
                        None => Some(b),
                        Some(a) => match inter(a, b)? {
                            Some(x) => Some(x),
                            None => return Ok(None),
                        },
                    };
                }
                for r in order {
                    // A cut flush with a turned wall can defeat an intersection
                    // with its boxed complement. Only skip the cut if SolidCore
                    // proves the two interiors disjoint. Unknown still cuts.
                    if let Region::Neg(tool) = r
                        && let Some(stock) = acc.take()
                    {
                        acc = match tool.build(bx)? {
                            None => Some(stock),
                            Some(cut) if matches!(stock.interiors_disjoint(&cut), Ok(Some(true))) => Some(stock),
                            Some(cut) => ops::boolean_past_rims(&stock, &cut, BooleanOp::Subtract).map_err(|e| EvalError::Runtime(format!("region cut: {e}")))?,
                        };
                        if acc.is_none() {
                            return Ok(None);
                        }
                        continue;
                    }
                    let Some(b) = r.build(bx)? else {
                        return Ok(None);
                    };
                    acc = match acc {
                        None => Some(b),
                        Some(a) => match inter(a, b)? {
                            Some(x) => Some(x),
                            None => return Ok(None),
                        },
                    };
                }
                Ok(acc)
            }
            Region::Min(rs) => {
                // Prisms of one profile whose z ranges meet unite as one prism first; merged
                // once, not to a fixed point: prisms it cannot join (other profiles, z gaps)
                // stay several, and are united below like any other piece.
                let merged;
                let rs = if rs.iter().filter(|r| matches!(r, Region::Solid(s) if s.prism.is_some())).count() > 1 {
                    let (solids, rest): (Vec<&Region>, Vec<&Region>) = rs.iter().partition(|r| matches!(r, Region::Solid(s) if s.prism.is_some()));
                    let solids = solids.into_iter().filter_map(|r| match r {
                        Region::Solid(s) => Some(s.clone()),
                        _ => None,
                    });
                    merged = crate::ink_eval::merge_prisms(solids.collect())?.into_iter().map(Region::Solid).chain(rest.into_iter().cloned()).collect::<Vec<Region>>();
                    &merged
                } else {
                    rs
                };
                let mut bodies = Vec::new();
                for r in rs {
                    if let Some(b) = r.build(bx)? {
                        bodies.push(b);
                    }
                }
                // One at a time: SolidCore's n-way union builds a ring of pieces that each overlap
                // their neighbours wrongly (a serrated washer's 16 tilted teeth gain 3% volume).
                let mut acc: Option<Body> = None;
                for b in bodies {
                    acc = Some(match acc {
                        None => b,
                        Some(a) => ops::boolean_past_rims(&a, &b, BooleanOp::Union)
                            .map_err(|e| EvalError::Runtime(format!("region union: {e}")))?
                            .ok_or_else(|| EvalError::Runtime("region union is empty".into()))?,
                    });
                }
                Ok(acc)
            }
            Region::Placed(r, m) => {
                let Some(b) = r.build(&box_to_local(*bx, m))? else {
                    return Ok(None);
                };
                b.transform(m).map_err(|e| EvalError::Runtime(format!("placed region: {e}")))?;
                Ok(Some(b))
            }
            Region::Neg(r) => {
                let whole = make_box(bx)?;
                match r.build(bx)? {
                    None => Ok(Some(whole)),
                    Some(b) => ops::boolean_past_rims(&whole, &b, BooleanOp::Subtract).map_err(|e| EvalError::Runtime(format!("region complement: {e}"))),
                }
            }
        }
    }

    /// Whether it does not vary along z.
    pub(crate) fn planar(&self) -> bool {
        match self {
            Region::Profile(p) => p.deferred_blend.is_none(),
            Region::Periodic { .. } | Region::HalfStadium { .. } => true,
            Region::PeriodicSlab { axis, .. } => *axis < 2,
            Region::Twisted { .. } | Region::CappedCylZ { .. } => false,
            Region::Clip(ClipItem::HalfSpace(h)) => h.normal[2] == 0.0,
            Region::Clip(ClipItem::Slab(s)) => s.axis < 2,
            Region::Clip(ClipItem::Convex(cv)) => cv.linear.a[2] == 0.0 && cv.abs_terms.iter().all(|(_, t)| t.a[2] == 0.0),
            Region::Cone(c) => c.az == 0.0,
            Region::Max(rs) | Region::Min(rs) => rs.iter().all(Region::planar),
            Region::Neg(r) => r.planar(),
            Region::Placed(r, m) => upright(m) && r.planar(),
            Region::Solid(_) => false,
        }
    }

    /// A planar region's 2D regions inside `rect`: those of the part of it that lies there.
    pub(crate) fn build_2d(&self, rect: &[cad_values::Region2]) -> Result<Vec<cad_values::Region2>, String> {
        let bool2 = |a: &[cad_values::Region2], b: &[cad_values::Region2], op| ops::bool_2d(a, b, op);
        Ok(match self {
            Region::Periodic { cell, periods } => {
                let (lo, hi) = profile_2d_bounds(rect).ok_or("missing periodic profile bounds")?;
                let copies = periodic_copies(cell, periods, lo, hi)?;
                if copies.is_empty() {
                    return Ok(vec![]);
                }
                bool2(&copies, rect, BooleanOp::Intersect)?
            }
            Region::PeriodicSlab { axis, lo, hi, pitch, center } if *axis < 2 => {
                let (rlo, rhi) = profile_2d_bounds(rect).ok_or("missing periodic slab bounds")?;
                let first = ((rlo[*axis] - *center) / *pitch - 0.5).ceil();
                let last = ((rhi[*axis] - *center) / *pitch + 0.5).floor();
                if !(first.is_finite() && last.is_finite()) || last - first + 1.0 > 4096.0 {
                    return Err("periodic slab requires at most 4096 cells".into());
                }
                let o = 1 - *axis;
                let span_o = (rhi[o] - rlo[o]) + 2.0;
                let mid_o = 0.5 * (rlo[o] + rhi[o]);
                let mut strips = Vec::new();
                let count = (last - first + 1.0).max(0.0) as usize;
                for i in 0..count {
                    let m = first + i as f64;
                    let a = *center + m * *pitch + *lo;
                    let b = *center + m * *pitch + *hi;
                    if b <= a + 1e-12 || b < rlo[*axis] - 1e-9 || a > rhi[*axis] + 1e-9 {
                        continue;
                    }
                    let w = b - a;
                    let mid = 0.5 * (a + b);
                    let (rw, rh, cx, cy) = if *axis == 0 { (w, span_o, mid, mid_o) } else { (span_o, w, mid_o, mid) };
                    let strip = ops::transform_regions(&ops::rect_2d(rw, rh)?, |p| cad_values::Vec2::new(p.x + cx, p.y + cy), 0.0, false);
                    strips.extend(strip);
                }
                if strips.is_empty() {
                    return Ok(vec![]);
                }
                bool2(&strips, rect, BooleanOp::Intersect)?
            }
            Region::PeriodicSlab { .. } | Region::Twisted { .. } => {
                return Err("not planar".into());
            }
            Region::HalfStadium { origin, dir, r } => {
                let (lo, hi) = profile_2d_bounds(rect).ok_or("missing half-stadium bounds")?;
                let regs = half_stadium_in_bounds(*origin, *dir, *r, lo, hi)?;
                if regs.is_empty() {
                    return Ok(vec![]);
                }
                bool2(&regs, rect, BooleanOp::Intersect)?
            }
            Region::Profile(p) => bool2(&p.regions, rect, BooleanOp::Intersect)?,
            Region::Clip(c) => crate::ink_eval::apply_clip_2d(rect, c).map_err(|e| e.to_string())?,
            Region::Cone(c) => {
                let r = c.radius(0.0);
                if r <= 0.0 {
                    return Ok(vec![]);
                }
                bool2(&ops::transform_regions(&ops::circle_2d(r)?, |p| cad_values::Vec2::new(p.x + c.c[0], p.y + c.c[1]), 0.0, false), rect, BooleanOp::Intersect)?
            }
            Region::Max(rs) => {
                let mut acc = rect.to_vec();
                for r in rs {
                    acc = bool2(&acc, &r.build_2d(rect)?, BooleanOp::Intersect)?;
                }
                acc
            }
            Region::Min(rs) => {
                let mut acc: Vec<cad_values::Region2> = vec![];
                for r in rs {
                    let b = r.build_2d(rect)?;
                    acc = if acc.is_empty() {
                        b
                    } else if b.is_empty() {
                        acc
                    } else {
                        bool2(&acc, &b, BooleanOp::Union)?
                    };
                }
                acc
            }
            Region::Neg(r) => {
                let b = r.build_2d(rect)?;
                if b.is_empty() { rect.to_vec() } else { bool2(rect, &b, BooleanOp::Subtract)? }
            }
            Region::Placed(r, m) if upright(m) => {
                let (lo, hi) = profile_2d_bounds(rect).ok_or("missing placed profile bounds")?;
                let b = box_to_local(([lo[0], lo[1], 0.0], [hi[0], hi[1], 0.0]), m);
                let (w, h) = (b.1[0] - b.0[0], b.1[1] - b.0[1]);
                let local = ops::transform_regions(&ops::rect_2d(w, h)?, |p| cad_values::Vec2::new(p.x + 0.5 * (b.0[0] + b.1[0]), p.y + 0.5 * (b.0[1] + b.1[1])), 0.0, false);
                let (m00, m01, m10, m11) = (m[0][0], m[0][1], m[1][0], m[1][1]);
                let (tx, ty) = (m[3][0], m[3][1]);
                let placed = ops::transform_regions(
                    &r.build_2d(&local)?,
                    |p| cad_values::Vec2::new(m00 * p.x + m10 * p.y + tx, m01 * p.x + m11 * p.y + ty),
                    m01.atan2(m00),
                    m00 * m11 - m01 * m10 < 0.0,
                );
                if placed.is_empty() { placed } else { bool2(&placed, rect, BooleanOp::Intersect)? }
            }
            Region::Solid(_) | Region::Placed(..) | Region::CappedCylZ { .. } => return Err("not planar".into()),
        })
    }
}

/// When every operand of `Region::Max` is a Z-prism, a planar region, or a Z-clip (and at least
/// one is a Z-prism or periodic profile), intersect all 2D regions first and extrude once over
/// `[zlo, zhi]`. Avoids 3D cylinder-cylinder seam failures and speeds up periodic arrays by ~100x.
fn build_prism_max(rs: &[Region], bx: &Bx, mut zlo: f64, mut zhi: f64) -> Result<Option<Option<Body>>, EvalError> {
    let has_prism_or_periodic = rs.iter().any(|r| matches!(r, Region::Periodic { .. }) || matches!(r, Region::Solid(s) if s.prism.is_some()));
    if !has_prism_or_periodic {
        return Ok(None);
    }
    let all_2d_or_z = rs.iter().all(|r| match r {
        Region::Solid(s) => s.prism.is_some(),
        Region::Clip(c) if axis_clip(c).is_some_and(|(k, ..)| k == 2) => true,
        other => other.planar(),
    });
    if !all_2d_or_z {
        return Ok(None);
    }
    let mut prisms: Vec<&[cad_values::Region2]> = Vec::new();
    let mut planars: Vec<&Region> = Vec::new();
    for r in rs {
        match r {
            Region::Solid(s) => {
                let p = s.prism.as_ref().unwrap();
                zlo = zlo.max(p.1);
                zhi = zhi.min(p.2);
                prisms.push(&p.0);
            }
            Region::Clip(c) if axis_clip(c).is_some_and(|(k, ..)| k == 2) => {
                let (_, lo, hi) = axis_clip(c).unwrap();
                zlo = zlo.max(lo);
                zhi = zhi.min(hi);
            }
            other => planars.push(other),
        }
    }
    if zhi - zlo <= 1e-12 {
        return Ok(Some(None));
    }
    let mut acc: Vec<cad_values::Region2> = if let Some((first, rest)) = prisms.split_first() {
        let mut regs = (*first).to_vec();
        for p in rest {
            regs = ops::bool_2d(&regs, p, BooleanOp::Intersect).map_err(EvalError::Runtime)?;
            if regs.is_empty() {
                return Ok(Some(None));
            }
        }
        regs
    } else {
        ops::transform_regions(
            &ops::rect_2d(bx.1[0] - bx.0[0], bx.1[1] - bx.0[1]).map_err(EvalError::Runtime)?,
            |p| cad_values::Vec2::new(p.x + 0.5 * (bx.0[0] + bx.1[0]), p.y + 0.5 * (bx.0[1] + bx.1[1])),
            0.0,
            false,
        )
    };
    // Process non-periodic planar operands first so `acc` is as tight as possible before periodic expansion.
    let (periodic, other_planar): (Vec<&Region>, Vec<&Region>) = planars.into_iter().partition(|r| matches!(r, Region::Periodic { .. }));
    for r in other_planar {
        let piece = r.build_2d(&acc).map_err(EvalError::Runtime)?;
        if piece.is_empty() {
            return Ok(Some(None));
        }
        acc = ops::bool_2d(&acc, &piece, BooleanOp::Intersect).map_err(EvalError::Runtime)?;
        if acc.is_empty() {
            return Ok(Some(None));
        }
    }
    for r in periodic {
        let Region::Periodic { cell, periods } = r else { unreachable!() };
        acc = intersect_periodic_2d(cell, periods, &acc).map_err(EvalError::Runtime)?;
        if acc.is_empty() {
            return Ok(Some(None));
        }
    }
    let body = ops::extrude_regions(&acc, 'z', zlo, zhi).map_err(EvalError::Runtime)?;
    Ok(Some(Some(body)))
}

/// Exact distance from 2D point `p` to the boundary of `regs` (all outer and hole loops).
fn dist_to_regions_boundary(p: [f64; 2], regs: &[cad_values::Region2]) -> f64 {
    use cad_values::Seg2;
    let mut best = f64::INFINITY;
    for reg in regs {
        for lp in std::iter::once(&reg.outer).chain(&reg.holes) {
            for seg in &lp.segs {
                let d = match *seg {
                    Seg2::Line { a, b } => {
                        let (vx, vy) = (b.x - a.x, b.y - a.y);
                        let l2 = vx * vx + vy * vy;
                        let t = if l2 > 0.0 { (((p[0] - a.x) * vx + (p[1] - a.y) * vy) / l2).clamp(0.0, 1.0) } else { 0.0 };
                        (p[0] - (a.x + t * vx)).hypot(p[1] - (a.y + t * vy))
                    }
                    Seg2::Arc { center, radius, start, sweep } => {
                        let (dx, dy) = (p[0] - center.x, p[1] - center.y);
                        let r = dx.hypot(dy);
                        let ang = dy.atan2(dx);
                        let on_arc = if sweep.abs() >= std::f64::consts::TAU - 1e-9 {
                            true
                        } else if sweep > 0.0 {
                            (ang - start).rem_euclid(std::f64::consts::TAU) <= sweep
                        } else {
                            (start - ang).rem_euclid(std::f64::consts::TAU) <= -sweep
                        };
                        if on_arc {
                            (r - radius).abs()
                        } else {
                            let end = start + sweep;
                            let d0 = (p[0] - (center.x + radius * start.cos())).hypot(p[1] - (center.y + radius * start.sin()));
                            let d1 = (p[0] - (center.x + radius * end.cos())).hypot(p[1] - (center.y + radius * end.sin()));
                            d0.min(d1)
                        }
                    }
                    _ => return 0.0,
                };
                best = best.min(d);
            }
        }
    }
    best
}

/// Exact point-in-loop test for a closed loop of lines and circular arcs via exact winding angle.
/// Assumes `p` is strictly away from the boundary.
fn point_in_loop(p: [f64; 2], lp: &cad_values::Loop2) -> Option<bool> {
    use cad_values::Seg2;
    use std::f64::consts::{PI, TAU};
    let mut wind = 0.0;
    let arc_piece_wind = |center: cad_values::Vec2, radius: f64, start: f64, sweep: f64| -> f64 {
        let end = start + sweep;
        let a = [center.x + radius * start.cos(), center.y + radius * start.sin()];
        let b = [center.x + radius * end.cos(), center.y + radius * end.sin()];
        let (ax, ay) = (a[0] - p[0], a[1] - p[1]);
        let (bx, by) = (b[0] - p[0], b[1] - p[1]);
        let mut ang = (ax * by - ay * bx).atan2(ax * bx + ay * by);
        let in_disc = (p[0] - center.x).hypot(p[1] - center.y) < radius;
        let on_arc_side = ((b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])) * sweep < 0.0;
        if in_disc && on_arc_side {
            ang += sweep.signum() * TAU;
        }
        ang
    };
    for seg in &lp.segs {
        match *seg {
            Seg2::Line { a, b } => {
                let (ax, ay) = (a.x - p[0], a.y - p[1]);
                let (bx, by) = (b.x - p[0], b.y - p[1]);
                wind += (ax * by - ay * bx).atan2(ax * bx + ay * by);
            }
            Seg2::Arc { center, radius, start, sweep } => {
                if sweep.abs() >= TAU - 1e-9 {
                    if (p[0] - center.x).hypot(p[1] - center.y) < radius {
                        wind += sweep.signum() * TAU;
                    }
                } else if sweep.abs() > PI {
                    let half = 0.5 * sweep;
                    wind += arc_piece_wind(center, radius, start, half);
                    wind += arc_piece_wind(center, radius, start + half, half);
                } else {
                    wind += arc_piece_wind(center, radius, start, sweep);
                }
            }
            _ => return None,
        }
    }
    Some(wind.abs() > PI)
}

fn point_in_regions(p: [f64; 2], regs: &[cad_values::Region2]) -> Option<bool> {
    for reg in regs {
        if point_in_loop(p, &reg.outer)? && !reg.holes.iter().try_fold(false, |acc, h| Some(acc || point_in_loop(p, h)?))? {
            return Some(true);
        }
    }
    Some(false)
}

/// Intersect a periodic 2D profile with `mask`. When copies are strictly separated by a gap inside
/// their cells, classifies each copy by exact distance to `mask`'s boundary and runs `bool_2d`
/// only on the boundary-straddling cells.
fn intersect_periodic_2d(cell: &Profile2D, periods: &[Option<(f64, f64)>; 2], mask: &[cad_values::Region2]) -> Result<Vec<cad_values::Region2>, String> {
    let Some((lo, hi)) = profile_2d_bounds(mask) else {
        return Ok(vec![]);
    };
    let Some((clo, chi)) = profile_2d_bounds(&cell.regions) else {
        return Ok(vec![]);
    };
    let separated = (0..2).all(|k| periods[k].is_none_or(|(pitch, _)| clo[k] > -0.5 * pitch + 1e-6 && chi[k] < 0.5 * pitch - 1e-6));
    if !separated {
        let copies = periodic_copies(cell, periods, lo, hi)?;
        if copies.is_empty() {
            return Ok(vec![]);
        }
        return ops::bool_2d(&copies, mask, BooleanOp::Intersect);
    }
    let at = periodic_offsets(periods, lo, hi)?;
    let cell_mid = [0.5 * (clo[0] + chi[0]), 0.5 * (clo[1] + chi[1])];
    let cell_rad = (0.5 * (chi[0] - clo[0])).hypot(0.5 * (chi[1] - clo[1]));
    let mut out = Vec::new();
    for &x in &at[0] {
        for &y in &at[1] {
            let cx = cell_mid[0] + x;
            let cy = cell_mid[1] + y;
            if cx + cell_rad < lo[0] - 1e-6 || cx - cell_rad > hi[0] + 1e-6 || cy + cell_rad < lo[1] - 1e-6 || cy - cell_rad > hi[1] + 1e-6 {
                continue;
            }
            let d = dist_to_regions_boundary([cx, cy], mask);
            if d > cell_rad + 1e-6
                && let Some(inside) = point_in_regions([cx, cy], mask)
            {
                if inside {
                    out.extend(ops::transform_regions(&cell.regions, |p| cad_values::Vec2::new(p.x + x, p.y + y), 0.0, false));
                }
                continue;
            }
            let shifted = ops::transform_regions(&cell.regions, |p| cad_values::Vec2::new(p.x + x, p.y + y), 0.0, false);
            out.extend(ops::bool_2d(&shifted, mask, BooleanOp::Intersect)?);
        }
    }
    Ok(out)
}

fn periodic_offsets(periods: &[Option<(f64, f64)>; 2], lo: [f64; 2], hi: [f64; 2]) -> Result<[Vec<f64>; 2], String> {
    let mut at: [Vec<f64>; 2] = [vec![0.0], vec![0.0]];
    for k in 0..2 {
        let Some((pitch, center)) = periods[k] else { continue };
        let first = ((lo[k] - center) / pitch - 0.5).ceil();
        let last = ((hi[k] - center) / pitch + 0.5).floor();
        if !(first.is_finite() && last.is_finite()) || last - first + 1.0 > 4096.0 {
            return Err("periodic warp requires at most 4096 cells along each axis of the stock".into());
        }
        at[k] = (0..(last - first + 1.0).max(0.0) as usize).map(|i| center + (first + i as f64) * pitch).collect();
    }
    if at[0].len() * at[1].len() > 1 << 16 {
        return Err(format!("periodic warp requires at most 65536 copies in the stock, not {} x {}", at[0].len(), at[1].len()));
    }
    Ok(at)
}

/// Only the cells meeting the bounding interval can contribute.
fn periodic_copies(cell: &Profile2D, periods: &[Option<(f64, f64)>; 2], lo: [f64; 2], hi: [f64; 2]) -> Result<Vec<cad_values::Region2>, String> {
    let at = periodic_offsets(periods, lo, hi)?;
    let mut out = Vec::new();
    for &x in &at[0] {
        for &y in &at[1] {
            out.extend(ops::transform_regions(&cell.regions, |p| cad_values::Vec2::new(p.x + x, p.y + y), 0.0, false));
        }
    }
    Ok(out)
}

/// The box `outer` narrowed by half-spaces `n · p <= d` that all hold: on each axis a plane
/// bounds, from the least the other axes' terms can be inside `outer`.
fn halfspaces_bound(hs: &[([f64; 3], f64)], outer: Bx) -> Bx {
    let mut b = outer;
    let least = |n: f64, lo: f64, hi: f64| {
        if n == 0.0 {
            0.0
        } else if n > 0.0 {
            n * lo
        } else {
            n * hi
        }
    };
    for _ in 0..2 {
        for (n, d) in hs {
            for k in 0..3 {
                if n[k].abs() <= EPS {
                    continue;
                }
                let rest: f64 = (0..3).filter(|&j| j != k).map(|j| least(n[j], b.0[j], b.1[j])).sum();
                if !rest.is_finite() {
                    continue;
                }
                let t = (d - rest) / n[k];
                if n[k] > 0.0 {
                    b.1[k] = b.1[k].min(t);
                } else {
                    b.0[k] = b.0[k].max(t);
                }
            }
        }
    }
    if finite(&b) {
        return b;
    }
    // Planes that each lean on two axes never bound one alone; the set's own corners do.
    meet(b, polytope_bound(hs, b))
}

/// The box of the convex set `n · p <= d` (all of `hs`) inside `outer`, from its corners: each
/// three planes' meeting point that every plane holds. A side `outer` leaves open stays open where
/// the set runs on past it (a corner on the stand-in plane far out). Too many planes, or a set
/// with no corner (empty, or no three planes meeting), leave `outer` as it was.
fn polytope_bound(hs: &[([f64; 3], f64)], outer: Bx) -> Bx {
    const FAR: f64 = 1e9;
    let mut planes: Vec<([f64; 3], f64)> = hs.to_vec();
    for k in 0..3 {
        let mut e = [0.0; 3];
        e[k] = 1.0;
        planes.push((e, if outer.1[k].is_finite() { outer.1[k] } else { FAR }));
        e[k] = -1.0;
        planes.push((e, if outer.0[k].is_finite() { -outer.0[k] } else { FAR }));
    }
    if planes.len() > 40 {
        return outer;
    }
    let cross = |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    let n = planes.len();
    for i in 0..n {
        for j in i + 1..n {
            for k in j + 1..n {
                let ((a, da), (b, db), (c, dc)) = (planes[i], planes[j], planes[k]);
                let (bc, ca, ab) = (cross(b, c), cross(c, a), cross(a, b));
                let det = dot(a, bc);
                let size = |v: [f64; 3]| dot(v, v).sqrt();
                if det.abs() <= 1e-9 * size(a) * size(b) * size(c) {
                    continue;
                }
                let p: [f64; 3] = std::array::from_fn(|m| (da * bc[m] + db * ca[m] + dc * ab[m]) / det);
                let tol = 1e-9 * (1.0 + p.iter().fold(0.0f64, |m, v| m.max(v.abs())));
                if planes.iter().all(|(nn, d)| dot(*nn, p) <= d + tol * size(*nn)) {
                    for m in 0..3 {
                        lo[m] = lo[m].min(p[m]);
                        hi[m] = hi[m].max(p[m]);
                    }
                }
            }
        }
    }
    if lo.iter().any(|v| !v.is_finite()) {
        return outer;
    }
    let open = 0.5 * FAR;
    (std::array::from_fn(|m| if lo[m] <= -open { outer.0[m] } else { lo[m] }), std::array::from_fn(|m| if hi[m] >= open { outer.1[m] } else { hi[m] }))
}

/// A frame that keeps z upright and moves the xy plane in itself: a planar region placed by it is
/// still planar. Its 2D map `(x, y) -> (m00 x + m10 y + tx, m01 x + m11 y + ty)`.
fn upright(m: &Mat4) -> bool {
    m[0][2] == 0.0 && m[1][2] == 0.0 && m[2][0] == 0.0 && m[2][1] == 0.0 && (m[2][2].abs() - 1.0).abs() <= EPS
}

/// A region that does not vary along z (2D profiles, clips whose planes stand vertical, upright
/// cylinders, and their min, max and complements) as the 2D profile it is, where it is bounded
/// in x and y: built with 2D booleans inside its box, so exactly.
pub fn planar_profile(v: &Val) -> Option<Profile2D> {
    let r = Region::of(v.clone()).ok()?;
    if !r.planar() {
        return None;
    }
    let b = r.bounds();
    if !(0..2).all(|k| b.0[k].is_finite() && b.1[k].is_finite() && b.0[k] < b.1[k]) {
        return None;
    }
    let m = 1.0 + 0.05 * ((b.1[0] - b.0[0]).hypot(b.1[1] - b.0[1]));
    let (lo, hi) = ([b.0[0] - m, b.0[1] - m], [b.1[0] + m, b.1[1] + m]);
    let rect =
        ops::transform_regions(&ops::rect_2d(hi[0] - lo[0], hi[1] - lo[1]).ok()?, |p| cad_values::Vec2::new(p.x + 0.5 * (lo[0] + hi[0]), p.y + 0.5 * (lo[1] + hi[1])), 0.0, false);
    let regions = r.build_2d(&rect).ok()?;
    if regions.is_empty() {
        return None;
    }
    let (mut provenance, mut threads) = (Vec::new(), Vec::new());
    r.collect(&mut provenance, &mut threads);
    provenance.push("planar-region".into());
    Some(Profile2D { regions, provenance, threads, ..Default::default() })
}

/// An axis-aligned clip as (axis, lo, hi).
fn axis_clip(c: &ClipItem) -> Option<(usize, f64, f64)> {
    match c {
        ClipItem::Slab(s) => Some((s.axis, s.lo, s.hi)),
        ClipItem::HalfSpace(h) => {
            let k = (0..3).find(|&k| (0..3).all(|j| j == k || h.normal[j] == 0.0))?;
            let n = h.normal[k];
            if n > 0.0 { Some((k, f64::NEG_INFINITY, h.offset / n)) } else { Some((k, h.offset / n, f64::INFINITY)) }
        }
        ClipItem::Convex(_) => None,
    }
}

fn inter(a: Body, b: Body) -> Result<Option<Body>, EvalError> {
    ops::boolean_past_rims(&a, &b, BooleanOp::Intersect)
        .or_else(|e1| ops::boolean_past_rims(&b, &a, BooleanOp::Intersect).map_err(|e| EvalError::Runtime(format!("region intersect: {e1}; swapped: {e}"))))
}

fn make_box(bx: &Bx) -> Result<Body, EvalError> {
    solidcore_ops::make_box(bx.0, std::array::from_fn(|k| bx.1[k] - bx.0[k])).map_err(|e| EvalError::Runtime(format!("region box: {e}")))
}

/// Build a finite stadium covering the half-stadium `{ hypot(perp, max(0, -along)) <= r }`
/// everywhere inside `[lo, hi]`.
pub(crate) fn half_stadium_in_bounds(origin: [f64; 2], dir: [f64; 2], r: f64, lo: [f64; 2], hi: [f64; 2]) -> Result<Vec<cad_values::Region2>, String> {
    if !(r > 1e-9 && r.is_finite()) {
        return Ok(vec![]);
    }
    let mut max_along = 0.0_f64;
    for x in [lo[0], hi[0]] {
        for y in [lo[1], hi[1]] {
            let along = (x - origin[0]) * dir[0] + (y - origin[1]) * dir[1];
            max_along = max_along.max(along);
        }
    }
    let reach = max_along + 2.0 * r + 10.0;
    ops::stadium_2d(origin[0], origin[1], origin[0] + reach * dir[0], origin[1] + reach * dir[1], r)
}

/// Build a freeform `twist-z` of planar `profile` across `bx`'s Z span using SolidCore's
/// `screw_sweep` (helicoid tolerance `1e-5 mm`).
fn build_twisted(profile: &Region, deg_per_mm: f64, bx: &Bx) -> Result<Option<Body>, EvalError> {
    use cad_values::{Loop2, Seg2};
    use solidcore_ops::sweep::{Curve, screw_sweep};
    let z0 = bx.0[2];
    let z1 = bx.1[2];
    let dz = z1 - z0;
    if dz <= 1e-9 {
        return Ok(None);
    }
    let rad = bx.0[0].abs().max(bx.1[0].abs()).hypot(bx.0[1].abs().max(bx.1[1].abs())) + 2.0;
    let disc = ops::circle_2d(rad).map_err(EvalError::Runtime)?;
    let regs = profile.build_2d(&disc).map_err(EvalError::Runtime)?;
    if regs.is_empty() {
        return Ok(None);
    }
    let a0 = (deg_per_mm * z0).to_radians();
    let (sa, ca) = a0.sin_cos();
    let rot_pt = |x: f64, y: f64| [x * ca - y * sa, x * sa + y * ca, z0];
    let loop_curves = |lp: &Loop2| -> Result<Vec<Curve>, EvalError> {
        let mut out = Vec::with_capacity(lp.segs.len());
        for seg in &lp.segs {
            match *seg {
                Seg2::Line { a, b } => out.push(Curve::Line { start: rot_pt(a.x, a.y), end: rot_pt(b.x, b.y) }),
                Seg2::Arc { center, radius, start, sweep } => {
                    let c = rot_pt(center.x, center.y);
                    let (axis, s_ang, e_ang) =
                        if sweep >= 0.0 { ([0.0, 0.0, 1.0], start + a0, start + sweep + a0) } else { ([0.0, 0.0, -1.0], -(start + a0), -(start + sweep + a0)) };
                    out.push(Curve::Arc { center: c, axis, reference: [1.0, 0.0, 0.0], radius, start: s_ang, end: e_ang });
                }
                _ => {
                    return Err(EvalError::Refused(crate::ink_eval::Refusal::new(
                        "twist-z",
                        "freeform-fit",
                        "`twist-z` supports line and circular arc sections only.",
                        "Export mesh via `ink mesh`.",
                    )));
                }
            }
        }
        Ok(out)
    };
    let (axis, pitch, turns) =
        if deg_per_mm > 0.0 { ([0.0, 0.0, 1.0], 360.0 / deg_per_mm, (deg_per_mm * dz) / 360.0) } else { ([0.0, 0.0, -1.0], -360.0 / (-deg_per_mm), ((-deg_per_mm) * dz) / 360.0) };
    let sweep_loop = |lp: &Loop2| -> Result<Body, EvalError> {
        let curves = loop_curves(lp)?;
        screw_sweep(&curves, [0.0; 3], axis, pitch, turns, None, 1e-5).map_err(|e| EvalError::Runtime(format!("twist-z screw_sweep: {e}")))
    };
    let mut bodies = Vec::with_capacity(regs.len());
    for reg in &regs {
        let mut cur = Some(sweep_loop(&reg.outer)?);
        for hole in &reg.holes {
            let Some(b) = cur.take() else { break };
            let tool = sweep_loop(&ops::reverse_loop2(hole))?;
            cur = boolean::boolean(b, tool, BooleanOp::Subtract).map_err(|e| EvalError::Runtime(format!("twist-z hole subtract: {e}")))?;
        }
        if let Some(b) = cur {
            bodies.push(b);
        }
    }
    if bodies.is_empty() {
        return Ok(None);
    }
    if bodies.len() == 1 {
        return Ok(bodies.into_iter().next());
    }
    boolean::union_all(bodies).map(Some).map_err(|e| EvalError::Runtime(format!("twist-z union: {e}")))
}

/// The cone across `bx`'s z range: a frustum (or cylinder), cut where its radius reaches 0.
fn cone_body(c: &Cone, bx: &Bx) -> Result<Option<Body>, EvalError> {
    let (mut z0, mut z1) = (bx.0[2], bx.1[2]);
    if c.az.abs() > EPS {
        let za = -c.k / c.az;
        if c.az > 0.0 {
            z1 = z1.min(za);
        } else {
            z0 = z0.max(za);
        }
    } else if c.radius(0.0) <= 0.0 {
        return Ok(None);
    }
    if z1 - z0 <= 1e-9 {
        return Ok(None);
    }
    let (r0, r1) = (c.radius(z0).max(0.0), c.radius(z1).max(0.0));
    let body = ops::prim_cone_z(r0, r1, z0, z1).map_err(EvalError::Runtime)?;
    if c.c != [0.0, 0.0] {
        body.transform(&ops::mat_translate(c.c[0], c.c[1], 0.0)).map_err(|e| EvalError::Runtime(format!("cone place: {e}")))?;
    }
    Ok(Some(body))
}
