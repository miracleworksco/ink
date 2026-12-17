//! A refined flow's level of its own: in gaps and round thin layers.

use super::*;

/// A slot between two plane walls off the nodes (at y -0.4 and w - 0.4,
/// 1 mm cells): its nodes' narrowest gap is the slot's width in cells,
/// along y (a wall nearer than half a link with no node beyond taken
/// half a link out, as the lattice takes it: 1.1 for a slot a cell wide).
/// The gap level (`refine::gap_level`): two plates 40 mm square, 1.5
/// mm apart, in a free stream on two levels of 1 mm finest cells: a
/// level of 0.5 mm cells over the slot between them (its cells there
/// owned), none far from it.
#[test]
fn a_thin_gap_gets_a_finer_level() {
    let ctx = Ctx::new(0.0, vec![]);
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let ax = g.un(UnOp::Abs, x);
    let az = g.un(UnOp::Abs, z);
    let half = g.constant(20.0);
    let ex = g.sub(ax, half);
    let ez = g.sub(az, half);
    let inplane = g.max(ex, ez);
    // the plates: y in [-3.75, -0.75] and [0.75, 3.75]
    let ay = g.un(UnOp::Abs, y);
    let mid = g.constant(2.25);
    let dy = g.sub(ay, mid);
    let ady = g.un(UnOp::Abs, dy);
    let t = g.constant(1.5);
    let thick = g.sub(ady, t);
    let plates = g.max(inplane, thick);
    let f = g.neg(plates);
    let mut st = Setup::new(Tape::new(&g, f), [-60.0, -40.0, -40.0], [100.0, 40.0, 40.0], 1.0, 1.8e-5, 1.2);
    st.faces = [[Face::Free([1000.0, 0.0, 0.0]); 2]; 3];
    st.levels = 2;
    let places = refine::places(&st, &ctx).unwrap();
    let n = places[0].grid[1];
    let fine = Domain::new(&refine::level_setup(&st, &places[1], n, st.h), &ctx).unwrap();
    let more = refine::gap_level(&places, &fine.vox, n, &[], &refine::marks(&places[1], &fine.vox, [false; 6], &[], &[])).expect("a gap level");
    assert_eq!(more.len(), 3);
    let p = &more[2];
    // the slot's middle, in the new level's cells from the box corner
    let at = |pt: V3| -> [usize; 3] { std::array::from_fn(|a| ((pt[a] - st.lo[a]) / 0.5) as usize) };
    assert!(p.size == 1 && p.covers(at([0.0, 0.0, 0.0])) && p.covers(at([15.0, 0.2, -15.0])));
    assert!(!p.covers(at([0.0, 10.0, 0.0])) && !p.covers(at([-40.0, 0.0, 0.0])), "{:?}", p.region);
}

/// Spheres 32 mm across (centres `at`, mm) in a free stream at Reynolds
/// `re` on 3 levels of 1 mm finest cells, box `lo`..`hi`: the places,
/// the finest level's setup and domain, its `finest_thin` and the level
/// `refine::gap_level` gives (riding: `ride`, per record).
fn layer_case(at: &[V3], re: f64, lo: V3, hi: V3, ride: bool) -> (Vec<refine::Place>, Setup, Domain, Vec<bool>, Option<Vec<refine::Place>>) {
    let ctx = Ctx::new(0.0, vec![]);
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let mut solid = None;
    for c in at {
        let d: Vec<_> = [x, y, z]
            .iter()
            .zip(c)
            .map(|(v, c)| {
                let k = g.constant(*c);
                let dv = g.sub(*v, k);
                g.un(UnOp::Square, dv)
            })
            .collect();
        let r2 = g.add(d[0], d[1]);
        let r2 = g.add(r2, d[2]);
        let r = g.un(UnOp::Sqrt, r2);
        let rad = g.constant(16.0);
        let f = g.sub(r, rad);
        solid = Some(solid.map_or(f, |s| g.min(s, f)));
    }
    let f = g.neg(solid.unwrap());
    let (u, rho) = (10_000.0, 1.2);
    let mut st = Setup::new(Tape::new(&g, f), lo, hi, 1.0, u * 32.0 / re * 1e-6 * rho, rho);
    st.faces = [[Face::Free([u, 0.0, 0.0]); 2]; 3];
    st.levels = 3;
    let places = refine::places(&st, &ctx).unwrap();
    let n = places[0].grid[1];
    let ls = refine::level_setup(&st, places.last().unwrap(), n, st.h);
    let fine = Domain::new(&ls, &ctx).unwrap();
    let thin = finest_thin(&st, &ls, &fine);
    let riding = if ride { vec![true; fine.vox.rec.len()] } else { vec![] };
    let more = refine::gap_level(&places, &fine.vox, n, &riding, &refine::marks(places.last().unwrap(), &fine.vox, [false; 6], &riding, &thin));
    (places, ls, fine, thin, more)
}

/// `ink flow`'s placement `k` of a lattice among its cells (ink-flow's
/// `shift`): Roberts' R3 sequence.
fn placed(k: usize) -> V3 {
    const G: f64 = 1.220_744_084_605_759_5;
    std::array::from_fn(|a| (k as f64 / G.powi(a as i32 + 1)).fract())
}

/// A ball's distance: radius `r` about `c`.
fn ball_d(g: &mut Graph, p: [ink_core::graph::NodeId; 3], c: V3, r: f64) -> ink_core::graph::NodeId {
    let sq: Vec<_> = (0..3)
        .map(|a| {
            let c = g.constant(c[a]);
            let d = g.sub(p[a], c);
            g.un(UnOp::Square, d)
        })
        .collect();
    let r2 = g.add(sq[0], sq[1]);
    let r2 = g.add(r2, sq[2]);
    let d = g.un(UnOp::Sqrt, r2);
    let r = g.constant(r);
    g.sub(d, r)
}

/// Air (15 mm^2/s) streaming along x at `u` mm/s past the solids at
/// distance `solid` (negative inside them), in the box `lo` to `hi`
/// moved `shift` of a cell down each axis, on `levels` levels of `h` mm
/// finest cells, its level of its own taken as `level_as`.
fn stream_past(
    solid: &dyn Fn(&mut Graph, [ink_core::graph::NodeId; 3]) -> ink_core::graph::NodeId,
    (lo, hi): (V3, V3),
    u: f64,
    (h, levels): (f64, usize),
    shift: V3,
    level_as: Option<LevelAs>,
) -> Setup {
    let fluid = field(|g, p| {
        let s = solid(g, p);
        g.neg(s)
    });
    let mut st = Setup::new(fluid, std::array::from_fn(|a| lo[a] - shift[a] * h), hi, h, 1.8e-5, 1.2);
    st.faces = [[Face::Free([u, 0.0, 0.0]); 2]; 3];
    (st.levels, st.level_as) = (levels, level_as);
    st
}

/// A solid's length along the stream, which its layer is judged on, is
/// its own wherever its nodes fall (`layer_scales`): a sphere 8 mm
/// across reads 8 mm, to 6% under, on cells of 1, 2 and 4 mm (8, 4 and
/// 2 across) at 8 placements each. By its nodes' extent less a cell it
/// read 6 mm at some placements on 2 mm cells and 4 mm on 4 mm cells.
#[test]
fn a_solids_length_along_the_stream_is_its_own_wherever_its_nodes_fall() {
    let ctx = Ctx::new(0.0, vec![]);
    for h in [1.0, 2.0, 4.0] {
        let lens: Vec<f64> = (0..8)
            .map(|k| {
                let st = stream_past(&|g, p| ball_d(g, p, [0.0; 3], 4.0), ([-32.0, -24.0, -24.0], [64.0, 24.0, 24.0]), 1000.0, (h, 1), placed(k), None);
                let d = Domain::new(&st, &ctx).unwrap();
                let (_, scales) = layer_scales(&st, &d.vox, d.nu, 1000.0, [1.0, 0.0, 0.0]);
                assert_eq!(scales.len(), 1, "one solid");
                let (len, scale) = *scales.values().next().unwrap();
                // (L / sqrt(Re) = sqrt(L nu / u))
                assert!((scale - (len * 15.0 / 1000.0).sqrt()).abs() < 1e-9, "{scale}");
                // (and the body of fluid's, which the wall law and the
                // layer's warning are judged on: `turbulent`)
                let body = turbulent(&st, &d.vox, &d.sections, &d.port_bodies, d.nu, Some(([1000.0, 0.0, 0.0], false)));
                assert!(
                    body.iter().any(|w| w.layer_cells.is_some_and(|c| (c * h - scale).abs() < 1e-9)),
                    "{h} mm cells, place {k}: {scale} mm by its solid, {:?} cells by its body",
                    body[0].layer_cells
                );
                len
            })
            .collect();
        eprintln!("8 mm sphere on {h} mm cells: {lens:.3?}");
        assert!(lens.iter().all(|l| (7.52..=8.0 + 1e-9).contains(l)), "{h}: {lens:?}");
    }
}

/// The cells a level was put round are the same place on any lattice
/// (`refine::CellSet`): on the lattice they are of, themselves; on one
/// of other cells, or moved among them, the cells that hold their
/// middles, and no other.
#[test]
fn cells_of_one_lattice_are_found_on_another() {
    let dims = [6, 5, 4];
    let marked: Vec<bool> = (0..120).map(|i| i % 7 == 3 || i == 119).collect();
    let lo = [-3.0, 1.0, 0.5];
    let set = refine::CellSet::of(lo, 0.5, dims, &marked).unwrap();
    assert_eq!(set.count(), marked.iter().filter(|m| **m).count());
    assert_eq!(set.on(lo, 0.5, dims), marked, "on its own lattice");
    assert!(refine::CellSet::of(lo, 0.5, dims, &[false; 120]).is_none());
    // on cells of 0.2, 0.5, 0.7 and 2 mm, moved by parts of a cell
    for (h, shift) in [(0.2, [0.0; 3]), (0.2, [0.3, 0.6, 0.9]), (0.5, [0.819, 0.671, 0.55]), (0.7, [0.1, 0.5, 0.8]), (2.0, [0.0; 3]), (2.0, [0.9, 0.2, 0.4])] {
        let o: V3 = std::array::from_fn(|a| lo[a] - 4.0 - shift[a] * h);
        let d = [(12.0 / h) as usize; 3];
        let on = set.on(o, h, d);
        for (id, &got) in on.iter().enumerate() {
            let c = [id % d[0], (id / d[0]) % d[1], id / (d[0] * d[1])];
            let holds = (0..120).filter(|&i| marked[i]).any(|i| {
                let m = [i % 6, (i / 6) % 5, i / 30];
                (0..3).all(|a| {
                    let x = lo[a] + (m[a] as f64 + 0.5) * 0.5;
                    o[a] + c[a] as f64 * h <= x && x < o[a] + (c[a] + 1) as f64 * h
                })
            });
            assert_eq!(got, holds, "cell {c:?} of {h} mm cells moved {shift:?}");
        }
        // (as many on the same cells moved; fewer on larger ones)
        assert!(on.iter().filter(|m| **m).count() <= set.count() && (h != 0.5 || on.iter().filter(|m| **m).count() == set.count()));
        assert!(set.middles().all(|p| set.holds(p)));
    }
}

/// A level of its own goes round what the run the setup is told put its
/// own round (`LevelAs`), on every lattice, so that the runs an answer
/// is read from at several cell sizes read the same walls on cells as
/// many times the answer's as their size is (`own_level`). Flows a run
/// on other cells sees otherwise, each as its run on 1 mm cells, on
/// cells of 0.5, 1, 1.41, 2 and 4 mm at 8 places of the lattice:
///
/// - a sphere at Reynolds 100 (its layer 0.8 mm) with two plates 2.6 mm
///   apart 60 mm downstream: the plates' layer is 1.26 mm, so the 1 mm
///   run's level is round them for their gap, 0.65 of a 4 mm cell;
/// - two cubes 3 mm apart in line, and two spheres 1.5 mm apart: one
///   solid, as long as both, on cells of 2 or 4 mm (`layer_scales`);
/// - a block over a still bar 3 mm under it: one with the bar there.
///
/// Each takes the level at every one, its cells holding every wall the
/// 1 mm run's held (points on each solid's walls and in each gap) and
/// every cell that run put its level round. Found again on each
/// lattice, as that run found it on its own, it was put round the
/// sphere and not the plates on 4 mm, and at none of 8 places on 2 and
/// on 4 mm round the cubes and the block.
#[test]
fn a_level_of_its_own_goes_round_what_the_run_it_is_told_put_its_round() {
    let ctx = Ctx::new(0.0, vec![]);
    type Solid = Box<dyn Fn(&mut Graph, [ink_core::graph::NodeId; 3]) -> ink_core::graph::NodeId>;
    let both = |a: Solid, b: Solid| -> Solid {
        Box::new(move |g, p| {
            let (a, b) = (a(g, p), b(g, p));
            g.min(a, b)
        })
    };
    let ball = |c: V3| -> Solid { Box::new(move |g, p| ball_d(g, p, c, 4.0)) };
    let slab = |lo: V3, hi: V3| -> Solid { Box::new(move |g, p| box_d(g, p, lo, hi)) };
    let cube = |x: f64| slab([x - 4.0, -4.0, -4.0], [x + 4.0, 4.0, 4.0]);
    let wide = ([-64.0, -24.0, -24.0], [80.0, 24.0, 24.0]);
    let long = ([-32.0, -24.0, -24.0], [80.0, 24.0, 24.0]);
    let lane = ([-16.0, -16.0, -16.0], [32.0, 16.0, 16.0]);
    let plate = |z: f64| slab([20.0, -8.0, z - 3.0], [40.0, 8.0, z + 3.0]);
    let cases: Vec<(&str, Solid, (V3, V3), Vec<V3>)> = vec![
        (
            "a sphere and two plates 2.6 mm apart",
            both(ball([-30.0, 0.0, 0.0]), both(plate(4.3), plate(-4.3))),
            wide,
            vec![
                [-34.0, 0.0, 0.0],
                [-26.0, 0.0, 0.0],
                [-30.0, 0.0, 4.0],
                [30.0, 0.0, 0.0],
                [21.0, 7.0, 0.0],
                [30.0, 0.0, 7.3],
                [30.0, 0.0, -7.3],
                [20.0, 0.0, 4.3],
                [40.0, 0.0, -4.3],
            ],
        ),
        ("two cubes 3 mm apart in line", both(cube(0.0), cube(11.0)), long, vec![[-4.0, 0.0, 0.0], [5.5, 0.0, 0.0], [15.0, 0.0, 0.0], [0.0, 4.0, 0.0], [11.0, 0.0, -4.0]]),
        ("two spheres 1.5 mm apart", both(ball([0.0; 3]), ball([9.5, 0.0, 0.0])), long, vec![[-4.0, 0.0, 0.0], [4.75, 0.0, 0.0], [13.5, 0.0, 0.0], [9.5, 4.0, 0.0]]),
        (
            "a block over a still bar",
            both(cube(0.0), slab([-100.0, -2.0, -11.0], [100.0, 2.0, -7.0])),
            lane,
            vec![[-4.0, 0.0, 0.0], [4.0, 0.0, 0.0], [0.0, 0.0, 4.0], [0.0, 0.0, -4.0], [0.0, 0.0, -5.5], [0.0, 0.0, -7.0]],
        ),
    ];
    for (name, solid, bx, walls) in &cases {
        let at = |h: f64, k: usize, level_as: Option<LevelAs>| level_places(&stream_past(solid, *bx, 187.5, (h, 2), placed(k), level_as), &ctx);
        let (answer, held) = at(1.0, 0, None).unwrap();
        let (LevelAs::Round(round), Some(held)) = (&answer, held) else { panic!("{name}: no level on 1 mm cells") };
        assert!(held.h == 0.5 && walls.iter().all(|p| held.holds(*p)), "{name}: the 1 mm run's level is not round every wall");
        // (told its own, on its own lattice: its own level)
        assert_eq!(at(1.0, 0, Some(answer.clone())).unwrap(), (answer.clone(), Some(held.clone())), "{name}");
        for h in [0.5, 1.0, std::f64::consts::SQRT_2, 2.0, 4.0] {
            for k in 0..8 {
                let (told, cells) = at(h, k, Some(answer.clone())).unwrap_or_else(|e| panic!("{name}, {h} mm cells, place {k}: {e}"));
                let cells = cells.unwrap_or_else(|| panic!("{name}: no level on {h} mm cells, place {k}"));
                assert!(told == answer && (cells.h - h / 2.0).abs() < 1e-12, "{name}, {h} mm cells: a level of {} mm", cells.h);
                let missed: Vec<&V3> = walls.iter().filter(|p| !cells.holds(**p)).collect();
                assert!(missed.is_empty(), "{name}, {h} mm cells, place {k}: its level does not hold the walls at {missed:?}");
                let out = round.middles().filter(|p| !cells.holds(*p)).count();
                assert_eq!(out, 0, "{name}, {h} mm cells, place {k}: {out} of the {} cells the 1 mm run put its level round are outside it", round.count());
            }
        }
    }
}

/// And a run told the answer's took none takes none, though its own
/// cells would: a sphere 8 mm across whose laminar layer is 1.2 mm
/// (Reynolds 44.4) takes none on cells of 1 mm, and one on 2 and 4 mm
/// (0.6 and 0.3 of a cell); as the 1 mm run, none there either,
/// wherever the lattice sits. One whose layer is 0.8 mm (Reynolds 100)
/// takes it on 1 mm and none on 0.5 mm (1.6 cells); as the 0.5 mm run,
/// none on 1, 2 or 4 mm. A uniform lattice takes none.
#[test]
fn a_run_told_no_level_was_taken_takes_none() {
    let ctx = Ctx::new(0.0, vec![]);
    let takes = |layer: f64, h: f64, k: usize, level_as: Option<LevelAs>| {
        let st = stream_past(&|g, p| ball_d(g, p, [0.0; 3], 4.0), ([-32.0, -24.0, -24.0], [64.0, 24.0, 24.0]), 8.0 * 15.0 / (layer * layer), (h, 2), placed(k), level_as);
        level_places(&st, &ctx).unwrap().1.is_some()
    };
    assert!(!takes(1.2, 1.0, 0, None) && takes(1.2, 2.0, 0, None) && takes(1.2, 4.0, 0, None), "a layer of 1.2 mm on cells of 1, 2 and 4 mm");
    assert!(takes(0.8, 1.0, 0, None) && !takes(0.8, 0.5, 0, None), "a layer of 0.8 mm on cells of 1 and 0.5 mm");
    for k in 0..4 {
        for h in [0.5, 1.0, 2.0, 4.0] {
            assert!(!takes(1.2, h, k, Some(LevelAs::Left)) && !takes(0.8, h, k, Some(LevelAs::Left)), "a run told no level was taken took one on {h} mm cells, place {k}");
        }
    }
    let flat = stream_past(&|g, p| ball_d(g, p, [0.0; 3], 4.0), ([-32.0, -24.0, -24.0], [64.0, 24.0, 24.0]), 187.5, (1.0, 1), [0.0; 3], None);
    assert_eq!(level_places(&flat, &ctx).unwrap(), (LevelAs::Left, None), "a uniform lattice has no levels");
}

/// A run whose lattice holds none of the cells it is told the answer's
/// level went round, with room for a level, is refused before a step
/// (`own_level`): its finest cells would be its size's own, not half
/// them, and it no sample of that size. Told of cells far upstream of
/// its sphere, where its finest level does not reach.
#[test]
fn a_run_that_cannot_put_the_level_where_it_is_told_is_refused() {
    let ctx = Ctx::new(0.0, vec![]);
    let far = refine::CellSet::of([-30.0, 0.0, 0.0], 1.0, [2, 1, 1], &[true, true]).unwrap();
    let st =
        stream_past(&|g, p| ball_d(g, p, [0.0; 3], 4.0), ([-32.0, -24.0, -24.0], [64.0, 24.0, 24.0]), 187.5, (1.0, 2), [0.0; 3], Some(LevelAs::Round(std::sync::Arc::new(far))));
    let e = level_places(&st, &ctx).unwrap_err().to_string();
    assert!(e.contains("round 2 of its cells of 1 mm") && e.contains("holds none of them with room"), "{e}");
    assert!(Lbm::new(&st, &ctx).is_err_and(|e| e.to_string().contains("holds none of them with room")));
    // A run whose level covers only part of the told cells (one cell on
    // the sphere, one far upstream outside its finest region) is refused
    // too rather than silently counting with a partial level.
    let mut mask = vec![false; 31];
    mask[0] = true;
    mask[30] = true;
    let partial = refine::CellSet::of([-30.0, 0.0, 4.0], 1.0, [31, 1, 1], &mask).unwrap();
    let st_partial = stream_past(
        &|g, p| ball_d(g, p, [0.0; 3], 4.0),
        ([-32.0, -24.0, -24.0], [64.0, 24.0, 24.0]),
        187.5,
        (1.0, 2),
        [0.0; 3],
        Some(LevelAs::Round(std::sync::Arc::new(partial))),
    );
    let e = level_places(&st_partial, &ctx).unwrap_err().to_string();
    assert!(e.contains("leaves 1 of them outside its level"), "{e}");
}

/// A wall riding the stream is no part of the solid it runs past: a
/// block 8 mm across (Reynolds 100, its layer 0.8 mm) over a bar riding
/// the stream 3 mm under it is judged on its own 8 mm on cells of 1, 2
/// and 4 mm alike, its layer thin at each, and takes a level of its
/// own. On 2 and 4 mm the bar's wall nodes are the block's neighbours,
/// and with the level's walls taken as still (`moving_as` not yet
/// asked) the two are one solid, as long as the bar in the box (48 mm:
/// a layer of 1.96 mm for the block's 0.8).
#[test]
fn a_wall_riding_the_stream_is_no_part_of_the_solid_it_runs_past() {
    let ctx = Ctx::new(0.0, vec![]);
    for h in [1.0, 2.0, 4.0] {
        let mut g = Graph::new();
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let mut slab = |v, c: f64, half: f64| {
            let c = g.constant(c);
            let d = g.sub(v, c);
            let a = g.un(UnOp::Abs, d);
            let half = g.constant(half);
            g.sub(a, half)
        };
        let block = [slab(x, 0.0, 4.0), slab(y, 0.0, 4.0), slab(z, 0.0, 4.0)];
        let bar = [slab(x, 0.0, 100.0), slab(y, 0.0, 2.0), slab(z, -9.0, 2.0)];
        let block = block.into_iter().reduce(|a, b| g.max(a, b)).unwrap();
        let bar = bar.into_iter().reduce(|a, b| g.max(a, b)).unwrap();
        let solid = g.min(block, bar);
        let f = g.neg(solid);
        let one = g.constant(1.0);
        let near = g.sub(bar, one);
        let (u, rho) = (187.5, 1.2);
        let mut st = Setup::new(Tape::new(&g, f), [-16.0; 3], [32.0, 16.0, 16.0], h, u * 8.0 / 100.0 * 1e-6 * rho, rho);
        st.faces = [[Face::Free([u, 0.0, 0.0]); 2]; 3];
        st.wall_motion = vec![WallMotion { region: Tape::new(&g, near), velocity: [u, 0.0, 0.0], spin: [0.0; 3], about: [0.0; 3] }];
        st.levels = 2;
        let places = refine::places(&st, &ctx).unwrap();
        let n = places[0].grid[1];
        let ls = refine::level_setup(&st, &places[1], n, st.h);
        let mut d = Domain::new(&ls, &ctx).unwrap();
        let lens = |d: &Domain| -> Vec<f64> { layer_scales(&ls, &d.vox, d.nu, u, [1.0, 0.0, 0.0]).1.values().map(|s| s.0).collect() };
        let thin = |d: &Domain| finest_thin(&st, &ls, d).iter().filter(|t| **t).count();
        let (still, joined) = (lens(&d), thin(&d));
        moving_as(&st, &ls, &mut d, &ctx);
        let (own, apart) = (lens(&d), thin(&d));
        eprintln!("{h} mm cells: solids {still:.2?} long with the bar taken as still ({joined} thin wall nodes), {own:.2?} riding ({apart})");
        assert!(own.len() == 1 && (own[0] - 8.0).abs() < 1e-3 && apart > 0, "{h}: {own:?}, {apart} thin");
        assert!(own_level(&st, &places, n, &ls, &d).unwrap().places.is_some(), "no level on {h} mm cells");
        if h > 1.0 {
            assert!(still.len() == 1 && still[0] > 40.0, "{h}: {still:?}, {joined} thin");
        }
    }
}

/// Each wall node of `fine` near `c` (within 20 mm): its cell in the next
/// level's cells from the box's corner.
fn wall_cells(places: &[refine::Place], ls: &Setup, fine: &Domain, c: V3) -> Vec<[usize; 3]> {
    let fp = places.last().unwrap();
    let d = fp.dims();
    let rec = &fine.vox.rec;
    (0..rec.len())
        .filter(|&r| rec.wall_port[r] & 1 != 0)
        .filter_map(|r| {
            let id = rec.cell[r] as usize;
            let cc = [id % d[0], (id / d[0]) % d[1], id / (d[0] * d[1])];
            let x = geometry::node(ls.lo, ls.h, cc);
            (ink_core::v3::norm(ink_core::v3::sub(x, c)) < 20.0).then(|| std::array::from_fn(|a| 2 * (fp.grid[0][a] + cc[a])))
        })
        .collect()
}

/// A solid in a free stream whose laminar boundary layer is under a
/// cell (its length over the root of its Reynolds number) gets a level
/// round all its walls (`finest_thin`, `refine::gap_level`); one past a
/// cell gets none. A sphere 32 mm across on 1 mm finest cells: at Re 1e4
/// (0.32 of a cell) every wall node's cell is the new level's and the
/// wake 3 diameters behind is not; at Re 100 (3.2 cells), no level.
#[test]
fn walls_whose_layer_is_under_a_cell_get_a_finer_level() {
    let (lo, hi) = ([-80.0, -64.0, -64.0], [160.0, 64.0, 64.0]);
    let (places, ls, fine, _, more) = layer_case(&[[0.0; 3]], 1e4, lo, hi, false);
    let more = more.expect("a level round the walls");
    assert_eq!(more.len(), places.len() + 1);
    let p = more.last().unwrap();
    let walls = wall_cells(&places, &ls, &fine, [0.0; 3]);
    assert!(walls.len() > 1000, "{}", walls.len());
    assert!(walls.iter().all(|c| p.covers(*c)), "a wall node outside the level");
    let behind: [usize; 3] = std::array::from_fn(|a| (2.0 * ([96.0, 0.0, 0.0][a] - lo[a])) as usize);
    assert!(!p.covers(behind), "the wake 3 diameters behind is in the level");
    assert!(spread(&more).is_none(), "{:?}", spread(&more));
    assert!(layer_case(&[[0.0; 3]], 100.0, lo, hi, false).4.is_none(), "a layer of 3.2 cells took a level");
}

/// The layer is judged per solid, not per body of fluid: a second
/// sphere 10 diameters downstream leaves the first's level as it was
/// (judged on both together, 330 mm, the first read 1.06 cells and lost
/// it). And walls riding the stream get none.
#[test]
fn a_distant_solid_leaves_a_spheres_layer_level() {
    let (lo, hi) = ([-80.0, -64.0, -64.0], [480.0, 64.0, 64.0]);
    let (places, ls, fine, thin, more) = layer_case(&[[0.0; 3], [320.0, 0.0, 0.0]], 1e4, lo, hi, false);
    assert!(thin.iter().filter(|t| **t).count() > 2000, "{}", thin.iter().filter(|t| **t).count());
    let more = more.expect("a level round both");
    let p = more.last().unwrap();
    assert!(wall_cells(&places, &ls, &fine, [0.0; 3]).iter().all(|c| p.covers(*c)), "the first sphere's walls outside the level");
    assert!(layer_case(&[[0.0; 3]], 1e4, lo, hi, true).4.is_none(), "riding walls took a level");
}

/// A body under the wall law (past the boundary layer's transition,
/// here a sphere at Re 6e5 on 1 mm cells) gets no layer level: the law is
/// its walls' resolution.
#[test]
fn a_wall_law_body_gets_no_layer_level() {
    let (lo, hi) = ([-80.0, -64.0, -64.0], [160.0, 64.0, 64.0]);
    let (_, _, _, thin, more) = layer_case(&[[0.0; 3]], 6e5, lo, hi, false);
    assert!(thin.iter().all(|t| !*t) && more.is_none());
}

/// A layer level whose box would be mostly not its own (two spheres at
/// opposite corners of the box: it owns 2% of its 70 M cells) is
/// declined (`spread`; `Lbm::refined` builds the gaps' level alone, here
/// none, and says why), not built over what lies between.
#[test]
fn a_layer_level_spread_over_far_solids_is_declined() {
    let (lo, hi) = ([-80.0, -240.0, -240.0], [160.0, 240.0, 240.0]);
    let (places, ls, fine, _, more) = layer_case(&[[0.0, -180.0, -180.0], [0.0, 180.0, 180.0]], 1e4, lo, hi, false);
    let more = more.expect("a level round both");
    let (all, own) = spread(&more).expect("declined");
    assert!(all > 30 * own, "{all} {own}");
    let gaps = refine::gap_level(&places, &fine.vox, places[0].grid[1], &[], &refine::marks(places.last().unwrap(), &fine.vox, [false; 6], &[], &[]));
    assert!(gaps.is_none() && ls.h == 1.0);
}

/// A slot between two plane walls off the nodes (at y -0.4 and w - 0.4,
/// 1 mm cells): its nodes' narrowest gap is the slot's width in cells,
/// along y (a wall nearer than half a link with no node beyond taken
/// half a link out, as the lattice takes it: 1.1 for a slot a cell wide).
#[test]
fn gaps_are_measured_across_a_slot() {
    let ctx = Ctx::new(0.0, vec![]);
    for (wide, expect) in [(1.0, 1.1), (2.0, 2.0), (3.5, 3.5)] {
        let mut g = Graph::new();
        let [_, y, _] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let top = g.constant(wide - 0.4);
        let bot = g.constant(-0.4);
        let a = g.sub(y, top);
        let b = g.sub(bot, y);
        let f = g.max(a, b);
        let mut st = Setup::new(Tape::new(&g, f), [0.0, -2.5, 0.0], [8.0, wide + 2.5, 8.0], 1.0, 1e-3, 1000.0);
        st.faces[0] = [Face::Periodic; 2];
        st.faces[2] = [Face::Periodic; 2];
        let dm = Domain::new(&st, &ctx).unwrap();
        let w = dm.vox.gap_runs([false; 6]).0;
        let fluid: Vec<f32> = (0..w.len()).filter(|&i| dm.vox.kind[i] & 3 != geometry::SOLID).map(|i| w[i]).collect();
        let (lo, hi) = fluid.iter().fold((f32::INFINITY, 0.0f32), |(a, b), v| (a.min(*v), b.max(*v)));
        assert!(!fluid.is_empty() && (lo - expect as f32).abs() < 1e-4 && (hi - expect as f32).abs() < 1e-4, "slot {wide}: gaps {lo} to {hi}");
    }
}

/// A concave corner (walls at x -0.4 and y -0.4, 1 mm cells) is no gap:
/// a diagonal crosses from one wall to the other at the corner's node
/// (1.4 cells), but the walls do not face each other; an Ahmed body's stilts
/// meeting its underside got a level of finer cells grown over the whole
/// body (Cd 0.39 at 5 mm against 0.32).
#[test]
fn a_corner_is_not_a_gap() {
    let ctx = Ctx::new(0.0, vec![]);
    let mut g = Graph::new();
    let [x, y, _] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let c = g.constant(-0.4);
    let a = g.sub(c, x);
    let b = g.sub(c, y);
    let f = g.max(a, b);
    let mut st = Setup::new(Tape::new(&g, f), [-2.5, -2.5, 0.0], [10.0, 10.0, 8.0], 1.0, 1e-3, 1000.0);
    st.faces[2] = [Face::Periodic; 2];
    let dm = Domain::new(&st, &ctx).unwrap();
    let w = dm.vox.gap_runs([false; 6]).0;
    let lo = (0..w.len()).filter(|&i| dm.vox.kind[i] & 3 != geometry::SOLID).map(|i| w[i]).fold(f32::INFINITY, f32::min);
    assert!(lo == f32::INFINITY, "a corner's narrowest gap {lo}");
}
