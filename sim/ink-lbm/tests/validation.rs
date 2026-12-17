//! The engine against flows with known answers.
// test: gpu
// test: slow

mod common;
use common::*;
use ink_core::V3;
use ink_core::graph::{BinOp, UnOp};
use ink_lbm::{Drive, Face, Lbm, Port, Setup, solve};
use std::f64::consts::PI;

/// Kinetic energy (per unit density) of the lattice's velocity field.
fn energy(lb: &Lbm) -> f64 {
    in_fluid(&lb.fields(false).0, lb.fluid_cells).iter().map(|(_, v)| v.iter().map(|c| (*c as f64).powi(2)).sum::<f64>()).sum()
}

#[test]
fn taylor_green_vortex_decays_at_the_viscosity() {
    // u = U sin(kx) cos(ky), v = -U cos(kx) sin(ky) decays as exp(-2 nu k^2
    // t), its energy exp(-4 nu k^2 t). Measured between two later times, past
    // the start's adjustment (equilibrium populations, no non-equilibrium
    // part): the decay rate is the viscosity the lattice has. 64 cells per
    // wavelength, tau 0.8.
    gpu();
    let (l, nu, u0) = (64.0, 100.0, 50.0); // mm, mm^2/s, mm/s
    let mut s = periodic_box([l, l, 1.0], 1.0, nu * 1e-3, 1000.0);
    s.speed = Some(u0);
    let mut lb = Lbm::new(&s, &ctx()).unwrap();
    let k = 2.0 * PI / l;
    let rho = 1000.0;
    lb.init(|p: V3| {
        let (x, y) = (k * p[0], k * p[1]);
        let pr = -rho * (u0 * 1e-3).powi(2) / 4.0 * ((2.0 * x).cos() + (2.0 * y).cos());
        (pr, [u0 * x.sin() * y.cos(), -u0 * x.cos() * y.sin(), 0.0])
    });
    let (t1, t2) = (200, 1200);
    lb.run(t1);
    let e1 = energy(&lb);
    lb.run(t2 - t1);
    let e2 = energy(&lb);
    let dt = lb.lattice.dt;
    let rate = (e1 / e2).ln() / ((t2 - t1) as f64 * dt);
    let expect = 4.0 * nu * k * k;
    let err = rate / expect - 1.0;
    eprintln!("tau {:.3}: energy decay rate {rate:.5}/s against 4 nu k^2 = {expect:.5}/s ({err:+.5})", lb.lattice.tau);
    // -0.04% (RTX 3090); a lattice viscosity off by a tenth of a percent fails
    assert!((lb.lattice.tau - 0.8).abs() < 1e-9);
    assert!(err.abs() < 1e-3, "decay rate {err:+.5} off");
}

/// Developed flow driven by a body force through a round pipe of radius 2
/// mm along `axis` (in the xy plane), periodic along it; its axis offset
/// from the grid. Returns the flow against Hagen-Poiseuille's
/// pi g R^4 / (8 nu), relative.
fn pipe_error(cells_per_radius: f64, diagonal: bool) -> f64 {
    let (r, nu, g) = (2.0, 1.0, 1.0); // mm, mm^2/s, mm/s^2
    let h = r / cells_per_radius;
    let (y0, z0) = (0.23, 0.11);
    let wall = r + 2.0 * h;
    let (s, len, axis) = if diagonal {
        // Pipes along x = y, repeating every l in x and y (so every l / sqrt 2
        // across): the field is the distance to the nearest one.
        let l = 8.0;
        let p = l / 2f64.sqrt();
        let fluid = tape(|g, [x, y, z]| {
            let d = g.sub(x, y);
            let k = g.constant(0.5f64.sqrt());
            let u = g.mul(d, k);
            let off = g.constant(-y0);
            let u = g.add(u, off);
            let pc = g.constant(p);
            let t = g.bin(BinOp::Div, u, pc);
            let half = g.constant(0.5);
            let t = g.add(t, half);
            let fl = g.un(UnOp::Floor, t);
            let shift = g.mul(fl, pc);
            let w = g.sub(u, shift);
            let zc = g.constant(z0);
            let zz = g.sub(z, zc);
            circle(g, w, zz, r)
        });
        let mut s = Setup::new(fluid, [0.0, 0.0, -wall], [l, l, wall], h, nu * 1e-3, 1000.0);
        s.faces[0] = [Face::Periodic; 2];
        s.faces[1] = [Face::Periodic; 2];
        // the pipe's length in the box
        (s, l * 2f64.sqrt(), [0.5f64.sqrt(), 0.5f64.sqrt(), 0.0])
    } else {
        let fluid = tape(|g, [_, y, z]| {
            let yc = g.constant(y0);
            let zc = g.constant(z0);
            let yy = g.sub(y, yc);
            let zz = g.sub(z, zc);
            circle(g, yy, zz, r)
        });
        let l = 4.0 * h;
        let mut s = Setup::new(fluid, [0.0, -wall, -wall], [l, wall, wall], h, nu * 1e-3, 1000.0);
        s.faces[0] = [Face::Periodic; 2];
        (s, l, [1.0, 0.0, 0.0])
    };
    let mut s = s;
    s.accel = axis.map(|a| a * g);
    s.speed = Some(g * r * r / (4.0 * nu));
    s.tol = 1e-6;
    let sol = solve(&s, &ctx()).unwrap();
    let rep = &sol.report;
    assert!(rep.converged, "not steady in {} steps (change {:e})", rep.steps, rep.change);
    let flux: f64 = in_fluid(&sol.mean_velocity, fluid_cells(&sol)).iter().map(|(_, v)| (0..3).map(|a| v[a] as f64 * axis[a]).sum::<f64>()).sum::<f64>() * h.powi(3) / len;
    let hp = PI * g * r.powi(4) / (8.0 * nu);
    let err = flux / hp - 1.0;
    eprintln!(
        "pipe{} at {cells_per_radius} cells per radius: flow {flux:.5} against Hagen-Poiseuille's {hp:.5} ({err:+.5}); tau {:.3}, {} steps, {:.0} MLUPS on {}",
        if diagonal { " at 45 degrees" } else { "" },
        rep.lattice.unwrap().tau,
        rep.steps,
        rep.mlups,
        rep.adapter
    );
    err
}

#[test]
fn pipe_flow_converges_at_second_order() {
    // The wall at the field's zero, between nodes (interpolated bounce-back):
    // the flow converges at second order in the cell size. Measured (Radeon
    // 8060S, the cumulant on D3Q27): -1.78% at 4 cells per radius (tau 0.8),
    // +0.45% at 8 (tau 1), the error changing sign between them, so the
    // ratio of the two reads 3.97 (the D3Q19 collision before: -1.95%,
    // +0.03%; ink-flow's was 2% and 0.4%). The wall's error grows as tau
    // nears 1/2 (water at Reynolds 150: -6.9% at 4, -1.3% at 8).
    gpu();
    let coarse = pipe_error(4.0, false);
    let fine = pipe_error(8.0, false);
    assert!(fine.abs() < 5e-3, "flow {fine:+.4} off Hagen-Poiseuille at 8 cells per radius");
    assert!(coarse.abs() > 3.5 * fine.abs(), "order below 2: {coarse:+.4} at h, {fine:+.4} at h / 2");
}

/// Water driven by a body force through a square duct 4 mm across along
/// x, periodic along it, its walls half way between nodes (0.5 mm cells, 8
/// across), at Reynolds number `re` (mean speed and the side): the flow
/// against the series solution, relative, and the largest speed across the
/// duct over the largest along it.
fn water_duct(re: f64) -> (f64, f64) {
    let (a, nu, h) = (2.0, 1.0, 0.5); // half side mm, mm^2/s, mm
    let fluid = tape(|g, [_, y, z]| {
        let y = g.un(UnOp::Abs, y);
        let z = g.un(UnOp::Abs, z);
        let m = g.max(y, z);
        let a = g.constant(a);
        g.sub(m, a)
    });
    // flow per unit acceleration: (4 a^4 / 3 nu)(1 - 192 / pi^5 sum tanh(n pi / 2) / n^5), n odd
    let series: f64 = (0..50).map(|k| (2 * k + 1) as f64).map(|n| (n * PI / 2.0).tanh() / n.powi(5)).sum();
    let per_g = 4.0 * a.powi(4) / (3.0 * nu) * (1.0 - 192.0 / PI.powi(5) * series);
    let um = re * nu / (2.0 * a);
    let g = um * 4.0 * a * a / per_g;
    let (len, wall) = (4.0 * h, a + 2.0 * h);
    let mut s = Setup::new(fluid, [0.0, -wall, -wall], [len, wall, wall], h, nu * 1e-3, 1000.0);
    s.faces[0] = [Face::Periodic; 2];
    s.accel = [g, 0.0, 0.0];
    s.speed = Some(2.1 * um);
    s.tol = 1e-6;
    let sol = solve(&s, &ctx()).unwrap();
    let r = &sol.report;
    assert!(r.converged, "not steady in {} steps (change {:e})", r.steps, r.change);
    let u = in_fluid(&sol.mean_velocity, fluid_cells(&sol));
    let v = u.iter().map(|(_, v)| v);
    let flux = v.clone().map(|v| v[0] as f64).sum::<f64>() * h.powi(3) / len;
    let across = v.clone().map(|v| (v[1] as f64).hypot(v[2] as f64)).fold(0.0, f64::max);
    let along = v.map(|v| v[0] as f64).fold(0.0, f64::max);
    let err = flux / (per_g * g) - 1.0;
    eprintln!(
        "water duct at Reynolds {re}: flow {err:+.5} off the series solution, speed across {:.2e} of along; tau {:.4}, {} steps",
        across / along,
        r.lattice.unwrap().tau,
        r.steps
    );
    (err, across / along)
}

#[test]
fn water_at_low_viscosity_flows_straight() {
    // D3Q19's second-order equilibrium carries -rho u_x^2 / 6 in its fourth
    // moment m_yyzz, which the Maxwellian has not; a two-relaxation-time
    // collision's slowly relaxing third moments (tau- ~ 50 to 100 here) made
    // its gradient a stress: this duct ran a secondary flow 2.4% of its
    // speed and carried 12% (Reynolds 150, tau 0.504) and 26% (300, tau
    // 0.502) too little, more as the Reynolds number rose though the flow
    // is the same parabola-like profile at any Reynolds number; a round
    // pipe diverged at 300. With the equilibrium matched to the Maxwellian
    // in every moment the lattice holds, both read -1.0%, the duct's
    // resolution, and what moves across is 1e-4 of the flow (RTX 3090).
    // Under the cumulant collision with K17's rates: -1.3% / -1.6%, 5e-5 /
    // 8e-5 across (Radeon 8060S); with the cumulant's limiter at every
    // node, -8.8%: its rates near 1 at the walls cost a bounce-back wall its
    // place near tau 1/2.
    gpu();
    for re in [150.0, 300.0] {
        let (err, across) = water_duct(re);
        assert!(err.abs() < 0.02, "Reynolds {re}: flow {err:+.4} off");
        assert!(across < 1e-3, "Reynolds {re}: a secondary flow {across:.2e} of the main");
    }
}

/// Laminar flow through a round pipe of radius 8 cells off the grid (by 0.3
/// cell), its viscosity near the lattice's least (tau 0.501), at pipe
/// Reynolds number 1000 (mean speed and diameter): within 2% of
/// Hagen-Poiseuille, the bar water at low viscosity is held to: -1.56%
/// (Radeon 8060S; -1.83% with the cumulant's limiter at every node). What holds:
/// past it the walls lose flow (-14.7% at
/// Reynolds 2150 at tau 0.500277), with the cell Reynolds number, not tau.
/// Started from the exact profile, run two diffusion times (its deviation
/// decays by e^-5).
#[test]
fn an_off_grid_pipe_holds_its_flow_to_reynolds_1000() {
    gpu();
    let (r, off, tau, re) = (8.0, 0.3, 0.501, 1000.0);
    let nu = 1.0; // mm^2/s, cells of 1 mm
    let dt = (tau - 0.5) / (3.0 * nu);
    let umax = re * 2.0 * nu / (2.0 * r); // mean speed umax / 2 over diameter 2 r
    let g = 4.0 * nu * umax / (r * r);
    let fluid = tape(|g, [_, y, z]| {
        let c = g.constant(off);
        let yy = g.sub(y, c);
        let zz = g.sub(z, c);
        circle(g, yy, zz, r)
    });
    let w = r + 2.0;
    let mut s = Setup::new(fluid, [0.0, -w, -w], [4.0, w, w], 1.0, nu * 1e-3, 1000.0);
    s.faces[0] = [Face::Periodic; 2];
    s.accel = [g, 0.0, 0.0];
    // the speed scale that sets the time step for tau
    s.speed = Some(s.lattice_speed / dt);
    let mut lb = Lbm::new(&s, &ctx()).unwrap();
    assert!((lb.lattice.tau - tau).abs() < 1e-9, "tau {}", lb.lattice.tau);
    let exact = |p: V3| (umax * (1.0 - ((p[1] - off).powi(2) + (p[2] - off).powi(2)) / (r * r))).max(0.0);
    lb.init(|p| (0.0, [exact(p), 0.0, 0.0]));
    lb.run((2.0 * r * r / nu / dt) as usize);
    let (u, _) = lb.fields(false);
    let (mut got, mut want) = (0.0, 0.0);
    for (id, v) in in_fluid(&u, lb.fluid_cells) {
        got += v[0] as f64;
        want += exact(lb.node(id));
    }
    let err = got / want - 1.0;
    eprintln!("pipe r 8 off the grid, tau {tau}, Reynolds {re} (u_max {:.4} cells per step): flow {:+.5}% off Hagen-Poiseuille's", umax * dt, 100.0 * err);
    assert!(err.abs() < 0.02, "flow {err:+.4} off at Reynolds {re}");
}

/// A round pipe 16 cells across and 6 diameters long at Reynolds 100, fed
/// through `inlet` at its start (a pressure outlet at its end), solved
/// steady. Its sections' mean pressures over each diameter from its third
/// node (two cells past the inlet's first) over Hagen-Poiseuille's gradient
/// for the flow it measured; the drop over those five diameters likewise,
/// less one; how far the inlet's first node's pressure stands over the line
/// from the third, in cells of that gradient; and the speed at its node
/// nearest the axis there.
fn fed_pipe(inlet: Drive) -> (Vec<f64>, f64, f64, f64) {
    let (r, len, mu) = (8.0, 96.0, 1e-3); // mm, mm, Pa s (nu 1 mm^2/s)
    let fluid = tape(|g, [_, y, z]| circle(g, y, z, r));
    let w = r + 2.0;
    let mut s = Setup::new(fluid, [0.0, -w, -w], [len, w, w], 1.0, mu, 1000.0);
    let end = |below: bool| {
        tape(|g, [x, _, _]| {
            let c = g.constant(if below { 1.0 } else { len - 2.0 });
            if below { g.sub(x, c) } else { g.sub(c, x) }
        })
    };
    s.ports.push(Port { name: "in".into(), region: end(true), drive: inlet });
    s.ports.push(Port { name: "out".into(), region: end(false), drive: Drive::Pressure(0.0) });
    s.tol = 1e-6;
    let sol = solve(&s, &ctx()).unwrap_or_else(|e| panic!("{e}"));
    assert!(sol.report.converged, "not steady in {} steps", sol.report.steps);
    let g = 8.0 * mu * sol.report.ports[0].flow / (PI * r.powi(4)); // Pa per mm
    // each section's mean pressure, at the nodes x = i + 1/2
    let [nx, ny, nz] = sol.dims;
    let section: Vec<f64> = (0..nx)
        .map(|i| {
            let p: Vec<f64> = (0..ny * nz).map(|k| i + nx * k).filter(|&id| sol.port_of[id] == 0).map(|id| sol.mean_pressure[id] as f64).filter(|p| p.is_finite()).collect();
            p.iter().sum::<f64>() / p.len().max(1) as f64
        })
        .collect();
    // the inlet's first node is at x = 1.5 (i = 1); from x = 3.5 on
    let each: Vec<f64> = (0..5).map(|k| (section[3 + 16 * k] - section[3 + 16 * (k + 1)]) / (16.0 * g)).collect();
    let drop = (section[3] - section[83]) / (80.0 * g) - 1.0;
    let first = (section[1] - section[3]) / g - 2.0;
    (each, drop, first, sol.mean_velocity[1 + nx * (ny / 2 + ny * (nz / 2))][0] as f64)
}

/// A pipe fed its own Hagen-Poiseuille profile (`Drive::Profile`) carries
/// the developed flow from its inlet: its speed by the axis at the inlet's
/// first node is the profile's there to 0.5%, and its pressure drop over
/// five diameters from two cells past that node Hagen-Poiseuille's to 1%
/// for the flow it measured, every diameter but the first to 1% and the
/// first to 2%; its first node's pressure stands under two cells of that
/// gradient over the line (the closure's offset, dying away over a few
/// cells, the velocity unchanged: no entrance).
/// Fed the same mean speed uniform, its first diameter's gradient is an
/// entrance's, half as much again as the developed one and more.
/// Measured (RTX 3080, tau 0.509): per diameter 1.0145, then 1.0061-1.0067
/// (the lattice's own at 8 cells per radius), over the five +0.81%, the
/// first node 1.19 cells over, its speed -0.26%; uniform, 1.87 in the first
/// diameter. The offset falls as tau leaves 1/2 (the first diameter from
/// the second node: 1.029 at Reynolds 100, 1.019 at 10, 1.008 at 2.4).
/// The ports' own pressure drop reads +4.5% of Hagen-Poiseuille's over
/// their 93 mm: the inlet's offset, and the outlet's last three nodes,
/// which lose three cells' worth whatever feeds the pipe.
#[test]
fn a_pipe_fed_its_profile_holds_poiseuilles_gradient_from_the_inlet() {
    gpu();
    let (r, umax) = (8.0, 12.5); // Reynolds 100 on the mean speed, 6.25 mm/s
    let parabola = tape(|g, [_, y, z]| {
        let y2 = g.un(UnOp::Square, y);
        let z2 = g.un(UnOp::Square, z);
        let s = g.add(y2, z2);
        let k = g.constant(-umax / (r * r));
        let s = g.mul(s, k);
        let u = g.constant(umax);
        g.add(u, s)
    });
    let (each, drop, first, axis) = fed_pipe(Drive::Profile(std::sync::Arc::new(parabola)));
    // (its node by the axis at y = z = 0.5)
    let axis = axis / (umax * (1.0 - 0.5 / (r * r))) - 1.0;
    let (uniform, ..) = fed_pipe(Drive::Speed(umax / 2.0));
    eprintln!(
        "pipe fed its parabola at Reynolds 100: gradient per diameter {each:.4?} of Hagen-Poiseuille's, over five {drop:+.4}; its first node {first:.3} cells over, by the axis {axis:+.4} of the profile; fed uniform: {uniform:.4?}"
    );
    assert!(
        drop.abs() < 0.01 && (each[0] - 1.0).abs() < 0.02 && each[1..].iter().all(|e| (e - 1.0).abs() < 0.01),
        "the profiled pipe's gradient {each:.4?} ({drop:+.4}) off Hagen-Poiseuille's"
    );
    assert!(axis.abs() < 0.005, "by the axis at the inlet {axis:+.4} off the profile");
    assert!(first.abs() < 2.0, "the inlet's first node {first:.3} cells of the gradient off the line");
    assert!(uniform[0] > 1.5, "the uniform inlet's first diameter {:.4} shows no entrance", uniform[0]);
}

#[test]
fn pipe_across_the_grid() {
    // A pipe at 45 degrees to the grid: its walls cut the links at every
    // fraction. Measured: +0.38% at 8 cells per radius.
    gpu();
    let err = pipe_error(8.0, true);
    assert!(err.abs() < 5e-3, "flow {err:+.4} off Hagen-Poiseuille at 45 degrees");
}

/// Drag coefficient of a sphere of `n` cells per diameter at Reynolds
/// number `re`, against the standard drag curve, relative: in a box 20 D
/// long (5 D upstream), 8 D square, free-slip sides (nTop's whitepaper's);
/// a uniform velocity inlet a cell deep and a pressure outlet 2 D deep; the
/// ports' sponges take out the sound that would ring between them.
fn sphere_drag(re: f64, n: f64) -> f64 {
    let (d, u, rho) = (10.0, 100.0, 1000.0); // mm, mm/s, kg/m^3
    let nu = u * d / re; // mm^2/s
    let h = d / n;
    let fluid = tape(|g, [x, y, z]| {
        let x2 = g.un(UnOp::Square, x);
        let y2 = g.un(UnOp::Square, y);
        let z2 = g.un(UnOp::Square, z);
        let s = g.add(x2, y2);
        let s = g.add(s, z2);
        let l = g.un(UnOp::Sqrt, s);
        let r = g.constant(d / 2.0);
        g.sub(r, l)
    });
    let (lo, hi) = ([-5.0 * d, -4.0 * d, -4.0 * d], [15.0 * d, 4.0 * d, 4.0 * d]);
    let mut s = Setup::new(fluid, lo, hi, h, nu * 1e-6 * rho, rho);
    s.faces[1] = [Face::Slip; 2];
    s.faces[2] = [Face::Slip; 2];
    let first = lo[0] + h;
    let last = hi[0] - 2.0 * d;
    s.ports.push(Port {
        name: "in".into(),
        region: tape(|g, [x, ..]| {
            let c = g.constant(first);
            g.sub(x, c)
        }),
        drive: Drive::Velocity([u, 0.0, 0.0]),
    });
    s.ports.push(Port {
        name: "out".into(),
        region: tape(|g, [x, ..]| {
            let c = g.constant(last);
            g.sub(c, x)
        }),
        drive: Drive::Pressure(0.0),
    });
    s.initial_velocity = [u, 0.0, 0.0];
    let sol = solve(&s, &ctx()).unwrap();
    let r = &sol.report;
    assert!(r.converged, "not steady in {} steps (change {:e})", r.steps, r.change);
    let area = PI * (d * 1e-3 / 2.0).powi(2);
    let cd = r.force[0] / (0.5 * rho * (u * 1e-3).powi(2) * area);
    // Clift, Grace and Weber (1978), Table 5.2: the standard drag curve.
    let w = re.log10();
    let cgw = if re <= 20.0 { 24.0 / re * (1.0 + 0.1315 * re.powf(0.82 - 0.05 * w)) } else { 24.0 / re * (1.0 + 10f64.powf(-0.881 + 0.82 * w - 0.05 * w * w)) };
    let sn = 24.0 / re * (1.0 + 0.15 * re.powf(0.687));
    eprintln!(
        "sphere Re {re}, {n} cells per diameter: Cd {cd:.4} against Clift-Grace-Weber {cgw:.4} ({:+.4}), Schiller-Naumann {sn:.4} ({:+.4}); side force {:.2e} N; tau {:.4}, u_lb {:.3}, {} cells, {} steps in {:.1} s ({:.0} MLUPS) + setup {:.1} s on {}",
        cd / cgw - 1.0,
        cd / sn - 1.0,
        r.force[1].hypot(r.force[2]),
        r.lattice.unwrap().tau,
        r.lattice.unwrap().u_lb,
        r.cells,
        r.steps,
        r.seconds,
        r.mlups,
        r.setup_seconds,
        r.adapter
    );
    cd / cgw - 1.0
}

#[test]
fn sphere_drag_at_re_20() {
    // (Re 100 below: each its own test, so the two run at once.)
    gpu();
    let e20 = sphere_drag(20.0, 10.0);
    assert!(e20.abs() < 0.06, "Cd at Re 20 {e20:+.4} off");
}

#[test]
fn sphere_drag_at_re_100() {
    // Steady to the default 1e-4 (the ports' sponges take out the sound
    // that rang between them: at 1e-4 it never settled). Measured (RTX
    // 3090), against Clift-Grace-Weber: Re 100 +5.2% at 10 cells per
    // diameter, +0.6% at 20; Re 20 +5.2% at 10, of which about 2.6% is the
    // box (10 D upstream and 16 D square read 2.2% lower). These were +1.1%
    // and +2.8% at 10 cells with a two-relaxation-time collision, whose
    // magic third-moment rate put a bounce-back wall exactly half way at
    // any viscosity; that rate is what diverged near tau 1/2, and with the
    // third moments relaxed at once the wall's error grows as tau nears 1/2. The bounds were 3% and 1.5%: loosened
    // to what that error allows at this resolution.
    //
    // The sigma model gives the steady wake an eddy viscosity (it is three-
    // dimensional), which adds drag that falls as the cell size squared
    // (without the model / with it, against Clift-Grace-Weber): Re 100
    // +5.21% / +6.43% at 10 cells per diameter, +1.69% / +2.17% at 15,
    // +0.59% / +0.85% at 20; Re 20 +5.21% / +5.46%, +3.31% / +3.41%, +3.08% /
    // +3.13%. So Re 100 is held at 15 cells,
    // where the bound measures the lattice rather than the coarse grid (30 s).
    gpu();
    let e100 = sphere_drag(100.0, 15.0);
    assert!(e100.abs() < 0.03, "Cd at Re 100 {e100:+.4} off");
}

/// Ghia, Ghia and Shin (1982), Table I: u / U on the vertical line through
/// the cavity's centre at height y / L, for Re 100 and 1000 (the stations
/// between the walls).
const GHIA: [(f64, f64, f64); 15] = [
    (0.9766, 0.84123, 0.65928),
    (0.9688, 0.78871, 0.57492),
    (0.9609, 0.73722, 0.51117),
    (0.9531, 0.68717, 0.46604),
    (0.8516, 0.23151, 0.33304),
    (0.7344, 0.00332, 0.18719),
    (0.6172, -0.13641, 0.05702),
    (0.5000, -0.20581, -0.06080),
    (0.4531, -0.21090, -0.10648),
    (0.2813, -0.15662, -0.27805),
    (0.1719, -0.10150, -0.38289),
    (0.1016, -0.06434, -0.29730),
    (0.0703, -0.04775, -0.22220),
    (0.0625, -0.04192, -0.20196),
    (0.0547, -0.03717, -0.18109),
];

/// The lid-driven square cavity at Reynolds number `re` (100 or 1000) on
/// `n` cells a side (one cell deep, periodic across): the largest difference
/// from Ghia's u on the vertical centreline, over the lid's speed.
fn cavity_error(re: f64, n: usize) -> f64 {
    let (l, u, rho) = (100.0, 100.0, 1000.0); // mm, mm/s, kg/m^3
    let h = l / n as f64;
    let mut s = filled_box([l, l, h], h, u * l / re * 1e-6 * rho, rho);
    s.faces[1][1] = Face::Moving([u, 0.0, 0.0]);
    s.faces[2] = [Face::Periodic; 2];
    let sol = solve(&s, &ctx()).unwrap();
    let r = &sol.report;
    // a closed box with a moving wall is held at its mass at each check
    // (`Lbm::hold_mass`; its lid brought +3.8e-4 at Re 100 on 64 cells
    // before): measured 9.9e-6 and 7.2e-6, the drift since the last check;
    // the answer reports it (mass_change)
    assert!(r.mass_change.abs() < 5e-5, "a closed cavity's mass changed by {:e}", r.mass_change);
    assert!(r.converged, "not steady in {} steps (change {:e})", r.steps, r.change);
    // u / U on x = L / 2 (between the two middle columns): the walls, half a
    // cell beyond the first and last rows, and the rows between
    let mut profile = vec![(0.0, 0.0)];
    for j in 0..n {
        let v = &sol.mean_velocity;
        profile.push(((j as f64 + 0.5) / n as f64, 0.5 * (v[n / 2 - 1 + n * j][0] + v[n / 2 + n * j][0]) as f64 / u));
    }
    profile.push((1.0, 1.0));
    let at = |y: f64| {
        let k = profile.iter().position(|p| p.0 >= y).unwrap().max(1);
        let ((y0, v0), (y1, v1)) = (profile[k - 1], profile[k]);
        v0 + (v1 - v0) * (y - y0) / (y1 - y0)
    };
    let worst = GHIA.iter().map(|g| (at(g.0) - if re < 500.0 { g.1 } else { g.2 }).abs()).fold(0.0, f64::max);
    eprintln!(
        "cavity Re {re} on {n}^2: largest difference from Ghia's centreline u {worst:.4} U; tau {:.4}, {} steps in {:.1} s on {}",
        r.lattice.unwrap().tau,
        r.steps,
        r.seconds,
        r.adapter
    );
    worst
}

#[test]
fn lid_driven_cavity_against_ghia() {
    gpu();
    let e100 = cavity_error(100.0, 64);
    let e1000 = cavity_error(1000.0, 128);
    assert!(e100 < 0.02, "Re 100: {e100:.4} U from Ghia");
    assert!(e1000 < 0.03, "Re 1000: {e1000:.4} U from Ghia");
}
