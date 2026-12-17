//! A `flow` form read into a setup: its box, faces and lattice, and
//! running it.

use super::*;

/// Per axis and side of the outer bounds `lo..hi` (up to `bound` out) whose
/// face is given (not a wall; None at a wall): where the fluid begins there,
/// which the lattice's face is put on (`lattice_box`), and the plane past
/// which the flow reads its fields as they are there, half a cell `h` past
/// it. Found to a thousandth of a cell by interval bounds on slabs
/// (`fluid_begins`); where they stall short of the fluid (a rotated or
/// blended shape: the plane half a cell past where they stop holds no
/// fluid), by planes sampled at most 256 times along each other axis
/// between there and the bounds' whole accuracy (where the fluid has
/// begun): the first that holds fluid. Where even that plane holds none
/// (the fluid narrower than the samples' spacing there), the fields are
/// read past the bounds' whole accuracy.
pub(crate) fn face_planes(tape: &Tape, ctx: &Ctx, lo: V3, hi: V3, bound: f64, faces: [[ink_lbm::Face; 2]; 3], h: f64) -> [[Option<(f64, f64)>; 2]; 3] {
    let tol = h / 1024.0;
    std::array::from_fn(|a| {
        std::array::from_fn(|side| {
            if faces[a][side] == ink_lbm::Face::Wall {
                return None;
            }
            let sign = [1.0, -1.0][side];
            let (b, c) = ((a + 1) % 3, (a + 2) % 3);
            let n = |k: usize| (((hi[k] - lo[k]) / h).ceil() as usize).clamp(1, 256);
            let (nb, nc) = (n(b), n(c));
            // whether the plane at `at` along `a` holds fluid at a sample
            let holds = |at: f64| {
                let pts: Vec<V3> = (0..nb * nc)
                    .map(|i| {
                        let mut p = [0.0; 3];
                        p[a] = at;
                        p[b] = lo[b] + ((i % nb) as f64 + 0.5) * (hi[b] - lo[b]) / nb as f64;
                        p[c] = lo[c] + ((i / nb) as f64 + 0.5) * (hi[c] - lo[c]) / nc as f64;
                        p
                    })
                    .collect();
                inside_at(tape, ctx, &pts).contains(&true)
            };
            let (at, left) = fluid_begins(tape, ctx, lo, hi, a, side, bound, tol);
            if holds(at + sign * (left + 0.5 * h)) {
                return Some((at, at + sign * (left + 0.5 * h)));
            }
            let (mut out, mut inn) = (at + sign * left, [lo, hi][side][a] + sign * (bound + 0.5 * h));
            if !holds(inn) {
                return Some((at, inn));
            }
            while (inn - out).abs() > tol {
                let mid = 0.5 * (out + inn);
                if holds(mid) { inn = mid } else { out = mid }
            }
            Some((out, inn + sign * 0.5 * h))
        })
    })
}

/// The coarsest cell for a flow with periodic axes, and per periodic axis
/// how many of them span its period (`periods`, written: the fluid's field
/// cannot say it, a wall at the end of the period and none at all being
/// the same fluid). A periodic lattice spans its period exactly: a lattice a
/// cell longer joins its faces a cell past the period, so a 2D body's force
/// per span (a cylinder in a slab 4 mm deep on a lattice 5 to 8 cells deep)
/// read 25 to 100% high, and one shorter (to where the fluid ends) dropped a
/// wall at the period's end. The fluid's own extent along it (`planes`)
/// must fit in the period. With the cell `top` asked (`own` false: a
/// command's or a claim's res, a band's coarser runs), every period must be
/// whole cells of it, or it is refused naming the nearest cells either side
/// that divide every period; picked by the flow (`own`: its (res r), else
/// the default), it is the nearest to `top` that makes every period four
/// cells or a multiple of four, so the cells of twice and four times it
/// (the band's and a claim's grid study) divide the periods too. Whole to a
/// hundredth of a cell.
fn periodic_cells(
    planes: &[[Option<(f64, f64)>; 2]; 3],
    faces: [[ink_lbm::Face; 2]; 3],
    periods: [Option<f64>; 3],
    top: f64,
    own: bool,
) -> Result<(f64, [Option<usize>; 3]), String> {
    let axes: Vec<usize> = (0..3).filter(|&a| faces[a][0] == ink_lbm::Face::Periodic).collect();
    if axes.is_empty() {
        return Ok((top, [None; 3]));
    }
    let name = |a: usize| ["x", "y", "z"][a];
    let mut p = [0.0; 3];
    for &a in &axes {
        p[a] = periods[a].ok_or_else(|| format!("its {} faces are periodic but give no period: (periodic P)", name(a)))?;
        if let (Some((lo, _)), Some((hi, _))) = (planes[a][0], planes[a][1])
            && hi - lo > p[a] + top / 100.0
        {
            return Err(format!("its fluid along {} spans {:.4} mm, past its period, {} mm: a periodic flow's fluid fits in one period", name(a), hi - lo, p[a]));
        }
    }
    let whole = |x: f64, of: f64| (x - x.round()).abs() <= 0.01 && x.round() >= 1.0 && (x.round() as u64).is_multiple_of(of as u64);
    // cells that divide every period, `of` cells or a multiple of `of` each:
    // the first axis's period over k of them
    let a0 = axes[0];
    let fits = |c: f64, of: f64| axes.iter().all(|&a| whole(p[a] / c, of));
    let near = |of: f64, below: bool| {
        (1..=1 << 16)
            .map(|k| p[a0] / (of * k as f64))
            .filter(|&c| fits(c, of))
            .filter(|&c| if below { c <= top * (1.0 + 1e-9) } else { c >= top * (1.0 - 1e-9) })
            .min_by(|x, y| (x / top).ln().abs().total_cmp(&(y / top).ln().abs()))
    };
    let periods_said = axes.iter().map(|&a| format!("{} mm along {}", p[a], name(a))).collect::<Vec<_>>().join(", ");
    let top = if own {
        let pick = [near(4.0, true), near(4.0, false)].into_iter().flatten().min_by(|x, y| (x / top).ln().abs().total_cmp(&(y / top).ln().abs()));
        pick.ok_or_else(|| format!("no cell divides its periods ({periods_said}) into whole cells: give periods with a common measure"))?
    } else if fits(top, 1.0) {
        top
    } else {
        let said = |c: Option<f64>| c.map_or("none".to_string(), |c| format!("{c:.6}"));
        return Err(format!(
            "its periods ({periods_said}) are not whole cells of {top:.6} mm: a periodic lattice spans its period exactly; give (res r) dividing every period, as {} or {}",
            said(near(1.0, true)),
            said(near(1.0, false))
        ));
    };
    let mut out = [None; 3];
    for &a in &axes {
        out[a] = Some((p[a] / top).round() as usize);
    }
    Ok((top, out))
}

/// The lattice's box for the outer bounds `lo..hi` and the given faces'
/// planes (`face_planes`): its face lies where the fluid begins on a given
/// side, and on a periodic axis it spans the period from there, `cells` of
/// `top` (`periodic_cells`), the fields read as they are to half a cell
/// `h` inside its far end (`planes` set so). Outside it, a body standing on the face (an
/// Ahmed body on its stilts, a car's wheels) had its section carried down
/// to the lattice's face at the outer bounds, its clearance grown by the
/// bounds' slack, which follows the box's size. With both sides of an axis
/// given, on the low one: the box grows to whole cells past the high one
/// (`ink_lbm::Setup::dims`; `refine::places`, whole cells `top`, the
/// coarsest), its fields read on there; with the high side alone, the box
/// grows past the low side's wall instead.
pub(crate) fn lattice_box(
    mut lo: V3,
    mut hi: V3,
    planes: &mut [[Option<(f64, f64)>; 2]; 3],
    faces: [[ink_lbm::Face; 2]; 3],
    top: f64,
    h: f64,
    cells: [Option<usize>; 3],
) -> (V3, V3) {
    for a in 0..3 {
        if let (Some((at, _)), Some(n)) = (planes[a][0], cells[a]) {
            (lo[a], hi[a]) = (at, at + n as f64 * top);
            // (the fields read as they are to half a cell inside the
            // period's end: a wall there is kept)
            planes[a][1] = Some((hi[a], hi[a] - 0.5 * h));
            continue;
        }
        if faces[a][0] == ink_lbm::Face::Periodic {
            continue;
        }
        match planes[a] {
            [Some((at, _)), _] => lo[a] = at,
            [None, Some((at, _))] => {
                lo[a] = at - ((at - lo[a]) / top - 1e-9).ceil().max(1.0) * top;
                hi[a] = at;
            }
            [None, None] => {}
        }
    }
    (lo, hi)
}

/// Where both faces of an axis are given and the high one a wall that
/// moves or a slip plane (a channel's, a lid's), how far the lattice's high
/// face lies past where the fluid ends (`lattice_box`: the box whole cells
/// `top` from the low face), as a warning: the fluid there is read on to
/// it, so the channel is that much deeper.
pub(crate) fn high_faces_past(lo: V3, hi: V3, planes: &[[Option<(f64, f64)>; 2]; 3], faces: [[ink_lbm::Face; 2]; 3], top: f64) -> Vec<String> {
    (0..3)
        .filter_map(|a| {
            let (Some(_), Some((end, _))) = (planes[a][0], planes[a][1]) else { return None };
            if !matches!(faces[a][1], ink_lbm::Face::Moving(_) | ink_lbm::Face::Slip) {
                return None;
            }
            let face = lo[a] + ((hi[a] - lo[a]) / top - 1e-9).ceil().max(1.0) * top;
            let past = face - end;
            (past > top / 1024.0).then(|| {
                format!(
                    "the +{} face lies {past:.4} mm past where the fluid ends ({:.4} of a cell): the lattice is whole cells from the -{} face, which lies where the fluid begins, and the fluid is read on to it; give the fluid a length along {} a whole number of cells ({top:.4} mm) to put both faces on it",
                    ["x", "y", "z"][a],
                    past / top,
                    ["x", "y", "z"][a],
                    ["x", "y", "z"][a]
                )
            })
        })
        .collect()
}

/// Where the fluid of `tape` begins on side `side` (0 low, 1 high) of axis
/// `a` of its outer bounds `lo..hi` (`query::bounds`, up to `bound` out):
/// the plane past which interval bounds prove no fluid (slabs of the box,
/// halved to `tol`), and how much further on it may still begin.
fn fluid_begins(tape: &Tape, ctx: &Ctx, lo: V3, hi: V3, a: usize, side: usize, bound: f64, tol: f64) -> (f64, f64) {
    let (mut out, mut inn) = if side == 0 { (lo[a], (lo[a] + bound).min(hi[a])) } else { (hi[a], (hi[a] - bound).max(lo[a])) };
    while (inn - out).abs() > tol {
        let mid = 0.5 * (out + inn);
        let mut b: [ink_core::interval::I; 3] = std::array::from_fn(|k| ink_core::interval::I::new(lo[k], hi[k]));
        b[a] = ink_core::interval::I::new(out.min(mid), out.max(mid));
        if eval::eval_interval(tape, ctx, b, None).lo > 0.0 {
            out = mid;
        } else {
            inn = mid;
        }
    }
    (out, (inn - out).abs())
}

/// Solve a document's `(flow ...)` at the given parameters.
pub fn run(doc: &mut crate::lang::Doc, ctx: &Ctx, name: &str, res: Option<f64>) -> Result<Solution, crate::InkError> {
    run_with(doc, ctx, name, res, None, [0.0; 3], true, &mut |_| true)
}

/// `run`, its lattice moved `shift` of a cell along each axis (`ink flow`'s
/// placements; 0, as `run`), its flow watched (`ink_lbm::solve_with`). Full
/// field results are requested by form outcomes or probes; summary commands
/// need only sample-time cell means. These direct runs do not share cached
/// outcomes.
///
/// `level_as`: the run whose level of its own a refined flow takes or
/// leaves (`ink_lbm::LevelAs`); None, as its own cells have it. One of the
/// runs an answer is read from at several cell sizes (its band's, a claim's
/// other grids') is given the answer's.
pub fn run_with(
    doc: &mut crate::lang::Doc,
    ctx: &Ctx,
    name: &str,
    res: Option<f64>,
    level_as: Option<LevelAs>,
    shift: V3,
    field_results: bool,
    watch: &mut dyn FnMut(&Progress) -> bool,
) -> Result<Solution, crate::InkError> {
    let (mut setup, face_notes) = setup_with(doc, ctx, name, res, shift, field_results)?;
    setup.flow.level_as = level_as;
    let mut sol = solve_with(&setup, ctx, watch).map_err(|m| crate::InkError::msg(format!("flow '{name}': {m}")))?;
    sol.report.warnings.extend(face_notes);
    Ok(sol)
}

/// The level of its own the flow takes on cells of `res` mm, its lattice
/// moved by `shift` and told `level_as`, as `run_with` runs it
/// (`ink_lbm::level_places`: found without a GPU): what a run taken as that
/// one is told (`Solution::level`), and the cells of the level it steps,
/// where it takes one.
pub fn level_taken(doc: &mut crate::lang::Doc, ctx: &Ctx, name: &str, res: f64, shift: V3, level_as: Option<LevelAs>) -> Result<(LevelAs, Option<CellSet>), crate::InkError> {
    let (mut setup, _) = setup_with(doc, ctx, name, Some(res), shift, false)?;
    setup.flow.level_as = level_as;
    ink_lbm::level_places(&setup.flow, ctx).map_err(|e| crate::InkError::msg(format!("flow '{name}': {e}")))
}

/// What setting `run_with`'s flow up would refuse, before a step and
/// without a GPU (`ink_lbm::preflight`): its ports' contact and overlap,
/// its relaxation time. Its answer: its cell size, and the ports that share
/// a body of fluid, each group by the ports' indices.
pub fn preflight(doc: &mut crate::lang::Doc, ctx: &Ctx, name: &str, res: Option<f64>, shift: V3) -> Result<(f64, Vec<Vec<usize>>), String> {
    let (setup, _) = setup_with(doc, ctx, name, res, shift, false).map_err(|e| e.message)?;
    Ok((setup.flow.h, ink_lbm::preflight(&setup.flow, ctx).map_err(|e| e.to_string())?))
}

/// A flow needs its enclosure even when its watch will stop it at step
/// zero. A stopped kernel search would leave the whole document window.
fn flow_geometry(doc: &mut lang::Doc, ctx: &Ctx, field: graph::NodeId) -> Result<Option<(graph::NodeId, std::sync::Arc<Tape>, query::Bounds)>, InkError> {
    use ink_kernel::stop::Limit;
    let reach = doc.reach(field, ctx);
    let (mut lo, mut hi) = (reach.lo, reach.hi);
    if reach.stopped {
        let tape = std::sync::Arc::new(Tape::new(&doc.g, field));
        match query::extent_with_limit(&tape, ctx, (lo, hi), Limit::NEVER) {
            query::Extent::Bounded(a, b) if (0..3).any(|k| a[k] < lo[k] || b[k] > hi[k]) => (lo, hi) = (a, b),
            query::Extent::Bounded(..) | query::Extent::Empty | query::Extent::Unbounded => {}
            query::Extent::Stopped => return Err(InkError::msg("the time limit stopped the search for the flow's enclosure")),
        }
    }
    let clipped = doc.clip(field, lo, hi);
    let tape = std::sync::Arc::new(Tape::new(&doc.g, clipped));
    let bounds = query::bounds_with_limit(&tape, ctx, lo, hi, Limit::NEVER).expect("the flow's enclosure has no search deadline");
    Ok(bounds.map(|b| (clipped, tape, b)))
}

/// `run_with`'s setup, and the notes on where its high faces lie.
fn setup_with(doc: &mut crate::lang::Doc, ctx: &Ctx, name: &str, res: Option<f64>, shift: V3, field_results: bool) -> Result<(Setup, Vec<String>), crate::InkError> {
    let f = doc.pick::<crate::FlowDef>("flow", Some(name))?;
    let (shape, visc, dens, steps, res0, faces, levels, band, periods) =
        (f.shape, doc.scalar(f.viscosity, ctx), doc.scalar(f.density, ctx), f.steps, f.res, f.faces, f.levels, f.band, f.periods);
    let (wall_motion, accel, speed) = (f.wall_motion.clone(), f.body_force, f.speed);
    let ports: Vec<(String, u32, Drive)> = f.ports.clone();
    let heat_def = f
        .heat
        .as_ref()
        .map(|h| (h.solid, doc.scalar(h.k_solid, ctx), h.inlet_temperature, h.sources.clone(), doc.scalar(f.k_fluid.expect("heat requires fluid conductivity"), ctx), f.cp_fluid));
    let (clipped, tape, (mut lo, mut hi, bound)) = flow_geometry(doc, ctx, shape)?.ok_or_else(|| InkError::msg(format!("flow '{name}': no fluid")))?;
    // With heat, the grid also covers the solid.
    if let Some((solid, ..)) = &heat_def
        && let Some((_, _, (slo, shi, _))) = flow_geometry(doc, ctx, *solid)?
    {
        (lo, hi) = ink_core::v3::box_union((lo, hi), (slo, shi));
    }
    // (refined, the cell given is the finest's; by default the coarsest's
    // is the uniform grid's)
    let given = res.or(res0);
    let mut h = given.unwrap_or(crate::query::max_extent(lo, hi) / 48.0 / (1u64 << (levels - 1)) as f64);
    // A face given (not a wall) closes the flow itself: the fluid reaches
    // it. Every field the flow reads is read, past half a cell inside where
    // the fluid begins on that side, as it is there, so the shape's own wall
    // on that side is the face (a tunnel's box-shaped air has slip sides,
    // not no-slip ones, where its faces are slip), and the lattice's face
    // lies where the fluid begins (`lattice_box`). Where the fluid begins is
    // found to a thousandth of a cell (`face_planes`): the bounds are an
    // outer box (the 20 mm Ahmed tunnel's were 10.7 mm out), and read past
    // their whole accuracy (a 256th of the model, 5.4 mm round a derby car)
    // a wheel on a moving floor stood on a block that deep, the wheel's
    // section there carried down to the floor, its front a wall the wheel's
    // spin moved through itself: the force on rolling wheels swung by their
    // whole drag and followed the box's size.
    let planes = face_planes(&tape, ctx, lo, hi, bound, faces, h);
    // A periodic axis's span is its period, where the fluid begins and ends
    // along it: whole cells (`periodic_cells`; by default the cells nearest
    // the usual size that divide it).
    let k = (1u64 << (levels - 1)) as f64;
    let (top, cells) = periodic_cells(&planes, faces, periods, h * k, res.is_none()).map_err(|e| crate::InkError::msg(format!("flow '{name}': {e}")))?;
    let mut notes = vec![];
    if let Some(r0) = res0.filter(|r0| res.is_none() && (top / k / r0 - 1.0).abs() > 1e-9) {
        notes.push(format!(
            "its (res {r0}) is taken as {:.6} mm: a periodic axis is whole cells of its period, four or a multiple of four, so the cells of twice and four times the size its band and claims read divide it too",
            top / k
        ));
    }
    h = top / k;
    let mut planes = planes;
    (lo, hi) = lattice_box(lo, hi, &mut planes, faces, top, h, cells);
    // Moved among the cells: the box, and with it its given faces, down by
    // `shift` of a cell along each axis but a periodic one (a periodic box
    // is its fluid's length); the box still reaches past the fluid's high
    // end (Setup::dims: whole cells), and the fluid is read on to a face
    // given there, as it is past the high face of an axis with both given.
    for a in (0..3).filter(|&a| faces[a][0] != ink_lbm::Face::Periodic) {
        lo[a] -= shift[a] * h;
    }
    let mut face_notes = high_faces_past(lo, hi, &planes, faces, top);
    face_notes.extend(notes);
    let reach_face = |g: &mut ink_core::graph::Graph, f: graph::NodeId| -> graph::NodeId {
        use ink_core::graph::Var;
        let map: Vec<(Var, graph::NodeId)> = [Var::X, Var::Y, Var::Z]
            .into_iter()
            .enumerate()
            .filter(|(a, _)| planes[*a].iter().any(|p| p.is_some()))
            .map(|(a, v)| {
                let mut c = g.var(v);
                if let Some((_, read)) = planes[a][0] {
                    let l = g.constant(read);
                    c = g.max(c, l);
                }
                if let Some((_, read)) = planes[a][1] {
                    let u = g.constant(read);
                    c = g.min(c, u);
                }
                (v, c)
            })
            .collect();
        if map.is_empty() { f } else { g.subst(f, &map) }
    };
    let fluid = reach_face(&mut doc.g, clipped);
    // (its walls' names from the shape as written: the clip's box, where its
    // side meets a wall, as the Ahmed tunnel's floor, took the wall's)
    let named = reach_face(&mut doc.g, shape);
    let mut flow = ink_lbm::Setup::new(Tape::new(&doc.g, fluid), lo, hi, h, visc, dens);
    flow.named = Some(Tape::new(&doc.g, named));
    flow.faces = faces;
    let regions: Vec<graph::NodeId> = ports.iter().map(|p| reach_face(&mut doc.g, p.1)).collect();
    flow.ports = ports
        .iter()
        .zip(&regions)
        .map(|((n, _, d), r)| ink_lbm::Port {
            name: n.clone(),
            region: Tape::new(&doc.g, *r),
            drive: match *d {
                Drive::Pressure(p) => ink_lbm::Drive::Pressure(doc.scalar(p, ctx) * 1e6), // MPa to the solver's Pa
                Drive::FlowRate(q) => ink_lbm::Drive::Flow(q),
                Drive::Speed(v) => ink_lbm::Drive::Speed(v),
                Drive::Profile(f) => ink_lbm::Drive::Profile(std::sync::Arc::new(Tape::new(&doc.g, f))),
            },
        })
        .collect();
    flow.field_results = field_results;
    flow.accel = accel;
    flow.speed = speed;
    flow.density_spread = DENSITY_SPREAD;
    flow.levels = levels;
    // the band by default where the flow meets a free stream (as fine as the
    // finest box round a body and its wake, at a fraction of the cells)
    flow.band = band.unwrap_or_else(|| flow.faces.iter().flatten().any(|f| matches!(f, ink_lbm::Face::Free(_))));
    flow.wall_motion = wall_motion
        .iter()
        .map(|(region, velocity, spin, about)| {
            let r = reach_face(&mut doc.g, *region);
            ink_lbm::WallMotion { region: Tape::new(&doc.g, r), velocity: *velocity, spin: *spin, about: *about }
        })
        .collect();
    if levels > 1 && heat_def.is_some() {
        return Err(crate::InkError::msg(format!("flow '{name}': heat on a refined flow (levels {levels}) is not solved yet: give it one level")));
    }
    if let Some(n) = steps {
        flow.max_steps = n;
    }
    let setup = Setup {
        names: doc.g.tag_names.clone(),
        flow,
        heat: heat_def.map(|(solid, k_solid, t_in, sources, k_fluid, cp_fluid)| Heat {
            solid: {
                let solid = reach_face(&mut doc.g, solid);
                Tape::new(&doc.g, solid)
            },
            k_solid,
            k_fluid,
            cp_fluid,
            inlet_temperature: t_in,
            sources: sources
                .iter()
                .map(|(n, r, p)| {
                    let r = reach_face(&mut doc.g, *r);
                    (n.clone(), Tape::new(&doc.g, r), *p)
                })
                .collect(),
        }),
    };
    Ok((setup, face_notes))
}
