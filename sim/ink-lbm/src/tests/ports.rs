//! Inlets and ports: what they hold, and their Reynolds numbers.

use super::*;

/// A velocity port holds its velocity uniform, as it always has: every
/// node of a pipe's inlet at Reynolds 1000 reads the port's velocity
/// exactly, and no eddies are made.
#[test]
fn a_laminar_inlet_is_uniform() {
    let st = pipe(20.0, 2.0, 50.0);
    let lb = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap();
    let (v, plan) = lb.gpu.port_velocities();
    assert!(plan.re_tau.iter().all(|r| r.is_none()) && plan.nodes.is_empty() && plan.eddies.is_empty());
    let want = (50.0 / lb.lattice.c()) as f32;
    let mine: Vec<&[f32; 3]> = v.iter().enumerate().filter(|(r, _)| lb.vox.rec.port[*r] == 1).map(|(_, v)| v).collect();
    assert!(!mine.is_empty() && mine.iter().all(|v| **v == [want, 0.0, 0.0]), "{:?}", &mine[..4]);
}

/// A profiled inlet holds a uniform field as stated at every node, along
/// its section, past transition too (it brings no eddies in), and
/// refuses a field that is not a number where it meets its fluid: an
/// infinity, or an undefined case (1 / 0, 1 / (y - 0.5) at the links
/// crossing y = 0.5), which evaluates to 0.
#[test]
fn a_profiled_inlet_holds_its_field() {
    let mut st = pipe(20.0, 2.0, 50.0);
    let uniform = field(|g, _| g.constant(500.0)); // Reynolds 10,000
    st.ports[0].drive = Drive::Profile(std::sync::Arc::new(uniform));
    let lb = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap();
    let (v, plan) = lb.gpu.port_velocities();
    assert!(plan.re_tau.iter().all(|r| r.is_none()) && plan.nodes.is_empty());
    let want = (500.0 / lb.lattice.c()) as f32;
    let mine: Vec<&[f32; 3]> = v.iter().enumerate().filter(|(r, _)| lb.vox.rec.port[*r] == 1).map(|(_, v)| v).collect();
    assert!(!mine.is_empty() && mine.iter().all(|v| (v[0] / want - 1.0).abs() < 1e-5 && v[1].abs() + v[2].abs() < 1e-6 * want), "{:?}", &mine[..4]);
    let one = |g: &mut Graph| g.constant(1.0);
    let fields = [
        field(|g, _| g.constant(f64::INFINITY)),
        field(|g, _| {
            let (a, z) = (one(g), g.constant(0.0));
            g.bin(BinOp::Div, a, z)
        }),
        field(|g, [_, y, _]| {
            let a = one(g);
            let c = g.constant(0.5);
            let d = g.sub(y, c);
            g.bin(BinOp::Div, a, d)
        }),
    ];
    for bad in fields {
        st.ports[0].drive = Drive::Profile(std::sync::Arc::new(bad));
        let e = Lbm::new(&st, &Ctx::new(0.0, vec![])).err().expect("a speed not a number is refused").to_string();
        assert!(e.contains("port 'in'") && e.contains("not a number"), "{e}");
    }
}

/// `solve3` is m's pseudo-inverse's: a full system to its rounding, and
/// one whose links span a line (one body diagonal) or a plane gives the
/// least-norm answer in their span, finite and of the size of b's.
#[test]
fn a_nodes_velocity_solve_holds_where_its_links_span_less() {
    let solve = |links: &[usize], u: V3| -> (V3, V3) {
        let (mut m, mut b) = ([[0.0; 3]; 3], [0.0; 3]);
        for &j in links {
            let c = d3q27::C[j].map(|v| v as f64);
            let w = 6.0 * d3q27::w(j);
            let cu = c[0] * u[0] + c[1] * u[1] + c[2] * u[2];
            for a in 0..3 {
                b[a] += w * c[a] * cu;
                for e in 0..3 {
                    m[a][e] += w * c[a] * c[e];
                }
            }
        }
        (solve3(m, b), b)
    };
    let u = [0.3, -0.2, 0.7];
    let all: Vec<usize> = (1..d3q27::Q).filter(|&j| d3q27::C[j][0] == 1).collect();
    let (got, _) = solve(&all, u);
    assert!((0..3).all(|a| (got[a] - u[a]).abs() < 1e-12), "{got:?}");
    // one body diagonal: u's part along it
    let diag = d3q27::dir([1, 1, 1]);
    let (got, _) = solve(&[diag], u);
    let along = (u[0] + u[1] + u[2]) / 3.0;
    assert!((0..3).all(|a| (got[a] - along).abs() < 1e-12), "{got:?} for {along}");
    // two in the plane z = 0: u's part in that plane
    let (got, _) = solve(&[d3q27::dir([1, 0, 0]), d3q27::dir([1, 1, 0])], u);
    assert!((got[0] - u[0]).abs() < 1e-12 && (got[1] - u[1]).abs() < 1e-12 && got[2].abs() < 1e-12, "{got:?}");
}

/// A pipe whose profiled inlet's nodes take few links (cut along a body
/// diagonal, or by a ball): its speed scale, the fastest its nodes hold,
/// is the profile's peak, not a node's blown up.
#[test]
fn a_profiled_inlets_nodes_hold_its_speeds_however_few_their_links() {
    let peak = 200.0;
    let parabola = |axis: V3, r: f64| {
        field(|g, p| {
            let t: Vec<_> = (0..3)
                .map(|i| {
                    let c = g.constant(axis[i]);
                    g.mul(p[i], c)
                })
                .collect();
            let s = g.add(t[0], t[1]);
            let along = g.add(s, t[2]);
            let sq: Vec<_> = p.iter().map(|&v| g.un(UnOp::Square, v)).collect();
            let s = g.add(sq[0], sq[1]);
            let s = g.add(s, sq[2]);
            let a2 = g.un(UnOp::Square, along);
            let rho2 = g.sub(s, a2);
            let k = g.constant(-peak / (r * r));
            let v = g.mul(rho2, k);
            let c = g.constant(peak);
            g.add(c, v)
        })
    };
    let ctx = Ctx::new(0.0, vec![]);
    let k = 1.0 / 3f64.sqrt();
    let mut oblique = pipe_along(10.0, 3.0, peak / 2.0, [k, k, k]);
    oblique.ports[0].drive = Drive::Profile(std::sync::Arc::new(parabola([k, k, k], 5.0)));
    oblique.speed = None;
    let mut ball = pipe(10.0, 3.0, peak / 2.0);
    // (a ball about x = -2 of radius 6: its cap crosses the pipe, 5 across)
    ball.ports[0].region = field(|g, [x, y, z]| {
        let c = g.constant(2.0);
        let x = g.add(x, c);
        let sq: Vec<_> = [x, y, z].iter().map(|&v| g.un(UnOp::Square, v)).collect();
        let s = g.add(sq[0], sq[1]);
        let s = g.add(s, sq[2]);
        let l = g.un(UnOp::Sqrt, s);
        let r = g.constant(6.0);
        g.sub(l, r)
    });
    ball.ports[0].drive = Drive::Profile(std::sync::Arc::new(parabola([1.0, 0.0, 0.0], 5.0)));
    ball.speed = None;
    for (name, st) in [("oblique", oblique), ("ball", ball)] {
        let d = Domain::new(&st, &ctx).unwrap();
        eprintln!("{name}: speed scale {:.2} mm/s for a peak of {peak}", d.speed);
        assert!(d.speed > 0.5 * peak && d.speed < 1.2 * peak, "{name}: speed scale {} for a peak of {peak}", d.speed);
    }
}

/// A speed inlet's planning and its report take one Reynolds number, its
/// section's flux (what its links bring: the speed times its area): a
/// pipe 20 cells across at 45 degrees to the grid, its port cut across
/// it on the staircase, fed 1% under and 1% over Reynolds 2300 by its
/// section, is planned laminar and turbulent, and the solve reports the
/// same side. (Planning took a velocity through the section and the
/// rescale the links' flux: a velocity port planned 2290 brought 2708
/// in, one planned 2310 brought 2213.)
#[test]
fn a_speed_inlet_is_planned_and_reported_by_one_reynolds_number_under_it() {
    speed_inlet_planned_and_reported_by_one_reynolds_number(0.99);
}

/// (Its own test, so the two sides run at once.)
#[test]
fn a_speed_inlet_is_planned_and_reported_by_one_reynolds_number_over_it() {
    speed_inlet_planned_and_reported_by_one_reynolds_number(1.01);
}

fn speed_inlet_planned_and_reported_by_one_reynolds_number(side: f64) {
    let axis = [0.5f64.sqrt(), 0.5f64.sqrt(), 0.0];
    let mut st = pipe_along(20.0, 3.0, 100.0, axis);
    let d = Domain::new(&st, &Ctx::new(0.0, vec![])).unwrap();
    let a = d.sections.iter().filter(|s| s.port == 0).map(|s| s.area()).sum::<f64>();
    let v = side * TRANSITION * d.nu / (4.0 * a / std::f64::consts::PI).sqrt();
    st.ports[0].drive = Drive::Speed(v);
    st.initial_velocity = axis.map(|c| c * v);
    st.speed = Some(1.3 * v);
    st.max_steps = 3000;
    let lb = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap();
    let turbulent = lb.gpu.port_velocities().1.re_tau[0].is_some();
    drop(lb);
    let sol = solve(&st, &Ctx::new(0.0, vec![])).unwrap_or_else(|e| panic!("{e}"));
    let re = sol.report.ports[0].reynolds.unwrap();
    eprintln!("45-degree pipe at {v:.2} mm/s ({side} x 2300 by its section): planned turbulent {turbulent}, reported Reynolds {re:.1}");
    assert!(turbulent == (side > 1.0) && (re > TRANSITION) == turbulent, "planned turbulent {turbulent}, reported {re}");
    assert!((re / (side * TRANSITION) - 1.0).abs() < 0.005, "reported {re} against {}", side * TRANSITION);
}

/// A port's sections take their flows from the same window as its
/// flow. Two sections of one port, equal in area, exchanging the flow
/// (75 / 25, then 25 / 75, check by check) at Reynolds 2000 each on
/// average: the report reads 2000, not the last check's 3000 (before
/// the fix the shares came from the last interval,
/// the port's flow from the window).
#[test]
fn sections_report_their_window_averaged_reynolds_numbers() {
    let (h, nu) = (1.0, 1.0);
    let area = 100.0;
    let side = || Section { port: 0, oriented: [area, 0.0, 0.0], faces: 100, records: vec![] };
    let sections = vec![side(), side()];
    let d = (4.0 * area / std::f64::consts::PI).sqrt();
    let q = 2000.0 * area * nu / d; // each section's mean flow for Reynolds 2000
    let mut a = stats::Averager::default();
    for k in 0..400 {
        let (s1, s2) = if k % 2 == 0 { (1.5 * q, 0.5 * q) } else { (0.5 * q, 1.5 * q) };
        a.push(vec![vec![s1 + s2, s1, s2]], vec![0.01, 0.0, 0.0]);
    }
    let w = a.window();
    assert!(w.kept > 0, "{w:?}");
    let last = [a.obs[399][1], a.obs[399][2]];
    let each = section_flows(Some(&w), 1, &last);
    let re = port_reynolds(&sections, h, nu, 1, &each.iter().map(|q| Some(*q)).collect::<Vec<_>>()).1[0].unwrap();
    eprintln!("sections exchanging flow: Reynolds {re:.1} (the last check's shares: {:.1})", 1.5 * 2000.0);
    assert!((re / 2000.0 - 1.0).abs() < 1e-9, "Reynolds {re}");
}

/// A velocity port holds the velocity it states at every node, in any
/// direction, bit for bit as before the speed inlet (one planned at
/// [-10, 0, 0] read infinite, at [0, 10, 0] zero), and
/// brings no eddies in at any Reynolds number (planned at [2944.93,
/// 3000, 0] through a cut at 45 degrees its profile's fit went NaN);
/// a speed inlet past transition does. A speed port's
/// sign is a flow rate's: negative takes fluid out, at the same nodes'
/// speed. On the CPU: the voxels and the plan, no lattice run.
#[test]
fn a_velocity_port_holds_what_it_states() {
    let ctx = Ctx::new(0.0, vec![]);
    let held = |drive: Drive| -> (Vec<[f32; 3]>, usize, f64) {
        let mut st = pipe(20.0, 2.0, 250.0);
        st.ports[0].drive = drive;
        st.speed = Some(400.0);
        let d = Domain::new(&st, &ctx).unwrap();
        let lat = Lattice::choose(1.0, d.nu, st.density, d.speed, d.pressure, st.lattice_speed, st.density_spread).unwrap();
        let drives: Vec<Drive> = st.ports.iter().map(|p| p.drive.clone()).collect();
        let plan = inflow_plan(&d.vox, &lat, &drives, &d.sections, d.nu, [false; 6]).unwrap();
        let mine: Vec<[f32; 3]> = (0..d.vox.rec.len()).filter(|&r| d.vox.rec.port[r] == 1).map(|r| plan.ue[r]).collect();
        (mine, plan.nodes.len(), lat.c())
    };
    // Reynolds 5000 by its section: past transition were it inflow
    for u in [[-250.0, 0.0, 0.0], [0.0, 250.0, 0.0], [50.0, 0.0, 0.0], [250.0, 0.0, 0.0], [176.7, 180.0, 0.0]] {
        let (mine, turbulent, c) = held(Drive::Velocity(u));
        let want = u.map(|v| (v / c) as f32);
        eprintln!("velocity {u:?}: {} nodes, {turbulent} turbulent", mine.len());
        assert!(turbulent == 0 && !mine.is_empty() && mine.iter().all(|v| v.map(f32::to_bits) == want.map(f32::to_bits)), "{u:?}: {:?}", &mine[..2]);
    }
    assert!(held(Drive::Speed(250.0)).1 > 0, "a speed inlet past transition brings turbulence in");
    let (into, _, _) = held(Drive::Speed(100.0));
    let (out, turbulent, _) = held(Drive::Speed(-100.0));
    assert!(turbulent == 0 && into.iter().zip(&out).all(|(a, b)| a.map(|v| -v) == *b && a[0] > 0.0), "{:?} / {:?}", &into[..2], &out[..2]);
}

/// A speed section whose nodes do not all take their links from the
/// port along its direction has no speed to hold there, and the
/// profile's fit is not defined: refused, one rule. A port, the
/// half-space x < 0 with a mushroom on it (a stem |y| < 0.5 out to x =
/// 2, a cap |y| < 2 from x = 2 to 3), its section open: the fluid under
/// the cap takes the cap's links along -x (W . dir -1). And a velocity
/// port, a plain Dirichlet velocity, is held as stated wherever it
/// points: [2944.93, 3000, 0] through a pipe's
/// inlet cut at 45 degrees, whose profile's fit went NaN, holds finite
/// velocities and brings no eddies in. On the CPU.
#[test]
fn a_speed_section_against_its_own_direction_is_refused() {
    let ctx = Ctx::new(0.0, vec![]);
    {
        let (half, cap) = (0.5, 2.0);
        let mut g = Graph::new();
        let fl = g.constant(-1.0);
        let fluid = Tape::new(&g, fl);
        let mut st = Setup::new(fluid, [-2.0, -10.0, 0.0], [8.0, 10.0, 2.0], 0.25, 1e-3, 1000.0);
        st.faces[2] = [Face::Periodic; 2];
        let mut g2 = Graph::new();
        let (x, y) = (g2.var(Var::X), g2.var(Var::Y));
        let ay = g2.un(ink_core::graph::UnOp::Abs, y);
        let k = |g: &mut Graph, v: f64| g.constant(v);
        let (one, h, c1, c25, half2, cap2) = (k(&mut g2, 1.0), k(&mut g2, half), k(&mut g2, 1.0), k(&mut g2, 2.5), k(&mut g2, 0.5), k(&mut g2, cap));
        let x1 = g2.sub(x, c1);
        let ax1 = g2.un(ink_core::graph::UnOp::Abs, x1);
        let s1 = g2.sub(ax1, one);
        let s2 = g2.sub(ay, h);
        let stem = g2.max(s1, s2);
        let x2 = g2.sub(x, c25);
        let ax2 = g2.un(ink_core::graph::UnOp::Abs, x2);
        let t1 = g2.sub(ax2, half2);
        let t2 = g2.sub(ay, cap2);
        let capr = g2.max(t1, t2);
        let m = g2.min(x, stem);
        let port = g2.min(m, capr);
        st.ports.push(Port { name: "in".into(), region: Tape::new(&g2, port), drive: Drive::Speed(10.0) });
        let mut g3 = Graph::new();
        let x = g3.var(Var::X);
        let c = g3.constant(7.0);
        let o = g3.sub(c, x);
        st.ports.push(Port { name: "out".into(), region: Tape::new(&g3, o), drive: Drive::Pressure(0.0) });
        st.speed = Some(20.0);
        let r = Domain::new(&st, &ctx).and_then(|d| {
            let lat = Lattice::choose(0.25, d.nu, st.density, d.speed, d.pressure, st.lattice_speed, st.density_spread)?;
            let drives: Vec<Drive> = st.ports.iter().map(|p| p.drive.clone()).collect();
            inflow_plan(&d.vox, &lat, &drives, &d.sections, d.nu, [false; 6]).map(|_| d.sections.iter().filter(|s| s.port == 0).count())
        });
        let e = r.expect_err("refused");
        assert!(e.to_string().contains("against the section's direction"), "{e}");
    }
    let mut st = pipe(20.0, 3.0, 100.0);
    let mut g = Graph::new();
    let (x, y) = (g.var(Var::X), g.var(Var::Y));
    let d = g.sub(x, y);
    let c = g.constant(12.0);
    let cut = g.sub(d, c);
    st.ports[0].region = Tape::new(&g, cut);
    let u = [2944.93, 3000.0, 0.0];
    st.ports[0].drive = Drive::Velocity(u);
    st.speed = Some(5000.0);
    let d = Domain::new(&st, &ctx).unwrap();
    let lat = Lattice::choose(1.0, d.nu, st.density, d.speed, d.pressure, st.lattice_speed, st.density_spread).unwrap();
    let drives: Vec<Drive> = st.ports.iter().map(|p| p.drive.clone()).collect();
    let plan = inflow_plan(&d.vox, &lat, &drives, &d.sections, d.nu, [false; 6]).unwrap();
    let want = u.map(|v| (v / lat.c()) as f32);
    assert!(plan.nodes.is_empty() && (0..d.vox.rec.len()).filter(|&r| d.vox.rec.port[r] == 1).all(|r| plan.ue[r] == want));
}

/// A port's Reynolds number does not depend on the grid or the cut: the
/// same bore (r = 10, air, a mean 2 m/s: Reynolds 2660, 2 mm cells)
/// along x; at 45 degrees to the grid; with its ports cut at 30 degrees
/// to it; and with blind bores crossing the port regions, against the
/// same bores sealed. A section's area is the size of its faces' summed
/// oriented areas, so the grid's staircase does not move it; a tilted
/// cut's section is an ellipse, 1 / cos 30 the bore's, its number
/// sqrt(cos 30) of the bore's; each connected piece of a port's section
/// is its own, so the blind bores' pieces leave the bore's alone, and
/// carrying nothing (steady) they do not count. (By wetted perimeter the
/// bore at 45 degrees read 20% high, and the blind bores halved it.) The
/// port's flow is given to its bore's section, as it is when steady (a
/// solve to steady took 16 s and read the same to 2.3e-8); the voxels
/// and the sections alone, on the CPU.
#[test]
fn a_ports_reynolds_number_does_not_depend_on_the_grid_or_the_cut() {
    use ink_core::graph::{NodeId, UnOp};
    let q = 2000.0 * std::f64::consts::PI * 100.0;
    let ctx = Ctx::new(0.0, vec![]);
    type F<'a> = dyn Fn(&mut Graph, [NodeId; 3]) -> NodeId + 'a;
    let tape = |f: &F<'_>| {
        let mut g = Graph::new();
        let p = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let r = f(&mut g, p);
        Tape::new(&g, r)
    };
    let re = |fluid: &F<'_>, inlet: &F<'_>, outlet: &F<'_>| -> f64 {
        let mut st = Setup::new(tape(fluid), [-24.0, -40.0, -14.0], [24.0, 40.0, 14.0], 2.0, 1.81e-5, 1.204);
        st.ports.push(Port { name: "in".into(), region: tape(inlet), drive: Drive::Flow(q) });
        st.ports.push(Port { name: "out".into(), region: tape(outlet), drive: Drive::Pressure(0.0) });
        let d = Domain::new(&st, &ctx).unwrap();
        // the flow through the bore's section, the port's largest
        let bore = (0..d.sections.len()).filter(|&i| d.sections[i].port == 0).max_by(|&i, &j| d.sections[i].area().total_cmp(&d.sections[j].area())).unwrap();
        let flows: Vec<Option<f64>> = (0..d.sections.len()).map(|i| (d.sections[i].port == 0).then_some(if i == bore { q } else { 0.0 })).collect();
        port_reynolds(&d.sections, 2.0, d.nu, 2, &flows).1[0].unwrap()
    };
    fn len2(g: &mut Graph, a: NodeId, b: NodeId) -> NodeId {
        let (a2, b2) = (g.un(UnOp::Square, a), g.un(UnOp::Square, b));
        let s = g.add(a2, b2);
        g.un(UnOp::Sqrt, s)
    }
    fn k(g: &mut Graph, v: f64) -> NodeId {
        g.constant(v)
    }
    // |u| < half along u, len2(v, w) < r: a bore
    fn bore(g: &mut Graph, u: NodeId, v: NodeId, w: NodeId, r: f64, half: f64) -> NodeId {
        let l = len2(g, v, w);
        let rr = k(g, r);
        let a = g.sub(l, rr);
        let au = g.un(UnOp::Abs, u);
        let hh = k(g, half);
        let b = g.sub(au, hh);
        g.max(a, b)
    }
    let along_x = |g: &mut Graph, [x, y, z]: [NodeId; 3]| bore(g, x, y, z, 10.0, 20.0);
    // ports: a plane across, at `at` along (cx, cy): in below, out above
    let cut = |cx: f64, cy: f64, at: f64, inlet: bool| {
        move |g: &mut Graph, [x, y, _]: [NodeId; 3]| {
            let (a, b) = (k(g, cx), k(g, cy));
            let (ax, by) = (g.mul(x, a), g.mul(y, b));
            let t = g.add(ax, by);
            let c = k(g, at);
            if inlet { g.add(t, c) } else { g.sub(c, t) }
        }
    };
    let along = re(&along_x, &cut(1.0, 0.0, 16.0, true), &cut(1.0, 0.0, 16.0, false));
    let hand = 2000.0 * 20.0 / (1.81e-5 / 1.204 * 1e6);
    let h = 0.5f64.sqrt();
    let rotated = re(
        &move |g: &mut Graph, [x, y, z]: [NodeId; 3]| {
            let hk = k(g, h);
            let (d, s) = (g.sub(x, y), g.add(x, y));
            let (u, v) = (g.mul(s, hk), g.mul(d, hk));
            bore(g, u, v, z, 10.0, 20.0)
        },
        &cut(h, h, 16.0, true),
        &cut(h, h, 16.0, false),
    );
    let tilted = re(&along_x, &cut(0.866, 0.5, 10.0, true), &cut(0.866, 0.5, 10.0, false));
    // four bores beside it, r = 4 at y = +-30: sealed between |x| < 8, or
    // blind, |x| from 10 to 20, into the port regions (the same grid)
    let side = |blind: bool| {
        re(
            &move |g: &mut Graph, [x, y, z]: [NodeId; 3]| {
                let main = bore(g, x, y, z, 10.0, 20.0);
                let ay = g.un(UnOp::Abs, y);
                let thirty = k(g, 30.0);
                let yy = g.sub(ay, thirty);
                let xx = if blind {
                    let ax = g.un(UnOp::Abs, x);
                    let f = k(g, 15.0);
                    g.sub(ax, f)
                } else {
                    x
                };
                let (r, half) = if blind { (4.0, 5.0) } else { (4.0, 8.0) };
                let b = bore(g, xx, yy, z, r, half);
                g.min(main, b)
            },
            &cut(1.0, 0.0, 16.0, true),
            &cut(1.0, 0.0, 16.0, false),
        )
    };
    let (sealed, blind) = (side(false), side(true));
    eprintln!("Reynolds {along} along x (hand {hand:.0}), {rotated} at 45 degrees, {tilted} through tilted ports, {blind} with blind bores ({sealed} sealed)");
    assert!((along / hand - 1.0).abs() < 0.05, "along x: {along} against {hand}");
    assert!((rotated / along - 1.0).abs() < 0.05, "at 45 degrees: {rotated} against {along}");
    let c = 30f64.to_radians().cos().sqrt();
    assert!((tilted / along / c - 1.0).abs() < 0.03, "tilted ports: {tilted} against {along} x {c}");
    assert!((blind / sealed - 1.0).abs() < 1e-6, "blind bores: {blind} against {sealed} sealed");
}
