use super::*;

mod solve;

/// A field from a graph over x, y, z.
fn field(f: impl FnOnce(&mut ink_core::graph::Graph, [ink_core::graph::NodeId; 3]) -> ink_core::graph::NodeId) -> Tape {
    use ink_core::graph::{Graph, Var};
    let mut g = Graph::new();
    let v = [Var::X, Var::Y, Var::Z].map(|a| g.var(a));
    let r = f(&mut g, v);
    Tape::new(&g, r)
}

/// docs/FLOW.md states `walls_basis` in its words (whitespace aside), so
/// the two cannot say different things.
#[test]
fn ir_md_states_the_walls_basis() {
    let ir = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../docs/FLOW.md")).unwrap();
    let flat = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(flat(&ir).contains(&flat(super::WALLS_BASIS)), "docs/FLOW.md does not state WALLS_BASIS as it is");
}

/// A free or moving face reads the fields half a cell past where the
/// fluid begins, however loose the bounds, and the lattice's face lies
/// there: a box of air 1400 mm wide (its bounds' accuracy a 256th of
/// that, 5.5 mm) on 1 mm cells reads its floor at 0.5 mm, not 5.5 (where
/// a wheel touching a moving floor stood on a block 5.5 mm deep, carried
/// down from its section there), and its lattice's floor is at 0, not
/// the bounds' (a body on it was that much further off it). Where
/// interval bounds stop short of the fluid (a term they cannot narrow,
/// up to 2 mm), the plane read is sampled: solid there, where the fluid
/// begins is found from sampled planes, and the floor and the plane read
/// are as exact (they lay 0.986 mm under the floor and 2.94 mm over it).
#[test]
fn a_face_reads_the_fields_half_a_cell_in() {
    use ink_core::graph::{Graph, UnOp, Var};
    for loose in [false, true] {
        let mut g = Graph::new();
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|a| g.var(a));
        let (ax, ay) = (g.un(UnOp::Abs, x), g.un(UnOp::Abs, y));
        let w = g.constant(700.0);
        let (fx, fy) = (g.sub(ax, w), g.sub(ay, w));
        let top = g.constant(400.0);
        let (mut fz0, fz1) = (g.un(UnOp::Neg, z), g.sub(z, top));
        if loose {
            // x x - x^2: 0, but its interval [-2 X^2, X^2]
            let (xx, x2, k) = (g.mul(x, x), g.un(UnOp::Square, x), g.constant(2e-6));
            let d = g.sub(xx, x2);
            let d = g.mul(k, d);
            fz0 = g.add(fz0, d);
        }
        let f = [fy, fz0, fz1].into_iter().fold(fx, |a, b| g.max(a, b));
        let tape = std::sync::Arc::new(Tape::new(&g, f));
        let ctx = Ctx::new(0.0, vec![]);
        let big = [-1000.0, -1000.0, -1000.0];
        let (lo, hi, bound) = query::bounds(&tape, &ctx, big, big.map(|v| -v)).unwrap();
        assert!(bound > 5.0, "the bounds' accuracy {bound}");
        let free = ink_lbm::Face::Free([1.0, 0.0, 0.0]);
        let faces = [[free; 2], [free; 2], [ink_lbm::Face::Moving([1.0, 0.0, 0.0]), ink_lbm::Face::Wall]];
        let planes = face_planes(&tape, &ctx, lo, hi, bound, faces, 1.0);
        let (blo, bhi) = lattice_box(lo, hi, &mut planes.clone(), faces, 1.0, 1.0, [None; 3]);
        for (a, side) in [(0, 0), (0, 1), (2, 0)] {
            let (at, read) = planes[a][side].unwrap();
            let begins = [[-700.0, 700.0], [-700.0, 700.0], [0.0, 400.0]][a][side];
            let (past, face) = ((read - begins) * [1.0, -1.0][side], (begins - at) * [1.0, -1.0][side]);
            assert!((0.5..=0.5 + 1.0 / 512.0).contains(&past), "loose {loose}, axis {a} side {side}: read {past} mm past where the fluid begins");
            assert!((0.0..=1.0 / 1024.0).contains(&face), "loose {loose}, axis {a} side {side}: the lattice's face {face} mm off the fluid's");
        }
        assert!(planes[2][1].is_none());
        // a slip ceiling too: 400.5 mm of fluid on 1 mm cells, its
        // ceiling half a cell past it, said
        let mut faces2 = faces;
        faces2[2][1] = ink_lbm::Face::Slip;
        let mut planes2 = planes;
        planes2[2][1] = Some((400.5, 400.0));
        let w = high_faces_past(blo, [bhi[0], bhi[1], 400.5], &planes2, faces2, 1.0);
        let past: f64 = w.first().and_then(|m| m.strip_prefix("the +z face lies ")?.split(' ').next()?.parse().ok()).unwrap_or(f64::NAN);
        assert!(w.len() == 1 && (past - 0.5).abs() <= 1.0 / 1024.0, "{w:?}");
        assert_eq!((blo[0], blo[2], bhi[2]), (planes[0][0].unwrap().0, planes[2][0].unwrap().0, hi[2]));
    }
}

/// Two separate 4 x 4 mm ducts (1 mm cells, oil-like: 0.1 Pa s, 1000
/// kg/m^3) share one inlet region at 20 Pa and one outlet region, which
/// cuts the first at x = 8 and the second at x = 15: the lattice carries
/// 280 and 133 mm^3/s. The heat's flow carries the same through each
/// (it carried 207 and 207: each port's flow was spread over its cells
/// by their open faces). Needs an adapter (a GPU, or lavapipe).
#[test]
fn the_heats_flow_keeps_each_passages_measured_flow() {
    use ink_core::graph::{Graph, NodeId, UnOp};
    // |y - c| - 2
    let duct = |g: &mut Graph, y: NodeId, c: f64| {
        let c = g.constant(c);
        let d = g.sub(y, c);
        let d = g.un(UnOp::Abs, d);
        let two = g.constant(2.0);
        g.sub(d, two)
    };
    let fluid = field(|g, [_, y, _]| {
        let a = duct(g, y, 2.0);
        let b = duct(g, y, 10.0);
        g.min(a, b)
    });
    let mut f = ink_lbm::Setup::new(fluid, [0.0; 3], [16.0, 12.0, 4.0], 1.0, 0.1, 1000.0);
    let inlet = field(|g, [x, ..]| {
        let c = g.constant(1.0);
        g.sub(x, c)
    });
    // x > 8 below y = 4, x > 15 above y = 8
    let outlet = field(|g, [x, y, _]| {
        let (c8, c4, c15) = (g.constant(8.0), g.constant(4.0), g.constant(15.0));
        let a = g.sub(c8, x);
        let b = g.sub(y, c4);
        let first = g.max(a, b);
        let a = g.sub(c15, x);
        let b = g.sub(c8, y);
        let second = g.max(a, b);
        g.min(first, second)
    });
    f.ports.push(ink_lbm::Port { name: "in".into(), region: inlet, drive: ink_lbm::Drive::Pressure(20.0) });
    f.ports.push(ink_lbm::Port { name: "out".into(), region: outlet, drive: ink_lbm::Drive::Pressure(0.0) });
    let sol = ink_lbm::solve(&f, &Ctx::new(0.0, vec![])).unwrap();
    assert!(sol.report.converged);
    let v: Vec<V3> = sol.mean_velocity.iter().map(|u| u.map(|c| c as f64)).collect();
    let g = Cells::from(&sol);
    let edge: Vec<f64> = sol.port_flow.iter().map(|q| q.1).collect();
    let (u, _) = faces(&g, &v, &edge);
    let mut lattice = vec![];
    for (lo, hi) in [(0, 4), (8, 12)] {
        let cells = || (lo..hi).flat_map(|y| (0..4).map(move |z| (y, z)));
        let slice: f64 = cells().map(|(y, z)| v[index([4, y, z], g.n)][0]).sum();
        // the faces between x cells 3 and 4
        let heat: f64 = cells().map(|(y, z)| u[0][index([3, y, z], g.n)]).sum();
        eprintln!("duct y {lo}..{hi}: the lattice's slice {slice:.3} mm^3/s, the heat's flow {heat:.3}");
        assert!((heat / slice - 1.0).abs() < 0.01, "duct y {lo}..{hi}: the heat carries {heat} mm^3/s, the lattice {slice}");
        lattice.push(slice);
    }
    assert!(lattice[0] > 1.5 * lattice[1], "the ducts' flows {lattice:?}");
}

/// A box periodic along x and z (16 x 4 x 4 mm, 1 mm cells), fluid below
/// y = 3 driven round by a body force along x, one pressure port across
/// it, and a solid cap above heated by 5 W: moving the port along x moves
/// nothing but the frame (the lattice reads 7.4726267 mm/s at most for
/// either). The heat closed every box face: it split the circulating
/// body at the seam, balanced its port's flow away, and dropped the
/// conduction across: the outlet read 46.2 C with the port at the seam,
/// 1.77e9 C with it in the middle, no warning. Its cells and faces are
/// now the lattice's (across periodic faces too). Needs an adapter.
#[test]
fn the_heat_crosses_periodic_faces_as_the_flow_does() {
    use ink_core::graph::UnOp;
    let mut out = vec![];
    for seam in [true, false] {
        let fluid = field(|g, [_, y, _]| {
            let c = g.constant(3.0);
            g.sub(y, c)
        });
        let mut f = ink_lbm::Setup::new(fluid, [0.0; 3], [16.0, 4.0, 4.0], 1.0, 0.001, 1000.0);
        f.faces[0] = [ink_lbm::Face::Periodic; 2];
        f.faces[2] = [ink_lbm::Face::Periodic; 2];
        f.speed = Some(20.0);
        f.accel = [10.0, 0.0, 0.0];
        // two cells across: at the seam (x < 1 and x > 15), or about x = 8
        let region = field(|g, [x, ..]| {
            if seam {
                let c = g.constant(1.0);
                let a = g.sub(x, c);
                let c = g.constant(15.0);
                let b = g.sub(c, x);
                g.min(a, b)
            } else {
                let c = g.constant(8.0);
                let a = g.sub(x, c);
                let a = g.un(UnOp::Abs, a);
                let c = g.constant(1.01);
                g.sub(a, c)
            }
        });
        f.ports.push(ink_lbm::Port { name: "p".into(), region, drive: ink_lbm::Drive::Pressure(0.0) });
        let solid = field(|g, [_, y, _]| {
            let c = g.constant(3.0);
            g.sub(c, y)
        });
        let ht = Heat { solid, k_solid: 167.0, k_fluid: 0.6, cp_fluid: 4186.0, inlet_temperature: 25.0, sources: vec![("chip".into(), field(|g, _| g.constant(-1.0)), 5.0)] };
        let s = solve(&Setup { flow: f, heat: Some(ht), names: vec![] }, &Ctx::new(0.0, vec![])).unwrap();
        let h = s.report.heat.as_ref().unwrap();
        eprintln!(
            "port at the seam {seam}: failure {:?}; largest speed {}; outlet {} C; {} W of 5 out; {} iterations",
            s.failure(),
            s.report.max_speed,
            h.outlet_temperature,
            h.power_out,
            h.iterations
        );
        assert!(s.failure().is_none(), "{:?}", s.failure());
        assert!((h.power_out - 5.0).abs() < 1e-6 * 5.0, "{} W of 5 out", h.power_out);
        out.push(h.outlet_temperature);
    }
    assert!((out[0] - out[1]).abs() < 1e-6 * out[0], "the outlet {} C with the port at the seam, {} in the middle", out[0], out[1]);
}

/// On a system with no solution (a graph Laplacian's, singular, its right
/// side not summing to nothing) BiCGSTAB's recursive residual can fall
/// below any tolerance while its iterate runs away: the residual it
/// reports is the true one, |b - A x| / |b|, which cannot fall below the
/// right side's part the operator cannot reach.
#[test]
fn the_heat_solve_reports_its_true_residual() {
    let n = 200;
    // a chain, insulated at both ends: (A x)_i = sum over neighbours (x_i - x_j)
    let apply = |x: &[f64], y: &mut [f64]| {
        for i in 0..n {
            let mut v = 0.0;
            if i > 0 {
                v += x[i] - x[i - 1];
            }
            if i + 1 < n {
                v += x[i] - x[i + 1];
            }
            y[i] = v;
        }
    };
    let precond = |r: &[f64]| r.iter().map(|v| v / 2.0).collect();
    let b: Vec<f64> = (0..n).map(|i| 1.0 + (i % 3) as f64).collect();
    let mut x = vec![0.0; n];
    let bn = dot(&b, &b).sqrt();
    let (_, res) = bicgstab(&apply, &precond, &b, &mut x, &vec![0; n], &[1e-9 * bn], 2000);
    let res = res[0] / bn;
    let mean = b.iter().sum::<f64>() / n as f64;
    let floor = mean * (n as f64).sqrt() / dot(&b, &b).sqrt();
    eprintln!("reported residual {res:e}; no x does better than {floor:e}");
    assert!(res >= 0.99 * floor, "reported {res:e}, below what any x reaches ({floor:e})");
}

#[test]
fn heat_linear_solve_is_independent_of_thread_count() {
    // A nonsymmetric, diagonally dominant operator with a known
    // solution. More than two reduction chunks, and a partial last one:
    // an unordered sum changes BiCGSTAB's trajectory between pools.
    let n = 16_387;
    let diagonal: Vec<f64> = (0..n).map(|i| 2.0 + 0.01 * (i % 5) as f64).collect();
    let want: Vec<f64> = (0..n).map(|i| (0.1 * i as f64).sin() + 0.1 * (i % 7) as f64).collect();
    let apply = |x: &[f64], y: &mut [f64]| {
        y.par_iter_mut().enumerate().for_each(|(i, v)| {
            *v = diagonal[i] * x[i];
            if i > 0 {
                *v -= 0.35 * x[i - 1];
            }
            if i + 1 < n {
                *v += 0.1 * x[i + 1];
            }
        });
    };
    let precond = |r: &[f64]| r.iter().zip(&diagonal).map(|(v, d)| v / d).collect();
    let mut b = vec![0.0; n];
    apply(&want, &mut b);
    let run = |threads| {
        rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap().install(|| {
            let mut x = vec![0.0; n];
            let bn = dot(&b, &b).sqrt();
            let (iterations, residual) = bicgstab(&apply, &precond, &b, &mut x, &vec![0; n], &[1e-12 * bn], 100);
            let residual = residual[0] / bn;
            assert!(residual <= 1e-12, "residual {residual:e}");
            let error = x.iter().zip(&want).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
            assert!(error < 1e-10, "solution error {error:e}");
            (iterations, residual.to_bits(), x)
        })
    };
    let baseline = run(1);
    for threads in [2, 4] {
        let got = run(threads);
        assert_eq!(got.0, baseline.0, "iterations with {threads} threads");
        assert_eq!(got.1, baseline.1, "residual with {threads} threads");
        for (i, (a, b)) in got.2.iter().zip(&baseline.2).enumerate() {
            assert_eq!(a.to_bits(), b.to_bits(), "solution[{i}] with {threads} threads");
        }
    }
}
