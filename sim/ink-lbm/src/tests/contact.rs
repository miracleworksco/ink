//! Contacts: a moving wall touching the floor, closed where it moves
//! against it.

use super::*;

/// A derby wheel (radius 16 mm, 9 wide) touching a floor moving at the
/// stream's 3.8 m/s, still and rolling, on two levels and the contact's
/// finer one: its contact a step a cell deep (`geometry::close_contacts`),
/// its drag on contact cells of 1 mm and 0.5 mm. Measured (Radeon 8060S,
/// unsteady, averaged 2-5 s of flow; at 1 mm two placements a quarter of
/// a base cell apart): still 2.33 / 2.41 then 2.53 mN, rolling 3.28 /
/// 3.26 then 2.93: 7-10% a halving, rolling over still +38% then +16%,
/// not settled. An hour and a half.
#[test]
#[ignore = "a measurement, 1.5 hours"]
fn a_touching_wheels_drag_follows_its_contact_cells() {
    let v = 3800.0;
    let drag = |h: f64, rolling: bool| {
        let mut g = Graph::new();
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|a| g.var(a));
        // (read half a base cell up, as `ink flow` reads the fields)
        let read = g.constant(h / 2.0);
        let z = g.max(z, read);
        let wheel = wheel_d(&mut g, [x, y, z], 0.0, 16.0, 16.0, 4.5);
        let f = g.neg(wheel);
        let m = g.constant(0.5);
        let region = g.sub(wheel, m);
        let mut st = Setup::new(Tape::new(&g, f), [-120.0, -40.0, 0.0], [80.0, 40.0, 60.0], h, 1.81e-5, 1.204);
        let stream = Face::Free([-v, 0.0, 0.0]);
        st.faces = [[stream; 2], [stream; 2], [Face::Moving([-v, 0.0, 0.0]), stream]];
        st.levels = 2;
        st.band = true;
        st.initial_velocity = [-v, 0.0, 0.0];
        st.max_steps = (400_000.0 * 2.0 / h) as usize;
        if rolling {
            st.wall_motion = vec![WallMotion { region: Tape::new(&g, region), velocity: [0.0; 3], spin: [0.0, v / 16.0, 0.0], about: [0.0, 0.0, 16.0] }];
        }
        let sol = solve(&st, &Ctx::new(0.0, vec![])).unwrap_or_else(|e| panic!("{e}"));
        assert!(sol.report.warnings.iter().any(|w| w.contains("nodes closed")), "no contact closed");
        -sol.report.force[0] * 1e3
    };
    // (each contact cell size's two solved at once)
    let at = |h: f64| {
        std::thread::scope(|s| {
            let still = s.spawn(move || drag(h, false));
            let rolling = s.spawn(move || drag(h, true));
            (still.join().unwrap(), rolling.join().unwrap())
        })
    };
    let (coarse, fine) = (at(2.0), at(1.0));
    eprintln!("contact cells 1 mm: still {:.3}, rolling {:.3} mN; 0.5 mm: still {:.3}, rolling {:.3} mN", coarse.0, coarse.1, fine.0, fine.1);
    assert!(fine.1 / fine.0 < coarse.1 / coarse.0, "rolling over still {:.3} then {:.3}", coarse.1 / coarse.0, fine.1 / fine.0);
}

/// A still wheel touching a rolling road, mirror-symmetric across its
/// width, takes no side force from the cells but where it sits among
/// them: a derby wheel (radius 16 mm, 9
/// wide) in the stream (3.8 m/s) on 1 mm cells, its section 1 mm up
/// carried down to the floor (as `ink flow` reads the fields half its
/// 2 mm base cell up from it), 3000 steps. The row of nodes behind its
/// contact, one across between the floor and the wheel, pushed it
/// sideways by 105% of its drag until `close_contacts` closed it (left
/// open now, 33%: what else closed it does too). Moved
/// across the cells, its side force is the placement's: none where it
/// sits symmetric among them, equal and opposite at a placement and its
/// mirror (its sides 0.014 and 0.986 of a cell past a node, as a derby
/// car's wheels sat: +-33%, Radeon 8060S; its drag 12% apart from the
/// symmetric one's), so the spread over placements covers its true
/// side force, none.
#[test]
fn a_still_wheel_on_a_rolling_road_takes_no_side_force_from_the_cells() {
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let up = g.constant(1.0);
    let z = g.max(z, up);
    let zc = g.constant(16.0);
    let dz = g.sub(z, zc);
    let x2 = g.un(UnOp::Square, x);
    let z2 = g.un(UnOp::Square, dz);
    let s2 = g.add(x2, z2);
    let r = g.un(UnOp::Sqrt, s2);
    let r0 = g.constant(16.0);
    let round = g.sub(r, r0);
    let ay = g.un(UnOp::Abs, y);
    let half = g.constant(4.5);
    let side = g.sub(ay, half);
    let wheel = g.max(round, side);
    let f = g.neg(wheel);
    let wheel = Tape::new(&g, f);
    let v = 3800.0;
    let stream = Face::Free([-v, 0.0, 0.0]);
    // the box moved d across, the wheel fixed: its sides 0.014 of a cell
    // past a node and 0.986 (d 0.014), mirrored (-0.014), symmetric (0)
    let forces: Vec<V3> = std::thread::scope(|sc| {
        let at = [0.014, -0.014, 0.0].map(|d: f64| {
            let wheel = wheel.clone();
            sc.spawn(move || {
                let mut st = Setup::new(wheel, [-40.757, -24.0 - d, 0.0], [71.243, 24.0 - d, 40.0], 1.0, 1.81e-5, 1.204);
                st.faces = [[stream; 2], [stream; 2], [Face::Moving([-v, 0.0, 0.0]), stream]];
                st.initial_velocity = [-v, 0.0, 0.0];
                st.max_steps = 3000;
                solve(&st, &Ctx::new(0.0, vec![])).unwrap_or_else(|e| panic!("{e}")).report.force
            })
        });
        at.map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).to_vec()
    });
    let side: Vec<f64> = forces.iter().map(|f| f[1] / f[0].abs()).collect();
    eprintln!(
        "still wheel on a rolling road: side force over drag {side:+.4?} at d 0.014 / -0.014 / 0; forces {:?} mN",
        forces.iter().map(|f| f.map(|c| c * 1e3)).collect::<Vec<_>>()
    );
    assert!(side[2].abs() < 1e-3, "sitting symmetric among the cells, a side force {:+.4} of its drag", side[2]);
    assert!((side[0] + side[1]).abs() < 0.01 * side[0].abs().max(side[1].abs()), "mirrored, its side force does not mirror: {side:+.4?}");
    let (lo, hi) = side.iter().fold((f64::MAX, f64::MIN), |(a, b), s| (a.min(*s), b.max(*s)));
    assert!(lo <= 0.0 && hi >= 0.0, "the placements' spread [{lo:+.4}, {hi:+.4}] misses the wheel's true side force, none");
    // small next to its drag
    assert!(side.iter().all(|s| s.abs() < 0.5), "a side force past half the drag: {side:+.4?}");
}

/// The contact rule (`geometry::close_contacts`): a wheel (radius 16 mm,
/// 6 wide) touching a floor sliding at 1 m/s, on 1 mm cells, beside a
/// still plate 1.25 mm off the floor touching nothing. The nodes one
/// across beside the wheel's contact close where the wheel moves against
/// the floor (at rest, implied or said; moving the other way; spinning
/// backwards; rolling, its tread's speed parting from the floor's along
/// the wedge) and not where it rides along with it;
/// the plate's clearance, a cell and a quarter, stays open (sealed, the
/// flow under it was gone and the gap level never saw it). A link from
/// the patch moves with the wheel only along the faces it crosses.
#[test]
fn a_contact_closes_where_its_wall_moves_against_the_floor() {
    let ctx = Ctx::new(0.0, vec![]);
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let zc = g.constant(16.0);
    let dz = g.sub(z, zc);
    let x2 = g.un(UnOp::Square, x);
    let z2 = g.un(UnOp::Square, dz);
    let s2 = g.add(x2, z2);
    let r = g.un(UnOp::Sqrt, s2);
    let r0 = g.constant(16.0);
    let round = g.sub(r, r0);
    let ay = g.un(UnOp::Abs, y);
    let half = g.constant(3.0);
    let side = g.sub(ay, half);
    let wheel = g.max(round, side);
    // the plate: x 20 to 40, z 1.25 to 4
    let pc = g.constant(30.0);
    let px = g.sub(x, pc);
    let apx = g.un(UnOp::Abs, px);
    let ten = g.constant(10.0);
    let sx = g.sub(apx, ten);
    let zm = g.constant(2.625);
    let pz = g.sub(z, zm);
    let apz = g.un(UnOp::Abs, pz);
    let th = g.constant(1.375);
    let sz = g.sub(apz, th);
    let plate = g.max(sx, sz);
    let solid = g.min(wheel, plate);
    let fluid = g.neg(solid);
    // the wheel's region: its own bounds and a margin
    let ax = g.un(UnOp::Abs, x);
    let w17 = g.constant(17.0);
    let rx = g.sub(ax, w17);
    let rz = g.sub(dz, w17);
    let region = g.max(rx, rz);
    let v = 1000.0;
    // (riding to a rounding: as `rides` takes it)
    let near = -999.9999999999999;
    let w = WallMotion { region: Tape::new(&g, region), velocity: [near, 0.0, 0.0], spin: [0.0, 1e-15, 0.0], about: [0.0, 0.0, 16.0] };
    assert!(rides(&w, Some([-v, 0.0, 0.0]), 1.0));
    let cases: [(&str, Option<(V3, V3)>, bool); 7] = [
        ("still", None, true),
        ("said at rest", Some(([0.0; 3], [0.0; 3])), true),
        ("riding", Some(([-v, 0.0, 0.0], [0.0; 3])), false),
        ("riding to a rounding", Some(([near, 0.0, 0.0], [0.0, 1e-15, 0.0])), false),
        ("against", Some(([v, 0.0, 0.0], [0.0; 3])), true),
        ("rolling", Some(([0.0; 3], [0.0, v / 16.0, 0.0])), true),
        ("spinning backwards", Some(([0.0; 3], [0.0, -v / 16.0, 0.0])), true),
    ];
    let mut closed_still = None;
    for (name, motion, closes) in cases {
        let mut st = Setup::new(Tape::new(&g, fluid), [-40.0, -8.0, 0.0], [60.0, 8.0, 40.0], 1.0, 1.8e-5, 1.2);
        st.faces = [[Face::Free([-v, 0.0, 0.0]); 2], [Face::Free([-v, 0.0, 0.0]); 2], [Face::Moving([-v, 0.0, 0.0]), Face::Free([-v, 0.0, 0.0])]];
        if let Some((velocity, spin)) = motion {
            st.wall_motion = vec![WallMotion { region: Tape::new(&g, region), velocity, spin, about: [0.0, 0.0, 16.0] }];
        }
        let dm = Domain::new(&st, &ctx).unwrap_or_else(|e| panic!("{name}: {e}"));
        let vox = &dm.vox;
        let [nx, ny, _] = vox.dims;
        let at = |id: u32| geometry::node(st.lo, st.h, [id as usize % nx, (id as usize / nx) % ny, id as usize / (nx * ny)]);
        // the plate's clearance is never closed
        assert!(vox.contacts.iter().all(|&(id, _)| at(id)[0] < 17.0), "{name}: closed under the plate");
        let mut xs: Vec<f64> = vox.contacts.iter().map(|&(id, _)| at(id)[0]).collect();
        xs.sort_by(f64::total_cmp);
        xs.dedup();
        eprintln!("{name}: {} closed at x {xs:?}", vox.contacts.len());
        assert_eq!(!vox.contacts.is_empty(), closes, "{name}: {:?}", vox.warnings);
        assert_eq!(vox.warnings.iter().any(|w| w.contains("nodes closed")), closes, "{name}");
        if closes {
            // beside the contact (the first-row nodes the wheel holds, |x| < 4), on both sides
            // the band beside the contact (|x| < 4 the wheel's, on the
            // floor), out to where the wheel is more than a cell and a
            // half up (|x| 6.76)
            assert_eq!(xs, [-6.5, -5.5, -4.5, 4.5, 5.5, 6.5], "{name}");
            let ids: Vec<u32> = vox.contacts.iter().map(|p| p.0).collect();
            assert!(closed_still.as_ref().is_none_or(|c| *c == ids), "{name}: a different patch");
            closed_still = Some(ids);
            // a link from the patch moves only along the faces it
            // crosses and the floor: moving along x, those crossing its
            // front and back rest; spinning, all (the wheel moves through
            // the floor there)
            let mut moved = 0;
            for r in 0..vox.rec.len() {
                for j in 1..d3q27::Q {
                    if let Some((_, across, _)) = vox.contact_wall(r, j)
                        && !vox.rec.wall_motion.is_empty()
                        && vox.rec.motion(r, j) != 0
                    {
                        // (said at rest, it moves at no speed: at rest, its owner's)
                        assert!(!across[0] || name == "said at rest", "{name}: record {r} link {j} moves across {across:?}");
                        moved += 1;
                    }
                }
            }
            assert_eq!(moved > 0, name == "against" || name == "said at rest", "{name}: {moved} links from the patch move");
        }
    }
}

/// A flow over a floor `floor` (1 mm cells, x -40 to 60, y -8 to 8, z 0
/// to 40, the stream and the floor's speed 1 m/s along -x where it moves)
/// past the field's walls at distance `d` (negative inside them), with
/// `motions`: its domain on one level.
fn contact_case(
    d: impl Fn(&mut Graph, [ink_core::graph::NodeId; 3]) -> ink_core::graph::NodeId,
    motions: Vec<(Box<dyn Fn(&mut Graph, [ink_core::graph::NodeId; 3]) -> ink_core::graph::NodeId>, V3, V3, V3)>,
    floor: Face,
) -> Domain {
    let tape = |f: &dyn Fn(&mut Graph, [ink_core::graph::NodeId; 3]) -> ink_core::graph::NodeId, neg: bool| {
        let mut g = Graph::new();
        let v = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let n = f(&mut g, v);
        let n = if neg { g.neg(n) } else { n };
        Tape::new(&g, n)
    };
    let v = 1000.0;
    let mut st = Setup::new(tape(&d, true), [-40.0, -8.0, 0.0], [60.0, 8.0, 40.0], 1.0, 1.8e-5, 1.2);
    st.faces = [[Face::Free([-v, 0.0, 0.0]); 2], [Face::Free([-v, 0.0, 0.0]); 2], [floor, Face::Free([-v, 0.0, 0.0])]];
    st.speed = Some(2.0 * v);
    st.wall_motion = motions.into_iter().map(|(r, velocity, spin, about)| WallMotion { region: tape(&*r, false), velocity, spin, about }).collect();
    Domain::new(&st, &Ctx::new(0.0, vec![])).unwrap_or_else(|e| panic!("{e}"))
}

/// The x of each node closed at a contact, sorted, once each.
fn closed_xs(dm: &Domain) -> Vec<f64> {
    let [nx, ..] = dm.vox.dims;
    let mut xs: Vec<f64> = dm.vox.contacts.iter().map(|&(id, _)| -40.0 + (id as usize % nx) as f64 + 0.5).collect();
    xs.sort_by(f64::total_cmp);
    xs.dedup();
    xs
}

/// A rolling wheel's contact is closed as a still one's on a sliding
/// floor: its wedge's first row, one across between the floor and a tread
/// whose speed parts from the floor's along it (`geometry::close_contacts`;
/// open, a wheel rolling on a moving floor diverged at some placements); a still
/// wheel on a resting floor, nothing moving, is left open.
#[test]
fn a_rolling_wheels_contact_is_closed_as_a_sliding_ones() {
    let region: Box<dyn Fn(&mut Graph, _) -> _> = Box::new(|g: &mut Graph, p| box_d(g, p, [-17.0, -8.0, -1.0], [17.0, 8.0, 33.0]));
    let rolling =
        contact_case(|g, p| wheel_d(g, p, 0.0, 16.0, 16.0, 3.0), vec![(region, [0.0; 3], [0.0, 1000.0 / 16.0, 0.0], [0.0, 0.0, 16.0])], Face::Moving([-1000.0, 0.0, 0.0]));
    let still = contact_case(|g, p| wheel_d(g, p, 0.0, 16.0, 16.0, 3.0), vec![], Face::Moving([-1000.0, 0.0, 0.0]));
    assert!(!closed_xs(&rolling).is_empty());
    assert_eq!(closed_xs(&rolling), closed_xs(&still));
    let resting = contact_case(|g, p| wheel_d(g, p, 0.0, 16.0, 16.0, 3.0), vec![], Face::Wall);
    assert_eq!(closed_xs(&resting), Vec::<f64>::new());
}

/// Two regions over one still wheel on a sliding floor, the first at rest
/// (said so), the second spinning it backwards: the first owns its walls,
/// so its contact closes and no link from the patch takes the second's
/// motion (the patch's test skipped a wall at rest and gave its links to
/// the next region).
#[test]
fn the_first_region_owns_a_contacts_patch_even_at_rest() {
    let r1: Box<dyn Fn(&mut Graph, _) -> _> = Box::new(|g: &mut Graph, p| box_d(g, p, [-17.0, -8.0, -1.0], [17.0, 8.0, 33.0]));
    let r2: Box<dyn Fn(&mut Graph, _) -> _> = Box::new(|g: &mut Graph, p| box_d(g, p, [-17.0, -8.0, -1.0], [17.0, 8.0, 33.0]));
    let dm = contact_case(
        |g, p| wheel_d(g, p, 0.0, 16.0, 16.0, 3.0),
        vec![(r1, [0.0; 3], [0.0; 3], [0.0, 0.0, 16.0]), (r2, [0.0; 3], [0.0, -1000.0 / 16.0, 0.0], [0.0, 0.0, 16.0])],
        Face::Moving([-1000.0, 0.0, 0.0]),
    );
    let vox = &dm.vox;
    assert!(!vox.contacts.is_empty());
    for r in 0..vox.rec.len() {
        for j in 1..d3q27::Q {
            if vox.contact_wall(r, j).is_some() && vox.rec.motion(r, j) != 0 {
                assert_eq!(vox.rec.motion(r, j), 1, "record {r} link {j} moves with the second region");
            }
        }
    }
}

/// A still wheel a quarter of a cell off a sliding floor touches nothing:
/// its first-row nodes are solid (their centres half a cell up) but the
/// floor runs under it, so nothing is closed.
#[test]
fn a_wheel_a_quarter_cell_off_the_floor_is_no_contact() {
    let dm = contact_case(|g, p| wheel_d(g, p, 0.0, 16.25, 16.0, 3.0), vec![], Face::Moving([-1000.0, 0.0, 0.0]));
    assert_eq!(closed_xs(&dm), Vec::<f64>::new());
}

/// A still plate 1.25 mm off a sliding floor (x 10 to 50) on a foot at
/// its front (x 10 to 12) touching the floor: the nodes beside the foot,
/// in the corner's wedge, close; the plate's flat underside does not
/// (filled from the foot, all 38 mm of it was sealed).
#[test]
fn a_plate_on_a_foot_keeps_its_clearance() {
    let dm = contact_case(
        |g, p| {
            let plate = box_d(g, p, [10.0, -6.0, 1.25], [50.0, 6.0, 4.0]);
            let foot = box_d(g, p, [10.0, -6.0, -1.0], [12.0, 6.0, 2.0]);
            g.min(plate, foot)
        },
        vec![],
        Face::Moving([-1000.0, 0.0, 0.0]),
    );
    let xs = closed_xs(&dm);
    assert!(xs.iter().all(|x| *x < 13.0), "{xs:?}");
}

/// A guide rail riding a sliding floor (y 2 to 4, 3 mm tall) with a
/// still skirt beside it 1.25 mm off the floor (y 4 to 7): the rail's
/// contact does not slide, so it seeds nothing, and the skirt touches
/// nothing itself: nothing closes.
#[test]
fn a_still_skirt_beside_a_riding_rail_is_left_open() {
    let rail: Box<dyn Fn(&mut Graph, _) -> _> = Box::new(|g: &mut Graph, p| box_d(g, p, [-50.0, 1.5, -1.0], [70.0, 4.0, 3.5]));
    let dm = contact_case(
        |g, p| {
            let rail = box_d(g, p, [-50.0, 2.0, -1.0], [70.0, 4.0, 3.0]);
            let skirt = box_d(g, p, [-50.0, 3.9, 1.25], [70.0, 7.0, 3.0]);
            g.min(rail, skirt)
        },
        vec![(rail, [-1000.0, 0.0, 0.0], [0.0; 3], [0.0; 3])],
        Face::Moving([-1000.0, 0.0, 0.0]),
    );
    assert_eq!(closed_xs(&dm), Vec::<f64>::new());
}

/// A wheel spinning on a resting floor slides on it, whether the floor is
/// a wall or a wall moving at nothing: the same nodes close (a `Wall`
/// face closed none).
#[test]
fn a_resting_floor_is_one_whether_wall_or_moving_at_nothing() {
    let run = |floor| {
        let region: Box<dyn Fn(&mut Graph, _) -> _> = Box::new(|g: &mut Graph, p| box_d(g, p, [-17.0, -8.0, -1.0], [17.0, 8.0, 33.0]));
        closed_xs(&contact_case(|g, p| wheel_d(g, p, 0.0, 16.0, 16.0, 3.0), vec![(region, [0.0; 3], [0.0, 1000.0 / 16.0, 0.0], [0.0, 0.0, 16.0])], floor))
    };
    let wall = run(Face::Wall);
    assert!(!wall.is_empty());
    assert_eq!(wall, run(Face::Moving([0.0; 3])));
}

/// A body touching a moving floor is answered with a warning: a cylinder 16 mm in radius on the floor of a box
/// whose floor slides; lifted 3 mm, or on a still floor, none.
#[test]
fn contact_with_a_moving_floor_is_warned_of() {
    let ctx = Ctx::new(0.0, vec![]);
    for (lift, moving, expect) in [(0.0, true, true), (3.0, true, false), (0.0, false, false)] {
        let mut g = Graph::new();
        let [x, _, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let zc = g.constant(16.0 + lift);
        let dz = g.sub(z, zc);
        let x2 = g.un(UnOp::Square, x);
        let z2 = g.un(UnOp::Square, dz);
        let s2 = g.add(x2, z2);
        let r = g.un(UnOp::Sqrt, s2);
        let r0 = g.constant(16.0);
        // (the fluid where the field is negative: outside the wheel)
        let wheel = g.sub(r0, r);
        let mut st = Setup::new(Tape::new(&g, wheel), [-40.0, -8.0, 0.0], [60.0, 8.0, 50.0], 1.0, 1.8e-5, 1.2);
        st.faces =
            [[Face::Free([-1000.0, 0.0, 0.0]); 2], [Face::Periodic; 2], [if moving { Face::Moving([-1000.0, 0.0, 0.0]) } else { Face::Wall }, Face::Free([-1000.0, 0.0, 0.0])]];
        let dm = Domain::new(&st, &ctx).unwrap();
        let warned = dm.vox.warnings.iter().any(|w| w.contains("touches a moving box face"));
        assert_eq!(warned, expect, "lift {lift} moving {moving}: {:?}", dm.vox.warnings);
    }
}
