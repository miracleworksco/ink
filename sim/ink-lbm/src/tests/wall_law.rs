//! The wall law: where it is taken, and the flows it holds.

use super::*;

/// A pipe 40 cells across, 8 diameters long, fed by a speed inlet at
/// Reynolds 5300 (Re_tau 180): fed turbulent, its wall's friction holds
/// the lattice's developed value (u_tau / U_b 0.0615: the last 10
/// diameters of a 30-diameter pipe, fed so or quiet, on an RTX 3090)
/// within 7% over every diameter past the first, and the inlet brings
/// its flow in within 1% (its links' flux is its speed times its area
/// every step, the rest the link closure's). (A velocity port holds its
/// velocity at every node, delivering what its links bring at that,
/// 1.5% under the speed times the area here: nodes by the wall have
/// diagonals cut.) Fed quiet, the same pipe's friction falls from
/// +11% to -12% over those diameters (a laminar entrance), turns
/// turbulent near 8 diameters and overshoots (+18% at 10).
///
/// Its first-node y+ (from each node's own viscous and subgrid stress)
/// reads under the y+ of the u_tau the wall's force gives, by docs/FLOW.md's
/// stated 6.0%: the node's stress leaves out the resolved eddies' part
/// of the stress there, -rho <u'v'> (its first nodes at y+ 0.2-15, mean
/// 2.9). Pinned two-sided to within a point: lower if the subgrid
/// viscosity left the stress, higher if the resolved part came into it.
/// Measured (Radeon 8060S, the cumulant on D3Q27): -5.99% past the first
/// diameter (-9.56% with the cumulant's limiter acting by size at the
/// wall nodes too); friction u_tau / U_b 0.0602-0.0634 past the first (the
/// D3Q19 collision before: -3.52% and 0.0590; El Khoury et al.'s DNS
/// 0.068: more of the wall's stress is the resolved eddies' now, nearer
/// the DNS's friction).
#[test]
fn a_pipe_fed_turbulent_holds_its_friction_from_the_inlet() {
    let (d, len, re) = (40.0, 8.0, 5300.0);
    let u = re / d; // nu 1 mm^2/s
    let lb = fed_pipe(d, len, re, false);
    let m = lb.means();
    let area = std::f64::consts::PI * d * d / 4.0;
    let flow = m.flow[0] / (u * area) - 1.0;
    let ratio = fed_friction(&lb, d, len, u);
    let nx = lb.dims[0];
    // its wall nodes' first-node y+ (cells of 1 mm, nu 1 mm^2/s) past
    // the first diameter, from their own viscous stress, against each
    // one's distance times the u_tau the wall's force gives here over its
    // diameter of length, weighted alike (its share of the wall); the
    // first holds the inflow's rim (its records are left out of
    // `fed_friction`)
    let y = lb.y_plus(false)[0].unwrap();
    let n = ratio.len();
    let (mut got, mut want, mut area) = (vec![0.0; n], vec![0.0; n], vec![0.0; n]);
    for (r, y) in lb.node_y_plus(false).into_iter().enumerate() {
        let x = (lb.vox.rec.cell[r] as usize % nx) as f64 + 0.5;
        let k = ((x / d) as usize).min(n - 1);
        if let (Some(Some(y)), Some(d)) = (y, lb.wall[r].reach) {
            let s = lb.wall[r].area;
            got[k] += s * y;
            want[k] += s * d * ratio[k] * u;
            area[k] += s;
        }
    }
    // past the first diameter, and per diameter (its spread)
    let sum = |v: &[f64]| v[1..].iter().sum::<f64>();
    let off = sum(&got) / sum(&want) - 1.0;
    let each: Vec<f64> = (1..n).map(|k| got[k] / want[k] - 1.0).collect();
    eprintln!(
        "pipe fed turbulent, D {d}, Re {re}: flow {flow:+.4}; u_tau / U_b per diameter {:.4?}; first-node y+ {y:?}, past the first diameter {:.4} against {:.4} from the wall's u_tau ({off:+.4}; per diameter {each:+.4?})",
        ratio,
        sum(&got) / sum(&area),
        sum(&want) / sum(&area)
    );
    assert!(flow.abs() < 0.01, "the inlet's flow is off by {flow:+.4}");
    for (k, r) in ratio.iter().enumerate().skip(1) {
        assert!((r / 0.0615 - 1.0).abs() < 0.07, "u_tau / U_b {r:.4} at {k}-{} diameters", k + 1);
    }
    assert!((off + 0.060).abs() < 0.010, "first-node y+ {off:+.4} from the wall's u_tau's (stated: -6.0%)");
}

/// A pipe `d` cells across and `len` diameters long fed by a speed inlet
/// at Reynolds `re` (nu 1 mm^2/s, cells of 1 mm), with the no-slip wall
/// or the law (`forced_law`): run two flow-through times, then sampled
/// over six.
fn fed_pipe(d: f64, len: f64, re: f64, law: bool) -> Lbm {
    let u = re / d;
    let mut st = pipe(d, len, u);
    st.ports[0].drive = Drive::Speed(u);
    let mut lb = if law { Lbm::on(&st, forced_law(&st), None, None).unwrap() } else { Lbm::on(&st, forced_no_slip(&st), None, None).unwrap() };
    let through = (len * d / u / lb.lattice.dt) as usize;
    lb.run(2 * through);
    lb.reset_means();
    for _ in 0..120 {
        lb.run(through / 20);
        lb.sample();
    }
    lb
}

/// `fed_pipe`'s friction u_tau / U_b per diameter of length, from the
/// wall's mean streamwise force there (the inlet's records left out).
fn fed_friction(lb: &Lbm, d: f64, len: f64, u: f64) -> Vec<f64> {
    let kf = lb.density * 1e-12 / (lb.lattice.dt * lb.lattice.dt);
    let nx = lb.dims[0];
    let mut fx = vec![0.0; len as usize];
    for (r, v) in lb.gpu.records().iter().enumerate() {
        if lb.vox.rec.port[r] == 0 {
            let x = (lb.vox.rec.cell[r] as usize % nx) as f64 + 0.5;
            let k = ((x / d) as usize).min(fx.len() - 1);
            fx[k] += v.force[0] as f64 * kf;
        }
    }
    fx.iter().map(|f| (f / (std::f64::consts::PI * d * d * 1e-6) / lb.density).sqrt() * 1e3 / u).collect()
}

/// `s`'s domain with every body's walls forced under (`on`) or off
/// (`!on`) the wall law, for matched no-slip vs law comparisons.
fn forced_law(s: &Setup) -> Domain {
    let ctx = Ctx::new(0.0, vec![]);
    let mut d = Domain::new(s, &ctx).unwrap();
    for w in &mut d.law {
        w.law = true;
    }
    d.vox.rec.law = wall_law(s, &d.vox, &ctx, &d.law);
    d
}

fn forced_no_slip(s: &Setup) -> Domain {
    let ctx = Ctx::new(0.0, vec![]);
    let mut d = Domain::new(s, &ctx).unwrap();
    for w in &mut d.law {
        w.law = false;
    }
    d.vox.rec.law = vec![None; d.vox.rec.len()];
    d
}

/// Hydrostatic equilibrium around a curved off-grid sphere at nonzero gauge
/// pressure (p = 500 Pa) with the wall law active: normal-momentum
/// projection and zero slip at rest preserve zero spurious velocity and
/// zero net wall force.
#[test]
fn a_wall_law_curved_wall_at_rest_has_no_spurious_force() {
    let d = 16.0;
    let fluid = field(|gr, [x, y, z]| {
        let cx = gr.constant(0.31);
        let cy = gr.constant(0.47);
        let cz = gr.constant(0.19);
        let dx = gr.sub(x, cx);
        let dy = gr.sub(y, cy);
        let dz = gr.sub(z, cz);
        let dx2 = gr.un(UnOp::Square, dx);
        let dy2 = gr.un(UnOp::Square, dy);
        let dz2 = gr.un(UnOp::Square, dz);
        let s1 = gr.add(dx2, dy2);
        let s = gr.add(s1, dz2);
        let l = gr.un(UnOp::Sqrt, s);
        let r = gr.constant(d / 2.0);
        gr.sub(r, l)
    });
    let mut st = Setup::new(fluid, [-20.0; 3], [20.0; 3], 1.0, 1.8e-5, 1.2);
    st.faces = [[Face::Periodic; 2]; 3];
    st.speed = Some(60_000.0);
    let mut lb = Lbm::on(&st, forced_law(&st), None, None).unwrap();
    lb.init(|_| (500.0, [0.0; 3]));
    lb.run(200);
    lb.reset_means();
    lb.run(200);
    lb.sample();
    let (u, _) = lb.fields(false);
    let max_u = u.iter().filter(|v| v[0].is_finite()).map(|v| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()).fold(0.0f32, f32::max);
    let f = lb.force();
    let fmag = (f[0] * f[0] + f[1] * f[1] + f[2] * f[2]).sqrt();
    eprintln!("hydrostatic sphere (p=500 Pa, forced wall law): max_u={max_u:.3e} mm/s, |F|={fmag:.3e} N");
    assert!(max_u < 1e-2, "spurious hydrostatic velocity {max_u}");
    assert!(fmag < 1e-6, "spurious hydrostatic force {fmag}");
}

/// Off-grid square rod at Re = 1e6 at placement 2 (shift 0.638, 0.342,
/// 0.099 cells), which diverged twice under unprojected local-slip walls
/// and held the iMEM cap on 32% of node-steps (Cd 3.43): normal-momentum
/// projection keeps it stable with finite physical drag.
#[test]
fn the_wall_law_stays_stable_on_an_off_grid_square_rod() {
    let (d, nu) = (16.0, 15.0);
    let u = 1e6 * nu / d;
    let sh = [0.638, 0.342];
    let fluid = field(move |gr, [x, y, _]| {
        let cx = gr.constant(sh[0]);
        let cy = gr.constant(sh[1]);
        let dx = gr.sub(x, cx);
        let dy = gr.sub(y, cy);
        let ax = gr.un(UnOp::Abs, dx);
        let ay = gr.un(UnOp::Abs, dy);
        let m = gr.max(ax, ay);
        let h = gr.constant(d / 2.0);
        gr.sub(h, m)
    });
    let mut st = Setup::new(fluid, [-4.0 * d, -3.0 * d, 0.0], [8.0 * d, 3.0 * d, 4.0], 1.0, nu * 1e-6 * 1.2, 1.2);
    st.faces = [[Face::Free([u, 0.0, 0.0]); 2], [Face::Free([u, 0.0, 0.0]); 2], [Face::Periodic; 2]];
    st.initial_velocity = [u, 0.0, 0.0];
    st.lattice_speed = 0.10;
    let mut lb = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap();
    assert!(lb.wall_law(0).is_some_and(|w| w.law), "rod at Re 1e6 must take the wall law");
    let ft = (12.0 * d / u / lb.lattice.dt).round() as usize;
    let q_area = 0.5 * 1.2 * (u * 1e-3).powi(2) * (d * 1e-3) * (4.0 * 1e-3);
    lb.run(2 * ft);
    lb.reset_means();
    lb.run(2 * ft);
    lb.sample();
    let cd = lb.force()[0] / q_area;
    eprintln!("off-grid square rod pl 2 at Re 1e6: Cd {cd:.3}");
    assert!(cd.is_finite() && (1.0..=4.0).contains(&cd), "unexpected rod Cd {cd}");
}

/// An under-resolved turbulent pipe (D = 20 cells, Re = 19,000, estimated
/// h+ ~ 52 > 25) automatically activates the wall law and tracks El Khoury
/// et al.'s (2013) DNS friction u_tau / U_b = 0.0579 within 15% (vs +99.7%
/// under the capped iMEM law and -15.5% under coarse no-slip).
#[test]
fn a_coarse_turbulent_pipe_activates_the_wall_law_and_tracks_dns() {
    let (d, len, re) = (20.0, 6.0, 19_000.0);
    let u = re / d;
    let mut st = pipe(d, len, u);
    st.ports[0].drive = Drive::Speed(u);
    let mut lb = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap();
    assert!(lb.wall_law(0).is_some_and(|w| w.law), "coarse Re 19k pipe must activate wall law");
    let through = (len * d / u / lb.lattice.dt) as usize;
    lb.run(2 * through);
    lb.reset_means();
    for _ in 0..80 {
        lb.run(through / 20);
        lb.sample();
    }
    let r = fed_friction(&lb, d, len, u);
    let past = r[1..].iter().sum::<f64>() / (r.len() - 1) as f64;
    let err = past / 0.0579 - 1.0;
    eprintln!("coarse fed pipe D {d}, Re {re}: u_tau / U_b {r:.4?}, past1 {past:.4} ({err:+.4} of 0.0579)");
    assert!(err.is_finite() && err.abs() < 0.12, "coarse turbulent pipe friction {past:.4} ({err:+.4} of DNS 0.0579)");
}

/// Exact algebraic invariants of the curved-wall normal-momentum projection
/// (`shader::wall_law`): over 1,000 random unit normals, wall-link masks,
/// Bouzidi fractions q in (0, 1], and tangential slip vectors uw, the
/// projected velocity vw = uw - (m_ntu / m_nn) n satisfies:
/// - zero net normal momentum transfer sum (c_j . n) df_j == 0,
/// - orthogonal projection contraction ||df_proj||_W <= ||df_unproj||_W
///   (so grazing/corner links never blow up even if |m_ntu/m_nn| >> |uw|),
/// - positive semi-definite (dissipative) tangential impulse along uw.
#[test]
fn normal_momentum_projection_cancels_normal_impulse_and_is_dissipative() {
    let mut seed = 0x517c_c1b7_2722_0a95u64;
    let mut rnd = || -> f64 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((seed >> 11) as f64) / ((1u64 << 53) as f64)
    };
    let mut tested = 0usize;
    for _ in 0..1000 {
        let mut n = [rnd() * 2.0 - 1.0, rnd() * 2.0 - 1.0, rnd() * 2.0 - 1.0];
        let nl = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if nl < 1e-6 {
            continue;
        }
        n = n.map(|v| v / nl);
        let mut uw = [rnd() * 2.0 - 1.0, rnd() * 2.0 - 1.0, rnd() * 2.0 - 1.0];
        let un = uw[0] * n[0] + uw[1] * n[1] + uw[2] * n[2];
        uw = std::array::from_fn(|a| uw[a] - un * n[a]);
        let mut links = vec![];
        for j in 1..d3q27::Q {
            let c = d3q27::C[j].map(|v| v as f64);
            let cn = c[0] * n[0] + c[1] * n[1] + c[2] * n[2];
            // wall links generally point into the fluid (cn > -0.2 for curved stairs)
            if cn > -0.2 && rnd() < 0.55 {
                let q = 0.02 + 0.98 * rnd();
                let kw = 6.0 * d3q27::w(j) * if q >= 0.5 { 0.5 / q } else { 1.0 };
                links.push((c, kw, cn));
            }
        }
        if links.is_empty() {
            continue;
        }
        let m_nn: f64 = links.iter().map(|(_, kw, cn)| kw * cn * cn).sum();
        if m_nn <= 1e-6 {
            continue;
        }
        let m_ntu: f64 = links.iter().map(|(c, kw, cn)| kw * cn * (c[0] * uw[0] + c[1] * uw[1] + c[2] * uw[2])).sum();
        let alpha = m_ntu / m_nn;
        let vw: [f64; 3] = std::array::from_fn(|a| uw[a] - alpha * n[a]);
        let mut dp_n = 0.0;
        let mut dp_uw = 0.0;
        let mut norm_proj = 0.0;
        let mut norm_unproj = 0.0;
        for &(c, kw, cn) in &links {
            let cu = c[0] * uw[0] + c[1] * uw[1] + c[2] * uw[2];
            let cv = c[0] * vw[0] + c[1] * vw[1] + c[2] * vw[2];
            dp_n += cn * kw * cv;
            dp_uw += cu * kw * cv;
            norm_proj += kw * cv * cv;
            norm_unproj += kw * cu * cu;
        }
        assert!(dp_n.abs() < 1e-12, "normal impulse did not cancel: {dp_n:e}");
        assert!(norm_proj <= norm_unproj + 1e-12, "projection amplified: {norm_proj} > {norm_unproj}");
        assert!(dp_uw >= -1e-12, "tangential slip reversed sign: {dp_uw:e}");
        tested += 1;
    }
    assert!(tested > 900, "too few random link configurations tested: {tested}");
}

/// Curved front-hemisphere drag on a sphere at Re = 1e6 under the wall law:
/// without normal-momentum projection on curved links, tangential wall slip
/// injects spurious normal suction on the front face (turning curved-nose
/// drag negative, as Ahmed's nose read -0.089); with projection, the front
/// hemisphere has strictly positive drag and the sphere stays near
/// supercritical drag (~0.2-0.3).
#[test]
fn a_wall_law_curved_nose_has_positive_front_drag() {
    let (d, nu) = (12.0, 15.0);
    let u = 1e6 * nu / d;
    let fluid = field(move |gr, [x, y, z]| {
        let x2 = gr.un(UnOp::Square, x);
        let y2 = gr.un(UnOp::Square, y);
        let z2 = gr.un(UnOp::Square, z);
        let s1 = gr.add(x2, y2);
        let s = gr.add(s1, z2);
        let l = gr.un(UnOp::Sqrt, s);
        let rad = gr.constant(d / 2.0);
        gr.sub(rad, l)
    });
    let mut st = Setup::new(fluid, [-3.0 * d, -2.5 * d, -2.5 * d], [6.0 * d, 2.5 * d, 2.5 * d], 1.0, nu * 1e-6 * 1.2, 1.2);
    st.faces = [[Face::Free([u, 0.0, 0.0]); 2]; 3];
    st.initial_velocity = [u, 0.0, 0.0];
    st.lattice_speed = 0.10;
    let mut lb = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap();
    assert!(lb.wall_law(0).is_some_and(|w| w.law), "sphere at Re 1e6 must take the wall law");
    let ft = (9.0 * d / u / lb.lattice.dt).round() as usize;
    lb.run(2 * ft);
    lb.reset_means();
    lb.run(ft);
    lb.sample();
    let kf = force_scale(&lb.lattice, lb.density);
    let qa = 0.5 * 1.2 * (u * 1e-3).powi(2) * std::f64::consts::FRAC_PI_4 * (d * 1e-3).powi(2);
    let [nx, ny, _] = lb.dims;
    let mut front_fx = 0.0;
    for (r, v) in lb.gpu.records().iter().enumerate() {
        let id = lb.vox.rec.cell[r] as usize;
        let p = geometry::node(st.lo, st.h, [id % nx, (id / nx) % ny, id / (nx * ny)]);
        if p[0] < 0.0 {
            front_fx += v.force[0] as f64 * kf;
        }
    }
    let cd_front = front_fx / qa;
    let cd_tot = lb.force()[0] / qa;
    eprintln!("sphere Re 1e6 (D 12): front Cd {cd_front:.4}, total Cd {cd_tot:.4}");
    assert!(cd_front > 0.02, "curved front hemisphere drag must stay positive (no normal-suction pull): {cd_front:.4}");
    assert!(cd_tot.is_finite() && (0.10..=0.45).contains(&cd_tot), "sphere total Cd {cd_tot:.4} out of range");
}

/// Coarse turbulent internal flows (`channel`, `periodic_pipe`, `fed_pipe`)
/// with no-slip forced off vs the cap-free wall law forced on: at Re_tau
/// 1000 on 10 cells per half height or radius (h+ 100), bulk speed over
/// u_tau against Lee and Moser's (2015) 19.92 and El Khoury et al.'s
/// (2013) 18.86; a pipe 20 cells across fed turbulent at Re 19,000 (h+ 55),
/// u_tau / U_b past the first diameter against 0.0579. Measured (Radeon
/// 8060S): channel 23.25 no-slip, 20.01 (+0.5%) law; periodic pipe 17.71
/// and 17.17 (-8.9%, turbulent); fed pipe 0.0489 (-15.5%) and 0.0627 (+8.3%).
#[test]
#[ignore]
fn the_wall_law_in_coarse_internal_flows() {
    for law in [false, true] {
        let name = if law { "the law" } else { "no slip" };
        let (m, lo, hi, force) = channel(1000.0, law);
        eprintln!("channel, {name}: U_b+ {m:.3} ({:+.4} of 19.92; the last 20 from {lo:.3} to {hi:.3}); wall force {force:+.4} of the drive's", m / 19.92 - 1.0);
        let (m, lo, hi, force) = periodic_pipe(1000.0, law);
        eprintln!("periodic pipe, {name}: U_b+ {m:.3} ({:+.4} of 18.86; the last 20 from {lo:.3} to {hi:.3}); wall force {force:+.4} of the drive's", m / 18.86 - 1.0);
        let (d, len, re) = (20.0, 8.0, 19000.0);
        let r = fed_friction(&fed_pipe(d, len, re, law), d, len, re / d);
        let past = r[1..].iter().sum::<f64>() / (r.len() - 1) as f64;
        eprintln!("fed pipe, {name}: u_tau / U_b per diameter {r:.4?}, past the first {past:.4} ({:+.4} of 0.0579)", past / 0.0579 - 1.0);
    }
}

/// A plane channel at `re_tau` on 10 cells per half height (2 pi x pi x
/// 2 half heights, periodic along x and y, driven by a body force
/// u_tau^2 / delta; `turbulent_bulk`).
fn channel(re_tau: f64, law: bool) -> (f64, f64, f64, f64) {
    let delta = 10.0;
    let ut = re_tau / delta; // nu 1 mm^2/s
    let fluid = field(|gr, [_, _, z]| {
        let z = gr.un(UnOp::Abs, z);
        let c = gr.constant(delta);
        gr.sub(z, c)
    });
    let (lx, ly) = (64.0, 32.0);
    let s = water(fluid, [0.0, 0.0, -delta - 2.0], [lx, ly, delta + 2.0], 1.0, [ut * ut / delta, 0.0, 0.0], 25.0 * ut);
    let modes = modes([4.0, 6.0, 3.0]);
    turbulent_bulk(&s, law, ut, delta, |p| {
        let mut e = [0.0; 3];
        for (k, ph) in &modes {
            let arg = std::f64::consts::TAU * (k[0] * p[0] / lx + k[1] * p[1] / ly);
            for (a, e) in e.iter_mut().enumerate() {
                *e += (arg + ph[a]).sin() * (std::f64::consts::PI * k[2] * p[2] / delta + ph[a]).cos();
            }
        }
        ((delta - p[2].abs()).max(0.0), 1.0 - (p[2] / delta).powi(2), e)
    })
}

/// A round pipe at `re_tau`, 10 cells per radius, its axis 0.3 of a cell
/// off the grid's (10 radii long, periodic, driven by a body force 2
/// u_tau^2 / R; `turbulent_bulk`).
fn periodic_pipe(re_tau: f64, law: bool) -> (f64, f64, f64, f64) {
    let (r, off) = (10.0, 0.3);
    let ut = re_tau / r; // nu 1 mm^2/s
    let fluid = field(move |gr, [_, y, z]| {
        let c = gr.constant(off);
        let y = gr.sub(y, c);
        let z = gr.sub(z, c);
        let y2 = gr.un(UnOp::Square, y);
        let z2 = gr.un(UnOp::Square, z);
        let s = gr.add(y2, z2);
        let l = gr.un(UnOp::Sqrt, s);
        let rr = gr.constant(r);
        gr.sub(l, rr)
    });
    let (lx, w) = (10.0 * r, r + 2.0);
    let mut s = Setup::new(fluid, [0.0, -w, -w], [lx, w, w], 1.0, 1e-3, 1000.0);
    s.faces[0] = [Face::Periodic; 2];
    s.accel = [2.0 * ut * ut / r, 0.0, 0.0];
    s.speed = Some(25.0 * ut);
    let modes = modes([4.0; 3]);
    turbulent_bulk(&s, law, ut, r, |p| {
        let rr = ((p[1] - off).powi(2) + (p[2] - off).powi(2)).sqrt();
        let mut e = [0.0; 3];
        for (k, ph) in &modes {
            let arg = std::f64::consts::TAU * k[0] * p[0] / lx;
            for (a, e) in e.iter_mut().enumerate() {
                *e += (arg + ph[a]).sin() * (std::f64::consts::PI * k[1] * p[1] / r + ph[a]).cos() * (std::f64::consts::PI * k[2] * p[2] / r + ph[a]).cos();
            }
        }
        ((r - rr).max(0.0), (1.0 - (rr / r).powi(2)).max(0.0), e)
    })
}

/// 48 random modes for `turbulent_bulk`'s start: per mode its wave numbers,
/// 1 to `k` along each of its axes, and a phase per component.
fn modes(k: [f64; 3]) -> Vec<([f64; 3], [f64; 3])> {
    let tau = std::f64::consts::TAU;
    let mut seed = 7u32;
    let mut rnd = || {
        seed = seed.wrapping_mul(747796405).wrapping_add(2891336453);
        (seed >> 8) as f64 / (1u32 << 24) as f64
    };
    (0..48).map(|_| ([1.0 + (rnd() * k[0]).floor(), 1.0 + (rnd() * k[1]).floor(), 1.0 + (rnd() * k[2]).floor()], [rnd() * tau, rnd() * tau, rnd() * tau])).collect()
}

/// `s`'s periodic flow of water (nu 1 mm^2/s) driven by its body force
/// along x, with the no-slip wall or the law (`forced_law`), started from
/// `start` at each point: its distance from the wall (mm), the
/// fluctuation's envelope and its modes' sum, on a log-law profile at
/// u_tau `ut` and a fluctuation 2.5 u_tau at most. Run 40 `scale` / `ut`,
/// then sampled over 20 more: its bulk speed over `ut` (their mean,
/// least and most) and its wall force over the drive's less one.
fn turbulent_bulk(s: &Setup, law: bool, ut: f64, scale: f64, start: impl Fn(V3) -> (f64, f64, [f64; 3]) + Sync) -> (f64, f64, f64, f64) {
    let mut lb = if law { Lbm::on(s, forced_law(s), None, None).unwrap() } else { Lbm::new(s, &Ctx::new(0.0, vec![])).unwrap() };
    lb.init(|p| {
        let (d, env, e) = start(p);
        let y = d * ut; // y+, nu 1
        let mean = if y < 11.0 { y } else { y.ln() / 0.41 + 5.2 };
        let amp = 2.5 / 24f64.sqrt() * env;
        (0.0, [(mean + amp * e[0]) * ut, amp * e[1] * ut, amp * e[2] * ut])
    });
    let unit = (scale / ut / lb.lattice.dt) as usize;
    let bulk = |lb: &Lbm| {
        let (v, _) = lb.fields(false);
        let u: Vec<f64> = v.iter().filter(|u| u[0].is_finite()).map(|u| u[0] as f64).collect();
        u.iter().sum::<f64>() / u.len() as f64 / ut
    };
    lb.run(40 * unit);
    lb.reset_means();
    let mut ub = vec![];
    for _ in 0..20 {
        lb.run(unit);
        lb.sample();
        ub.push(bulk(&lb));
    }
    // the drive: rho g over the fluid's volume (N)
    let drive = s.density * s.accel[0] * 1e-3 * lb.fluid_cells as f64 * s.h.powi(3) * 1e-9;
    (ub.iter().sum::<f64>() / ub.len() as f64, ub.iter().cloned().fold(f64::INFINITY, f64::min), ub.iter().cloned().fold(0.0, f64::max), lb.means().force[0].abs() / drive - 1.0)
}

/// The wall law takes the flow relative to its wall: a square rod 10 mm
/// across along a periodic x (64 mm, 2 mm cells) in an axial stream at
/// 300 m/s (Reynolds 1.3e6 on its length: the law), from the stream at
/// once, its walls still, and sliding along x at 0.99 of the stream.
/// By Galilean invariance the sliding rod meets a stream of 0.01 of it,
/// and its friction is a small part of the still rod's (under 1%:
/// the law's stress goes as the relative speed to the power 1.8 or so).
/// Taken in the lattice's frame the law gave the sliding rod the still
/// one's friction, 0.997 of it; in its wall's, 0.0003 (Radeon 8060S).
#[test]
fn the_wall_law_takes_the_flow_relative_to_its_wall() {
    let u = 300_000.0;
    let mut g = Graph::new();
    let [_, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let ay = g.un(UnOp::Abs, y);
    let az = g.un(UnOp::Abs, z);
    let c5 = g.constant(5.0);
    let ey = g.sub(ay, c5);
    let ez = g.sub(az, c5);
    let rod = g.max(ey, ez);
    let f = g.neg(rod);
    let c7 = g.constant(7.0);
    let near = g.sub(rod, c7);
    let friction = |slide: Option<f64>| {
        let mut st = Setup::new(Tape::new(&g, f), [0.0, -32.0, -32.0], [64.0, 32.0, 32.0], 2.0, 1.8e-5, 1.2);
        st.faces = [[Face::Periodic; 2], [Face::Free([u, 0.0, 0.0]); 2], [Face::Free([u, 0.0, 0.0]); 2]];
        st.initial_velocity = [u, 0.0, 0.0];
        if let Some(k) = slide {
            st.wall_motion = vec![WallMotion { region: Tape::new(&g, near), velocity: [k * u, 0.0, 0.0], spin: [0.0; 3], about: [0.0; 3] }];
        }
        let mut lb = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap();
        let law = (0..lb.vox.rec.len()).filter(|&r| lb.vox.rec.law.get(r).is_some_and(|l| l.is_some())).count();
        assert!(law > 0, "no node takes the law: {:?}", lb.warnings);
        lb.run(200);
        lb.reset_means();
        lb.run(200);
        lb.sample();
        lb.finish();
        lb.force()[0]
    };
    let (still, sliding) = (friction(None), friction(Some(0.99)));
    eprintln!("the rod's friction: still {still:.4e} N, sliding at 0.99 of the stream {sliding:.4e} N ({:.4} of it)", sliding / still);
    assert!(still > 0.0 && (sliding / still).abs() < 0.01, "still {still:e}, sliding {sliding:e}");
}

/// The wall law's rule (`turbulent`) and its nodes' geometry
/// (`wall_law`), before any lattice: a pipe fed past Reynolds 2300 keeps
/// its plain wall (ports feed resolved internal flows); a block in a free
/// stream takes the law past a boundary layer's transition, 5e5, on its
/// length along the stream (here 4 mm, so above 125 m/s at nu 1), not
/// below. Asked for at the pipe's
/// wall, every law node's normal is its radial one into the fluid (at its nearest
/// link's crossing), its distance along it its distance from the wall
/// (within 0.05 cell: the wall curves between its links' crossings), and
/// its sample one lattice direction further in, at its own distance.
#[test]
fn the_wall_law_holds_where_the_flow_is_turbulent() {
    let ctx = Ctx::new(0.0, vec![]);
    let d = 16.0;
    let law = |re: f64| {
        let mut st = pipe(d, 2.0, re / d);
        st.ports[0].drive = Drive::Speed(re / d);
        Domain::new(&st, &ctx).unwrap()
    };
    // a resolved pipe keeps its plain wall (D 16 at Re 5300: h+ ~ 21.3 <= 25);
    // an under-resolved turbulent pipe (D 20 at Re 19,000: h+ ~ 52.4 > 25) takes
    // the wall law automatically
    let mut dm = law(5300.0);
    assert!(dm.law.iter().all(|w| !w.law));
    let mut st_coarse = pipe(20.0, 2.0, 19_000.0 / 20.0);
    st_coarse.ports[0].drive = Drive::Speed(19_000.0 / 20.0);
    let dm_coarse = Domain::new(&st_coarse, &ctx).unwrap();
    assert!(dm_coarse.law.iter().any(|w| w.law && w.why.contains("internal")), "{:?}", dm_coarse.law);
    // a slip-walled tunnel fed by a speed inlet is not a duct and must not
    // activate the internal wall law (even when inlet Re > 2300 and h+ > 25)
    let mut st_tunnel = pipe(20.0, 2.0, 19_000.0 / 20.0);
    st_tunnel.ports[0].drive = Drive::Speed(19_000.0 / 20.0);
    st_tunnel.faces[1] = [Face::Slip; 2];
    st_tunnel.lo[1] = -8.0;
    st_tunnel.hi[1] = 8.0;
    let dm_tunnel = Domain::new(&st_tunnel, &ctx).unwrap();
    assert!(dm_tunnel.law.iter().all(|w| !w.law), "slip-walled tunnel should not take internal wall law: {:?}", dm_tunnel.law);
    // multi-port body: a small laminar branch port with larger h+ must not hide a
    // qualifying turbulent under-resolved port on the same body
    let tee = field(|g, [x, y, z]| {
        let y2 = g.un(UnOp::Square, y);
        let z2 = g.un(UnOp::Square, z);
        let s1 = g.add(y2, z2);
        let r1 = g.un(UnOp::Sqrt, s1);
        let c10 = g.constant(10.0);
        let main = g.sub(r1, c10);
        let c20 = g.constant(20.0);
        let dx = g.sub(x, c20);
        let dx2 = g.un(UnOp::Square, dx);
        let s2 = g.add(dx2, z2);
        let r2 = g.un(UnOp::Sqrt, s2);
        let c12 = g.constant(1.5);
        let br_rad = g.sub(r2, c12);
        let c0 = g.constant(0.0);
        let br_y = g.sub(c0, y);
        let branch = g.max(br_rad, br_y);
        g.min(main, branch)
    });
    let mut st_multi = Setup::new(tee, [0.0, -11.0, -11.0], [40.0, 14.0, 11.0], 1.0, 1e-3, 1000.0);
    let end_x = |below: bool| {
        field(move |g, [x, ..]| {
            let c = g.constant(if below { 1.0 } else { 38.0 });
            if below { g.sub(x, c) } else { g.sub(c, x) }
        })
    };
    let end_y = field(|g, [_, y, _]| {
        let c = g.constant(12.5);
        g.sub(c, y)
    });
    st_multi.ports.push(Port { name: "in".into(), region: end_x(true), drive: Drive::Speed(19_000.0 / 20.0) });
    st_multi.ports.push(Port { name: "out".into(), region: end_x(false), drive: Drive::Pressure(0.0) });
    // D ~ 3 mm at speed 600 mm/s -> Re ~ 1800 (laminar), naive h+ ~ 44; Re=2100 -> h+ ~ 56 > 52.4
    st_multi.ports.push(Port { name: "side".into(), region: end_y, drive: Drive::Speed(700.0) });
    let dm_multi = Domain::new(&st_multi, &ctx).unwrap();
    assert!(dm_multi.law.iter().any(|w| w.law), "laminar side port must not mask turbulent inlet: {:?}", dm_multi.law);
    let st = pipe(d, 2.0, 5300.0 / d);
    let ask = vec![Treatment { law: true, why: String::new(), free: false, layer_cells: None }; dm.law.len()];
    dm.vox.rec.law = wall_law(&st, &dm.vox, &ctx, &ask);
    let [nx, ny, _] = dm.dims;
    let rec = &dm.vox.rec;
    let mut n = 0;
    for (r, l) in rec.law.iter().enumerate() {
        let Some(l) = l else { continue };
        n += 1;
        let id = rec.cell[r] as usize;
        let x = geometry::node([0.0, -(d / 2.0 + 1.0), -(d / 2.0 + 1.0)], 1.0, [id % nx, (id / nx) % ny, id / (nx * ny)]);
        let rho = x[1].hypot(x[2]);
        let radial = [0.0, -x[1] / rho, -x[2] / rho];
        assert!(l.n[0].abs() < 1e-12 && (ink_core::v3::norm(l.n) - 1.0).abs() < 1e-12 && ink_core::v3::dot(l.n, radial) > 0.9, "normal {:?} at {x:?}", l.n);
        assert!((l.y[0] - (d / 2.0 - rho)).abs() < 0.05, "distance {} at {rho}", l.y[0]);
        let c = d3q27::C[l.dir].map(|v| v as f64);
        assert!((l.y[1] - l.y[0] - ink_core::v3::dot(c, l.n)).abs() < 1e-12 && l.y[1] > l.y[0]);
    }
    let walls = rec.wall_reach.iter().zip(&rec.port).filter(|(w, p)| **w != 0.0 && **p == 0).count();
    eprintln!("pipe D {d} at Reynolds 5300: {n} law nodes of {walls} wall nodes off its ports");
    assert!(n > 0 && n == walls);
    // a block of 4 mm in a free stream along x
    let block = |v: f64| {
        let mut g = Graph::new();
        let p = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let a: Vec<_> = p
            .iter()
            .map(|&q| {
                let q = g.un(UnOp::Abs, q);
                let c = g.constant(2.0);
                g.sub(q, c)
            })
            .collect();
        let m = g.max(a[0], a[1]);
        let m = g.max(m, a[2]);
        let f = g.neg(m);
        let mut st = Setup::new(Tape::new(&g, f), [-8.0; 3], [8.0; 3], 1.0, 1e-3, 1000.0);
        st.faces = [[Face::Free([v, 0.0, 0.0]); 2]; 3];
        let dm = Domain::new(&st, &ctx).unwrap();
        turbulent(&st, &dm.vox, &dm.sections, &dm.port_bodies, dm.nu, free_stream(&st).map(|u| (u, false)))
    };
    assert!(block(100_000.0).iter().all(|w| !w.law && w.why.contains("laminar")));
    // (its laminar layer's scale: 4 mm / sqrt(4e5), 0.0063 cells)
    assert!(block(100_000.0).iter().any(|w| w.layer_cells.is_some_and(|c| (c - 4.0 / 4e5f64.sqrt()).abs() < 1e-9)), "{:?}", block(100_000.0));
    assert!(block(150_000.0).iter().any(|w| w.law && w.why.contains("free stream")));
}
