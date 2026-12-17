//! Turbulence: the subgrid model (the sigma model) where the
//! lattice resolves none of the dissipation.
// test: gpu

mod common;
use common::*;
use ink_core::V3;
use ink_lbm::{Face, Lbm, Setup};
use std::f64::consts::PI;

/// The Taylor-Green vortex u = V0 sin(x/L) cos(y/L) cos(z/L), v = -V0
/// cos(x/L) sin(y/L) cos(z/L), w = 0 in a periodic box 2 pi L on `n`^3
/// cells at Reynolds number `re` = V0 L / nu: its kinetic energy per unit
/// mass over V0^2 (0.125 at the start) every 0.125 L / V0 to 19.875, and
/// -dE/dt at t = 0.25 k (k = 1..79) by central differences.
fn taylor_green(n: usize, re: f64) -> (Vec<f64>, Vec<f64>) {
    let (v0, rho) = (100.0, 1000.0); // mm/s, kg/m^3; cells of 1 mm
    let l = n as f64 / (2.0 * PI);
    let nu = v0 * l / re; // mm^2/s
    let fluid = tape(|g, _| g.constant(-1.0));
    let mut s = Setup::new(fluid, [0.0; 3], [n as f64; 3], 1.0, nu * 1e-6 * rho, rho);
    s.faces = [[Face::Periodic; 2]; 3];
    s.speed = Some(v0);
    let mut lb = Lbm::new(&s, &ctx()).unwrap_or_else(|e| panic!("{e}"));
    lb.init(|p: V3| {
        let [x, y, z] = p.map(|c| c / l);
        let pr = rho * (v0 * 1e-3).powi(2) / 16.0 * ((2.0 * x).cos() + (2.0 * y).cos()) * ((2.0 * z).cos() + 2.0);
        (pr, [v0 * x.sin() * y.cos() * z.cos(), -v0 * x.cos() * y.sin() * z.cos(), 0.0])
    });
    // steps per L / V0
    let per = l / v0 / lb.lattice.dt;
    let cells = (n * n * n) as f64;
    let mut e = vec![];
    for k in 0..=159 {
        let at = (0.125 * k as f64 * per).round() as usize;
        lb.run(at - lb.steps);
        let (u, _) = lb.fields(false);
        let sum: f64 = in_fluid(&u, lb.fluid_cells).iter().map(|(_, v)| v.iter().map(|c| (*c as f64 / v0).powi(2)).sum::<f64>()).sum();
        e.push(0.5 * sum / cells);
    }
    let eps: Vec<f64> = (1..80).map(|k| -(e[2 * k + 1] - e[2 * k - 1]) / 0.25).collect();
    eprintln!("Taylor-Green Re {re} on {n}^3: tau {:.7}, u_lb {:.3}, {} steps; adapter {}", lb.lattice.tau, lb.lattice.u_lb, lb.steps, lb.adapter());
    (e, eps)
}

/// With no viscosity (Reynolds 5e5, tau 1/2 + 3e-6) the 64^3 lattice holds
/// none of the turbulence's dissipation: the subgrid model is all of it.
/// The flow stays finite, its energy never passes the start's, and it
/// dissipates at about the rate the turbulence at Reynolds 1600 does (peak
/// within a factor 2 of the spectral DNS's 0.012855: the inviscid vortex's
/// peaks higher and later). (The bar was first that the energy never grows
/// by 1e-4 of it between samples: the weakly compressible start trades 0.8%
/// of it with sound in the first 0.25 L / V0 and takes up to 0.5% back, in
/// every collision, with or without the model or the initial pressure, at
/// Reynolds 1600 too.) Without the model the lattice refused this flow
/// (tau under 0.5005).
#[test]
fn taylor_green_vortex_without_viscosity_stays_physical() {
    gpu();
    let (e, eps) = taylor_green(64, 5e5);
    let (k, peak) = eps.iter().enumerate().fold((0, f64::NEG_INFINITY), |a, (k, v)| if *v > a.1 { (k, *v) } else { a });
    let most = e.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    eprintln!("  inviscid 64^3: energy {:.5} at t 19.875, at most {most:.6} (0.125 at the start); peak -dE/dt {peak:.6} at t {:.2}", e[159], 0.25 * (k + 1) as f64);
    assert!(e.iter().all(|v| v.is_finite()), "the energy is not finite");
    assert!(most <= e[0], "the energy grew past the start's: {most:.6}");
    assert!(peak > 0.5 * 0.012855 && peak < 2.0 * 0.012855, "peak dissipation {peak:.6}");
}

/// A flow that never settles to a steady state is averaged to its stated
/// spread: a cylinder (10 cells across, a cell off the channel's
/// middle so it sheds soon) at Reynolds 100 in a 2D channel, sides free
/// slip, sheds vortices. The solve finds it unsteady and runs until the
/// means are known to 1% of their scales at 95%: the drag's mean with its
/// half-width, the lift's mean nought within its spread and its rms the
/// shedding's; the speed's rms field is the wake's.
#[test]
fn a_shedding_flow_is_averaged_to_its_spread() {
    use ink_lbm::{Drive, Port, Regime, solve};
    gpu();
    let (d, u, rho, re) = (10.0, 100.0, 1000.0, 100.0); // mm, mm/s, kg/m^3
    let fluid = tape(|g, [x, y, _]| {
        let yc = g.constant(1.0);
        let yy = g.sub(y, yc);
        let c = circle(g, x, yy, d / 2.0);
        g.neg(c)
    });
    let (lo, hi) = ([-5.0 * d, -4.0 * d, 0.0], [20.0 * d, 4.0 * d, 1.0]);
    let mut s = Setup::new(fluid, lo, hi, 1.0, u * d / re * 1e-6 * rho, rho);
    s.faces[1] = [Face::Slip; 2];
    s.faces[2] = [Face::Periodic; 2];
    let (first, last) = (lo[0] + 1.0, hi[0] - 2.0);
    let inlet = tape(|g, [x, ..]| {
        let c = g.constant(first);
        g.sub(x, c)
    });
    let outlet = tape(|g, [x, ..]| {
        let c = g.constant(last);
        g.sub(c, x)
    });
    s.ports.push(Port { name: "in".into(), region: inlet, drive: Drive::Velocity([u, 0.0, 0.0]) });
    s.ports.push(Port { name: "out".into(), region: outlet, drive: Drive::Pressure(0.0) });
    s.initial_velocity = [u, 0.0, 0.0];
    // (settles at 504,600 steps on an RTX 3090, 20 s: its window spans 50
    // autocorrelation times; a quarter cell off, its shedding is slower to
    // start)
    s.max_steps = 1_000_000;
    let sol = solve(&s, &ctx()).unwrap_or_else(|e| panic!("{e}"));
    let r = &sol.report;
    let q = 0.5 * rho * (u * 1e-3).powi(2) * d * 1e-3 * 1e-3; // N per unit force coefficient (1 mm deep)
    let fs = r.force_spread.expect("averaged");
    eprintln!(
        "cylinder Re 100: {:?} in {} steps (interval {}); Cd {:.4} +- {:.4} (rms {:.4}), Cl {:+.4} +- {:.4} (rms {:.4}); {:.1} s",
        r.regime,
        r.steps,
        r.interval,
        r.force[0] / q,
        fs[0].half_width / q,
        fs[0].rms / q,
        r.force[1] / q,
        fs[1].half_width / q,
        fs[1].rms / q,
        r.seconds
    );
    assert!(matches!(r.regime, Regime::Unsteady { stationary: true, settled: true, .. }), "{:?}", r.regime);
    assert!(r.converged);
    // the lift's mean nought within its spread, and the shedding swinging
    // it by a good part of the drag
    assert!(r.force[1].abs() <= 2.0 * fs[1].half_width, "lift mean {} against its half-width {}", r.force[1], fs[1].half_width);
    assert!(fs[1].rms > 0.1 * r.force[0].abs(), "lift rms {}", fs[1].rms);
    let rms = sol.rms_speed.as_ref().expect("an rms field");
    let wake = in_fluid(rms, fluid_cells(&sol)).iter().map(|(_, v)| *v).fold(0.0, f32::max);
    assert!(wake > 0.05 * u as f32, "largest rms speed {wake}");
}

/// Kinetic energy (per unit density) of the lattice's velocity field.
fn energy_of(lb: &Lbm) -> f64 {
    in_fluid(&lb.fields(false).0, lb.fluid_cells).iter().map(|(_, v)| v.iter().map(|c| (*c as f64).powi(2)).sum::<f64>()).sum()
}

#[test]
fn a_three_dimensional_flow_gets_the_eddy_viscosity() {
    // The Arnold-Beltrami-Childress flow u = U (sin kz + cos ky, sin kx + cos
    // kz, sin ky + cos kx) is three-dimensional, its velocity gradient of
    // full rank, so the sigma model gives it an eddy viscosity; its energy
    // decays as exp(-2 nu_eff k^2 t). (A two-dimensional or two-component
    // flow gets none: taylor_green_vortex_decays_at_the_viscosity reads the
    // lattice's own viscosity to 1e-3, and the cylinder still sheds.)
    // 32 cells per wavelength, tau 0.503.
    gpu();
    let (l, nu, u0, rho) = (32.0, 1.0, 50.0, 1000.0); // mm, mm^2/s, mm/s, kg/m^3
    let fluid = tape(|g, _| g.constant(-1.0));
    let mut s = Setup::new(fluid, [0.0; 3], [l; 3], 1.0, nu * 1e-6 * rho, rho);
    s.faces = [[Face::Periodic; 2]; 3];
    s.speed = Some(u0);
    let mut lb = Lbm::new(&s, &ctx()).unwrap();
    let k = 2.0 * PI / l;
    lb.init(|p: V3| {
        let [x, y, z] = p.map(|c| k * c);
        let u = [u0 * (z.sin() + y.cos()), u0 * (x.sin() + z.cos()), u0 * (y.sin() + x.cos())];
        // Beltrami: p + rho |u|^2 / 2 is uniform
        (-rho * 1e-6 * (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]) / 2.0, u)
    });
    let (t1, t2) = (100, 600);
    lb.run(t1);
    let e1 = energy_of(&lb);
    lb.run(t2 - t1);
    let e2 = energy_of(&lb);
    let nu_eff = (e1 / e2).ln() / ((t2 - t1) as f64 * lb.lattice.dt) / (2.0 * k * k);
    eprintln!("ABC flow, tau {:.4}: energy decays at nu_eff = {nu_eff:.3} mm^2/s against nu {nu}", lb.lattice.tau);
    // 1.69 with the model, 1.02 without (RTX 3090)
    assert!(nu_eff.is_finite() && nu_eff > 1.3 * nu, "the subgrid model adds no viscosity: nu_eff {nu_eff:.3} against {nu}");
}

/// The subgrid model's velocity gradient reads only the neighbours the
/// streaming pulls from: a wall 0.2 cells thick between two bodies of
/// fluid (its links cut at 0.4 of a cell) parts them. The flow on the far
/// side changes nothing on the near side, which holds a three-dimensional
/// flow the model gives an eddy viscosity. (Reading across the wall, the
/// near side's eddy viscosity changed 54-fold with the far side's
/// velocity.)
#[test]
fn the_subgrid_model_does_not_read_across_a_wall() {
    gpu();
    let (l, u0) = (8.0, 50.0); // mm, mm/s
    let fluid = tape(|g, [x, ..]| {
        let w = slab(g, x, l / 2.0, 0.1);
        g.neg(w)
    });
    let mut s = Setup::new(fluid, [0.0; 3], [l; 3], 1.0, 1e-3, 1000.0);
    s.faces[1] = [Face::Periodic; 2];
    s.faces[2] = [Face::Periodic; 2];
    s.speed = Some(2.0 * u0);
    assert_eq!(Lbm::new(&s, &ctx()).unwrap().bodies.len(), 2, "the wall parts the box");
    let k = 2.0 * PI / l;
    // the near side's velocities after 5 steps, the far side's flow moved
    // by `far` mm/s
    let near = |far: f64| {
        let mut lb = Lbm::new(&s, &ctx()).unwrap();
        lb.init(|p: V3| {
            let [x, y, z] = p.map(|c| k * c);
            let abc = [u0 * (z.sin() + y.cos()), u0 * (x.sin() + z.cos()), u0 * (y.sin() + x.cos())];
            let jump = if p[0] > l / 2.0 { far } else { 0.0 };
            (0.0, [abc[0], abc[1] + jump * y.cos(), abc[2] + jump * z.sin()])
        });
        lb.run(5);
        let (u, _) = lb.fields(false);
        in_fluid(&u, lb.fluid_cells).into_iter().filter(|(id, _)| lb.node(*id)[0] < l / 2.0).collect::<Vec<_>>()
    };
    let (a, b) = (near(0.0), near(30.0));
    assert_eq!(a.len(), 4 * 8 * 8);
    let off = a.iter().zip(&b).map(|((_, u), (_, v))| (0..3).map(|i| (u[i] - v[i]).abs()).fold(0.0, f32::max)).fold(0.0, f32::max);
    assert!(off == 0.0, "the far side's flow moved the near side's by {off:e} mm/s");
}
