//! Field-based FEM: the finite cell method on a regular grid, no mesh.
//! Every integrand is degree <= 2 per local coordinate, so a cell's matrix is exactly 27
//! constant matrices weighted by the moments of (coef * inside) xi^a eta^b zeta^c.

mod buckle;
mod cached;
mod cells;
mod creases;
mod eigen;
mod element;
mod hold;
mod laminate;
mod mechanisms;
mod memory;
mod multigrid;
mod numerics;
mod occupancy;
mod packed;
mod report;
mod slivers;
mod solution;
mod solve;
mod surface;
mod system;
mod transient;
mod uncounted;

use ink_core::{V3, eval, graph, interval, tape, v3};
use ink_kernel::{cache, mesh, octree, query};

pub use crate::cached::{set_up_cached, solve_cached_at, solve_cached_checked, solve_cached_with_hints, solved_report};
pub use crate::cells::{VOID_SHARE, variation_resolved};
pub use crate::creases::{Corners, surface_radius};
use crate::eval::{Ctx, eval_interval};
use crate::occupancy::tangent_offsets;
pub use crate::report::{
    Actor, Buckle, Footprint, HeldIssue, Incomplete, NamedMessage, Report, Subject, SurfaceMeasure, cells_of, interface_shared_what, interface_stepped_what, material_left_warning,
    material_left_what, parting_cell, sig_down, spread_of, thin_left_warning,
};
pub use crate::solution::{
    Extreme, GridFields, Landing, Mixed, MixedCell, NearestSupport, RESOLVED_RADIUS_CELLS, RHS_SOURCE_MULTI, SUPPORT_MARGIN_MM, Solution, buckle_of_sum, merge_rhs_source,
    von_mises, von_mises_bounds,
};
pub use crate::solve::{Assembly, SampledCells, SolveError, buckled_warning, crease_margin, set_up, solve, solve_checked, solve_redesigned};
use crate::surface::{Facet, region_share};
use crate::tape::Tape;
use rayon::prelude::*;
use std::sync::Arc;

// Least work per parallel task; split finer, coarse levels' tasks wait on each other more than they compute.
const GRAIN: usize = 4096;
const MAX_ITER: usize = 200_000;
const MODAL_ITER: usize = 300;
const CELL_GRAIN: usize = 64;
const NODE_GRAIN: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Physics {
    /// Linear elasticity. Units: mm, N, MPa. Coefficient field: Young's modulus E.
    Elastic { nu: f64 },
    /// Steady heat conduction. Units: mm, W, K. Coefficient field: conductivity in W/(mm K).
    Heat,
}

impl Physics {
    pub fn ndof(&self) -> usize {
        match self {
            Physics::Elastic { .. } => 3,
            Physics::Heat => 1,
        }
    }
}

pub enum RegionSel {
    /// Material where this field is negative.
    Field(Arc<Tape>),
    /// Material within `depth` under the surface where provenance names `tag`
    /// (and, if given, the outward normal is within 30 degrees of `normal`).
    Face { shape: Arc<Tape>, tag: u32, normal: Option<V3>, depth: f64 },
}

impl RegionSel {
    /// Conservative.
    fn may_touch(&self, ctx: &Ctx, b: [crate::interval::I; 3]) -> bool {
        match self {
            RegionSel::Field(t) => eval_interval(t, ctx, b, None).lo < 0.0,
            RegionSel::Face { shape, depth, .. } => {
                let r = eval_interval(shape, ctx, b, None);
                r.lo < 0.0 && r.hi > -depth
            }
        }
    }

    /// Boundary-inclusive: a face selector can touch a mirror at exactly zero field value.
    fn touches_plane(&self, ctx: &Ctx, plane: [interval::I; 3]) -> bool {
        match self {
            Self::Field(t) => eval_interval(t, ctx, plane, None).lo <= 0.0,
            Self::Face { shape, depth, .. } => {
                let r = eval_interval(shape, ctx, plane, None);
                r.lo <= 0.0 && r.hi >= -depth
            }
        }
    }

    fn face_members(shape: &Tape, tag: u32, normal: Option<V3>, ctx: &Ctx, pts: &[V3], band: f64, slack: f64) -> Vec<bool> {
        let g = crate::eval::eval_grads(shape, ctx, pts);
        pts.iter()
            .zip(&g)
            .map(|(p, g)| {
                if !(g[0] >= -band && g[0] <= slack) {
                    return false;
                }
                if let Some(n) = normal {
                    let l = (g[1] * g[1] + g[2] * g[2] + g[3] * g[3]).sqrt();
                    if !(l > 0.0 && (g[1] * n[0] + g[2] * n[1] + g[3] * n[2]) / l > libm::cos(30f64.to_radians())) {
                        return false;
                    }
                }
                crate::eval::provenance(shape, ctx, *p).contains(&tag)
            })
            .collect()
    }

    /// Each sample's weight and its region part's xi offset: a thin region must act where it is,
    /// not at the sub-cell centre (a symmetry slab there misplaced 1/8 of the reaction).
    fn occupied(&self, ctx: &Ctx, pts: &[V3], h: f64) -> Vec<(f64, V3)> {
        match self {
            RegionSel::Field(t) => tangent_offsets(t, ctx, pts, h).0.into_iter().map(|(o, off)| (o, off.map(|v| v * 2.0 / h))).collect(),
            RegionSel::Face { shape, tag, normal, depth } => {
                Self::face_members(shape, *tag, *normal, ctx, pts, *depth, 0.0).into_iter().map(|b| (f64::from(b), [0.0; 3])).collect()
            }
        }
    }

    pub(crate) fn contains_points(&self, ctx: &Ctx, pts: &[V3]) -> Vec<bool> {
        match self {
            RegionSel::Field(t) => {
                let mut v = Vec::new();
                crate::eval::eval_points(t, ctx, pts, &mut v);
                v.into_iter().map(|v| v <= 0.0).collect()
            }
            RegionSel::Face { shape, tag, normal, depth } => Self::face_members(shape, *tag, *normal, ctx, pts, *depth, 0.0),
        }
    }

    /// Each facet's share of the region and its centroid. The facet's share, not a box's round
    /// its centroid: that box is half outside the part, so a thin slab caught half the face.
    fn on_surface(&self, ctx: &Ctx, facets: &[Facet], samples: &[V3], h: f64) -> Vec<(f64, V3)> {
        match self {
            RegionSel::Face { .. } => {
                let pts: Vec<V3> = facets.iter().map(|f| f.at).collect();
                self.holds_on_surface(ctx, &pts, h).into_iter().zip(pts).map(|(b, p)| (f64::from(b), p)).collect()
            }
            RegionSel::Field(t) => {
                const W: [[f64; 3]; 4] =
                    [[4.0 / 6.0, 1.0 / 6.0, 1.0 / 6.0], [1.0 / 6.0, 4.0 / 6.0, 1.0 / 6.0], [1.0 / 6.0, 1.0 / 6.0, 4.0 / 6.0], [1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0]];
                let tie = 1e-9 * h;
                facets
                    .par_iter()
                    .enumerate()
                    .map(|(i, f)| {
                        // Corners moved by the affine fit through the three outer samples (inverse barycentric
                        // weights 2 I - J / 3); the centre sample's misfit is the slack.
                        let off: [f64; 4] = std::array::from_fn(|k| {
                            let w = W[k];
                            let flat: V3 = std::array::from_fn(|a| w[0] * f.corners[0][a] + w[1] * f.corners[1][a] + w[2] * f.corners[2][a]);
                            v3::dot(v3::sub(samples[4 * i + k], flat), f.normal)
                        });
                        let mean = (off[0] + off[1] + off[2]) / 3.0;
                        let corner: [V3; 3] = std::array::from_fn(|k| v3::add(f.corners[k], v3::scale(f.normal, 2.0 * off[k] - mean)));
                        let slack = (off[3] - mean).abs() + tie;
                        region_share(t, ctx, corner, slack, tie)
                    })
                    .collect()
            }
        }
    }

    fn holds_on_surface(&self, ctx: &Ctx, pts: &[V3], h: f64) -> Vec<bool> {
        match self {
            RegionSel::Face { shape, tag, normal, depth } => {
                if pts.len() >= 1024 {
                    pts.par_chunks(1024).flat_map_iter(|c| Self::face_members(shape, *tag, *normal, ctx, c, *depth, *depth)).collect()
                } else {
                    Self::face_members(shape, *tag, *normal, ctx, pts, *depth, *depth)
                }
            }
            RegionSel::Field(t) => crate::eval::eval_points_par(t, ctx, pts).into_iter().map(|v| v <= 1e-9 * h).collect(),
        }
    }

    fn near(&self, ctx: &Ctx, pts: &[V3], margin: f64) -> Vec<bool> {
        match self {
            RegionSel::Field(t) => crate::eval::eval_points_par(t, ctx, pts).into_iter().map(|v| v < margin).collect(),
            RegionSel::Face { shape, tag, normal, depth } => {
                pts.par_chunks(1024).flat_map_iter(|c| Self::face_members(shape, *tag, *normal, ctx, c, depth + margin, margin)).collect()
            }
        }
    }
}

#[derive(Clone)]
pub enum Held {
    Number(f64),
    Field(Arc<Tape>),
}

/// Only a declared mirror asserts that geometry, supports and loads reflect; a plain hold may merely sit on a cut.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Boundary {
    Unspecified,
    Support,
    Mirror { axis: usize, at: f64 },
}

/// A Dirichlet condition: material in `region` is held at `value`.
pub struct Fix {
    pub boundary: Boundary,
    pub name: String,
    pub region: RegionSel,
    pub dofs: [bool; 3],
    /// Per axis displacement (elastic, mm), or temperature (heat: the first; with `film`, the ambient).
    pub value: [Held; 3],
    /// Heat: film coefficient in W/(mm^2 K), making the fix a Robin condition h (value - T).
    pub film: Option<f64>,
    /// Hold only the displacement along the surface normal (frictionless).
    pub normal: bool,
    /// Rigid motions left free: the value is held relative to their best fit, whose amplitudes are unknowns.
    pub free: Vec<Motion>,
    /// With free motions: hold the region rigidly but for them, pointwise, not its mean motion.
    pub rigid: bool,
}

/// Displacement per unit amplitude: omega x (p - at) + v (per radian for a turn, per mm for a slide).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Motion {
    pub omega: V3,
    pub at: V3,
    pub v: V3,
}

impl Motion {
    /// Rotation about unit `axis` through `at` (per radian; stored as supplied, not normalised).
    pub fn turn(at: V3, axis: V3) -> Motion {
        Motion { omega: axis, at, v: [0.0; 3] }
    }

    /// Translation along unit `dir` (per mm; stored as supplied, not normalised).
    pub fn slide(dir: V3) -> Motion {
        Motion { omega: [0.0; 3], at: [0.0; 3], v: dir }
    }

    pub fn at(&self, p: V3) -> V3 {
        let r: V3 = std::array::from_fn(|k| p[k] - self.at[k]);
        let w = self.omega;
        [w[1] * r[2] - w[2] * r[1] + self.v[0], w[2] * r[0] - w[0] * r[2] + self.v[1], w[0] * r[1] - w[1] * r[0] + self.v[2]]
    }

    pub fn describe(&self) -> String {
        let f = |v: V3| format!("({})", v.map(|c| format!("{}", (c * 1e6).round() / 1e6 + 0.0)).join(", "));
        if self.omega == [0.0; 3] { format!("slide along {} (mm)", f(self.v)) } else { format!("turn about {} through {} (rad)", f(self.omega), f(self.at)) }
    }
}

/// A load of total size `total` spread over the material inside `region`,
/// proportional to volume (force in N, or heat power in W).
pub struct Load {
    pub name: String,
    pub region: RegionSel,
    pub total: [f64; 3],
    /// Totals over time (transient); `total` is then unused.
    pub total_t: Option<[Arc<Tape>; 3]>,
    /// Surface pressure (MPa): traction -p n on the surface inside `region`; `total` is then unused.
    pub pressure: Option<Arc<Tape>>,
    /// Torque (N mm) about the region's centroid, as a rigid rotation's forces; `total` is then unused.
    pub torque: Option<[f64; 3]>,
}

/// Heat from t = 0 to `duration` in `steps` equal backward Euler steps.
#[derive(Clone, Copy, Debug)]
pub struct Transient {
    pub duration: f64,
    pub steps: usize,
    pub initial: f64,
    /// Specific heat capacity, J/(kg K) (with the density field).
    pub capacity: f64,
}

pub struct Setup {
    pub physics: Physics,
    /// Shape field, already clipped to a bounded region.
    pub shape: Arc<Tape>,
    /// E (MPa) or conductivity (W/(mm K)); `coef_const` short-circuits sampling.
    pub coef: Arc<Tape>,
    pub coef_const: Option<f64>,
    /// Elastic: Poisson's ratio as a field (None: the physics' constant nu).
    pub nu: Option<Arc<Tape>>,
    /// Yield strength field (MPa): unread by the solve, but cells it varies across are split for claims.
    pub strength: Option<Arc<Tape>>,
    /// Body force density in N/mm^3 per unit of the `body` field (e.g. rho * g).
    pub body: Option<(Arc<Tape>, [f64; 3])>,
    pub fixes: Vec<Fix>,
    pub loads: Vec<Load>,
    pub lo: V3,
    pub hi: V3,
    pub h: f64,
    /// Nominal grid for proving planar pressure faces, shared by every comparison grid.
    pub pressure_grid: f64,
    pub tol: f64,
    /// Stresses closer than this to a fix region are reported separately (mm).
    pub support_margin: f64,
    /// Vibration modes to find (0 = static solve).
    pub modes: usize,
    /// Density (kg/m^3) for modal mass and heat capacity.
    pub density: Option<Arc<Tape>>,
    /// Needs `density`.
    pub transient: Option<Transient>,
    /// Split cells as a grid of this size (mm) would, no thin feature refused: a claim's
    /// comparison grids then differ from its own only as their sizes do.
    pub split_as: Option<f64>,
    /// Also run buckling for reversed loads: a summed solve's weight may be negative.
    pub both_ways: bool,
}

/// A local cell size in the material intersecting the negative side of `region`.
pub struct Refinement {
    pub region: Arc<Tape>,
    pub res: f64,
}

pub struct RefinedSetup {
    pub setup: Setup,
    pub refinements: Vec<Refinement>,
}

impl std::ops::Deref for RefinedSetup {
    type Target = Setup;

    fn deref(&self) -> &Setup {
        &self.setup
    }
}

impl std::ops::DerefMut for RefinedSetup {
    fn deref_mut(&mut self) -> &mut Setup {
        &mut self.setup
    }
}

#[derive(Clone, Copy)]
pub struct SetupRef<'a> {
    setup: &'a Setup,
    refinements: &'a [Refinement],
}

impl<'a> From<&'a Setup> for SetupRef<'a> {
    fn from(setup: &'a Setup) -> Self {
        Self { setup, refinements: &[] }
    }
}

impl<'a> From<&'a RefinedSetup> for SetupRef<'a> {
    fn from(s: &'a RefinedSetup) -> Self {
        Self { setup: &s.setup, refinements: &s.refinements }
    }
}

impl Setup {
    pub fn with_refinements(self, refinements: Vec<Refinement>) -> RefinedSetup {
        RefinedSetup { setup: self, refinements }
    }

    /// Cache key: this crate's code, every tape and setting, and the context projected to what the
    /// tapes read (solve in it); not tol (a tighter solve serves a looser one) nor names. None: unhashable.
    pub fn key(&self, ctx: &Ctx) -> Option<(u128, Ctx)> {
        self.key_with(ctx, "", &[])
    }

    /// `key` as a redesign asks it: its settings as `words`, and the fields it reads.
    pub fn key_with(&self, ctx: &Ctx, words: &str, tapes: &[&Tape]) -> Option<(u128, Ctx)> {
        SetupRef::from(self).key_as(ctx, words, tapes, self.both_ways)
    }

    pub fn key_both_ways(&self, ctx: &Ctx) -> Option<(u128, Ctx)> {
        SetupRef::from(self).key_as(ctx, "", &[], true)
    }
}

impl RefinedSetup {
    pub fn key(&self, ctx: &Ctx) -> Option<(u128, Ctx)> {
        self.key_with(ctx, "", &[])
    }

    pub fn key_with(&self, ctx: &Ctx, words: &str, tapes: &[&Tape]) -> Option<(u128, Ctx)> {
        SetupRef::from(self).key_as(ctx, words, tapes, self.both_ways)
    }

    pub fn key_both_ways(&self, ctx: &Ctx) -> Option<(u128, Ctx)> {
        SetupRef::from(self).key_as(ctx, "", &[], true)
    }
}

impl SetupRef<'_> {
    pub fn tol(self) -> f64 {
        self.setup.tol
    }

    pub fn key(self, ctx: &Ctx) -> Option<(u128, Ctx)> {
        self.key_as(ctx, "", &[], self.setup.both_ways)
    }

    pub fn key_both_ways(self, ctx: &Ctx) -> Option<(u128, Ctx)> {
        self.key_as(ctx, "", &[], true)
    }

    /// Content key for in-memory `SampledCells` reuse across studies on the same `Doc`
    /// (hashes only what `sampled()` reads: shape, material fields, fix geometry, grid, refinements).
    pub fn cells_mem_key(self, ctx: &Ctx) -> Option<u128> {
        let Setup { physics, shape, coef, coef_const, nu, strength, body, fixes, lo, hi, h, modes, density, transient, split_as, .. } = self.setup;
        let is_const = |t: &Tape| t.forms.is_empty() && t.opaque.is_empty() && t.ssa.len() == 1 && matches!(t.ssa[0].op, ink_core::tape::Op::Const(_));
        let mass_read = *modes > 0 || transient.is_some();
        let mut fp = graph::Fingerprint::default();
        fp.str("cells_mem");
        fp.str(&format!("{physics:?} {coef_const:?} {lo:?} {hi:?} {h:?} {split_as:?}"));
        let mut slots: Vec<Option<&Tape>> = vec![
            Some(shape),
            coef_const.is_none().then_some(&**coef),
            nu.as_deref(),
            strength.as_deref(),
            body.as_ref().map(|b| &*b.0).filter(|t| !is_const(t)),
            density.as_deref().filter(|t| mass_read && !is_const(t)),
        ];
        fp.word(fixes.len() as u64);
        let mut faces = Vec::new();
        for Fix { region, boundary, dofs, film, normal, free, .. } in fixes {
            fp.str(&format!("{boundary:?} {dofs:?} {} {normal} {}", film.is_some(), free.is_empty()));
            slots.push(Some(match region {
                RegionSel::Field(t) => {
                    fp.word(0);
                    t
                }
                RegionSel::Face { shape, tag, normal, depth } => {
                    fp.word(1).str(&format!("{normal:?} {depth:?}"));
                    faces.push(*tag);
                    shape
                }
            }));
        }
        fp.word(self.refinements.len() as u64);
        for Refinement { region, res } in self.refinements {
            fp.f64(*res);
            slots.push(Some(region));
        }
        fp.word(slots.len() as u64);
        slots.iter().for_each(|s| _ = fp.word(s.is_some() as u64));
        let tapes: Vec<&Tape> = slots.into_iter().flatten().collect();
        let ctx = ctx.project(&tapes);
        let names = cache::question(&mut fp, &tapes, &ctx)?;
        faces.iter().for_each(|&t| _ = fp.word(names.tag(t) as u64));
        Some(cache::key(crate::code(), fp.value()))
    }

    /// Content key for multi-grid warm-starting across grid resolutions `h` (excludes `h`,
    /// `split_as`, `refinements`, `tol`, `both_ways`, and `pressure_grid`).
    pub fn warm_key(self, ctx: &Ctx) -> Option<u128> {
        self.warm_key_for(ctx, None)
    }

    /// Like `warm_key`, substituting `shape_override` (e.g. the unclipped study shape, without
    /// the resolution-dependent `2*h` clip padding) for `setup.shape` and `RegionSel::Face::shape`.
    pub fn warm_key_for(self, ctx: &Ctx, shape_override: Option<&Tape>) -> Option<u128> {
        let Setup { physics, shape, coef, coef_const, nu, body, fixes, loads, lo, hi, modes, density, transient, .. } = self.setup;
        if transient.is_some() {
            return None;
        }
        let shape_key = shape_override.unwrap_or(shape);
        let mut fp = graph::Fingerprint::default();
        fp.str("warm_grid");
        let gravity = body.as_ref().map(|b| b.1);
        fp.str(&format!("{physics:?} {coef_const:?} {gravity:?} {lo:?} {hi:?} {modes}"));
        let mut slots: Vec<Option<&Tape>> = vec![Some(shape_key), Some(coef), nu.as_deref(), (*modes > 0).then_some(density.as_deref()).flatten(), body.as_ref().map(|b| &*b.0)];
        fp.word(fixes.len() as u64).word(loads.len() as u64);
        for Fix { boundary, dofs, value, film, normal, free, rigid, .. } in fixes {
            fp.str(&format!("{boundary:?} {dofs:?} {film:?} {normal} {free:?} {rigid}"));
            for v in value {
                match v {
                    Held::Number(x) => _ = fp.word(0).f64(*x),
                    Held::Field(t) => {
                        fp.word(1);
                        slots.push(Some(t));
                    }
                }
            }
        }
        for Load { total, total_t, pressure, torque, .. } in loads {
            fp.str(&format!("{total:?} {torque:?}"));
            slots.extend((0..3).map(|k| total_t.as_ref().map(|t| &*t[k])).chain([pressure.as_deref()]));
        }
        let mut faces = Vec::new();
        for r in fixes.iter().map(|f| &f.region).chain(loads.iter().map(|l| &l.region)) {
            slots.push(Some(match r {
                RegionSel::Field(t) => {
                    fp.word(0);
                    t
                }
                RegionSel::Face { shape, tag, normal, .. } => {
                    fp.word(1).str(&format!("{normal:?}"));
                    faces.push(*tag);
                    shape_override.unwrap_or(shape)
                }
            }));
        }
        fp.word(slots.len() as u64);
        slots.iter().for_each(|s| _ = fp.word(s.is_some() as u64));
        let tapes: Vec<&Tape> = slots.into_iter().flatten().collect();
        let ctx = ctx.project(&tapes);
        let names = cache::question(&mut fp, &tapes, &ctx)?;
        faces.iter().for_each(|&t| _ = fp.word(names.tag(t) as u64));
        Some(cache::key(crate::code(), fp.value()))
    }

    fn key_as(&self, ctx: &Ctx, words: &str, tapes: &[&Tape], both_ways: bool) -> Option<(u128, Ctx)> {
        // Every field named, so one added must be keyed too.
        let Setup {
            physics,
            shape,
            coef,
            coef_const,
            nu,
            strength,
            body,
            fixes,
            loads,
            lo,
            hi,
            h,
            pressure_grid,
            tol: _,
            support_margin,
            modes,
            density,
            transient,
            split_as,
            both_ways: _,
        } = self.setup;
        let mut fp = graph::Fingerprint::default();
        fp.str(words);
        if both_ways {
            fp.str("both ways");
        }
        let gravity = body.as_ref().map(|b| b.1);
        fp.str(&format!("{physics:?} {coef_const:?} {gravity:?} {lo:?} {hi:?} {h:?} {pressure_grid:?} {support_margin:?} {modes} {transient:?} {split_as:?}"));
        let mut slots: Vec<Option<&Tape>> = vec![Some(shape), Some(coef), nu.as_deref(), strength.as_deref(), density.as_deref(), body.as_ref().map(|b| &*b.0)];
        fp.word(fixes.len() as u64).word(loads.len() as u64);
        for Fix { name: _, region: _, boundary, dofs, value, film, normal, free, rigid } in fixes {
            fp.str(&format!("{boundary:?} {dofs:?} {film:?} {normal} {free:?} {rigid}"));
            for v in value {
                match v {
                    Held::Number(x) => _ = fp.word(0).f64(*x),
                    Held::Field(t) => {
                        fp.word(1);
                        slots.push(Some(t));
                    }
                }
            }
        }
        for Load { name: _, region: _, total, total_t, pressure, torque } in loads {
            fp.str(&format!("{total:?} {torque:?}"));
            slots.extend((0..3).map(|k| total_t.as_ref().map(|t| &*t[k])).chain([pressure.as_deref()]));
        }
        // Face tags are renumbered by the hashed question.
        let mut faces = Vec::new();
        for r in fixes.iter().map(|f| &f.region).chain(loads.iter().map(|l| &l.region)) {
            slots.push(Some(match r {
                RegionSel::Field(t) => {
                    fp.word(0);
                    t
                }
                RegionSel::Face { shape, tag, normal, depth } => {
                    fp.word(1).str(&format!("{normal:?} {depth:?}"));
                    faces.push(*tag);
                    shape
                }
            }));
        }
        fp.word(self.refinements.len() as u64);
        for Refinement { region, res } in self.refinements {
            fp.f64(*res);
            slots.push(Some(region));
        }
        slots.extend(tapes.iter().map(|t| Some(*t)));
        fp.word(slots.len() as u64);
        slots.iter().for_each(|s| _ = fp.word(s.is_some() as u64));
        let tapes: Vec<&Tape> = slots.into_iter().flatten().collect();
        let ctx = ctx.project(&tapes);
        let names = cache::question(&mut fp, &tapes, &ctx)?;
        faces.iter().for_each(|&t| _ = fp.word(names.tag(t) as u64));
        Some((cache::key(crate::code(), fp.value()), ctx))
    }
}

/// `run` on each job, at most `n` at a time; results in job order.
pub fn at_once<J: Sync, T: Send>(n: usize, jobs: &[J], run: impl Fn(&J) -> T + Sync) -> Vec<T> {
    jobs.chunks(n.max(1)).flat_map(|some| some.par_iter().map(&run).collect::<Vec<T>>()).collect()
}

/// Solves of `need` bytes each that fit in available memory, at least one. `memory_estimate` is
/// 0.31 to 1.47x the true need, so they may fill 0.3 of it.
pub fn solves_at_once(need: f64) -> usize {
    memory::available().map_or(1, |have| (0.3 * have / need.max(1.0)) as usize).max(1)
}

#[cfg(test)]
mod cache_validation_tests;

// `code()`, the cache-key identity of this crate's code (build.rs); last, so it hashes the rest.
include!(concat!(env!("OUT_DIR"), "/code.rs"));
