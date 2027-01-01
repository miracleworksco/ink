use super::budget::{Budget, Refine, Rescue, SAMPLED_PER_CELL, afford, box_area, ladder, view_floor, work};
use super::target::bounded_local;
use crate::{Arc, Args, CliView, HashMap, InkError, Instant, Item, Mesh, Rigid, Session, Tape, V3, json, max_extent, measured, mesh, n, paint, union_bounds};
use ink::lang::look::Look;
use ink::view::Local;

/// The most cells `--res` accepts across a target's bounding span.
pub(super) const RES_CELLS: f64 = 20000.0;

pub struct Meshed {
    pub label: String,
    pub mesh: Arc<Mesh>,
    /// A colour for each of `paint_at`.
    pub colors: Arc<Vec<[f32; 3]>>,
    pub normals: Arc<Vec<[f32; 3]>>,
    pub paint_at: Arc<Vec<V3>>,
    /// Each triangle's corners' places in `paint_at` (seen::Viewed::paint); empty: its vertices'.
    pub paint: Arc<Vec<[u32; 3]>>,
    pub quality: Arc<Quality>,
    pub place: Option<Rigid>,
    pub off: f64,
    /// The triangles an STL holds for it, where the fold check made them and found none folded.
    pub stl: Option<Arc<Mesh>>,
}

pub struct Quality {
    pub res: f64,
    pub tol: f64,
    pub uniform_triangles: usize,
    pub moved: f64,
    pub deviation: Option<ink::simplify::Deviation>,
    pub unresolved: mesh::Unresolved,
    /// The box it was meshed in, in its own frame (`Meshed::place` puts it in the world).
    pub bounds: (V3, V3),
}

impl Meshed {
    pub(super) fn world(&self) -> Mesh {
        self.mapped(|p| self.world_point(p))
    }

    pub(super) fn mapped(&self, point: impl Fn(V3) -> V3) -> Mesh {
        self.mapped_from(&self.mesh, point)
    }

    /// `mesh`, in this body's frame, as this placement winds it: a reflection turns each triangle over.
    pub(super) fn mapped_from(&self, mesh: &Mesh, point: impl Fn(V3) -> V3) -> Mesh {
        Mesh {
            verts: mesh.verts.iter().copied().map(point).collect(),
            tris: if self.place.is_some_and(|r| r.det() < 0.0) { mesh.tris.iter().map(|&[a, b, c]| [a, c, b]).collect() } else { mesh.tris.clone() },
        }
    }

    pub(super) fn world_point(&self, p: V3) -> V3 {
        self.place.map_or(p, |r| r.apply(p))
    }
}

pub struct MeshHow {
    pub div: f64,
    pub tol_per_res: f64,
    pub measure: bool,
    pub budget: f64,
    pub by_area: bool,
    pub finest: f64,
    pub seen: bool,
    /// Cut at paint steps, for what shows paint (GLB, 3MF, render); geometry alone (STL, print-check) is not.
    pub paint: bool,
    /// Cut seams only for spatial RGB color (3MF holds RGB color only, not metallic/roughness/transmission).
    pub paint_color_only: bool,
    /// Cut seams only for spatial transmission (the renderer samples colour/finish per pixel).
    pub paint_transmission_only: bool,
    /// Only read the first vertex's colour (legend / uniform base when the renderer samples per pixel).
    pub first_color_only: bool,
    /// A picture alone: what its meshes may miss is sought only where that decides which are made finer,
    /// so its triangles are those of a view that reports it (`Unresolved::unsought` says which were not).
    pub picture: bool,
    /// Exporting STL: verify placed float32 triangles and re-simplify any placement whose
    /// world-placed float32 rounding folds triangles.
    pub stl: bool,
}

impl MeshHow {
    pub(super) const PRINT: Self = Self {
        div: 256.0,
        tol_per_res: 1.0 / 30.0,
        measure: false,
        budget: 0.0,
        by_area: false,
        finest: 0.0,
        seen: false,
        paint: false,
        paint_color_only: false,
        paint_transmission_only: false,
        first_color_only: false,
        picture: false,
        stl: false,
    };

    // `cap`: the most triangles a mesh the rescue pays for may sample (Refine::cap); else INFINITY.
    fn limit(&self, at_1: f64, h: f64, cap: f64) -> mesh::Limit {
        let planned = at_1 / (h * h);
        let most = self.budget.min(cap);
        match self.seen {
            true => mesh::Limit { bricks: mesh::Limit::bricks_for(most), search: mesh::Limit::samples_for(planned.min(most)) },
            false => mesh::Limit { bricks: usize::MAX, search: mesh::Limit::samples_for(planned) },
        }
    }
}

#[test]
fn refined_mesh_search_tracks_cell_area_until_capped() {
    let view = MeshHow { seen: true, budget: 500.0, ..MeshHow::PRINT };
    let coarse = view.limit(100.0, 1.0, f64::INFINITY);
    let fine = view.limit(100.0, 0.5, f64::INFINITY);
    assert_eq!(fine.search, coarse.search * 4.0);
    assert_eq!(fine.bricks, coarse.bricks);
    assert_eq!(view.limit(100.0, 0.25, 300.0).search, mesh::Limit::samples_for(300.0));
    assert_eq!(view.limit(100.0, 0.25, f64::INFINITY).search, mesh::Limit::samples_for(500.0));
    assert_eq!(MeshHow::PRINT.limit(100.0, 0.25, 300.0).search, mesh::Limit::samples_for(1600.0));
}

pub(super) fn mesh_items(s: &mut Session, a: &Args, items: &[Item], how: MeshHow) -> Result<(Vec<Meshed>, Option<Budget>), InkError> {
    let plan = plan_meshes(s, a, items, &how)?;
    make_meshes(s, a, plan, &how)
}

pub struct Plan {
    pub playback: Playback,
    pub jobs: Vec<(Item, usize)>,
    pub boxes: Vec<(V3, V3, f64, Option<f64>)>,
    pub times: Vec<f64>,
    pub targets: Vec<(String, usize, Option<Rigid>, Option<(Local, V3, V3)>)>,
    pub frames: Option<Box<dyn Fn(&[(usize, usize, usize, f64)]) -> f64>>,
    pub res: Option<f64>,
    pub coarsest: f64,
    div: f64,
    floor: f64,
    seen: bool,
}

impl Plan {
    // Keep the 3MF targets first so their palette indices stay unchanged. Only spatial paint
    // changes the mesher's inputs. Give those jobs a bare copy for STL, shared across placements.
    pub(super) fn add_stl(&mut self, s: &Session, color_only: bool) {
        let mut bare = HashMap::new();
        for j in 0..self.jobs.len() {
            let (it, k) = &self.jobs[j];
            let has_spatial = if color_only { spatial_color(s, &it.attrs).next().is_some() } else { spatial_paint(s, &it.attrs).next().is_some() };
            if has_spatial {
                bare.insert(j, self.jobs.len());
                self.jobs.push((Item { attrs: Default::default(), ..it.clone() }, *k));
                self.boxes.push(self.boxes[j]);
                self.times.push(self.times[j]);
            }
        }
        if !bare.is_empty() {
            let n = self.targets.len();
            self.targets.extend_from_within(..);
            for (_, j, _, _) in &mut self.targets[n..] {
                if let Some(&other) = bare.get(j) {
                    *j = other;
                }
            }
        }
    }

    pub fn own(&self, lo: V3, hi: V3) -> f64 {
        let h = match self.seen {
            true => (box_area(lo, hi) / (6.0 * self.div * self.div)).sqrt(),
            false => (max_extent(lo, hi) / self.div).max(self.floor),
        };
        h.min(self.coarsest)
    }
}

pub(super) fn moves(s: &Session, it: &Item) -> bool {
    it.instance.as_ref().is_some_and(|(_, xf)| ink::claims::reads_t(s, &xf.r.iter().flatten().chain(&xf.t).copied().collect::<Vec<_>>()))
}

// Check the proper part R(t) F of a moving reflection with the same rigidity
// test at every sample. Keep R itself for placement and export.
fn moving_reflection(s: &mut Session, it: &Item, moments: &[ink::eval::Ctx]) -> Option<(String, Rigid)> {
    let (_, xf) = it.instance.as_ref()?;
    let at = s.numbers(xf)?;
    if at.det() >= 0.0 || !moves(s, it) {
        return None;
    }
    let mut proper = it.clone();
    for row in &mut proper.instance.as_mut()?.1.r {
        row[0] = s.doc.g.neg(row[0]);
    }
    s.rigid(&proper, moments).map(|(body, _)| (body, at))
}

pub fn plan_meshes(s: &mut Session, a: &Args, items: &[Item], how: &MeshHow) -> Result<Plan, InkError> {
    let res = a.cell("res")?;
    let coarsest = a.cell("max-res")?.unwrap_or(f64::INFINITY);
    let tol = a.f64("accuracy")?;
    if tol.is_some_and(|t| !(t >= 0.0 && t.is_finite())) {
        return Err(InkError::msg("--accuracy must be 0 (uniform) or positive and finite"));
    }
    if tol.is_some_and(|t| t > 0.0 && !(t / 4.0).is_normal()) {
        return Err(InkError::msg("--accuracy is too small to measure a crossing"));
    }
    let mut playback = Playback::default();
    // The load-pose picture only places each body here. Its moving wires have no other poses.
    if how.seen && !(a.cmd == "render" && a.flag("load-pose")?) && items.iter().any(|it| moves(s, it)) {
        playback.sample(s, items)?;
    }
    // One picture is of this moment alone. An animation holds a part at every sample.
    let refused = if a.cmd == "render" { Vec::new() } else { std::mem::take(&mut playback.refused) };
    let open: Vec<Item>;
    let items = if refused.is_empty() {
        items
    } else {
        open = items.iter().filter(|it| refused.iter().all(|(who, _)| *who != it.label)).cloned().collect();
        if open.is_empty() {
            return Err(ink::lang::not_available(&refused[0].0, &refused[0].1));
        }
        s.refused.extend(refused);
        &open
    };
    let moments = &playback.contexts;
    let locals: Vec<Option<(u32, Rigid, Option<Local>)>> = items
        .iter()
        .map(|it| {
            let local = bounded_local(s, it)?;
            // Only GLB export reflects the corner normals and paint along with the mesh.
            let rigid = s.rigid(it, moments).or_else(|| {
                if moments.is_empty() || a.cmd == "render" {
                    return None;
                }
                moving_reflection(s, it, moments)
            });
            Ok(match (rigid, local) {
                (Some(_), Some(l)) => Some((l.shape, l.at, Some(l))),
                (Some((body, rg)), None) if how.seen => {
                    let shape = s.doc.body(&body).unwrap().shape;
                    s.whole(shape).then_some((shape, rg, None))
                }
                _ => None,
            })
        })
        .collect::<Result<_, InkError>>()?;
    let bounds: Vec<Option<(V3, V3, f64)>> = items
        .iter()
        .zip(&locals)
        .map(|(it, l)| {
            let result = match l {
                Some((shape, rg, _)) if how.seen => s.bounds_checked(*shape).map(|b| {
                    b.map(|(lo, hi, h)| {
                        let (a, b) = rg.aabb(lo, hi);
                        (a, b, h)
                    })
                }),
                _ => s.item_bounds_checked(it).map(|b| b.0),
            };
            result.map_err(|_| InkError::bounds_stopped(&it.label))
        })
        .collect::<Result<_, _>>()?;
    let all: Vec<(V3, V3, f64)> = bounds.iter().flatten().copied().collect();
    let empty = || {
        let names: Vec<&str> = items.iter().map(|it| it.label.as_str()).collect();
        InkError {
            hint: Some("a shape is empty where nothing is inside it: a max (intersection) of shapes that do not overlap, say; a union is their min".into()),
            ..InkError::msg(format!("nothing to mesh: every target is empty ({})", names.join(", ")))
        }
    };
    let Some((ulo, uhi)) = union_bounds(&all) else { return Err(empty()) };
    let floor = if how.seen { 0.0 } else { max_extent(ulo, uhi) / (8.0 * how.div) };
    let mut plan = Plan { playback, jobs: Vec::new(), boxes: Vec::new(), times: Vec::new(), targets: Vec::new(), frames: None, res, coarsest, div: how.div, floor, seen: how.seen };
    let mut shared: HashMap<(String, u64), usize> = HashMap::new();
    for (k, ((it, b), l)) in items.iter().zip(&bounds).zip(&locals).enumerate() {
        let Some((lo, hi, _)) = *b else { continue };
        let h = res.unwrap_or(plan.own(lo, hi));
        ink::lang::command::too_fine("--res", h, max_extent(lo, hi), RES_CELLS, &format!("'{}'", it.label))?;
        if let Some((shape, rg, local)) = *l {
            let body = it.instance.as_ref().unwrap().0.clone();
            let Some((llo, lhi, _)) = s.bounds(shape) else { continue };
            let h = res.unwrap_or(plan.own(llo, lhi));
            let j = *shared.entry((body.clone(), h.to_bits())).or_insert_with(|| {
                plan.jobs.push((Item { label: body.clone(), shape, attrs: it.attrs.clone(), instance: None, links: Vec::new() }, k));
                plan.boxes.push((llo, lhi, h, None));
                plan.jobs.len() - 1
            });
            plan.targets.push((it.label.clone(), j, Some(rg), local.map(|l| (l, llo, lhi))));
            continue;
        }
        plan.jobs.push((Item { label: it.label.clone(), shape: s.doc.placed_field(it), attrs: s.doc.placed_attrs(it), instance: None, links: it.links.clone() }, k));
        plan.boxes.push((lo, hi, h, None));
        plan.targets.push((it.label.clone(), plan.jobs.len() - 1, None, None));
    }
    if plan.targets.is_empty() {
        return Err(empty());
    }
    plan.times = vec![1.0; plan.jobs.len()];
    Ok(plan)
}

fn thickness(lo: V3, hi: V3) -> f64 {
    ink::v3::sub(hi, lo).into_iter().fold(f64::INFINITY, f64::min)
}

// Bounds are conservative and can be several cells wider than the material.
// On a blank retry, find an interior plane along the shortest axis. This
// lets even a large sheet cross the grid without refining its entire area.
fn sheet_origin(tape: &Tape, ctx: &ink::eval::Ctx, mut lo: V3, hi: V3, how: &mut ink::seen::How) -> V3 {
    let span = ink::v3::sub(hi, lo);
    let axis = (0..3).min_by(|&i, &j| span[i].total_cmp(&span[j])).unwrap();
    let points: [V3; 65] = std::array::from_fn(|k| std::array::from_fn(|i| lo[i] + span[i] * if i == axis { k as f64 / 64.0 } else { 0.5 }));
    let mut values = Vec::new();
    ink::eval::eval_points(tape, ctx, &points, &mut values);
    if let Some((k, _)) = values.iter().enumerate().filter(|(_, v)| **v < 0.0).min_by(|a, b| a.1.total_cmp(b.1)) {
        // Pad outward by less than one cell, leaving the clipping tape alone.
        lo[axis] -= (lo[axis] - points[k][axis]).rem_euclid(how.res);
        // Simplifying across both sides at once can make the whole sheet
        // fail the crossing check and fall back to the unsimplified grid.
        let inside = values[..k].iter().rev().take_while(|&&v| v < 0.0).count() + values[k..].iter().take_while(|&&v| v < 0.0).count();
        let width = span[axis] * inside as f64 / 64.0;
        if how.tol.is_none() && width < how.res {
            how.tol = Some(width * how.tol_per_res);
        }
    }
    lo
}

/// How thick the material behind the surface at `at` is (INFINITY: thicker than `res`), as most of it is: each point,
/// moved onto the surface, is stepped inward along the field's normal, in steps 2^(1/4) apart from `res` / 1024 to `res`,
/// to where the field turns positive again, an upper bound within a step; of those that went inside, the first eighth.
/// A sheet thinner than a mesh's cells is drawn in stripes or not at all, and the mesh sees only what it sampled inside.
fn behind(tape: &Tape, ctx: &ink::eval::Ctx, at: &[V3], res: f64) -> f64 {
    use ink::v3::{norm, scale, sub};
    const SAMPLES: usize = 256;
    const STEPS: usize = 41;
    // How far outside the surface, along the field's unit normal, and that normal.
    let normal = |g: &[f64; 4]| {
        let d = [g[1], g[2], g[3]];
        let l = norm(d);
        (l > 0.0 && l.is_finite() && g[0].is_finite()).then(|| (g[0] / l, scale(d, 1.0 / l)))
    };
    let mut at: Vec<V3> = at.iter().step_by((at.len() / SAMPLES).max(1)).copied().collect();
    let mut grads = ink::eval::eval_grads(tape, ctx, &at);
    for _ in 0..2 {
        for (p, g) in at.iter_mut().zip(&grads) {
            if let Some((off, n)) = normal(g) {
                *p = sub(*p, scale(n, off));
            }
        }
        grads = ink::eval::eval_grads(tape, ctx, &at);
    }
    let depth = |k: usize| res * 2f64.powf((k as f64 - (STEPS - 1) as f64) / 4.0);
    let lines: Vec<V3> =
        at.iter().zip(&grads).filter_map(|(&p, g)| normal(g).map(|(_, n)| (p, n))).flat_map(|(p, n)| (0..STEPS).map(move |k| sub(p, scale(n, depth(k))))).collect();
    let mut f = Vec::new();
    ink::eval::eval_points(tape, ctx, &lines, &mut f);
    let mut thick: Vec<f64> = f
        .chunks(STEPS)
        .filter_map(|line| {
            let inside = line.iter().position(|&v| v < 0.0)?;
            Some(line[inside..].iter().position(|&v| v > 0.0).map_or(f64::INFINITY, |out| depth(inside + out)))
        })
        .collect();
    thick.sort_by(f64::total_cmp);
    thick.get(thick.len() / 8).copied().unwrap_or(f64::INFINITY)
}

/// Print advice only needs the surface. For a proven box its twelve triangles
/// are exact, including the bed footprint, at any sampling resolution.
fn box_surface(bounds: [[f64; 2]; 3]) -> Mesh {
    let verts = (0..8).map(|i: usize| std::array::from_fn(|k| bounds[k][(i >> k) & 1])).collect();
    let faces = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    let tris = faces.into_iter().flat_map(|[a, b, c, d]| [[a, b, c], [a, c, d]]).collect();
    Mesh { verts, tris }
}

pub fn make_meshes(s: &mut Session, a: &Args, plan: Plan, how: &MeshHow) -> Result<(Vec<Meshed>, Option<Budget>), InkError> {
    let (res, coarsest, tol) = (plan.res, plan.coarsest, a.f64("accuracy")?);
    let Plan { jobs, mut boxes, times, targets, frames, div, .. } = plan;
    use rayon::prelude::*;
    let sized = how.seen && res.is_none();
    let areas: Vec<f64> = match sized {
        true => {
            let fields: Vec<Arc<Tape>> = jobs.iter().map(|(it, _)| Arc::new(Tape::new(&s.doc.g, it.shape))).collect();
            fields.par_iter().zip(&boxes).map(|(t, b)| ink::seen::surface(t, &s.ctx, b.0, b.1)).collect()
        }
        false => vec![0.0; jobs.len()],
    };
    if sized && how.by_area {
        for (b, &area) in boxes.iter_mut().zip(&areas).filter(|(_, a)| **a > 0.0) {
            b.2 = b.2.min((area / (6.0 * div * div)).sqrt());
        }
    }
    let at_1: Vec<f64> = areas.iter().zip(&boxes).zip(&times).map(|((&area, b), t)| t * SAMPLED_PER_CELL * if area > 0.0 { area } else { box_area(b.0, b.1) }).collect();
    let parts: Vec<(f64, f64, f64)> = (0..jobs.len()).map(|j| (at_1[j], boxes[j].2, times[j])).collect();
    let floor = if sized { view_floor(&parts) } else { 0.0 };
    if sized {
        for (b, p) in boxes.iter_mut().zip(&parts) {
            let mut h = p.1.max(floor * p.2.cbrt());
            if how.by_area {
                // Don't let the assembly floor erase a small prototype. Aim for two
                // cells through it, within the sampling cost of one ordinary part.
                let thin = thickness(b.0, b.1);
                let affordable = (p.0 / (SAMPLED_PER_CELL * 6.0 * div * div)).sqrt();
                h = h.min((thin / 2.0).max(affordable).max(max_extent(b.0, b.1) / RES_CELLS));
            }
            b.2 = ladder(h).min(coarsest);
        }
    }
    let plan: Vec<(String, usize, Option<Rigid>, f64)> =
        targets.into_iter().map(|(label, j, place, local)| (label, j, place, local.map_or(0.0, |(l, lo, hi)| l.off(lo, hi, 2.0 * boxes[j].2)))).collect();
    let tapes: Vec<Arc<Tape>> = jobs.iter().zip(&boxes).map(|((it, _), &(lo, hi, h, _))| tape_of(s, it, lo, hi, h)).collect();
    let paints: Vec<Vec<Arc<Tape>>> = jobs
        .iter()
        .map(|(it, _)| {
            if !how.paint {
                Vec::new()
            } else if how.paint_transmission_only {
                transmission_tapes(s, &it.attrs)
            } else if how.paint_color_only {
                color_tapes(s, &it.attrs)
            } else {
                paint_tapes(s, &it.attrs)
            }
        })
        .collect();
    let ctx = &s.ctx;
    let labels: Vec<&str> = jobs.iter().map(|(it, _)| it.label.as_str()).collect();
    let free = |j: usize| sized && tol.is_none() && boxes[j].2 < coarsest;
    // A GLB uses the view's sampling budget, but a mesh export still
    // needs to check for crossings introduced by simplification.
    let seen_how = |j: usize, h: f64, cap: f64| ink::seen::How {
        res: h,
        limit: how.limit(at_1[j], h, cap),
        tol,
        tol_per_res: how.tol_per_res,
        bend: boxes[j].3,
        export: !how.seen || a.cmd == "mesh",
    };
    let mesh = |j: usize, h: f64, cap: f64, blank: bool, sought: bool| {
        let (lo, hi, _, _) = boxes[j];
        if !how.seen
            && !how.measure
            && !how.paint
            && tol.is_none()
            && let Some(bounds) = ink::lang::axis_box(&s.doc.g, ctx, jobs[j].0.shape)
        {
            let m = box_surface(bounds);
            let q = Quality { res: h, tol: 0., uniform_triangles: m.tris.len(), moved: 0., deviation: None, unresolved: Default::default(), bounds: (lo, hi) };
            return ((m, vec![], q, vec![], vec![]), 0.);
        }
        let mut options = seen_how(j, h, cap);
        let origin = if blank && how.by_area { sheet_origin(&tapes[j], ctx, lo, hi, &mut options) } else { lo };
        let want_normals = how.seen;
        let want_paint_at = how.seen || !paints[j].is_empty();
        let (v, dev) = match sought {
            true => drawn_with(&tapes[j], &paints[j], ctx, origin, hi, options, labels[j], want_normals, want_paint_at, how.measure),
            false => {
                let t = Instant::now();
                let v = ink::seen::mesh_unsought(&tapes[j], &paints[j], ctx, origin, hi, options);
                reported(&format!("{} at res {}", labels[j], measured(h)), v.cached, t);
                (v, None)
            }
        };
        let cost = work(&v);
        let mut m = viewed(v, (lo, hi));
        if how.measure {
            m.2.deviation = dev;
        }
        (m, cost)
    };
    // If the first pass uses little of the budget, we have to sample most meshes twice to decide what to refine.
    // Skip the extra pass for small plans. The estimate can still overshoot, e.g. for the cable wrist.
    let planned: f64 = at_1.iter().zip(&boxes).map(|(a, b)| a / (b.2 * b.2)).sum();
    let picture = how.picture && planned > how.budget / 3.0;
    let mut total = REPORTED.load(std::sync::atomic::Ordering::Relaxed) + jobs.len();
    if how.seen {
        ink::claims::progress(json!({"total": total, "of": "meshes", "kept": true}));
    }
    // Dispatch heaviest jobs first (longest-processing-time-first) to avoid straggler tails,
    // while placing results back in deterministic job order.
    let mut order: Vec<usize> = (0..jobs.len()).collect();
    order.sort_by(|&a, &b| {
        let wa = (at_1[a] / (boxes[a].2 * boxes[a].2)) * (tapes[a].len().max(1) as f64);
        let wb = (at_1[b] / (boxes[b].2 * boxes[b].2)) * (tapes[b].len().max(1) as f64);
        wb.total_cmp(&wa).then(a.cmp(&b))
    });
    let ordered: Vec<(usize, (Made, f64))> = order.par_iter().map(|&j| (j, mesh(j, boxes[j].2, f64::INFINITY, false, !picture))).collect();
    let mut slots: Vec<Option<(Made, f64)>> = (0..jobs.len()).map(|_| None).collect();
    for (j, res) in ordered {
        slots[j] = Some(res);
    }
    let first: Vec<_> = slots.into_iter().map(Option::unwrap).collect();
    let mut own: Vec<f64> = first.iter().map(|m| m.1).collect();
    let mut made: Vec<Made> = first.into_iter().map(|m| m.0).collect();
    if picture {
        // What a mesh missed can make it finer, and the work of finding out counts toward the budget that pays
        // for it. So it is sought a few meshes at a time, those that read most for each triangle first (the most
        // work for the least drawn again), until that budget is spent or no mesh is left that could be made
        // finer: seeking the rest would change no triangle. A blank mesh may be drawn past the budget, and the
        // picture names it, so each of those is sought.
        let (mut ask, mut rest): (Vec<usize>, Vec<usize>) = order.iter().partition(|&&j| made[j].0.tris.is_empty());
        let each = |j: usize| own[j] / made[j].2.uniform_triangles as f64;
        rest.sort_by(|&a, &b| each(b).total_cmp(&each(a)).then(a.cmp(&b)));
        loop {
            total += ask.len();
            ink::claims::progress(json!({"total": total, "of": "meshes", "kept": true}));
            let sought: Vec<_> = ask.par_iter().map(|&j| (j, mesh(j, boxes[j].2, f64::INFINITY, false, true))).collect();
            for (j, (m, cost)) in sought {
                (made[j], own[j]) = (m, cost);
            }
            let finer = |j: usize| {
                let (q, blank) = (&made[j].2, made[j].0.tris.is_empty());
                free(j) && (blank || how.finest < q.res && q.unresolved.refused == 0.0 && (q.unresolved.unsought || q.unresolved.thinnest > 0.0))
            };
            if rest.is_empty() || own.iter().sum::<f64>() >= how.budget || !(0..jobs.len()).any(finer) {
                break;
            }
            ask = rest.drain(..rest.len().min(4)).collect();
        }
    }
    let mut spent: f64 = own.iter().sum();
    let spent_first = spent;
    // A mesh that drew nothing leaves its body off the picture: when the view's budget is spent (the
    // first meshes of a big assembly can spend it several times over), it may still spend up to one more.
    let mut rescue = Rescue::new(how.budget);
    if how.seen && (how.by_area || sized && tol.is_none()) {
        let mut retries = vec![Some(0); jobs.len()];
        // A body whose first mesh drew nothing though its surface was measured is there: a view sized by bounds (which
        // a swept body's may overstate many times over) meshes it as that surface plans, and finer than its material,
        // gauged at some 1000 points of that surface, then at what it draws.
        let rescuing: Vec<bool> = (0..jobs.len()).map(|j| made[j].0.tris.is_empty() && areas[j] > 0.0 && !how.by_area).collect();
        let mut thick: Vec<f64> = (0..jobs.len())
            .into_par_iter()
            .map(|j| match rescuing[j] {
                true => {
                    let (lo, hi, _, _) = boxes[j];
                    let cells = (max_extent(lo, hi) / (areas[j] / 1000.0).sqrt()).min(RES_CELLS);
                    let at: Vec<V3> = ink::feature::surface(&tapes[j], ctx, lo, hi, cells).0.into_iter().map(|p| p.0).collect();
                    behind(&tapes[j], ctx, &at, made[j].2.res)
                }
                false => f64::INFINITY,
            })
            .collect();
        loop {
            let live: Vec<(usize, usize, usize, f64)> =
                (0..jobs.len()).filter(|&j| times[j] > 1.0).map(|j| (j, made[j].2.uniform_triangles, made[j].0.tris.len(), own[j])).collect();
            let frames = match &frames {
                Some(f) if !live.is_empty() => f(&live),
                _ => 0.0,
            };
            let mut room = how.budget - spent - frames;
            let candidates: Vec<Refine> = (0..jobs.len())
                .filter_map(|j| {
                    let q = &made[j].2;
                    let u = &q.unresolved;
                    let blank = made[j].0.tris.is_empty();
                    let attempts = retries[j]?;
                    let (lo, hi, _, _) = boxes[j];
                    // An empty grid can miss all evidence of material, including
                    // the thickness estimate. Retry per prototype even then.
                    let next = if blank && how.by_area {
                        if attempts >= 3 {
                            return None;
                        }
                        let thin = thickness(lo, hi);
                        let target = if thin > 0.0 { thin / 2.0 } else { q.res / 2.0 };
                        let estimate = if u.thinnest > 0.0 { u.thinnest.min(q.res) } else { q.res };
                        target.min(estimate / 2f64.powf(0.25)).max((at_1[j] / how.budget).sqrt())
                    } else if rescuing[j] && (blank || thick[j] < q.res) {
                        if blank && attempts >= 3 {
                            return None;
                        }
                        // As its surface plans, then a quarter as coarse each time it still draws nothing; under its
                        // material, as gauged or as the mesh saw it.
                        let surface = match (blank, attempts) {
                            (false, _) => f64::INFINITY,
                            (true, 0) => (areas[j] / (6.0 * div * div)).sqrt(),
                            (true, _) => q.res / 4.0,
                        };
                        let seen = if u.thinnest > 0.0 { u.thinnest.min(q.res) } else { f64::INFINITY };
                        surface.min(thick[j].min(seen) / 2f64.powf(0.25))
                    } else if free(j) && u.thinnest > 0.0 {
                        u.thinnest.min(q.res) / 2f64.powf(0.25)
                    } else {
                        return None;
                    };
                    // Half a pixel bounds the detail drawn, not whether a sheet thinner than that is drawn at all.
                    let finest = if rescuing[j] { 0.0 } else { how.finest };
                    let h = ladder(next).max(finest).max(ladder(max_extent(lo, hi) / RES_CELLS));
                    let drawn = 2.0 * u.material as f64 * q.res * q.res;
                    // A blank mesh's work is the search of its bounds: what its measured surface plans is the guide.
                    let planned = at_1[j] / (h * h);
                    let cost = if blank && rescuing[j] { planned } else { (times[j] * own[j] * (q.res / h).powi(2)).max(planned) };
                    (u.refused == 0.0 && h < q.res).then_some(Refine { job: j, res: h, cost, drawn, blank, rescued: false, cap: f64::INFINITY })
                })
                .collect();
            let again = afford(candidates, &mut room, &mut rescue);
            if again.is_empty() {
                break;
            }
            total += again.len();
            ink::claims::progress(json!({"total": total, "of": "meshes", "kept": true}));
            let finer: Vec<_> = again.par_iter().map(|r| (r, mesh(r.job, r.res, r.cap, r.blank, true))).collect();
            for (r, (m, c)) in finer {
                spent += c;
                if r.rescued {
                    rescue.settle(r, c);
                }
                // A change of grid phase can also miss a previously visible part.
                if !m.0.tris.is_empty() || r.blank {
                    retries[r.job] = retries[r.job].map(|n| n + 1);
                    if rescuing[r.job] && !m.0.tris.is_empty() {
                        thick[r.job] = behind(&tapes[r.job], ctx, &m.0.verts, m.2.res);
                    }
                    (made[r.job], own[r.job]) = (m, c);
                } else {
                    retries[r.job] = None;
                }
            }
        }
    }
    let budget = sized.then(|| Budget {
        jobs: plan.iter().map(|p| (p.0.clone(), p.1)).collect(),
        names: (0..jobs.len()).map(|j| plan.iter().find(|p| p.1 == j).map_or(jobs[j].0.label.clone(), |p| p.0.clone())).collect(),
        made: made.iter().zip(&times).map(|(m, t)| (m.2.res, t * m.2.uniform_triangles as f64)).collect(),
        parts,
        frames: vec![None; jobs.len()],
        floor,
        boxes: boxes.clone(),
        spent,
        first: spent_first,
        rescued: rescue.spent,
    });
    type Shared = (Arc<Mesh>, Arc<Vec<[f32; 3]>>, Arc<Vec<[f32; 3]>>, Arc<Vec<V3>>, Arc<Vec<[u32; 3]>>, Arc<Quality>);
    let first_only = how.first_color_only;
    let made: Vec<_> = made
        .into_par_iter()
        .enumerate()
        .map(|(j, (m, normals, q, at, paint))| {
            let at = match paints[j].is_empty() {
                true => at,
                false => inward(&tapes[j], ctx, boxes[j].0, boxes[j].2, &at, &m, &paint, &normals),
            };
            (m, normals, q, at, paint)
        })
        .collect();
    let want_colors = how.seen || how.paint;
    let made: Vec<Shared> = made
        .into_iter()
        .zip(&jobs)
        .map(|((m, normals, q, at, paint), (it, k))| {
            let colors = if !want_colors {
                Vec::new()
            } else {
                let sample_at = if first_only { &at[..at.len().min(1)] } else { &at[..] };
                s.colors(it, sample_at, *k)
            };
            (Arc::new(m), Arc::new(colors), Arc::new(normals), Arc::new(at), Arc::new(paint), Arc::new(q))
        })
        .collect();
    let palette = |k: usize| ink::lang::look::PALETTE[k % ink::lang::look::PALETTE.len()];
    let unpainted: Vec<bool> = jobs.iter().map(|(it, _)| ink::lang::look::Look::of(&it.attrs).color.is_none()).collect();
    // When exporting STL, check whether world-placed f32 rounding introduces a fold
    // that single-flip repair did not resolve; re-simplify only those placements.
    type PlaceKey = (usize, Option<([[u64; 3]; 3], [u64; 3])>);
    let place_key = |j: usize, place: Option<Rigid>| -> PlaceKey { (j, place.map(|r| (r.r.map(|row| row.map(f64::to_bits)), r.t.map(f64::to_bits)))) };
    let mut placed_fixes: HashMap<PlaceKey, Shared> = HashMap::default();
    let mut unfolded: HashMap<PlaceKey, Arc<Mesh>> = HashMap::default();
    if how.stl {
        let mut unique_places: Vec<(PlaceKey, usize, Option<Rigid>)> = Vec::new();
        let mut seen_keys = std::collections::HashSet::new();
        for &(_, j, place, _) in &plan {
            let key = place_key(j, place);
            if made[j].5.tol > 0.0 && seen_keys.insert(key) {
                unique_places.push((key, j, place));
            }
        }
        let checked: Vec<Option<Arc<Mesh>>> = unique_places
            .par_iter()
            .map(|&(_, j, place)| {
                let stl_mesh = super::mesh_output::stl_placed_mesh(&made[j].0, place);
                let folded = matches!(mesh::folded_faces(&stl_mesh, mesh::Coordinates::Binary, || false), Ok(Some(_)));
                (!folded).then(|| Arc::new(stl_mesh))
            })
            .collect();
        let mut folded_places: Vec<(PlaceKey, usize, Option<Rigid>)> = Vec::new();
        for (at, kept) in unique_places.into_iter().zip(checked) {
            match kept {
                Some(m) => _ = unfolded.insert(at.0, m),
                None => folded_places.push(at),
            }
        }
        if !folded_places.is_empty() {
            let rebuilt: Vec<(PlaceKey, usize, Made)> = folded_places
                .into_par_iter()
                .map(|(key, j, place)| {
                    let (lo, hi, _, _) = boxes[j];
                    let h = made[j].5.res;
                    let options = seen_how(j, h, f64::INFINITY);
                    let want_normals = how.seen;
                    let want_paint_at = how.seen || !paints[j].is_empty();
                    let check = |o: &Mesh| -> Vec<u32> {
                        let placed: Vec<V3> = o.verts.iter().map(|&p| place.map_or(p, |r| r.apply(p)).map(|x| (x as f32 + 0.0) as f64)).collect();
                        if placed.iter().flatten().all(|x| x.is_finite()) { mesh::folded_triangles(&placed, &o.tris, mesh::Coordinates::Stl) } else { Vec::new() }
                    };
                    let (v, dev) = ink::seen::mesh_with_check(&tapes[j], &paints[j], ctx, lo, hi, options, want_normals, want_paint_at, how.measure, &check);
                    let mut m = viewed(v, (lo, hi));
                    if how.measure {
                        m.2.deviation = dev;
                    }
                    // If local-pinning retries still leave a placed STL fold after single-flip
                    // repair, check whether the unsimplified uniform mesh exports unfolded.
                    let stl_mesh = super::mesh_output::stl_placed_mesh(&m.0, place);
                    if matches!(mesh::folded_faces(&stl_mesh, mesh::Coordinates::Binary, || false), Ok(Some(_))) {
                        let unsimp = ink::seen::How { tol: Some(0.0), ..options };
                        let (vu, devu) = ink::seen::mesh_with(&tapes[j], &paints[j], ctx, lo, hi, unsimp, want_normals, want_paint_at, how.measure);
                        let mut mu = viewed(vu, (lo, hi));
                        if how.measure {
                            mu.2.deviation = devu;
                        }
                        let u_stl = super::mesh_output::stl_placed_mesh(&mu.0, place);
                        if matches!(mesh::folded_faces(&u_stl, mesh::Coordinates::Binary, || false), Ok(None)) {
                            m = mu;
                        }
                    }
                    if !paints[j].is_empty() {
                        m.3 = inward(&tapes[j], ctx, boxes[j].0, boxes[j].2, &m.3, &m.0, &m.4, &m.1);
                    }
                    (key, j, m)
                })
                .collect();
            for (key, j, (m, normals, q, at, paint)) in rebuilt {
                let (it, k) = &jobs[j];
                let colors = if !want_colors {
                    Vec::new()
                } else {
                    let sample_at = if first_only { &at[..at.len().min(1)] } else { &at[..] };
                    s.colors(it, sample_at, *k)
                };
                placed_fixes.insert(key, (Arc::new(m), Arc::new(colors), Arc::new(normals), Arc::new(at), Arc::new(paint), Arc::new(q)));
            }
        }
    }
    Ok((
        plan.into_iter()
            .enumerate()
            .map(|(k, (label, j, place, off))| {
                let key = place_key(j, place);
                let (mesh, mut colors, normals, paint_at, paint, quality) = placed_fixes.get(&key).unwrap_or(&made[j]).clone();
                if unpainted[j] {
                    colors = Arc::new(vec![palette(k); colors.len()]);
                }
                Meshed { label, mesh, colors, normals, paint_at, paint, quality, place, off, stl: unfolded.get(&key).cloned() }
            })
            .collect(),
        budget,
    ))
}

/// Paint is read at least this far into the material, mm: where two pieces of a paint end on one face
/// (a heatsink cut by a shroud's cap, both topped at one height) or are tied there to within a few
/// micrometres, a point on the face is as near both, and which piece the paint picks turns on the
/// point's last digits, vertex to vertex. 4 µm in, it is in one and out of the other by twice that.
/// As the viewport reads it (shade.wgsl `paint_inward`).
pub const MIN_PAINT_INWARD: f64 = 0.004;

/// How far a point reading paint on a seam's side (a vertex where a paint steps reads it once a side,
/// just either side of the step) moves into its own side, in `MIN_PAINT_INWARD`s: a step leaning to the
/// surface would otherwise be crossed going in. Enough, where its triangles are some 64 µm across or
/// more (it moves at most a quarter of the way to them), for a step leaning up to about 60°.
const SEAM_ASIDE: f64 = 4.0;

/// `at`, where `tape`'s mesh `m` reads its paint (`Meshed::paint_at`, its corners' places in `paint`, their
/// normals `normals`), each moved `MIN_PAINT_INWARD` into the material along the field's gradient (Newton),
/// else along its corners' normal. A point on a seam moves first into its side, toward its triangles. In
/// a wall thinner than twice the depth, half as far, and so on; a point that would leave the material
/// stays where it was.
fn inward(tape: &Arc<Tape>, ctx: &ink::eval::Ctx, lo: V3, h: f64, at: &[V3], m: &Mesh, paint: &[[u32; 3]], normals: &[[f32; 3]]) -> Vec<V3> {
    use ink::v3::{add, cross, dot, norm, scale, sub, unit};
    let d = MIN_PAINT_INWARD;
    let corners = |f: usize| paint.get(f).copied().unwrap_or(m.tris[f]);
    // Each point's normal (its corners'), and whether it is read on a seam's side.
    let mut normal = vec![[0.0f64; 3]; at.len()];
    let mut seam = vec![false; m.verts.len()];
    for (f, t) in m.tris.iter().enumerate() {
        for (c, (&w, i)) in t.iter().zip(corners(f)).enumerate() {
            let n = normals.get(3 * f + c).map_or([0.0; 3], |n| n.map(f64::from));
            normal[i as usize] = add(normal[i as usize], n);
            seam[w as usize] |= i != w;
        }
    }
    let normal: Vec<V3> = normal.iter().map(|&n| if norm(n) > 0.0 { scale(n, 1.0 / norm(n)) } else { n }).collect();
    let mut toward = vec![([0.0f64; 3], [0.0f64; 3], 0usize); at.len()];
    for (f, t) in m.tris.iter().enumerate().filter(|(_, t)| t.iter().any(|&w| seam[w as usize])) {
        let mid = scale(add(add(m.verts[t[0] as usize], m.verts[t[1] as usize]), m.verts[t[2] as usize]), 1.0 / 3.0);
        for (c, (&w, i)) in t.iter().zip(corners(f)).enumerate().filter(|(_, (w, _))| seam[**w as usize]) {
            // Interior edges cancel in the fan for one paint read. The two
            // boundary edges give the seam tangent even when a long, narrow
            // triangle pulls the mean centroid almost parallel to the seam.
            let edge = |j: usize| unit(sub(m.verts[t[(c + j) % 3] as usize], m.verts[w as usize]));
            let e = &mut toward[i as usize];
            *e = (add(e.0, mid), add(e.1, sub(edge(1), edge(2))), e.2 + 1);
        }
    }
    let start: Vec<V3> = (0..at.len())
        .map(|i| {
            let (sum, tangent, k) = toward[i];
            if k == 0 {
                return at[i];
            }
            let to = sub(scale(sum, 1.0 / k as f64), at[i]);
            let along = sub(to, scale(normal[i], dot(to, normal[i])));
            let across = unit(cross(normal[i], tangent));
            let width = dot(along, across);
            let (dir, reach) = if width > 0.0 { (across, width) } else { (unit(along), norm(along)) };
            add(at[i], scale(dir, (SEAM_ASIDE * d).min(0.25 * reach)))
        })
        .collect();
    let local = ink::octree::Local::new(tape, ctx, lo, (8.0 * h).max(1e-3));
    let grads = |p: &[V3]| -> Vec<[f64; 4]> { local.grads(p) };
    let deep = |g: &[f64; 4]| {
        let n = norm([g[1], g[2], g[3]]);
        n > 0.0 && n.is_finite() && g[0] <= -0.9 * d * n
    };
    // Newton toward f = -d |grad f| (one step on a plane), kept where it lands deep enough and near.
    let mut p = start.clone();
    let mut done = vec![false; at.len()];
    let mut todo: Vec<usize> = (0..at.len()).collect();
    for step in 0..5 {
        let g = grads(&todo.iter().map(|&i| p[i]).collect::<Vec<_>>());
        todo = todo
            .into_iter()
            .zip(g)
            .filter_map(|(i, g)| {
                let n2 = g[1] * g[1] + g[2] * g[2] + g[3] * g[3];
                if deep(&g) {
                    done[i] = norm(sub(p[i], start[i])) <= 2.0 * d;
                    return None;
                }
                if step == 4 || !(n2 > 0.0 && n2.is_finite()) {
                    return None;
                }
                p[i] = sub(p[i], scale([g[1], g[2], g[3]], (g[0] + d * n2.sqrt()) / n2));
                Some(i)
            })
            .collect();
    }
    // Else along the corners' normal, a thin wall's half as far, and so on.
    for k in 0..4 {
        let left: Vec<usize> = (0..at.len()).filter(|&i| !done[i] && norm(normal[i]) > 0.0).collect();
        if left.is_empty() {
            break;
        }
        let q: Vec<V3> = left.iter().map(|&i| sub(start[i], scale(normal[i], d / f64::from(1 << k)))).collect();
        let g = grads(&q);
        for ((&i, q), g) in left.iter().zip(q).zip(g) {
            if g[0] < 0.0 {
                (p[i], done[i]) = (q, true);
            }
        }
    }
    (0..at.len()).map(|i| if done[i] { p[i] } else { at[i] }).collect()
}

pub fn drawn(tape: &Arc<Tape>, paint: &[Arc<Tape>], ctx: &ink::eval::Ctx, lo: V3, hi: V3, how: ink::seen::How, label: &str) -> ink::seen::Viewed {
    drawn_with(tape, paint, ctx, lo, hi, how, label, true, true, false).0
}

#[allow(clippy::too_many_arguments)]
fn drawn_with(
    tape: &Arc<Tape>,
    paint: &[Arc<Tape>],
    ctx: &ink::eval::Ctx,
    lo: V3,
    hi: V3,
    how: ink::seen::How,
    label: &str,
    want_normals: bool,
    want_paint_at: bool,
    measure: bool,
) -> (ink::seen::Viewed, Option<ink::simplify::Deviation>) {
    let t = Instant::now();
    let (v, dev) = ink::seen::mesh_with(tape, paint, ctx, lo, hi, how, want_normals, want_paint_at, measure);
    reported(&format!("{label} at res {}", measured(how.res)), v.cached, t);
    (v, dev)
}

/// A mesh, its corners' normals, how it was made, and where its paint is read by which corners.
type Made = (Mesh, Vec<[f32; 3]>, Quality, Vec<V3>, Vec<[u32; 3]>);

fn viewed(v: ink::seen::Viewed, bounds: (V3, V3)) -> Made {
    let q = Quality { res: v.res, tol: v.tol, uniform_triangles: v.uniform_triangles, moved: v.moved, deviation: None, unresolved: v.unresolved, bounds };
    (Mesh { verts: v.verts, tris: v.tris }, v.normals, q, v.paint_at, v.paint)
}

fn spatial_paint<'a>(s: &'a Session, attrs: &ink::lang::Attrs) -> impl Iterator<Item = u32> + 'a {
    let spatial = move |f: u32| s.doc.g.depends_on(f, |v| matches!(v, ink::graph::Var::X | ink::graph::Var::Y | ink::graph::Var::Z));
    Look::of(attrs).channels().into_iter().flatten().filter(move |&f| spatial(f))
}

fn spatial_color<'a>(s: &'a Session, attrs: &ink::lang::Attrs) -> impl Iterator<Item = u32> + 'a {
    let spatial = move |f: u32| s.doc.g.depends_on(f, |v| matches!(v, ink::graph::Var::X | ink::graph::Var::Y | ink::graph::Var::Z));
    Look::of(attrs).color.into_iter().flatten().filter(move |&f| spatial(f))
}

pub fn paint_tapes(s: &Session, attrs: &ink::lang::Attrs) -> Vec<Arc<Tape>> {
    spatial_paint(s, attrs).map(|f| Arc::new(Tape::new(&s.doc.g, f))).collect()
}

fn color_tapes(s: &Session, attrs: &ink::lang::Attrs) -> Vec<Arc<Tape>> {
    spatial_color(s, attrs).map(|f| Arc::new(Tape::new(&s.doc.g, f))).collect()
}

fn transmission_tapes(s: &Session, attrs: &ink::lang::Attrs) -> Vec<Arc<Tape>> {
    Look::of(attrs)
        .transmission
        .filter(|&f| s.doc.g.depends_on(f, |v| matches!(v, ink::graph::Var::X | ink::graph::Var::Y | ink::graph::Var::Z)))
        .map(|f| Arc::new(Tape::new(&s.doc.g, f)))
        .into_iter()
        .collect()
}

pub fn looks(s: &Session, attrs: &ink::lang::Attrs, verts: &[V3]) -> Vec<[f32; 3]> {
    use ink::lang::look::{METALLIC, ROUGHNESS, TRANSMISSION};
    let look = Look::of(attrs);
    paint(s, [look.metallic, look.roughness, look.transmission], [METALLIC, ROUGHNESS, TRANSMISSION], verts)
}

pub fn tape_of(s: &mut Session, it: &Item, lo: V3, hi: V3, h: f64) -> Arc<Tape> {
    let f = s.doc.clip(it.shape, [lo[0] - h, lo[1] - h, lo[2] - h], [hi[0] + h, hi[1] + h, hi[2] + h]);
    Arc::new(Tape::new(&s.doc.g, f))
}

pub static REPORTED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn reported(what: &str, cached: bool, t: Instant) {
    REPORTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let status = if cached { "cached" } else { "made" };
    ink::claims::progress(json!({"done": what, "status": status, "ms": n(t.elapsed().as_secs_f64() * 1e3)}));
}

/// One export's placement samples. Use the very poses that passed the
/// rigidity check when writing the animation, including its brief events.
#[derive(Default)]
pub struct Playback {
    pub times: Vec<f64>,
    pub contexts: Vec<ink::eval::Ctx>,
    pub warnings: Vec<String>,
    /// The parts that cannot be read at one of the samples, each with why at the first.
    pub refused: Vec<(String, InkError)>,
}

impl Playback {
    /// Samples the poses `items` are played back at.
    pub fn sample(&mut self, s: &Session, items: &[Item]) -> Result<(), InkError> {
        if self.times.is_empty() {
            *self = playback(s, items)?;
        }
        Ok(())
    }
}

fn playback(s: &Session, items: &[Item]) -> Result<Playback, InkError> {
    let mut warnings = Vec::new();
    let span = s.doc.t_span.unwrap_or((0.0, 1.0));
    let mut roots: Vec<_> =
        s.doc.assemblies.iter().flat_map(|a| &a.instances).flat_map(|i| i.at.r.iter().flatten().chain(&i.at.t)).copied().filter(|&i| s.doc.g.depends_on_t(i)).collect();
    roots.sort_unstable();
    roots.dedup();
    let len = span.1 - span.0;
    let n = ink::gltf::motion_intervals(len);
    let frames = (0..=n).map(|i| span.0 + len * i as f64 / n as f64).collect();
    let knots = if roots.is_empty() {
        vec![]
    } else {
        let tape = Tape::from_roots(&s.doc.g, &roots);
        let (knots, unchecked) = ink::motion::playback_events(&tape, &s.ctx.params, span, ink::stop::reached);
        if unchecked > 0 {
            warnings.push(format!("Motion event search left {unchecked} intervals unchecked. The animation may miss brief movements."));
        }
        knots
    };
    let times = ink::gltf::motion_times(frames, &knots);
    let moving: Vec<&Item> = items.iter().filter(|it| ink::claims::reads_t(s, &it.reads())).collect();
    let read: Vec<Vec<u32>> = moving.iter().map(|it| it.reads()).collect();
    let mut refused: Vec<(String, InkError)> = Vec::new();
    let mut contexts = Vec::with_capacity(times.len());
    for &t in &times {
        if ink::stop::reached() {
            return Err(InkError::time_limit("sampling motion"));
        }
        let (ctx, why) = s.doc.pose(&s.overrides, t).map_err(|e| InkError::msg(format!("at t = {t}: {e}")))?.each(&s.doc, &read);
        for (it, e) in moving.iter().zip(why) {
            if let Some(e) = e.filter(|_| refused.iter().all(|(who, _)| *who != it.label)) {
                refused.push((it.label.clone(), InkError { message: format!("at t = {t}: {}", e.message), ..e }));
            }
        }
        contexts.push(ctx);
    }
    Ok(Playback { times, contexts, warnings, refused })
}

#[test]
fn brief_lift_in_export_contexts() {
    for (seconds, peak, height) in
        [(150, 37.5625, 0), (150, 37.5, 3), (150, 37.5625, 3), (150, 37.625, 3), (150, 1.35, 3), (10, 1.35, 3), (10, 2.5, 3), (10, 0.954915028125263, 3), (10, 1.25, 3)]
    {
        let src = format!(
            r#"(import "std")
            (t-span 0 {seconds}s)
            (def u (/ t 1s))
            (def r (max 0 (- 1 (/ (abs (- u {peak})) 0.060))))
            (def ztip (* {height} (* r r) (- 3 (* 2 r))))
            (body tip (shape (box 2 2 2)))
            (assembly root (instance pen tip (at (move (+ 10 u) 20 ztip))))"#
        );
        let doc = ink::load_str(&src, "lift.ink", std::path::Path::new(".")).unwrap();
        let ctx = doc.ctx(&[], 0.).unwrap();
        let z = Tape::new(&doc.g, doc.assemblies.last().unwrap().instances[0].at.t[2]);
        let Playback { times, contexts, .. } = playback(&Session::new(doc, ctx), &[]).unwrap();
        let samples: Vec<_> = contexts.iter().map(|c| ink::eval::eval_point(&z, c, [0.; 3]) as f32).collect();
        eprintln!("{seconds}s peak {peak}: {} frames", times.len());
        assert!(times.len() <= (seconds * 30).min(1200) + 34);
        for ms in -70..=70 {
            let dt = ms as f64 / 1000.;
            let t = (peak + dt) as f32;
            let i = times.partition_point(|&x| (x as f32) < t);
            let s = (t - times[i - 1] as f32) / (times[i] as f32 - times[i - 1] as f32);
            let value = samples[i - 1] + s * (samples[i] - samples[i - 1]);
            let r = (1. - dt.abs() / 0.060).max(0.);
            assert!((value as f64 - height as f64 * r * r * (3. - 2. * r)).abs() < 0.01, "peak {peak}, offset {ms} ms: {value}");
        }
    }
}

#[test]
fn coarse_glb_keeps_thin_prototypes_and_both_washer_placements() {
    let src = r#"(import "std")
(body frame (shape (box 300 300 20)))
(body washer (shape (subtract (cylinder-z 3.5 0.5) (cylinder-z 1.6 2))))
(body sheet (shape (box 200 150 0.5)))
(body housing (shape (box 13 6 7)))
(body blade (shape (box 16.7 4 0.6)))
(assembly root (instance base frame) (instance left washer (at (move 20 0 11))) (instance right washer (at (move -20 0 11))) (instance shim sheet (at (move 0 0 12))) (instance switch housing (at (move 0 0 18))) (instance lever blade (at (move 0 0 22))))"#;
    let doc = ink::load_str(src, "thin.ink", std::path::Path::new(".")).unwrap();
    let ctx = doc.ctx(&[], 0.).unwrap();
    let mut s = Session::new(doc, ctx);
    let out = std::env::temp_dir().join(format!("ink-thin-{}.glb", std::process::id()));
    let a = Args::parse(&["mesh", "thin.ink", "--res", "2", "--out", out.to_str().unwrap()].map(str::to_string));
    let report = super::cmd_mesh(&mut s, &a).unwrap();
    let bytes = std::fs::read(&out).unwrap();
    std::fs::remove_file(out).unwrap();
    assert_eq!(report["watertight"], true);
    assert_eq!(report["instances"], 6);
    assert_eq!(report["distinct_meshes"], 5);
    for part in report["objects"].as_array().unwrap() {
        assert!(part["triangles"].as_u64().unwrap() > 0 && part["mesh_volume"].as_f64().unwrap() > 0. && part["shells"] == 1, "{part}");
    }

    let len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    let glb: serde_json::Value = serde_json::from_slice(&bytes[20..20 + len]).unwrap();
    let nodes = glb["nodes"].as_array().unwrap();
    let index = |name: &str| nodes.iter().find(|n| n["name"] == name).unwrap()["mesh"].as_u64().unwrap();
    assert_eq!(index("root/left"), index("root/right"));
    for (name, half) in [("root/left", [3.5, 3.5, 0.25]), ("root/shim", [100., 75., 0.25]), ("root/lever", [8.35, 2., 0.3])] {
        let primitive = &glb["meshes"][index(name) as usize]["primitives"][0];
        let pos = &glb["accessors"][primitive["attributes"]["POSITION"].as_u64().unwrap() as usize];
        let body = glb["meshes"][index(name) as usize]["name"].as_str().unwrap();
        let field = Tape::new(&s.doc.g, s.doc.body(body).unwrap().shape);
        let view = &glb["bufferViews"][pos["bufferView"].as_u64().unwrap() as usize];
        let offset = 28 + len + view["byteOffset"].as_u64().unwrap() as usize;
        for xyz in bytes[offset..][..view["byteLength"].as_u64().unwrap() as usize].as_chunks::<12>().0 {
            let point = std::array::from_fn(|i| f32::from_le_bytes(xyz[i * 4..][..4].try_into().unwrap()) as f64);
            assert!(ink::eval::eval_point(&field, &s.ctx, point).abs() < 0.05, "{name} {point:?}");
        }
        for (key, sign) in [("min", -1.), ("max", 1.)] {
            for (i, extent) in half.iter().enumerate() {
                let error = (pos[key][i].as_f64().unwrap() - sign * extent).abs();
                assert!(error < if i == 2 { 1e-5 } else { 0.05 }, "{name} {key} axis {i}: {error}");
            }
        }
    }
}

#[test]
fn a_broad_sheet_can_be_thinner_than_the_finest_affordable_cell() {
    let doc = ink::load_str(r#"(import "std") (body film (shape (box 1000 1000 0.2)))"#, "film.ink", std::path::Path::new(".")).unwrap();
    let ctx = doc.ctx(&[], 0.).unwrap();
    let mut s = Session::new(doc, ctx);
    let a = Args::parse(&["mesh", "film.ink", "--out", "film.glb"].map(str::to_string));
    let items = s.items(&a).unwrap();
    let (made, _) = mesh_items(&mut s, &a, &items, MeshHow { div: 32., budget: 1e5, ..super::SEEN }).unwrap();
    let sheet = &made[0];
    let analysis = mesh::analyze(&sheet.mesh);
    assert!(sheet.quality.res > 0.2);
    assert_eq!((analysis.boundary_edges, analysis.nonmanifold_edges), (0, 0));
    assert!((analysis.volume - 200_000.).abs() < 2_000., "{analysis:?}");
}
