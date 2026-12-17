//! Walls that move in their own surface.

use super::*;

/// A wall of the field moving in its own surface (`WallMotion`), by a
/// spin about a point far off: a fluid ten times as viscous as water
/// between two plane walls 10.6 mm apart along y (their crossings at 0.8
/// of a link: off the nodes' midpoints), the upper turning at -0.01 rad/s
/// about a point 1 m below it (10 mm/s along x there), periodic along x
/// and z: plane Couette flow, a straight profile, to 0.15%.
#[test]
fn a_wall_sliding_by_its_spin_drives_couette_flow() {
    let mut g = Graph::new();
    let [_, y, _] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let ay = g.un(UnOp::Abs, y);
    let c = g.constant(5.3);
    let f = g.sub(ay, c);
    let top = g.neg(y);
    let big = 1000.0;
    let mut st = Setup::new(Tape::new(&g, f), [0.0, -7.0, 0.0], [4.0, 7.0, 4.0], 1.0, 1e-2, 1000.0);
    st.faces[0] = [Face::Periodic; 2];
    st.faces[2] = [Face::Periodic; 2];
    st.wall_motion = vec![WallMotion { region: Tape::new(&g, top), velocity: [0.0; 3], spin: [0.0, 0.0, -10.0 / big], about: [2.0, 5.3 - big, 2.0] }];
    let mut lb = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap();
    lb.run(20_000);
    let (u, _) = lb.fields(false);
    let [nx, ny, _] = lb.dims;
    let mut worst = 0.0f64;
    for j in 0..ny {
        let p = geometry::node(lb.origin, lb.lattice.dx, [1, j, 1]);
        let v = u[1 + nx * (j + ny)];
        if v[0].is_finite() {
            worst = worst.max((v[0] as f64 - 10.0 * (p[1] + 5.3) / 10.6).abs() / 10.0);
        }
    }
    assert!(worst < 1.5e-3, "{worst}");
}

/// A wall of the field moving in its own surface (`WallMotion`): fluid
/// between two cylinders along z (radii 6 and 12 mm, 1 mm cells,
/// periodic along z), the inner spinning at 1 rad/s, the outer still,
/// steady: Taylor-Couette flow, u_theta = A r + B / r with A = -w R1^2
/// / (R2^2 - R1^2), B = w R1^2 R2^2 / (R2^2 - R1^2); both spinning, a
/// rigid rotation. Its mass held (`Lbm::hold_mass`, every 1000 steps).
/// Measured, the azimuthal speed between r 7.5 and 10.5 at its worst
/// cell and the radial or axial flow over the wall's speed: at tau 0.75,
/// 1.04% and 0.28% (2 mm cells, 1.05%: the error no longer grows with
/// the cells), rigid 0.05% and 0.07%; at tau
/// 0.5025, 2.8% and 0.41%, rigid 0.2% and 0.03% (tau 0.50125, 1.1%:
/// not steady in the run); the mass within 2e-6. Held to 2%, 4% near
/// tau 1/2, 1% across, the mass to 1e-5.
#[test]
fn a_spinning_wall_drives_taylor_couette_flow() {
    let (r1, r2, w) = (6.0, 12.0, 1.0);
    let run = |nu: f64, rigid: bool| {
        let mut g = Graph::new();
        let [x, y, _] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let x2 = g.un(UnOp::Square, x);
        let y2 = g.un(UnOp::Square, y);
        let s2 = g.add(x2, y2);
        let rho = g.un(UnOp::Sqrt, s2);
        let a = g.constant(r1);
        let b = g.constant(r2);
        let inner = g.sub(a, rho);
        let outer = g.sub(rho, b);
        let f = g.max(inner, outer);
        // the moving walls: within 9 mm of the axis (the inner), or all
        let c = g.constant(if rigid { 100.0 } else { 9.0 });
        let near = g.sub(rho, c);
        let mut st = Setup::new(Tape::new(&g, f), [-13.0, -13.0, 0.0], [13.0, 13.0, 4.0], 1.0, nu, 1000.0);
        st.faces[2] = [Face::Periodic; 2];
        st.wall_motion = vec![WallMotion { region: Tape::new(&g, near), velocity: [0.0; 3], spin: [0.0, 0.0, w], about: [0.0; 3] }];
        // (run a fixed time, many times its spin-up R2^2 / nu: `solve`'s
        // steady check judges the walls' net force, which a symmetric spin
        // leaves at its noise)
        let mut lb = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap();
        let m0 = lb.mass();
        for _ in 0..40 {
            lb.run(1000);
            lb.hold_mass(m0);
        }
        lb.run(1);
        let mass = lb.mass() / m0 - 1.0;
        let (u, _) = lb.fields(false);
        let (aa, bb) = (-w * r1 * r1 / (r2 * r2 - r1 * r1), w * r1 * r1 * r2 * r2 / (r2 * r2 - r1 * r1));
        let [nx, ny, _] = lb.dims;
        let (mut worst, mut across, mut n) = (0.0f64, 0.0f64, 0);
        for (id, u) in u.iter().enumerate() {
            let p = geometry::node(lb.origin, lb.lattice.dx, [id % nx, (id / nx) % ny, id / (nx * ny)]);
            let r = p[0].hypot(p[1]);
            if !(7.5..=10.5).contains(&r) || !u[0].is_finite() {
                continue;
            }
            let (t, rad) = ([-p[1] / r, p[0] / r], [p[0] / r, p[1] / r]);
            let ut = u[0] as f64 * t[0] + u[1] as f64 * t[1];
            let exact = if rigid { w * r } else { aa * r + bb / r };
            worst = worst.max((ut / exact - 1.0).abs());
            across = across.max((u[0] as f64 * rad[0] + u[1] as f64 * rad[1]).abs().max((u[2] as f64).abs()) / (w * r1));
            n += 1;
        }
        eprintln!(
            "{} at tau {:.4}: {n} cells, azimuthal speed within {worst:.4}, radial or axial {across:.2e} of the wall's speed, mass {mass:.1e}",
            if rigid { "rigid rotation" } else { "Taylor-Couette" },
            lb.lattice.tau
        );
        assert!(n > 100 && across < 0.01 && mass.abs() < 1e-5, "{across} {mass}");
        worst
    };
    assert!(run(1e-2, false) < 0.02);
    assert!(run(1e-4, false) < 0.04);
    assert!(run(1e-2, true) < 0.02);
}

/// A wall's motion is taken where a link meets it, not where the closure
/// moves it to: a guide rail (7.94 wide, 7.35 tall from 1 mm under a
/// rolling road) on 8 mm cells, riding the stream, its first-row nodes'
/// links up toward it with the floor behind them closed half a link out
/// (`geometry::link`: no second node to interpolate with), 5.7 mm along
/// a diagonal, over the rail's top, outside its region: such links were
/// closed as a still wall (204 along a derby lane's rail on its 8 mm
/// level, its force in the walls'). Every link to the rail rides.
#[test]
fn a_link_takes_the_motion_where_it_meets_the_wall() {
    let ctx = Ctx::new(0.0, vec![]);
    let v = 3800.0;
    let mut g = Graph::new();
    let [_, y, z] = [Var::X, Var::Y, Var::Z].map(|a| g.var(a));
    let k = |g: &mut Graph, c: f64| g.constant(c);
    let (yc, hw, zc, hh) = (k(&mut g, 16.67), k(&mut g, 3.97), k(&mut g, 2.675), k(&mut g, 3.675));
    let dy = g.sub(y, yc);
    let ady = g.un(UnOp::Abs, dy);
    let ey = g.sub(ady, hw);
    let dz = g.sub(z, zc);
    let adz = g.un(UnOp::Abs, dz);
    let ez = g.sub(adz, hh);
    let rail = g.max(ey, ez);
    let f = g.neg(rail);
    let m = k(&mut g, 0.5);
    let region = g.sub(rail, m);
    for sy in [0.0, 1.5137, 3.0] {
        let mut st = Setup::new(Tape::new(&g, f), [-64.0, -48.0 + sy, 0.0], [64.0, 80.0 + sy, 64.0], 8.0, 1.81e-5, 1.204);
        let stream = Face::Free([-v, 0.0, 0.0]);
        st.faces = [[stream; 2], [stream; 2], [Face::Moving([-v, 0.0, 0.0]), stream]];
        st.wall_motion = vec![WallMotion { region: Tape::new(&g, region), velocity: [-v, 0.0, 0.0], spin: [0.0; 3], about: [0.0; 3] }];
        let dm = Domain::new(&st, &ctx).unwrap();
        let rec = &dm.vox.rec;
        // (links reach the rail, and some were moved)
        let walls = (0..rec.len()).map(|r| (1..d3q27::Q).filter(|&j| rec.q[j][r] > 0.0).count()).sum::<usize>();
        assert!(walls > 0 && !rec.moved.is_empty(), "sy {sy}: {walls} wall links, {} moved", rec.moved.len());
        let still: Vec<(usize, usize)> =
            (0..rec.len()).flat_map(|r| (1..d3q27::Q).filter(move |&j| rec.q[j][r] > 0.0).map(move |j| (r, j))).filter(|&(r, j)| !rec.rides(r, j)).collect();
        assert!(still.is_empty(), "sy {sy}: {} links to the rail closed still, the first record {} link {}", still.len(), still[0].0, still[0].1);
    }
}

/// Two walls moving along x at different speeds meeting at a corner: a
/// square duct 16 mm across (1 mm cells, its walls half way between
/// nodes, periodic along x), its floor at V1 100 mm/s, a side at V2
/// 300, the others still. Unidirectional, its flow solves Laplace's
/// equation, by Fourier series exact (each moving side's: sum over odd
/// n of 4 V / (n pi) sin(n pi s) sinh(n pi d) / sinh(n pi), s along the
/// side, d from the side opposite, both over its width). Each corner's
/// node has links to both its walls; at the moving walls' corner,
/// with one motion a node, it took one and closed the other's links
/// still: 162.4 mm/s against 199.6 (12% of V2 off). Measured (Radeon
/// 8060S): every corner's node within 0.1% of V2 (the moving walls'
/// 199.8 mm/s), every node within 4.2% (beside a corner where a wall's
/// speed jumps, which no cell resolves).
#[test]
fn two_walls_moving_otherwise_meet_at_a_corner() {
    let (a, v1, v2) = (8.0, 100.0, 300.0);
    let mut g = Graph::new();
    let [_, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let ay = g.un(UnOp::Abs, y);
    let az = g.un(UnOp::Abs, z);
    let k = |g: &mut Graph, c: f64| g.constant(c);
    let ca = k(&mut g, a);
    let ey = g.sub(ay, ca);
    let ez = g.sub(az, ca);
    let f = g.max(ey, ez);
    // each wall's region: within 0.5 mm of it, nearer it than the walls
    // it meets (the corners' diagonals)
    let c75 = k(&mut g, 7.5);
    let fz = g.add(z, c75);
    let zpy = g.add(z, y);
    let zmy = g.sub(z, y);
    let floor = g.max(fz, zpy);
    let floor = g.max(floor, zmy);
    let fy = g.sub(c75, y);
    let nzy = g.neg(zpy);
    let side = g.max(fy, nzy);
    let side = g.max(side, zmy);
    let mut st = Setup::new(Tape::new(&g, f), [0.0, -9.0, -9.0], [4.0, 9.0, 9.0], 1.0, 0.1, 1000.0);
    st.faces[0] = [Face::Periodic; 2];
    st.wall_motion = vec![
        WallMotion { region: Tape::new(&g, floor), velocity: [v1, 0.0, 0.0], spin: [0.0; 3], about: [0.0; 3] },
        WallMotion { region: Tape::new(&g, side), velocity: [v2, 0.0, 0.0], spin: [0.0; 3], about: [0.0; 3] },
    ];
    // one side's flow: V at s along it, d from the side opposite
    let series = |v: f64, s: f64, d: f64| -> f64 {
        (0..200)
            .map(|m| {
                let n = (2 * m + 1) as f64 * std::f64::consts::PI;
                // sinh(n d) / sinh(n), without overflow
                let r = (n * (d - 1.0)).exp() * (1.0 - (-2.0 * n * d).exp()) / (1.0 - (-2.0 * n).exp());
                4.0 * v / n * (n * s).sin() * r
            })
            .sum()
    };
    let exact = |p: V3| {
        let (s, t) = ((p[1] + a) / (2.0 * a), (p[2] + a) / (2.0 * a));
        series(v1, s, 1.0 - t) + series(v2, t, s)
    };
    let mut lb = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap();
    lb.run(30_000);
    let (u, _) = lb.fields(false);
    let [nx, ny, _] = lb.dims;
    let (mut worst, mut corner) = ((0.0f64, [0.0; 3]), None::<f64>);
    for (id, u) in u.iter().enumerate() {
        let p = geometry::node(lb.origin, lb.lattice.dx, [id % nx, (id / nx) % ny, id / (nx * ny)]);
        if !u[0].is_finite() || p[0] > 1.0 {
            continue;
        }
        let e = (u[0] as f64 - exact(p)).abs() / v2;
        if e > worst.0 {
            worst = (e, p);
        }
        if (p[1].abs() - 7.5).abs() < 1e-9 && (p[2].abs() - 7.5).abs() < 1e-9 {
            eprintln!("corner node at {:?}: {:.1} mm/s, by the series {:.1}", &p[1..], u[0], exact(p));
            corner = Some(corner.map_or(e, |c| c.max(e)));
        }
    }
    let corner = corner.expect("the corners' nodes");
    eprintln!("worst {:.4} of V2 at {:?}; at the corners {corner:.4}", worst.0, worst.1);
    assert!(corner < 0.01 && worst.0 < 0.05, "{:.4} of V2 at {:?}; at the corners {corner:.4}", worst.0, worst.1);
}

/// A link takes the motion of the wall it meets, by where it meets it,
/// not where the closure moves it: a ball 0.1 of a diagonal from a node
/// over a resting floor, reached by diagonals alone (each moved half
/// way: the floor behind the node), a plane 0.6 of a cell along -x, each
/// in a motion's region; the ball's links move with the ball (by the
/// moved links' half way, 0.71 of a cell and more, the plane's region
/// held them), the plane's with the plane (a node took one motion, its
/// nearest crossing's, and closed the plane's links still).
#[test]
fn a_link_takes_the_motion_of_the_wall_it_meets() {
    let ctx = Ctx::new(0.0, vec![]);
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|a| g.var(a));
    let k = |g: &mut Graph, c: f64| g.constant(c);
    // the ball: radius 0.3 at (10.812, 8.5, 0.812), its surface 0.1 of
    // the (1, 0, 1) link from the node at (10.5, 8.5, 0.5), off its
    // axial links (only diagonals, moved, reach it)
    let c = 0.6 + 0.3 / 2f64.sqrt();
    let (cx, cy, cz) = (k(&mut g, 10.0 + c), k(&mut g, 8.5), k(&mut g, c));
    let dx = g.sub(x, cx);
    let dy = g.sub(y, cy);
    let dz = g.sub(z, cz);
    let (dx2, dy2, dz2) = (g.un(UnOp::Square, dx), g.un(UnOp::Square, dy), g.un(UnOp::Square, dz));
    let s2 = g.add(dx2, dy2);
    let s2 = g.add(s2, dz2);
    let r = g.un(UnOp::Sqrt, s2);
    let r0 = k(&mut g, 0.3);
    let ball = g.sub(r, r0);
    // the plane: solid where x < 9.9
    let at = k(&mut g, 9.9);
    let plane = g.sub(x, at);
    let solid = g.min(ball, plane);
    let f = g.neg(solid);
    let m = k(&mut g, 0.3);
    let (near_ball, near_plane) = (g.sub(ball, m), g.sub(plane, m));
    let mut st = Setup::new(Tape::new(&g, f), [0.0; 3], [24.0, 17.0, 12.0], 1.0, 1e-3, 1000.0);
    st.wall_motion = vec![
        WallMotion { region: Tape::new(&g, near_ball), velocity: [0.0, 100.0, 0.0], spin: [0.0; 3], about: [0.0; 3] },
        WallMotion { region: Tape::new(&g, near_plane), velocity: [0.0, 0.0, 100.0], spin: [0.0; 3], about: [0.0; 3] },
    ];
    let dm = Domain::new(&st, &ctx).unwrap();
    let rec = &dm.vox.rec;
    // Cell (10, 8, 0): x + nx (y + ny z), z = 0.
    let nx = dm.vox.dims[0];
    let id = 10 + nx * 8;
    let r = (0..rec.len()).find(|&r| rec.cell[r] as usize == id).expect("a wall node at (10.5, 8.5, 0.5)");
    let diag = d3q27::dir([-1, 0, -1]);
    assert!(rec.moved.iter().any(|m| m.0 == ((r as u64) << 5 | diag as u64)), "the diagonal link is not moved: {:?}", rec.q[diag][r]);
    // each wall link its own wall's motion: the ball's (judged where
    // they meet it) the ball's, the plane's the plane's
    let mut seen = [0; 2];
    for j in (1..d3q27::Q).filter(|&j| rec.q[j][r] > 0.0) {
        let p = dm.vox.crossing(r, j, [0.0; 3], 1.0);
        let ball = ((p[0] - 10.812).powi(2) + (p[1] - 8.5).powi(2) + (p[2] - 0.812).powi(2)).sqrt() < 0.35;
        assert_eq!(rec.motion(r, j), if ball { 1 } else { 2 }, "link {j}, meeting a wall at {p:?}");
        seen[!ball as usize] += 1;
    }
    assert!(seen[0] > 0 && seen[1] > 0, "{seen:?}");
}

/// The kinetic energy of a dipole heading for a wall (Clercx and
/// Bruneau 2006's shielded monopoles, Re 10000 on its half width W, in a
/// channel periodic along x, 128 cells per W, tau 0.50038) at t = 0.05,
/// 0.1, .. 0.5 W / U, of the two-step, 2 x 2-cell mean velocity less the
/// boost: with walls still, and with walls and fluid moving along the
/// walls at 5 U (lattice speed 0.05, a derby floor's).
fn dipole_energies(boost: f64) -> Vec<f64> {
    let (n, re, uu) = (128usize, 10_000.0, 100.0);
    let w = n as f64;
    let mut g = Graph::new();
    let f = g.constant(-1.0);
    let mut st = Setup::new(Tape::new(&g, f), [0.0; 3], [2.0 * w, 2.0 * w, 1.0], 1.0, uu * w / re * 1e-3, 1000.0);
    st.speed = Some(5.0 * uu);
    let wall = if boost != 0.0 { Face::Moving([uu * boost, 0.0, 0.0]) } else { Face::Wall };
    st.faces = [[Face::Periodic; 2], [wall; 2], [Face::Periodic; 2]];
    st.initial_velocity = [uu * boost, 0.0, 0.0];
    let mut lb = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap();
    let p0 = lb.p_ref;
    let (r0, we) = (0.1 * w, 299.528385375226 * uu / w);
    let mono = |x: V3, xc: f64, s: f64| {
        let (dx, dy) = (x[0] - xc, x[1] - w);
        let a = 0.5 * s * we * (-(dx * dx + dy * dy) / (r0 * r0)).exp();
        (-a * dy, a * dx)
    };
    lb.init(|x| {
        let (a, b) = (mono(x, 0.9 * w, 1.0), mono(x, 1.1 * w, -1.0));
        (p0, [uu * boost + a.0 + b.0, a.1 + b.1, 0.0])
    });
    let per = (w / uu / lb.lattice.dt).round() as usize;
    let [nx, ny, _] = lb.dims;
    let mut out = vec![];
    for _ in 0..10 {
        lb.run(per / 20 - 1);
        let (v0, _) = lb.fields(false);
        lb.run(1);
        let (v1, _) = lb.fields(false);
        let mut c = vec![[0.0f64; 2]; nx * ny / 4];
        for j in 0..ny {
            for i in 0..nx {
                let (k, id) = (i / 2 + nx / 2 * (j / 2), i + nx * j);
                c[k][0] += 0.125 * ((v0[id][0] + v1[id][0]) as f64 - 2.0 * uu * boost);
                c[k][1] += 0.125 * (v0[id][1] + v1[id][1]) as f64;
            }
        }
        out.push(c.iter().map(|q| 2.0 * (q[0] * q[0] + q[1] * q[1])).sum::<f64>() / (uu * uu * w * w));
    }
    lb.finish();
    out
}

/// A dipole hitting a wall is the same flow with the walls and the fluid
/// moving along the walls (Galilean invariance): its energy within 1% of
/// the still walls' up to t = 0.5 (0.5% measured; bounced back in the
/// lattice's frame with Ladd's term, 14.9%, near tau 1/2 the walls'
/// grid-scale mode feeding the dipole's wall vorticity; with every
/// collision rate past the second at 1, 0.7%).
/// Needs an adapter.
#[test]
fn a_dipole_hitting_a_wall_is_the_same_with_the_walls_moving_along() {
    let (still, moving) = (dipole_energies(0.0), dipole_energies(5.0));
    assert!(still.iter().chain(&moving).all(|e| e.is_finite() && *e > 0.0), "an energy is not finite and positive: still {still:?}, moving {moving:?}");
    let worst = still.iter().zip(&moving).map(|(a, b)| (b - a).abs() / a).fold(0.0, f64::max);
    eprintln!("dipole energy, walls still {still:.4?}, moving {moving:.4?}: worst {:.2}%", 100.0 * worst);
    assert!(worst < 0.01, "the dipole's energy {:.2}% off with the walls moving along", 100.0 * worst);
}

/// The force a moving wall reads is the momentum it actually gave the
/// fluid, step by step, in a transient too: a slab of the field (solid
/// under 4 mm, the links' crossings half way) sliding at 100 mm/s under
/// fluid at rest (periodic along it, free-slip top; 1 mm cells, tau
/// 0.5015), one sample over its first 400 steps: the walls' mean force
/// times 400 is the fluid's momentum then, to 1e-3 (the momentum is
/// what the exchange moved: a force read at a sample's instant, as the
/// shear decays, would not be).
#[test]
fn a_sliding_wall_reads_the_momentum_it_gave_in_a_transient() {
    let mut g = Graph::new();
    let z = g.var(Var::Z);
    let c = g.constant(4.0);
    let f = g.sub(z, c);
    let m = g.constant(3.5);
    let region = g.sub(c, z);
    let region = g.sub(region, m);
    let u = 100.0;
    let tau = 0.5015;
    let nu = (tau - 0.5) / 3.0 * 2000.0; // mm^2/s at dx 1 mm, dt 5e-4 s (lattice speed 0.05 at 100 mm/s)
    let mut st = Setup::new(Tape::new(&g, f), [0.0; 3], [8.0, 4.0, 36.0], 1.0, nu * 1e-3, 1000.0);
    st.speed = Some(u);
    st.faces = [[Face::Periodic; 2], [Face::Periodic; 2], [Face::Wall, Face::Slip]];
    st.wall_motion = vec![WallMotion { region: Tape::new(&g, region), velocity: [u, 0.0, 0.0], spin: [0.0; 3], about: [0.0; 3] }];
    let mut lb = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap();
    let p0 = lb.p_ref;
    lb.init(|_| (p0, [0.0; 3]));
    let n = 400;
    lb.run(n);
    lb.sample();
    let fx: f64 = lb.gpu.records().iter().map(|r| r.force[0] as f64).sum();
    let (v, _) = lb.fields(false);
    let ulb = lb.lattice.dt / lb.lattice.dx; // mm/s to lattice units
    let px: f64 = v.iter().zip(&lb.vox.kind).filter(|(_, k)| **k & 3 != geometry::SOLID).map(|(w, _)| w[0] as f64 * ulb).sum();
    lb.finish();
    eprintln!("sliding wall, first {n} steps: the walls' mean force x steps {:.6}, the fluid's momentum {px:.6} (lattice units)", -fx * n as f64);
    assert!(px > 0.0 && (-fx * n as f64 / px - 1.0).abs() < 1e-3, "the walls moved {} of momentum, the fluid holds {px}", -fx * n as f64);
}

/// A lattice by a moving wall set going again (`init`) after it ran
/// steps as one set going fresh: the wall's closure reads the state
/// before the last step (`shader::wall_frame_fill`), so `init` writes
/// both population sets (one alone, the restarted lattice's first steps
/// read the old run's history): a cylinder spinning in a periodic box,
/// 500 steps, then both from one state for 20 steps, the walls' force
/// and the velocity the same to 1e-6.
#[test]
fn a_moving_wall_set_going_again_steps_as_fresh() {
    let go = |run: usize| {
        let mut lb = Lbm::new(&spinning_cylinder(2e-4, [30.0, 0.0, 0.0], 20.0), &Ctx::new(0.0, vec![])).unwrap();
        let p0 = lb.p_ref;
        lb.init(|_| (p0, [30.0, 0.0, 0.0]));
        lb.run(run);
        lb.init(|x| (p0, [20.0, 2.0 * (x[0] - 8.0), 0.0]));
        lb.run(20);
        lb.sample();
        let f = lb.gpu.records().iter().fold([0.0f64; 3], |a, m| std::array::from_fn(|k| a[k] + m.force[k] as f64));
        let (v, _) = lb.fields(false);
        lb.finish();
        (f, v)
    };
    let ((ff, vf), (fa, va)) = (go(0), go(500));
    let dv = vf.iter().zip(&va).filter(|(a, _)| a[0].is_finite()).map(|(a, b)| (0..3).map(|k| (a[k] - b[k]).abs()).fold(0.0f32, f32::max)).fold(0.0f32, f32::max);
    eprintln!("moving wall, 20 steps after init: force fresh {ff:?}, set going again {fa:?}; velocity apart up to {dv:.2e} mm/s");
    assert!(ff.iter().zip(&fa).all(|(a, b)| (a - b).abs() <= 1e-6 * a.abs().max(1e-9)), "{ff:?} against {fa:?}");
    assert!(dv <= 1e-6 * 30.0, "the velocity apart by {dv} mm/s");
}

/// A flow that diverges is restarted from rest once, at a time step 0.6
/// times as long, and diverging again stops with why and where, not
/// restarted five more times (tau driven to 1/2 + 3e-5) to answer at the
/// end: a closed box whose lid moves 10,000 times as fast as the speed
/// the setup gives. Needs an adapter.
#[test]
fn a_diverging_flow_is_restarted_once_and_then_stopped() {
    let mut g = Graph::new();
    let f = g.constant(-1.0);
    let mut st = Setup::new(Tape::new(&g, f), [0.0; 3], [16.0; 3], 1.0, 1e-3, 1000.0);
    st.faces[2][1] = Face::Moving([10_000.0, 0.0, 0.0]);
    st.speed = Some(1.0);
    st.max_steps = 20_000;
    let mut restarts = 0;
    let e = solve_with(&st, &Ctx::new(0.0, vec![]), &mut |p| {
        restarts = restarts.max(p.retimes);
        true
    });
    let Err(Error::Diverged(m)) = e else { panic!("{:?}", e.map(|s| s.report.steps)) };
    assert!(m.contains("after a restart") && m.contains("fastest") || m.contains("first check"), "{m}");
    assert_eq!(restarts, 1, "{m}");
}

/// A disc spinning in its plane a gap from a still wall (1 mm cells):
/// one fluid node across (1.3 cells, 1.4 as the lattice takes it, its
/// still wall half a link out; it diverged at tau 0.5002) is refused,
/// naming the `res` that gives two cells; two (1.5 cells, which ran) are
/// taken, and so is one between two moving walls (`wall_motions`).
#[test]
fn a_moving_wall_one_node_from_a_still_one_is_refused() {
    let ctx = Ctx::new(0.0, vec![]);
    let setup = |gap: f64, slower: Option<f64>| {
        let mut g = Graph::new();
        let [_, y, _] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let top = g.constant(gap - 0.4);
        let bot = g.constant(-0.4);
        let a = g.sub(y, top);
        let b = g.sub(bot, y);
        let f = g.max(a, b);
        let near = g.neg(y);
        let mut st = Setup::new(Tape::new(&g, f), [0.0, -2.5, 0.0], [16.0, gap + 2.5, 16.0], 1.0, 1.6e-6, 1.2);
        st.wall_motion = vec![WallMotion { region: Tape::new(&g, near), velocity: [0.0; 3], spin: [0.0, -125.0, 0.0], about: [8.0, 0.0, 8.0] }];
        if let Some(s) = slower {
            st.wall_motion.push(WallMotion { region: Tape::new(&g, y), velocity: [0.0; 3], spin: [0.0, -125.0 * s, 0.0], about: [8.0, 0.0, 8.0] });
        }
        Domain::new(&st, &ctx)
    };
    match setup(1.3, None) {
        Err(Error::Setup(m)) => assert!(m.contains("single fluid node") && m.contains("`res` 0.700 mm"), "{m}"),
        r => panic!("taken: {:?}", r.err()),
    }
    assert!(setup(1.5, None).is_ok());
    // the far wall spinning too, with it or 30% slower
    assert!(setup(1.3, Some(1.0)).is_ok() && setup(1.3, Some(0.7)).is_ok());
}
