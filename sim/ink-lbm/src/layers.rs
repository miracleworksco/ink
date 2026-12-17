//! A refined flow's level of its own: round solids whose laminar boundary
//! layer is under a cell, and in thin gaps.

use super::*;

/// How thin a laminar boundary layer may be, in cells of the walls' level,
/// before a refined flow puts a level finer round those walls (`thin_layers`,
/// `refine::gap_level`). Measured (ladder, sub-cell moves of
/// the box, half-spread of the drag): a sphere at Re 1e4 at 0.32 of a cell
/// +-12.9%, 0.64 +-5.0%; at Re 1e3 at 0.76 +-1.9%, 1.5 +-0.4%: past a cell
/// the spread is that of a resolved wall.
pub const LAYER_CELLS: f64 = 1.0;

/// Per solid of `vox` with a still wall, its length along the free stream
/// `e` (a unit vector) and its laminar boundary layer's scale on it, L /
/// sqrt(Re) = sqrt(L nu / |u|) (mm), by the smallest of its records: its
/// wall nodes taken by connection (each record's 26 neighbours; a solid's
/// nodes join round it, two solids' do not unless they lie within a node of
/// each other), L the extent of where their links meet the wall
/// (`Voxels::crossing`: the solid's own length, wherever its nodes fall).
/// And each record's solid (its smallest record; itself, where it has no
/// still wall).
///
/// Read from the nodes' own extent less a cell, L followed the lattice, and
/// a level of its own came and went with where the lattice sat and with
/// the cell size. Measured (a sphere, its box moved to 8 places among the
/// cells): 8 cells across, the nodes read all of L at each; 4 across, 3/4
/// of L to all of it (the scale up to 13.4% short); 2 across, half of L to
/// all (29.3%): a solid 8 cells long on an answer's cells is 2 long on
/// cells four times the size, where it then took a level its layer, up to
/// 1.41 cells, had no need of on the answer's. By its crossings: 2.1% and
/// 5.7% of L short at most (the scale 1.1% and 2.9%), 0.7% at 8 across.
pub(crate) fn layer_scales(s: &Setup, vox: &geometry::Voxels, nu: f64, speed: f64, e: V3) -> (Vec<u32>, std::collections::HashMap<u32, (f64, f64)>) {
    let rec = &vox.rec;
    let d = vox.dims;
    let wall = |r: usize| rec.wall_reach[r] != 0.0 && rec.still_wall(r);
    // clusters of wall records: union-find over neighbouring cells
    let mut parent: Vec<u32> = (0..rec.len() as u32).collect();
    fn find(p: &mut [u32], mut x: u32) -> u32 {
        while p[x as usize] != x {
            p[x as usize] = p[p[x as usize] as usize];
            x = p[x as usize];
        }
        x
    }
    for r in 0..rec.len() {
        if !wall(r) {
            continue;
        }
        let id = rec.cell[r] as usize;
        let c = ijk(id, d);
        for o in 0..27usize {
            let off = [o % 3, (o / 3) % 3, o / 9].map(|v| v as i64 - 1);
            let m: Option<usize> = (0..3).try_fold(0usize, |acc, a| {
                let v = c[a] as i64 + off[a];
                (v >= 0 && v < d[a] as i64).then(|| acc + v as usize * [1, d[0], d[0] * d[1]][a])
            });
            let Some(m) = m.filter(|&m| m != id) else { continue };
            if vox.kind[m] & 3 != geometry::BOUNDARY {
                continue;
            }
            let q = (vox.kind[m] >> 2) as usize;
            if wall(q) {
                let (a, b) = (find(&mut parent, r as u32), find(&mut parent, q as u32));
                parent[a.max(b) as usize] = a.min(b);
            }
        }
    }
    let mut span: std::collections::HashMap<u32, (f64, f64)> = std::collections::HashMap::new();
    for r in (0..rec.len()).filter(|&r| wall(r)) {
        let k = find(&mut parent, r as u32);
        let sp = span.entry(k).or_insert((f64::INFINITY, f64::NEG_INFINITY));
        for j in (1..d3q27::Q).filter(|&j| rec.q[j][r] > 0.0 && !rec.rides(r, j)) {
            let t = ink_core::v3::dot(vox.crossing(r, j, s.lo, s.h), e);
            *sp = (sp.0.min(t), sp.1.max(t));
        }
    }
    let solid = (0..rec.len() as u32).map(|r| find(&mut parent, r)).collect();
    (solid, span.into_iter().map(|(k, (lo, hi))| (k, (hi - lo, ((hi - lo) * nu / speed).sqrt()))).collect())
}

/// Per record of `vox`, whether its wall is one of a solid whose laminar
/// boundary layer is under `LAYER_CELLS` thick: each solid judged on its
/// own length along the free stream `u` (`layer_scales`): Re = |u| L / nu
/// under `BOUNDARY_TRANSITION` and L / sqrt(Re) under `LAYER_CELLS` cells
/// of `s.h`. Walls of a body of fluid that takes
/// the wall law (`law`) are not: the law is their resolution. (Judged per
/// body of fluid, a sphere 32 mm across at Re 1e4 with a second one 10
/// diameters downstream was judged on both, 0.32 of a cell to 1.06, and lost
/// its level.)
fn thin_layers(s: &Setup, vox: &geometry::Voxels, nu: f64, u: V3, law: &[Treatment]) -> Vec<bool> {
    let rec = &vox.rec;
    let speed = ink_core::v3::norm(u);
    if !(speed > 0.0) {
        return vec![false; rec.len()];
    }
    let (solid, scales) = layer_scales(s, vox, nu, speed, u.map(|v| v / speed));
    (0..rec.len())
        .map(|r| {
            let thin = scales.get(&solid[r]).is_some_and(|&(len, scale)| speed * len / nu <= BOUNDARY_TRANSITION && scale < LAYER_CELLS * s.h);
            thin && !law.get(vox.bodies.label[rec.cell[r] as usize] as usize).is_some_and(|w| w.law)
        })
        .collect()
}

/// A gap or layer level's box (`more`'s last place) where it is mostly not
/// its own: its cells and its own, where the box holds more than
/// `refine::LEVEL_SPREAD` times its own (its grid is a box, every cell of it
/// held in memory, stepped or not: walls it must reach far apart, or a
/// hollow body's, spread it over what lies between). Round one sphere it
/// owns 70% of its box; round two at opposite corners of a box, 2%.
pub(crate) fn spread(more: &[refine::Place]) -> Option<(usize, usize)> {
    let p = more.last()?;
    let (all, own) = (p.dims().iter().product::<usize>(), p.mask.iter().filter(|m| **m).count());
    (all > refine::LEVEL_SPREAD * own).then_some((all, own))
}

/// A refined flow's level of its own, finer than its finest (`ls` and `d`,
/// `places`' last, the box `n` of its cells): in that level's thin gaps and
/// round the walls of solids whose laminar boundary layer is under a cell
/// (`refine::gap_level`, `finest_thin`), `d`'s walls moving as the flow's
/// do (`moving_as`: one riding the stream has no layer, and is no part of a
/// solid it runs past). The levels' places with it, where it takes one, and
/// what it was put round (`LevelAs`: what another run is told); a layer's
/// level declined for its spread (`spread`: the gaps' alone is then taken),
/// its box's cells and its own; and whether a layer's was left out at the
/// most levels (8: no level more).
///
/// Taken as another run's (`Setup::level_as`), nothing is judged here: none
/// where that run left it, and where it took one, one round the cells of
/// this lattice that hold the middles of those it put its own round
/// (`LevelAs::Round`), nor declined for its spread (that run's was not). A
/// lattice whose new level does not hold every one of them (none, or only
/// part of them because its finest level's region ends within 3 of its
/// cells of some) is refused, before a step.
pub(crate) fn own_level(s: &Setup, places: &[refine::Place], n: [usize; 3], ls: &Setup, d: &Domain) -> Result<OwnLevel, Error> {
    let fin = places.last().expect("a level");
    // (the records whose walls all ride the free stream: none still)
    let rec = &d.vox.rec;
    let ride: Vec<bool> = if rec.motions.iter().any(|m| m[geometry::RIDES] != 0.0) { (0..rec.len()).map(|r| !rec.still_wall(r)).collect() } else { vec![] };
    let level = |marked: &[bool]| if s.levels < 8 { refine::gap_level(places, &d.vox, n, &ride, marked) } else { None };
    match &s.level_as {
        None => {}
        Some(LevelAs::Left) => return Ok(OwnLevel { places: None, level: LevelAs::Left, declined: None, skipped: false }),
        Some(LevelAs::Round(cells)) => {
            return match level(&cells.on(ls.lo, ls.h, fin.dims())) {
                Some(more) => {
                    let missed = owned_cells(s, &more).map_or(cells.count(), |owned| cells.middles().filter(|p| !owned.holds(*p)).count());
                    if missed == 0 {
                        Ok(OwnLevel { places: Some(more), level: LevelAs::Round(cells.clone()), declined: None, skipped: false })
                    } else {
                        Err(Error::Setup(format!(
                            "the answer's run put a level of cells finer than its own round {} of its cells of {} mm (a thin boundary layer, a gap or a contact), \
                             and this run's lattice leaves {} of them outside its level (its finest level's region ends within 3 of its cells of them): \
                             its level would not cover the same walls",
                            cells.count(),
                            cells.h,
                            missed
                        )))
                    }
                }
                None => Err(Error::Setup(format!(
                    "the answer's run put a level of cells finer than its own round {} of its cells of {} mm (a thin boundary layer, a gap or a contact), \
                     and this run's lattice holds none of them with room for such a level (its finest level's region ends within 3 of its cells of them, \
                     or it has 8 levels already): its finest cells would not be its size's",
                    cells.count(),
                    cells.h
                ))),
            };
        }
    }
    let thin = finest_thin(s, ls, d);
    let skipped = s.levels >= 8 && thin.iter().any(|t| *t);
    let faces: [bool; 6] = std::array::from_fn(|f| matches!(ls.faces[f / 2][f % 2], Face::Moving(u) if u != [0.0; 3]));
    let marks = |thin: &[bool]| refine::marks(fin, &d.vox, faces, &ride, thin);
    let mut marked = marks(&thin);
    let mut more = level(&marked);
    // a layer level spread over far walls is not built: the gaps' alone
    // (as before there was one), said by `Lbm::refined`
    let mut declined = None;
    if thin.iter().any(|t| *t)
        && let Some(m) = &more
        && let Some(sp) = spread(m)
    {
        declined = Some(sp);
        marked = marks(&[]);
        more = level(&marked);
    }
    let cells = more.as_ref().and_then(|m| {
        let owned = owned_cells(s, m)?;
        let dims = fin.dims();
        let kept: Vec<bool> = marked
            .iter()
            .enumerate()
            .map(|(id, &mk)| {
                if !mk {
                    return false;
                }
                let c = ijk(id, dims);
                owned.holds(std::array::from_fn(|a| ls.lo[a] + (c[a] as f64 + 0.5) * ls.h))
            })
            .collect();
        refine::CellSet::of(ls.lo, ls.h, dims, &kept)
    });
    Ok(OwnLevel { places: more, level: cells.map_or(LevelAs::Left, |c| LevelAs::Round(std::sync::Arc::new(c))), declined, skipped })
}

/// The cells stepped by the finest level of `more`.
fn owned_cells(s: &Setup, more: &[refine::Place]) -> Option<refine::CellSet> {
    let p = more.last().expect("a level");
    refine::CellSet::of(std::array::from_fn(|a| s.lo[a] + p.grid[0][a] as f64 * s.h / 2.0), s.h / 2.0, p.dims(), &p.mask)
}

/// `own_level`'s answer.
pub(crate) struct OwnLevel {
    pub(crate) places: Option<Vec<refine::Place>>,
    pub(crate) level: LevelAs,
    pub(crate) declined: Option<(usize, usize)>,
    pub(crate) skipped: bool,
}

/// The level of its own a flow takes (`own_level`), found as `Lbm::new`
/// finds it, without a GPU: what a run taken as this one is told
/// (`LevelAs`), and the cells of that level the flow steps (those its
/// region owns), where it takes one. A uniform lattice takes none.
pub fn level_places(s: &Setup, ctx: &Ctx) -> Result<(LevelAs, Option<refine::CellSet>), Error> {
    if s.levels < 2 {
        return Ok((LevelAs::Left, None));
    }
    let places = refine::places(s, ctx)?;
    let (n, fin) = (places[0].grid[1], places.last().expect("a level"));
    let ls = refine::level_setup(s, fin, n, s.h);
    let boxed: [[bool; 2]; 3] = std::array::from_fn(|a| [fin.grid[0][a] == 0, fin.grid[1][a] == n[a]]);
    let mut d = Domain::moved_by(&ls, &s.wall_motion, boxed, ctx)?;
    moving_as(s, &ls, &mut d, ctx);
    let own = own_level(s, &places, n, &ls, &d)?;
    let owned = own.places.as_ref().and_then(|p| owned_cells(s, p));
    Ok((own.level, owned))
}

/// Gives a refined flow's finest level (`ls`, `d`) its walls' motions as
/// the flow `s` says them (a level's setup has none:
/// `refine::level_setup`), refusing nothing (`wall_motions` does, once the
/// levels are all there). A level of its own is judged by them
/// (`own_level`): a wall riding the stream has no layer, and is no part of
/// a solid it runs past (`layer_scales`). Taken as still, a bar riding 3 mm
/// under a block 8 mm long, joined to it on cells of 2 mm, gave the block
/// the bar's 52 mm for its length, a layer of 2.04 mm for its 0.80.
pub(crate) fn moving_as(s: &Setup, ls: &Setup, d: &mut Domain, ctx: &Ctx) {
    if !s.wall_motion.is_empty() {
        d.vox.rec.wall_motion = motion_of(&s.wall_motion, ls.lo, ls.h, &d.vox, ctx).0;
        d.vox.rec.motions = motion_table(&s.wall_motion, free_stream(s), ls.lo, ls.h);
    }
}

/// `thin_layers` on a refined flow's finest level (`ls`, `d`) of `s`, which
/// meets the free stream through the coarser ones (none without one).
pub(crate) fn finest_thin(s: &Setup, ls: &Setup, d: &Domain) -> Vec<bool> {
    free_stream(s).map_or(vec![], |u| thin_layers(ls, &d.vox, d.nu, u, &turbulent(ls, &d.vox, &d.sections, &d.port_bodies, d.nu, Some((u, true)))))
}
