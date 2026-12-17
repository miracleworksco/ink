//! Defects found, each as the smallest flow that showed it.
// test: gpu

mod common;
use common::*;
use ink_lbm::{Drive, Face, Lbm, Port, Regime, Setup, solve, solve_with};

/// Fluid below y = 4 at rest on a wall, the box periodic across: it pushes
/// nothing, whatever the time step. The force counted the lattice's rest
/// pressure, which the reported pressure leaves out and which scales with
/// the time step: 0.0107 N at a speed scale of 100 mm/s, 0.0427 N at 200.
#[test]
fn fluid_at_rest_exerts_no_force() {
    gpu();
    for speed in [100.0, 200.0] {
        let fluid = tape(|g, [_, y, _]| {
            let c = g.constant(4.0);
            g.sub(y, c)
        });
        let mut s = Setup::new(fluid, [0.0; 3], [8.0, 8.0, 2.0], 1.0, 0.01, 1000.0);
        s.faces[0] = [Face::Periodic; 2];
        s.faces[2] = [Face::Periodic; 2];
        s.speed = Some(speed);
        let mut lb = Lbm::new(&s, &ctx()).unwrap();
        lb.run(100);
        lb.reset_means();
        lb.sample();
        let f = lb.force();
        eprintln!("speed scale {speed} mm/s: force of fluid at rest {f:?} N");
        assert!(f.iter().all(|v| v.abs() < 1e-12), "fluid at rest pushes {f:?} N");
    }
}

/// A sheet 0.2 mm thick across a periodic channel, between two nodes 1 mm
/// apart: no node is in it, but it is solid. Driven by a body force, the
/// fluid is held back, and the sheet takes the whole force. The sheet was
/// lost (no node in it): 10 mm/s through it after 1 s, no force on it.
#[test]
fn a_wall_thinner_than_a_cell_blocks_the_flow() {
    gpu();
    let fluid = tape(|g, [x, ..]| {
        let s = slab(g, x, 4.0, 0.1);
        g.neg(s)
    });
    let (g_acc, rho) = (10.0, 1000.0); // mm/s^2, kg/m^3
    let mut s = Setup::new(fluid, [0.0; 3], [8.0, 4.0, 2.0], 1.0, 0.01, rho);
    s.faces = [[Face::Periodic; 2]; 3];
    s.accel = [g_acc, 0.0, 0.0];
    s.speed = Some(100.0);
    let mut lb = Lbm::new(&s, &ctx()).unwrap();
    let steps = (1.0 / lb.lattice.dt) as usize; // 1 s: unblocked, 10 mm/s
    lb.run(steps);
    lb.reset_means();
    for _ in 0..50 {
        lb.run(10);
        lb.sample();
    }
    let (u, _) = lb.fields(true);
    let umax = in_fluid(&u, lb.fluid_cells).iter().map(|(_, v)| v[0].abs()).fold(0.0, f32::max);
    let f = lb.force();
    // the sheet holds the fluid's weight along x: rho g V
    let held = rho * g_acc * 1e-3 * (8.0 * 4.0 * 2.0) * 1e-9;
    eprintln!("sheet 0.2 cells thick: largest speed {umax} mm/s, force {:.4e} N against rho g V {held:.4e} N", f[0]);
    assert!(umax < 0.01, "{umax} mm/s through a solid sheet");
    assert!((f[0] / held - 1.0).abs() < 0.05, "sheet holds {} N of {held} N", f[0]);
}

/// Plane Couette flow, N = 8 cells high: a wall below, the lid moving at U
/// above; steady, the top row moves at U (1 - 1/16) = 93.75 mm/s.
fn couette_top(bottom: Face, lid: V3, density_rise: f64) -> Result<f64, ink_lbm::Error> {
    let (n, u) = (8.0, 100.0);
    let mut s = filled_box([8.0, n, 1.0], 1.0, 0.2, 1000.0);
    s.faces[0] = [Face::Periodic; 2];
    s.faces[2] = [Face::Periodic; 2];
    s.faces[1] = [bottom, Face::Moving(lid)];
    s.speed = Some(u);
    let mut lb = Lbm::new(&s, &ctx())?;
    let c = lb.lattice.c();
    // a uniformly denser fluid: p = drho c_s^2
    let p = density_rise / 3.0 * 1000.0 * (c * 1e-3).powi(2);
    lb.init(|_| (p, [0.0; 3]));
    lb.run(8000);
    let (v, _) = lb.fields(false);
    let top = (0..8).map(|i| v[i + 8 * 7][0] as f64).sum::<f64>() / 8.0;
    Ok(top)
}
type V3 = [f64; 3];

#[test]
fn moving_walls_are_walls_at_any_density() {
    gpu();
    let want = 93.75;
    let base = couette_top(Face::Wall, [100.0, 0.0, 0.0], 0.0).unwrap();
    // a wall moving at nothing is a wall: it leaked the opposite face's
    // populations through (the top row then read 4.17 mm/s too fast)
    let still = couette_top(Face::Moving([0.0; 3]), [100.0, 0.0, 0.0], 0.0).unwrap();
    // the lid drags the fluid by the momentum it gives, rho u: at the
    // lattice's reference density it read 92.82 at +1% density, 85.23 at
    // +10%
    let dense = couette_top(Face::Wall, [100.0, 0.0, 0.0], 0.1).unwrap();
    eprintln!("Couette top row: {base:.3} (resting wall below), {still:.3} (moving at 0), {dense:.3} (10% denser); want {want}");
    for (what, v) in [("a wall", base), ("a wall moving at 0", still), ("a 10% denser fluid", dense)] {
        assert!((v - want).abs() < 0.05, "top row {v} mm/s with {what}, want {want}");
    }
    // a wall cannot move across itself
    let across = couette_top(Face::Wall, [100.0, 5.0, 0.0], 0.0);
    assert!(across.is_err(), "a lid moving across itself was accepted");
}

/// A velocity inlet at 10 mm/s across a channel between free-slip faces,
/// its region outside the lattice: each link from it is a wall moving at
/// its velocity, which brings in rho u per unit of its edge. Under a body force along the duct
/// (whose half-force a port's velocity once read back without: 10.25 for
/// 10), the flow through the duct is 10 mm/s times its section, at the
/// density there.
#[test]
fn a_velocity_inlet_delivers_its_velocity() {
    gpu();
    let mut s = velocity_duct();
    s.accel = [1000.0, 0.0, 0.0];
    let sol = solve(&s, &ctx()).unwrap();
    let r = &sol.report;
    let p = &r.ports[0];
    // its edge's density: 1 + 3 p / (rho c^2)
    let c = r.lattice.unwrap().dx / r.lattice.unwrap().dt * 1e-3;
    let rho = 1.0 + 3.0 * p.pressure / (1000.0 * c * c);
    eprintln!("velocity inlet: {} mm^3/s against {} (10 mm/s over 16 mm^2 at density {rho:.5}); steady {}", p.flow, 160.0 * rho, r.converged);
    assert!(r.converged && (p.flow / (160.0 * rho) - 1.0).abs() < 1e-3, "{} mm^3/s", p.flow);
    assert!((r.ports[1].flow + p.flow).abs() < 1e-3 * p.flow, "out {}", r.ports[1].flow);
}

/// Restarting starts the means again: from 10 mm/s, then from 20, the mean
/// of the second run is 20 (it was 15: the restart kept the count).
#[test]
fn a_restart_restarts_the_means() {
    gpu();
    let mut s = periodic_box([8.0, 8.0, 8.0], 1.0, 0.01, 1000.0);
    s.speed = Some(100.0);
    let mut lb = Lbm::new(&s, &ctx()).unwrap();
    lb.init(|_| (0.0, [10.0, 0.0, 0.0]));
    lb.run(10);
    lb.sample();
    lb.sample();
    lb.init(|_| (0.0, [20.0, 0.0, 0.0]));
    lb.run(10);
    lb.sample();
    let (mean, _) = lb.fields(true);
    eprintln!("mean after restarting at 20 mm/s: {}", mean[0][0]);
    assert!((mean[0][0] - 20.0).abs() < 1e-3);
}

/// A step limit bounds the steps, and a solve stopped by it is not steady.
/// It ran a whole check interval past the limit, and called that steady
/// (1,000 asked, 1,800 run).
#[test]
fn the_step_limit_holds() {
    gpu();
    let mut s = periodic_box([64.0, 64.0, 1.0], 1.0, 0.01, 1000.0);
    s.speed = Some(100.0);
    s.accel = [10.0, 0.0, 0.0]; // driven, never steady (nothing holds it back)
    s.max_steps = 1000;
    let r = solve(&s, &ctx()).unwrap().report;
    eprintln!("step limit 1000: {} steps, interval {}, converged {}", r.steps, r.interval, r.converged);
    assert!(r.steps <= 1000 && !r.converged);
}

/// A watched solve is told where it is, and stops where its watch says, its
/// report the state reached: after a check, that check's (a call stopped
/// at its time limit answered nothing: `ink flow` was killed, its steps
/// lost); between checks, the means since the last, over the time stated
/// (they were said to be the last check interval's). Told before its
/// lattice is built, its watch is not heeded (the doc said it stopped
/// there; the geometry was built anyway). Driven along a periodic box,
/// never steady.
#[test]
fn a_watched_solve_stops_where_its_watch_says() {
    gpu();
    let mut s = periodic_box([64.0, 64.0, 1.0], 1.0, 0.01, 1000.0);
    s.speed = Some(100.0);
    s.accel = [10.0, 0.0, 0.0];
    // after its first check
    let mut seen = vec![];
    let r = solve_with(&s, &ctx(), &mut |p| {
        seen.push((p.lattice.is_some(), p.steps, p.next_check));
        p.history.is_empty()
    })
    .unwrap()
    .report;
    eprintln!("stopped after a check: {} steps, interval {}, history {:?}", r.steps, r.interval, r.history);
    assert_eq!(seen[0], (false, 0, 0), "told before the lattice is built");
    assert_eq!(seen[1], (true, 0, r.interval), "and once it is, with its first check");
    assert!(r.stopped && !r.converged && r.history.len() == 1 && r.steps == r.interval && r.history[0].0 == r.interval);
    assert!(r.force.iter().all(|f| f.is_finite()));
    // not before its lattice
    let r = solve_with(&s, &ctx(), &mut |p| p.lattice.is_some() && p.history.is_empty()).unwrap().report;
    assert!(r.stopped && r.history.len() == 1 && r.steps == r.interval, "{} steps", r.steps);
    // within an interval: its means since the last check, or the start
    let dt = r.lattice.unwrap().dt;
    let fields = |r: &ink_lbm::Report| match r.regime {
        Regime::Unsteady { fields, averaged: 0.0, .. } => fields,
        _ => panic!("{:?}", r.regime),
    };
    let r = solve_with(&s, &ctx(), &mut |p| p.steps < 40).unwrap().report;
    assert!(r.stopped && r.steps == 40 && r.history.is_empty(), "{} steps", r.steps);
    assert_eq!(fields(&r), 40.0 * dt);
    let r = solve_with(&s, &ctx(), &mut |p| p.history.is_empty() || p.steps < p.history[0].0 + 40).unwrap().report;
    assert!(r.stopped && r.steps == r.interval + 40 && r.history.len() == 1, "{} steps", r.steps);
    assert_eq!(fields(&r), 40.0 * dt);
}

/// Plane Poiseuille flow through a slit across a periodic channel, driven
/// by a body force: centre speed g w^2 / (8 nu). One cell wide (walls half
/// a link from the node row): exact at tau 7/8, where the collision's
/// (tau - 1/2)(1/omega_odd - 1/2) is 3/16 (elsewhere bounce-back's wall
/// moves with tau: 0.4 mm/s at tau 0.65). 0.2 cells wide, one node row with
/// walls 0.1 cell from it on both sides: no closure tried represents it
/// (interpolated bounce-back needs a second fluid node; Zhao and Yong's
/// single-node scheme read 1.48 mm/s for 0.04, velocity-extrapolated
/// bounce-back diverged), so the wall is taken half way, and the solve
/// says it moved it. It was moved silently (both slits read 1 mm/s).
fn slit(w: f64) -> (f64, f64, Vec<String>) {
    // tau = 1/2 + 3 nu dt / h^2, dt = 0.05 h / speed: 7/8
    let (g_acc, nu) = (20.0, 2.5); // mm/s^2, mm^2/s
    let fluid = tape(|g, [_, y, _]| slab(g, y, 1.5, w / 2.0));
    let mut s = Setup::new(fluid, [0.0; 3], [4.0, 4.0, 1.0], 1.0, nu * 1e-3, 1000.0);
    s.faces[0] = [Face::Periodic; 2];
    s.faces[2] = [Face::Periodic; 2];
    s.accel = [g_acc, 0.0, 0.0];
    s.speed = Some(1.0);
    s.tol = 1e-6;
    let sol = solve(&s, &ctx()).unwrap();
    assert!(sol.report.converged);
    (sol.mean_velocity[4][0] as f64, g_acc * w * w / (8.0 * nu), sol.report.warnings) // the row at y = 1.5
}

#[test]
fn a_gap_too_narrow_to_resolve_is_reported() {
    gpu();
    let (wide, want, warned) = slit(1.0);
    let (thin, _, warnings) = slit(0.2);
    eprintln!("slit 1 cell: {wide:.5} mm/s (plane Poiseuille {want}); 0.2 cells: {thin:.5}; warnings {warnings:?}");
    assert!((wide / want - 1.0).abs() < 1e-3 && warned.is_empty(), "{wide} {warned:?}");
    assert!(warnings.iter().any(|w| w.contains("had their wall moved") && w.contains("0.1000 mm")), "{warnings:?}");
}

/// Two ducts with no fluid between them, one 2 cells across fed at 1 mm/s,
/// one 6 across at 1e-6 mm/s (it settles 9 times slower), water-like
/// (1 mm^2/s), at a lattice speed.
fn two_ducts(fast: bool, lattice_speed: f64) -> Setup {
    let fluid = tape(|g, [_, y, z]| {
        let a = slab(g, y, 2.0, 1.0);
        let za = slab(g, z, 2.0, 1.0);
        let duct_a = g.max(a, za);
        let b = slab(g, y, 8.0, 3.0);
        let zb = slab(g, z, 4.0, 3.0);
        let duct_b = g.max(b, zb);
        if fast { g.min(duct_a, duct_b) } else { duct_b }
    });
    let mut s = Setup::new(fluid, [0.0; 3], [32.0, 12.0, 8.0], 1.0, 1e-3, 1000.0);
    let port = |at: f64, side: f64, yc: f64, half: f64| {
        tape(move |g, [x, y, _]| {
            let c = g.constant(at);
            let d = g.sub(x, c);
            let k = g.constant(side);
            let px = g.mul(d, k);
            let py = slab(g, y, yc, half + 0.5);
            g.max(px, py)
        })
    };
    if fast {
        s.ports.push(Port { name: "in a".into(), region: port(1.0, 1.0, 2.0, 1.0), drive: Drive::Velocity([1.0, 0.0, 0.0]) });
        s.ports.push(Port { name: "out a".into(), region: port(31.0, -1.0, 2.0, 1.0), drive: Drive::Pressure(0.0) });
    }
    s.ports.push(Port { name: "in b".into(), region: port(1.0, 1.0, 8.0, 3.0), drive: Drive::Velocity([1e-6, 0.0, 0.0]) });
    s.ports.push(Port { name: "out b".into(), region: port(31.0, -1.0, 8.0, 3.0), drive: Drive::Pressure(0.0) });
    // one lattice for both runs: none retimed
    s.speed = Some(1.0);
    s.lattice_speed = lattice_speed;
    s.density_spread = 0.05;
    s
}

/// Steady is per connected body of fluid, as in ink-flow: the slow duct is
/// steady when its own flow is, however small beside the other. Judged over
/// the whole fluid, the fast duct decided.
#[test]
fn each_body_of_fluid_is_steady_on_its_own() {
    gpu();
    let steps = |fast| {
        let r = solve(&two_ducts(fast, 0.0125), &ctx()).unwrap().report;
        assert!(r.converged);
        r.steps
    };
    let (both, slow) = (steps(true), steps(false));
    eprintln!("steady at {both} steps with both ducts, {slow} with the slow one alone");
    assert!(both >= slow, "the pair was called steady at {both} steps, the slow duct alone needs {slow}");
}

/// The narrow duct at lattice speed 0.05 needs pressure differences of the
/// order of the lattice's density (half of it across 30 cells): past what
/// a nearly incompressible lattice holds. It diverged (step 56,120, saying
/// only that); then it stopped, naming the lattice speed to ask for. It is
/// retimed: restarted from its state at a shorter time step, as often as
/// its density spread passes twice the one asked, and solves.
#[test]
fn a_flow_too_compressible_for_its_lattice_is_retimed() {
    gpu();
    let mut s = two_ducts(true, 0.05);
    s.density_spread = 0.01;
    let r = solve(&s, &ctx()).unwrap().report;
    eprintln!(
        "retimed {} times to dt {:.3e} s (u_lb {:.4}), density spread {:.4}, steady {} at {} steps",
        r.retimes,
        r.lattice.unwrap().dt,
        r.lattice.unwrap().u_lb,
        r.density_spread,
        r.converged,
        r.steps
    );
    assert!(r.retimes >= 1 && r.converged && r.density_spread <= 0.02, "{} retimes, spread {}", r.retimes, r.density_spread);
}

/// Air coming in at 10 m/s through a duct's end into air at rest, past a
/// block (a wind tunnel, small): set going at once, the inlet sent a
/// density step of u / c_s (8.7% at lattice speed 0.05) down the duct,
/// barely damped at tau 0.5002, so it was retimed at its first check (to
/// lattice speed 0.033, its steps 1.5 times as many), and a wind tunnel on
/// 10 mm cells, the same at scale, diverged before its first. The inlet
/// comes up over the first check interval: its spread is the flow's own.
#[test]
fn an_inlet_started_from_rest_makes_no_shock() {
    gpu();
    let fluid = tape(|g, [x, y, z]| {
        let bx = slab(g, x, 40.0, 4.0);
        let by = slab(g, y, 16.0, 4.0);
        let bz = slab(g, z, 8.0, 4.0);
        let b = g.max(bx, by);
        let block = g.max(b, bz);
        g.neg(block)
    });
    let mut s = Setup::new(fluid, [0.0; 3], [128.0, 32.0, 32.0], 1.0, 1.8e-5, 1.2);
    let at = |c: f64, sign: f64| {
        tape(move |g, [x, ..]| {
            let c = g.constant(c);
            let d = g.sub(x, c);
            let k = g.constant(sign);
            g.mul(k, d)
        })
    };
    s.ports.push(Port { name: "in".into(), region: at(1.0, 1.0), drive: Drive::Speed(10_000.0) });
    s.ports.push(Port { name: "out".into(), region: at(127.0, -1.0), drive: Drive::Pressure(0.0) });
    s.max_steps = 4000;
    let r = solve(&s, &ctx()).unwrap().report;
    let l = r.lattice.unwrap();
    eprintln!("a block in a duct from rest: {} retimes, tau {:.5}, u_lb {:.4}, spread {:.4} at {} steps ({:?})", r.retimes, l.tau, l.u_lb, r.density_spread, r.steps, r.history);
    assert!(r.retimes == 0 && r.density_spread < 0.02, "{} retimes, density spread {}", r.retimes, r.density_spread);
}

/// Fluid filling a periodic box (its field's wall lies outside, at x =
/// 8.2): no walls, and a uniform flow stays uniform. The search for walls
/// along links that wrap read the field outside the box: 8 boundary cells,
/// the flow -0.00282 mm/s after 200 steps.
#[test]
fn a_periodic_box_sees_only_itself() {
    gpu();
    let fluid = tape(|g, [x, ..]| {
        let c = g.constant(8.2);
        g.sub(x, c)
    });
    let mut s = Setup::new(fluid, [0.0; 3], [8.0, 2.0, 2.0], 1.0, 0.01, 1000.0);
    s.faces = [[Face::Periodic; 2]; 3];
    s.speed = Some(100.0);
    let mut lb = Lbm::new(&s, &ctx()).unwrap();
    lb.init(|_| (0.0, [10.0, 0.0, 0.0]));
    lb.run(200);
    lb.reset_means();
    lb.sample();
    let (u, _) = lb.fields(false);
    let worst = u.iter().map(|v| (v[0] - 10.0).abs()).fold(0.0, f32::max);
    eprintln!("periodic box, wall outside: {} boundary cells, u off 10 by {worst}, force {:?}", lb.boundary_cells, lb.force());
    assert_eq!(lb.boundary_cells, 0);
    assert!(worst < 1e-4);
}

/// A sheet 0.1 mm thick just inside the box at x = 0, the box periodic in
/// x: the link from the last node (x = 7.5) across the seam to the first
/// (0.5) passes through it. Driven by a body force, the fluid is held. Seen
/// from that side the sheet was searched for beyond the box (x 8 to 8.5),
/// where the field is fluid: the flow leaked through it.
#[test]
fn a_sheet_at_the_periodic_seam_holds_from_both_sides() {
    gpu();
    let fluid = tape(|g, [x, ..]| {
        let s = slab(g, x, 0.0, 0.1);
        g.neg(s)
    });
    let mut s = Setup::new(fluid, [0.0; 3], [8.0, 2.0, 2.0], 1.0, 0.01, 1000.0);
    s.faces = [[Face::Periodic; 2]; 3];
    s.accel = [10.0, 0.0, 0.0];
    s.speed = Some(100.0);
    let mut lb = Lbm::new(&s, &ctx()).unwrap();
    lb.run((1.0 / lb.lattice.dt) as usize);
    let (u, _) = lb.fields(false);
    let umax = in_fluid(&u, lb.fluid_cells).iter().map(|(_, v)| v[0].abs()).fold(0.0, f32::max);
    eprintln!("sheet at the seam: largest speed {umax} mm/s after 1 s (10 unblocked)");
    assert!(umax < 0.01, "{umax} mm/s through the sheet");
}

/// A 64^2 cavity, its walls at rest, started at 10 mm/s: nothing drives
/// it, and it is steady only once it has stopped. It was called steady at
/// the first check (900 steps) still moving at 9.43 mm/s: a body nothing
/// drives was taken as settled, and not watched.
#[test]
fn an_undriven_flow_is_steady_only_at_rest() {
    gpu();
    let mut s = filled_box([64.0, 64.0, 1.0], 1.0, 0.01, 1000.0);
    s.faces[2] = [Face::Periodic; 2];
    s.speed = Some(10.0);
    s.initial_velocity = [10.0, 0.0, 0.0];
    s.max_steps = 3000;
    let sol = solve(&s, &ctx()).unwrap();
    let umax = sol.velocity.iter().map(|v| v[0].hypot(v[1])).fold(0.0, f32::max);
    eprintln!("undriven cavity: steady {} at {} steps, still {umax} mm/s", sol.report.converged, sol.report.steps);
    assert!(!sol.report.converged || umax < 0.01, "called steady at {umax} mm/s");
    // at rest from the start, it is steady at once
    s.initial_velocity = [0.0; 3];
    let r = solve(&s, &ctx()).unwrap().report;
    assert!(r.converged && r.steps == r.interval, "at rest: {} steps", r.steps);
}

/// Plane Poiseuille flow between a box wall (y = 0) and a field wall at y =
/// 0.6, one node row (y = 0.5) between: the field's wall is 0.1 from the
/// node with no fluid node beyond the node (the box face), so it is taken
/// half a link out; the solve says it moved the wall (0.2 mm/s is due, the
/// moved wall gives 1.0). It said nothing: the report counted only gaps
/// between two field walls.
#[test]
fn a_moved_wall_is_reported_whatever_faces_it() {
    gpu();
    let fluid = tape(|g, [_, y, _]| {
        let c = g.constant(0.6);
        g.sub(y, c)
    });
    let mut s = Setup::new(fluid, [0.0; 3], [4.0, 4.0, 1.0], 1.0, 1e-3, 1000.0);
    s.faces[0] = [Face::Periodic; 2];
    s.faces[2] = [Face::Periodic; 2];
    s.accel = [8.0, 0.0, 0.0];
    s.speed = Some(1.0);
    let sol = solve(&s, &ctx()).unwrap();
    eprintln!("wall facing a box wall: {} mm/s (0.2 due); {:?}", sol.mean_velocity[0][0], sol.report.warnings);
    assert!(sol.report.warnings.iter().any(|w| w.contains("had their wall moved") && w.contains("0.1000 mm")), "{:?}", sol.report.warnings);
}

/// Sheets across a periodic channel driven by a body force, thinner than a
/// cell between two nodes: 2e-4 of a cell thick, found (the bounds prove
/// solid within it) and holding the flow; 1e-9 thick, past what the search
/// resolves (a 2^-14 piece of a link, sampled every 2^-17): taken as its
/// samples say (fluid), and said so. Both had vanished without a word (six
/// halvings, then nine fluid samples, opened the link); then the undecided
/// piece was taken as a wall, which invented walls wherever a field's
/// bounds were loose (`loose_bounds_invent_no_walls`).
fn sheet(thick: f64) -> (f32, Vec<String>) {
    let fluid = tape(|g, [x, ..]| {
        let s = slab(g, x, 4.0009, thick / 2.0);
        g.neg(s)
    });
    let mut s = Setup::new(fluid, [0.0; 3], [8.0, 2.0, 2.0], 1.0, 0.01, 1000.0);
    s.faces = [[Face::Periodic; 2]; 3];
    s.accel = [10.0, 0.0, 0.0];
    s.speed = Some(100.0);
    let mut lb = Lbm::new(&s, &ctx()).unwrap();
    lb.run((1.0 / lb.lattice.dt) as usize);
    let (u, _) = lb.fields(false);
    (u.iter().map(|v| v[0].abs()).fold(0.0, f32::max), lb.warnings.clone())
}

#[test]
fn a_sheet_the_search_cannot_resolve_is_reported() {
    gpu();
    let (found, w_found) = sheet(2e-4);
    let (lost, w_lost) = sheet(1e-9);
    eprintln!("sheet 2e-4 cell: {found} mm/s, {w_found:?}\nsheet 1e-9 cell: {lost} mm/s, {w_lost:?}");
    assert!(found < 0.01, "{found} mm/s through");
    assert!(w_found.iter().any(|w| w.contains("thinner than a cell")) && !w_found.iter().any(|w| w.contains("could not decide")));
    // unseen, the sheet lets the flow through (10 mm/s after 1 s), and the
    // solve says where it could not tell
    assert!(lost > 9.0, "{lost} mm/s");
    assert!(w_lost.iter().any(|w| w.contains("could not decide") && w.contains("taken as fluid")), "{w_lost:?}");
    assert!(!w_lost.iter().any(|w| w.contains("thinner than a cell") || w.contains("moved")), "{w_lost:?}");
}

/// 100000 x - (100000 x + 1), -1 everywhere, its interval bounds loose:
/// every link was searched to its last halving, undecided, and closed as a
/// wall: 320 wall links and 8 bodies in an 8 x 2 x 2 periodic box, the flow
/// held at ~0 where a body force of 10 mm/s^2 gives 10 mm/s after 1 s, and
/// warnings of thin solids and moved walls. It flows freely, with no word.
#[test]
fn a_field_with_loose_bounds_flows_freely() {
    gpu();
    let fluid = tape(|g, [x, ..]| {
        let k = g.constant(100000.0);
        let a = g.mul(k, x);
        let one = g.constant(1.0);
        let b = g.add(a, one);
        g.sub(a, b)
    });
    let mut s = Setup::new(fluid, [0.0; 3], [8.0, 2.0, 2.0], 1.0, 0.01, 1000.0);
    s.faces = [[Face::Periodic; 2]; 3];
    s.accel = [10.0, 0.0, 0.0];
    s.speed = Some(100.0);
    let mut lb = Lbm::new(&s, &ctx()).unwrap();
    lb.run((1.0 / lb.lattice.dt) as usize);
    let (u, _) = lb.fields(false);
    let slowest = u.iter().map(|v| v[0]).fold(f32::INFINITY, f32::min);
    eprintln!("loose bounds: {} boundary cells, {} bodies, slowest {slowest} mm/s after 1 s, {:?}", lb.boundary_cells, lb.bodies.len(), lb.warnings);
    assert_eq!(lb.boundary_cells, 0);
    assert!(lb.warnings.is_empty(), "{:?}", lb.warnings);
    assert!((slowest - 10.0).abs() < 0.01, "{slowest} mm/s");
}

/// A uniform 10 mm/s flow, nothing driving it, in a periodic box and
/// between free-slip faces: it coasts, a steady state. Judged as at rest or
/// not, it ran to the step limit at 9.999999 mm/s, never steady.
#[test]
fn a_coasting_flow_is_steady_at_once() {
    gpu();
    for slip in [false, true] {
        let mut s = periodic_box([8.0, 4.0, 4.0], 1.0, 0.01, 1000.0);
        if slip {
            s.faces[1] = [Face::Slip; 2];
            s.faces[2] = [Face::Slip; 2];
        }
        s.speed = Some(10.0);
        s.initial_velocity = [10.0, 0.0, 0.0];
        s.max_steps = 20_000;
        let sol = solve(&s, &ctx()).unwrap();
        let r = &sol.report;
        eprintln!("coasting (slip {slip}): steady {} at {} steps (interval {}), u {}", r.converged, r.steps, r.interval, sol.mean_velocity[0][0]);
        assert!(r.converged && r.steps == r.interval, "slip {slip}: steady {} at {} steps", r.converged, r.steps);
        assert!((sol.mean_velocity[0][0] - 10.0).abs() < 1e-4);
    }
}

/// Restarting at 10 mm/s under a body force (1000 mm/s^2, dt 0.5 ms) reads
/// 10 before a step: the state was written at the velocity asked, and read
/// back less half the force (9.75; 19.75 at 20).
#[test]
fn a_restart_under_a_body_force_reads_its_velocity() {
    gpu();
    let mut s = periodic_box([8.0, 4.0, 4.0], 1.0, 0.01, 1000.0);
    s.accel = [1000.0, 0.0, 0.0];
    s.speed = Some(100.0);
    let mut lb = Lbm::new(&s, &ctx()).unwrap();
    for v in [10.0, 20.0] {
        lb.init(|_| (0.0, [v, 0.0, 0.0]));
        let (u, _) = lb.fields(false);
        eprintln!("started at {v} mm/s, reads {}", u[0][0]);
        assert!((u[0][0] as f64 - v).abs() < 1e-3);
    }
}

/// Water at Reynolds 300 through a square duct 4 mm across (0.5 mm cells,
/// tau 0.502), a flow-rate inlet at one end and a pressure port at the
/// other, the inflow a plug meeting the walls at the inlet's rim. It
/// diverged within 100 steps at the inlet's corners: with third and fourth
/// moments relaxing slowly (a two-relaxation-time collision, or its rates
/// above 0.2), and with a port's node keeping its normal stress, which the
/// collision only flipped each step near tau 1/2 (bounce-back returns it).
/// It settles, the outlet taking what the inlet brings.
#[test]
fn water_through_ports_at_reynolds_300_settles() {
    gpu();
    let (a, len, h) = (2.0, 20.0, 0.5);
    let fluid = tape(|g, [_, y, z]| {
        let y = g.un(ink_core::graph::UnOp::Abs, y);
        let z = g.un(ink_core::graph::UnOp::Abs, z);
        let m = g.max(y, z);
        let a = g.constant(a);
        g.sub(m, a)
    });
    let mut s = Setup::new(fluid, [0.0, -a - h, -a - h], [len, a + h, a + h], h, 1e-3, 1000.0);
    let end = |at: f64, sign: f64| {
        tape(move |g, [x, _, _]| {
            let c = g.constant(at);
            let d = g.sub(x, c);
            let k = g.constant(sign);
            g.mul(k, d)
        })
    };
    // Reynolds 300 on the side: mean 75 mm/s through 16 mm^2
    s.ports.push(Port { name: "in".into(), region: end(1.0, 1.0), drive: Drive::Flow(1200.0) });
    s.ports.push(Port { name: "out".into(), region: end(len - 1.0, -1.0), drive: Drive::Pressure(0.0) });
    let sol = solve(&s, &ctx()).unwrap();
    let r = &sol.report;
    eprintln!(
        "water duct through ports: steady {} at {} steps (tau {:.4}), flows {:.3} / {:.3} mm^3/s, inlet {:.3} Pa",
        r.converged,
        r.steps,
        r.lattice.unwrap().tau,
        r.ports[0].flow,
        r.ports[1].flow,
        r.ports[0].pressure
    );
    assert!(r.converged, "not steady in {} steps (change {:e})", r.steps, r.change);
    assert!((r.ports[1].flow + 1200.0).abs() < 1e-3 * 1200.0, "out {}", r.ports[1].flow);
}

/// A uniform oblique flow, (10, 5, 0) mm/s, through a box periodic across
/// (16 x 4 x 4 mm, 1 mm cells, viscosity 0.1 Pa s), between a velocity
/// inlet at x < 1 and a pressure outlet: every cell keeps its velocity. The
/// outlet's links bounced back the node's populations, which reverses
/// their tangential momentum, so its edge was a no-slip wall along it: the
/// tangential speed fell from 4.91 mm/s at the inlet to 0.32 at the outlet,
/// steady, with no warning. A uniform flow along x between free-slip sides
/// (18 mm long) into an outlet cut at x = 17 - y / 2 departed from 10 mm/s
/// by 4.3 mm/s by the cut (its staircase's corners, reached only along
/// diagonals, were walls). Where the flow leaves, a port's link now brings
/// what the node's neighbour along the edge sends along it (the flow
/// passes the edge unchanged; the port's pressure still sets its mass).
#[test]
fn a_port_passes_the_flow_along_its_edge() {
    gpu();
    let below = |at: f64| {
        tape(move |g, [x, ..]| {
            let c = g.constant(at);
            g.sub(x, c)
        })
    };
    let above = |at: f64| {
        tape(move |g, [x, ..]| {
            let c = g.constant(at);
            g.sub(c, x)
        })
    };
    // the cut at x = 17 - y / 2: from x 17 to 15 across the box
    let tilted = tape(|g, [x, y, _]| {
        let h = g.constant(0.5);
        let y = g.mul(h, y);
        let c = g.constant(17.0);
        let c = g.sub(c, y);
        g.sub(c, x)
    });
    let (oblique, along) = ([10.0, 5.0, 0.0], [10.0, 0.0, 0.0]);
    let mut results = vec![];
    for (what, u0, len, side, inlet, outlet) in [
        ("velocity inlet, outlet", oblique, 16.0, Face::Periodic, Drive::Velocity(oblique), above(15.0)),
        ("velocity inlet, tilted outlet", along, 18.0, Face::Slip, Drive::Velocity(along), tilted),
    ] {
        let mut s = filled_box([len, 4.0, 4.0], 1.0, 0.1, 1000.0);
        s.faces[1] = [side; 2];
        s.faces[2] = [side; 2];
        s.initial_velocity = u0;
        s.ports.push(Port { name: "in".into(), region: below(1.0), drive: inlet });
        s.ports.push(Port { name: "out".into(), region: outlet, drive: Drive::Pressure(0.0) });
        let sol = solve(&s, &ctx()).unwrap();
        let r = &sol.report;
        // the largest departure from u0 over the fluid's cells, and where
        let (off, id) = in_fluid(&sol.mean_velocity, fluid_cells(&sol))
            .into_iter()
            .map(|(id, v)| ((0..3).map(|a| (v[a] as f64 - u0[a]).abs()).fold(0.0, f64::max), id))
            .fold((0.0, 0), |a, b| if b.0 > a.0 { b } else { a });
        let [nx, ny, _] = sol.dims;
        eprintln!(
            "{what}: steady {} at {} steps; largest departure {off:.4} mm/s at cell {:?}: {:?}",
            r.converged,
            r.steps,
            [id % nx, (id / nx) % ny, id / (nx * ny)],
            sol.mean_velocity[id]
        );
        results.push((what, r.converged, off));
    }
    for (what, steady, off) in results {
        assert!(steady && off < 1e-3 * 10.0, "{what}: steady {steady}, the flow departs by {off} mm/s");
    }
}

/// Two ducts, y < 3 and y > 5 (18 x 8 x 2 mm, 1 mm cells), between free-slip
/// faces at y = 0 and 8, periodic in z, each fed by its own velocity inlet
/// and both draining through x > 17 at 0 Pa: separate bodies of fluid on one
/// lattice (its time step fixed, none retimed), the lower duct's flow
/// exactly independent of the upper one's. A port's outflowing link read
/// the node's neighbour along the edge wrapped across every face, so the
/// lower duct's node by the outlet took the upper duct's across the slip
/// faces: (1.358, -0.0002) mm/s beside 1 mm/s above, (1.980, -0.982) beside
/// 10 (RTX 3090). Which neighbour a link joins is now only the geometry's
/// (`Link::Pull`). And the flows the lattice measured per edge node
/// (`Solution::port_flow`) sum to each port's own (shared among port cells
/// found by wrapping every coordinate, the inlets read 8.694 and 54.107
/// mm^3/s for 5.671 and 57.130).
#[test]
fn ducts_beside_slip_faces_do_not_see_each_other() {
    gpu();
    let run = |upper: f64| {
        let fluid = tape(|g, [_, y, _]| {
            let a = g.constant(3.0);
            let a = g.sub(y, a);
            let b = g.constant(5.0);
            let b = g.sub(b, y);
            g.min(a, b)
        });
        let mut s = Setup::new(fluid, [0.0; 3], [18.0, 8.0, 2.0], 1.0, 0.1, 1000.0);
        s.faces[1] = [Face::Slip; 2];
        s.faces[2] = [Face::Periodic; 2];
        s.speed = Some(20.0);
        // one lattice for both runs: none retimed
        s.density_spread = 0.2;
        for (name, v, above) in [("low", 1.0, false), ("high", upper, true)] {
            let region = tape(move |g, [x, y, _]| {
                let c = g.constant(1.0);
                let a = g.sub(x, c);
                let c = g.constant(4.0);
                let b = if above { g.sub(c, y) } else { g.sub(y, c) };
                g.max(a, b)
            });
            s.ports.push(Port { name: name.into(), region, drive: Drive::Velocity([v, 0.0, 0.0]) });
        }
        let out = tape(|g, [x, ..]| {
            let c = g.constant(17.0);
            g.sub(c, x)
        });
        s.ports.push(Port { name: "out".into(), region: out, drive: Drive::Pressure(0.0) });
        let sol = solve(&s, &ctx()).unwrap();
        let l = sol.report.lattice.unwrap();
        eprintln!("upper {upper}: steady {} at {} steps, dt {:e}, tau {}, retimes {}", sol.report.converged, sol.report.steps, l.dt, l.tau, sol.report.retimes);
        assert!(sol.report.converged);
        for (k, p) in sol.report.ports.iter().enumerate() {
            let sum: f64 = sol.port_flow.iter().filter(|(q, _)| *q as usize == k + 1).map(|(_, f)| f).sum();
            eprintln!("port {}: {} mm^3/s, its edge nodes' flows sum to {sum}", p.name, p.flow);
            assert!((sum - p.flow).abs() < 1e-9 * p.flow.abs().max(1.0), "port {}: {} mm^3/s, its edge nodes' {sum}", p.name, p.flow);
        }
        // the lower duct's node by the outlet (x 16, y 0, z 0)
        sol.mean_velocity[16]
    };
    let (slow, fast) = (run(1.0), run(10.0));
    eprintln!("lower duct by the outlet: {slow:?} beside 1 mm/s above, {fast:?} beside 10");
    for a in 0..3 {
        assert!((slow[a] - fast[a]).abs() < 1e-4, "the lower duct by the outlet: {slow:?} beside 1 mm/s, {fast:?} beside 10");
    }
}

/// A 24 x 6 x 6 mm box (1 mm cells) whose four side walls move at 10 mm/s
/// along x, between an inlet at x < 1 and an outlet at x > 23 at 0 Pa: a plug
/// flow at 10 mm/s, 360 mm^3/s through every section. Where a moving wall
/// meets a port, a diagonal link from the port's corner crosses the wall
/// face, and the wall's closure brings in the fluid the wall carries: it
/// crossed the port's edge but was not counted. The ports read 320 mm^3/s
/// with 360 flowing; a flow-rate inlet asked for 360 delivered 397.5 (340
/// at half the cell size: first order). That fluid is now the port's: in
/// its flow, and in a flow-rate inlet's control.
#[test]
fn a_moving_wall_at_a_ports_rim_passes_its_fluid_through_the_port() {
    gpu();
    for flow_rate in [false, true] {
        let mut s = filled_box([24.0, 6.0, 6.0], 1.0, 0.1, 1000.0);
        s.faces[1] = [Face::Moving([10.0, 0.0, 0.0]); 2];
        s.faces[2] = [Face::Moving([10.0, 0.0, 0.0]); 2];
        s.speed = Some(20.0);
        s.initial_velocity = [10.0, 0.0, 0.0];
        for (name, at, sign) in [("in", 1.0, 1.0), ("out", 23.0, -1.0)] {
            let region = tape(move |g, [x, ..]| {
                let c = g.constant(at);
                let d = g.sub(x, c);
                let k = g.constant(sign);
                g.mul(d, k)
            });
            let drive = match (name, flow_rate) {
                ("out", _) => Drive::Pressure(0.0),
                (_, true) => Drive::Flow(360.0),
                _ => Drive::Velocity([10.0, 0.0, 0.0]),
            };
            s.ports.push(Port { name: name.into(), region, drive });
        }
        let sol = solve(&s, &ctx()).unwrap();
        assert!(sol.report.converged);
        let [nx, ny, nz] = sol.dims;
        let section: f64 = (0..ny).flat_map(|y| (0..nz).map(move |z| nx / 2 + nx * (y + ny * z))).map(|l| sol.mean_velocity[l][0] as f64).sum();
        let ports: Vec<f64> = sol.report.ports.iter().map(|p| p.flow).collect();
        eprintln!("moving walls, {}: {section:.4} mm^3/s through the middle section, ports {ports:?}", if flow_rate { "flow-rate inlet" } else { "velocity inlet" });
        assert!((section - 360.0).abs() < 1e-3 * 360.0, "{section} mm^3/s through the middle");
        assert!((ports[0] - section).abs() < 1e-3 * 360.0 && (ports[1] + section).abs() < 1e-3 * 360.0, "ports {ports:?} with {section} flowing");
    }
}

/// Air coasting at 20 m/s through a periodic box (20 mm cells, lattice
/// speed 0.05, tau 1/2 + 6e-6), stirred by a 20 mm/s disturbance in every
/// cell: nothing damps it but the collision, and the subgrid model adds
/// nothing to a uniform stream. On D3Q19 under the projected collision the
/// disturbance grew to 0.7 m/s in 2000 steps (a mode growing 0.4% per
/// step); under the cumulant collision on
/// D3Q27 it dies away.
#[test]
fn a_quiet_stream_near_tau_half_stays_quiet() {
    gpu();
    let h = 20.0;
    let mut s = periodic_box([100.0 * h, 30.0 * h, 20.0 * h], h, 1.81e-5, 1.204);
    let v = 20_000.0;
    s.initial_velocity = [v, 0.0, 0.0];
    let mut lb = Lbm::new(&s, &ctx()).unwrap();
    eprintln!("tau 1/2 + {:.1e}, lattice speed {:.3}", lb.lattice.tau - 0.5, lb.lattice.u_lb);
    assert!(lb.lattice.tau - 0.5 < 1e-5);
    // a disturbance of 20 mm/s per component, a hash of the cell
    let noise = |x: [f64; 3], k: u64| {
        let i = (x.map(|c| (c / h).floor() as i64 as u64)).iter().fold(k.wrapping_mul(0x9E3779B97F4A7C15), |a, &c| (a ^ c).wrapping_mul(0xBF58476D1CE4E5B9));
        20.0 * (((i >> 11) as f64 / (1u64 << 53) as f64) * 2.0 - 1.0)
    };
    lb.init(|x| (0.0, [v + noise(x, 1), noise(x, 2), noise(x, 3)]));
    let rms = |lb: &Lbm| {
        let (u, _) = lb.fields(false);
        let n = u.len() as f64;
        (u.iter().map(|u| (u[0] as f64 - v).powi(2) + (u[1] as f64).powi(2) + (u[2] as f64).powi(2)).sum::<f64>() / n).sqrt()
    };
    let start = rms(&lb);
    let mut last = start;
    for k in 1..=4 {
        lb.run(1000);
        lb.finish();
        last = rms(&lb);
        eprintln!("step {}: rms disturbance {last:.3} mm/s (from {start:.3})", 1000 * k);
    }
    assert!(last.is_finite() && last < start, "the disturbance grew: {start:.3} -> {last:.3} mm/s");
}

/// A box open on every side to a free stream (`Face::Free`): a uniform
/// stream at its velocity passes through it unchanged, and a pulse of
/// sound leaves through its faces where a walled box keeps it ringing.
/// Measured (Radeon 8060S): the stream holds to 1e-5 of itself; after the
/// pulse has crossed the box three times the walled box keeps 0.43 of its
/// energy, the free one under 1e-4.
#[test]
fn a_free_face_lets_the_stream_through_and_the_sound_out() {
    gpu();
    let fluid = tape(|g, _| g.constant(-1.0));
    let n = 32.0;
    let air = |faces: [[Face; 2]; 3], v: f64| {
        let mut s = Setup::new(fluid.clone(), [0.0; 3], [n, n, n], 1.0, 1.81e-5, 1.204);
        s.faces = faces;
        s.speed = Some(1000.0);
        s.initial_velocity = [v, 0.0, 0.0];
        s
    };
    // the stream: uniform, and so it stays
    let v = 1000.0;
    let mut lb = Lbm::new(&air([[Face::Free([v, 0.0, 0.0]); 2]; 3], v), &ctx()).unwrap();
    lb.run(2000);
    lb.finish();
    let (u, p) = lb.fields(false);
    let off = u.iter().map(|u| ((u[0] as f64 - v).abs()).max((u[1] as f64).abs()).max((u[2] as f64).abs())).fold(0.0, f64::max);
    let dp = p.iter().map(|p| (*p as f64).abs()).fold(0.0, f64::max);
    eprintln!("a uniform stream through free faces: off by {off:.2e} mm/s, pressure {dp:.2e} Pa");
    // (fp32 holds a lattice velocity to 1e-7 of itself: the stream to 1e-5 of
    // itself over the steps)
    assert!(off < 1e-4 * v && dp < 1e-3, "{off} mm/s, {dp} Pa");
    // the pulse: a Gaussian bump of pressure in the middle, the fluid at rest
    let energy = |lb: &Lbm| {
        let (u, p) = lb.fields(false);
        // J/m^3: p^2 / (2 rho c_s^2) + rho u^2 / 2, SI
        let rc2 = 1.204 * (lb.lattice.c() * 1e-3 / 3f64.sqrt()).powi(2);
        u.iter().zip(&p).map(|(u, p)| 0.5 * (*p as f64).powi(2) / rc2 + 0.5 * 1.204 * u.iter().map(|v| (*v as f64 * 1e-3).powi(2)).sum::<f64>()).sum::<f64>()
    };
    let mut left = vec![];
    for faces in [[[Face::Wall; 2]; 3], [[Face::Free([0.0; 3]); 2]; 3]] {
        let mut lb = Lbm::new(&air(faces, 0.0), &ctx()).unwrap();
        // (wide, 5 cells: the bulk viscosity damps a narrow pulse in a few
        // crossings whatever the faces do)
        lb.init(|x| (1.0 * (-(x.iter().map(|c| (c - n / 2.0).powi(2)).sum::<f64>()) / 50.0).exp(), [0.0; 3]));
        let e0 = energy(&lb);
        // three crossings of the box at the speed of sound (n / c_s steps)
        lb.run((3.0 * n * 3f64.sqrt()) as usize);
        lb.finish();
        left.push(energy(&lb) / e0);
    }
    eprintln!("a pulse's energy left after three crossings: walls {:.4}, free faces {:.4}", left[0], left[1]);
    assert!(left[0] > 0.2 && left[1] < 0.05 * left[0], "{left:?}");
}

/// A flow started far faster than its lattice holds (its speed given as a
/// tenth of its own, so it starts at lattice speed 0.5), into a block,
/// diverges before its first check: started
/// again as it began at 0.6 times the time step, and retimed as its speed
/// asks, it coasts to rest, steady well within its steps. (The quiet stream
/// that showed it, air at 20 m/s down a tunnel at lattice speed 0.05, is
/// stable under the cumulant collision on D3Q27.) The fluid is ten times as
/// viscous as air, so its coast is laminar: as air (Reynolds 2700 on the
/// block) its wake was turbulent, and it came within 1e-4 of rest at
/// 49,680 steps on one GPU and 50,160 on lavapipe, either side of its
/// 50,000, by its rounding alone; laminar, both at 20,160.
#[test]
fn a_flow_that_diverges_starts_again_at_a_shorter_time_step() {
    gpu();
    // a block across the box's middle, which the stream hits
    let fluid = tape(|g, [x, y, z]| {
        let bx = slab(g, x, 8.0, 2.0);
        let by = slab(g, y, 4.0, 2.0);
        let bz = slab(g, z, 4.0, 2.0);
        let b = g.max(bx, by);
        let block = g.max(b, bz);
        g.neg(block)
    });
    let mut s = Setup::new(fluid, [0.0; 3], [16.0, 8.0, 8.0], 1.0, 1.81e-4, 1.204);
    s.faces = [[Face::Periodic; 2]; 3];
    s.speed = Some(1000.0);
    s.lattice_speed = 0.05;
    s.initial_velocity = [10_000.0, 0.0, 0.0];
    s.max_steps = 50_000;
    let r = solve(&s, &ctx()).unwrap().report;
    let l = r.lattice.unwrap();
    eprintln!(
        "started at 10 times its speed: {} retimes, lattice speed now {:.4} ({:.3} for the flow), steady {} at step {}; {:?}",
        r.retimes,
        l.u_lb,
        l.u_lb * 10.0,
        r.converged,
        r.steps,
        r.warnings
    );
    assert!(r.retimes >= 1 && r.warnings.iter().any(|w| w.contains("diverged")) && r.converged, "{:?}", r.warnings);
    // (its steps from the restart: a coast that settles only at the end of
    // its budget passes or fails by the backend's rounding)
    assert!(r.steps <= s.max_steps / 2, "steady only at step {} of {}", r.steps, s.max_steps);
}

/// A uniform stream through a refined box (`Setup::levels`: 3 levels round
/// a small block, every face free): its velocity stays the stream's on every
/// level far from the block, and the flow round the block is finite and
/// steady to its averages. The coupling's units and scaling: a stream that
/// came out of an interface faster or slower than it went in would show.
#[test]
fn a_stream_passes_a_refined_box_unchanged() {
    gpu();
    let fluid = tape(|g, [x, y, z]| {
        let bx = slab(g, x, 32.0, 2.0);
        let by = slab(g, y, 16.0, 2.0);
        let bz = slab(g, z, 16.0, 2.0);
        let b = g.max(bx, by);
        let block = g.max(b, bz);
        g.neg(block)
    });
    let v = 1000.0;
    let mut s = Setup::new(fluid, [0.0; 3], [96.0, 32.0, 32.0], 0.5, 1.81e-5, 1.204);
    s.faces = [[Face::Free([v, 0.0, 0.0]); 2]; 3];
    s.initial_velocity = [v, 0.0, 0.0];
    s.levels = 3;
    let mut lb = Lbm::new(&s, &ctx()).unwrap();
    eprintln!("refined: {:?}, finest {:?} at {} mm, period {}", lb.warnings, lb.dims, lb.lattice.dx, lb.period());
    lb.run(400 * lb.period());
    lb.finish();
    let (u, _) = lb.fields(false);
    let finite = u.iter().filter(|u| u[0].is_finite()).count();
    let worst = u.iter().filter(|u| u[0].is_finite()).map(|u| (u[0] as f64 - v).abs()).fold(0.0, f64::max);
    eprintln!("finest level: {finite} fluid cells, largest departure from the stream {worst:.1} mm/s");
    for (h, o, d, u, _) in lb.coarse_fields(false) {
        // the departure from the stream by distance from the block (in mm)
        let mut band = [0.0f64; 6];
        for (id, u) in u.iter().enumerate() {
            let c = [id % d[0], (id / d[0]) % d[1], id / (d[0] * d[1])];
            let x: Vec<f64> = (0..3).map(|a| o[a] + (c[a] as f64 + 0.5) * h).collect();
            // upstream of the block (its wake is no interface's)
            if !u[0].is_finite() || x[0] > 30.0 {
                continue;
            }
            let r = ((x[0] - 32.0).abs().max((x[1] - 16.0).abs()).max((x[2] - 16.0).abs()) / 8.0) as usize;
            let dv = ((u[0] as f64 - v).powi(2) + (u[1] as f64).powi(2) + (u[2] as f64).powi(2)).sqrt();
            band[r.min(5)] = band[r.min(5)].max(dv);
        }
        eprintln!("level of {h} mm cells: largest departure by distance from the block (8 mm bands): {band:.1?}");
        // upstream, two bands (16 mm, four block sizes) out, a block's
        // disturbance is a few thousandths of the stream (as (a / r)^3)
        assert!(band[2..].iter().all(|d| *d < 0.01 * v), "level of {h} mm: {band:?}");
    }
    assert!(finite > 0 && worst < 2.0 * v && worst.is_finite(), "{worst}");
}

/// A sphere at Reynolds 100 (12 cells across, free faces), on a uniform
/// grid of its cells and on three levels (cells 4 times as large at the box's
/// edge): the same drag. What the levels' coupling carries is the flow the
/// uniform grid has: a coupling that lost momentum, or rescaled the stress
/// wrongly, would show in the drag of the finest level's sphere.
#[test]
fn a_refined_sphere_drags_as_a_uniform_one() {
    gpu();
    let (r, v, re) = (6.0, 1000.0, 100.0);
    let nu = v * 2.0 * r / re; // mm^2/s
    let cd = |levels: usize| {
        let fluid = tape(|g, [x, y, z]| circle3(g, x, y, z, r));
        let mut s = Setup::new(fluid, [-36.0, -36.0, -36.0], [84.0, 36.0, 36.0], 1.0, nu * 1e-6 * 1.204, 1.204);
        s.faces = [[Face::Free([v, 0.0, 0.0]); 2]; 3];
        s.initial_velocity = [v, 0.0, 0.0];
        s.levels = levels;
        s.max_steps = 100_000;
        let sol = solve(&s, &ctx()).unwrap();
        let q = 0.5 * 1.204 * (v * 1e-3).powi(2) * std::f64::consts::PI * (r * 1e-3).powi(2);
        eprintln!(
            "{levels} levels: Cd {:.4}, {:?}, {} steps, {} cells, {:.1} s",
            sol.report.force[0] / q,
            sol.report.regime,
            sol.report.steps,
            sol.report.cells,
            sol.report.seconds
        );
        (sol.report.force[0] / q, sol.report.converged)
    };
    let (uniform, refined) = (cd(1), cd(3));
    assert!(uniform.1 && refined.1, "{uniform:?} {refined:?}");
    assert!((refined.0 / uniform.0 - 1.0).abs() < 0.02, "Cd {:.4} refined against {:.4} uniform", refined.0, uniform.0);
}

/// The fluid's mass across levels, in a box closed by walls (its faces)
/// with a block in a stream that dies away: on one level mass is conserved
/// on the lattice's links (to fp32's sum); across levels the interpolation
/// moves density, not mass, and the ledger puts back what its edge did not
/// pass (`refine::Ledger`). The block alone (3 levels), and with a second
/// 1 mm behind it, a gap of 2 finest cells that takes a level more (4, its
/// finest a mask, not a box). Measured (Radeon 8060S), 3000 finest steps:
/// without the ledger -1.9e-4 after 2000 (3 levels); with it under 1e-7 on
/// three levels and four, 6e-7 on one.
#[test]
fn mass_across_levels_is_conserved() {
    gpu();
    // a block 4 mm a side at x 32, and with `twin` a second 1 mm behind it
    let blocks = |twin: bool| {
        tape(move |g, [x, y, z]| {
            let mut solid = None;
            for cx in if twin { vec![32.0, 37.0] } else { vec![32.0] } {
                let bx = slab(g, x, cx, 2.0);
                let by = slab(g, y, 16.0, 2.0);
                let bz = slab(g, z, 16.0, 2.0);
                let b = g.max(bx, by);
                let b = g.max(b, bz);
                solid = Some(solid.map_or(b, |s| g.min(s, b)));
            }
            g.neg(solid.unwrap())
        })
    };
    for (twin, levels, finer) in [(false, 1, 0), (false, 3, 0), (true, 3, 1)] {
        let mut s = Setup::new(blocks(twin), [0.0; 3], [96.0, 32.0, 32.0], 0.5, 1.81e-5, 1.204);
        s.speed = Some(1000.0);
        s.initial_velocity = [1000.0, 0.0, 0.0];
        s.levels = levels;
        let mut lb = Lbm::new(&s, &ctx()).unwrap();
        assert_eq!(lb.period(), 1 << (levels - 1 + finer), "{levels} levels and {finer} more at the gap: {:?}", lb.warnings);
        let m0 = lb.mass();
        lb.run(3000);
        lb.finish();
        let drift = lb.mass() / m0 - 1.0;
        eprintln!("{} levels: after 3000 finest steps {drift:+.3e} of its mass", levels + finer);
        assert!(drift.abs() < 1e-6, "{} levels: {drift:e} of its mass", levels + finer);
        // started again as it started (as a diverged flow's restart does):
        // what the run before's edges owed is not owed to this one. A start
        // that kept the ledger's sums began 1.0e-5 of its mass heavy (3 levels).
        lb.init(|_| (0.0, [1000.0, 0.0, 0.0]));
        let fresh = lb.mass() / m0 - 1.0;
        lb.run(1000);
        lb.finish();
        let drift = lb.mass() / m0 - 1.0;
        eprintln!("{} levels: started again {fresh:+.3e}, 1000 steps on {drift:+.3e}", levels + finer);
        assert!(fresh.abs() < 1e-7 && drift.abs() < 1e-6, "{} levels started again: {fresh:e}, then {drift:e}", levels + finer);
    }
}

/// A square cylinder 16 cells a side, a face to the stream, at Reynolds
/// 22,000 (tau 1/2 + 1e-4), started as a uniform stream (Trias, Gorobets
/// and Oliva's box halved: 4.75 sides upstream and across, 9.75
/// downstream; 4 cells of periodic span, the flow nearly two-dimensional;
/// free faces). With K17's third-order rates limited only by their
/// cumulants' step-to-step growth it diverged by step 1,360 (on the full
/// box, 51 cells of span, at 2,160): a burst grows slower than a step can
/// see. Limited by their rise past their running mean (`shader::LIMITER`)
/// its forces stay finite through 3,000 steps (9 passages of the stream
/// past it), its Cd over the second half 1.55 (Radeon 8060S; run to 20,000
/// steps, finite, 1.56; the full box's published 2.0 to 2.2).
#[test]
fn a_square_cylinders_wake_at_reynolds_22000_stays_finite() {
    gpu();
    let d = 16.0;
    let fluid = tape(|g, [x, y, _]| {
        let half = g.constant(d / 2.0);
        let ax = g.un(ink_core::graph::UnOp::Abs, x);
        let ay = g.un(ink_core::graph::UnOp::Abs, y);
        let sx = g.sub(ax, half);
        let sy = g.sub(ay, half);
        let m = g.max(sx, sy);
        g.neg(m)
    });
    let (u, rho, span) = (10_000.0, 1.204, 4.0);
    let nu = u * d / 22_000.0;
    let mut s = Setup::new(fluid, [-5.0 * d, -5.0 * d, 0.0], [10.0 * d, 5.0 * d, span], 1.0, nu * 1e-6 * rho, rho);
    s.faces = [[Face::Free([u, 0.0, 0.0]); 2], [Face::Free([u, 0.0, 0.0]); 2], [Face::Periodic; 2]];
    s.initial_velocity = [u, 0.0, 0.0];
    let mut lb = Lbm::new(&s, &ctx()).unwrap();
    let q = 0.5 * rho * (u * 1e-3).powi(2) * d * span * 1e-6;
    let mut cd = vec![];
    for k in 1..=30 {
        lb.reset_means();
        lb.run(100);
        lb.sample();
        let f = lb.force();
        assert!(f.iter().all(|c| c.is_finite()), "the wake diverged by step {}", 100 * k);
        cd.push(f[0] / q);
    }
    let late = cd[15..].iter().sum::<f64>() / 15.0;
    eprintln!("square cylinder at Reynolds 22,000: Cd per 100 steps {cd:.2?}, {late:.3} over the second half");
    assert!(late > 0.8 && late < 3.5, "Cd {late:.3} over the second half");
}

/// A lid-driven cavity at Reynolds 22,000 on 64 cells a side (4 deep,
/// periodic; tau 1/2 + 4.4e-4), from rest, its lid ramped up as any drive
/// is: its fluid never outruns its lid. With K17's third-order rates
/// limited only by their rise past their running mean, the lid fed it
/// energy: 1,473 mm/s at step 6,000 against the lid's 1,000, 7,540 by
/// 18,000, then not finite; limited by size as well at the nodes the lid
/// drives (`shader::LIMITER`), its fastest stays near 610 mm/s (Radeon
/// 8060S; 60,000 steps alike).
#[test]
fn a_cavity_never_outruns_its_lid() {
    gpu();
    let (u, rho, n) = (1000.0, 1.204, 64.0);
    let mut s = filled_box([n, n, 4.0], 1.0, u * n / 22_000.0 * 1e-6 * rho, rho);
    s.faces[1][1] = Face::Moving([u, 0.0, 0.0]);
    s.faces[2] = [Face::Periodic; 2];
    s.speed = Some(u);
    let mut lb = Lbm::new(&s, &ctx()).unwrap();
    for _ in 0..4 {
        lb.run(2000);
        let (v, _) = lb.fields(false);
        let fastest = v.iter().map(|v| v.iter().map(|c| (*c as f64).powi(2)).sum::<f64>().sqrt()).fold(0.0, f64::max);
        eprintln!("cavity at Reynolds 22,000, step {}: fastest {fastest:.0} mm/s", lb.steps);
        assert!(fastest.is_finite() && v.iter().flatten().all(|c| c.is_finite()), "not finite by step {}", lb.steps);
        assert!(fastest < u, "{fastest:.0} mm/s at step {}, its lid {u}", lb.steps);
    }
}
