//! The stresses the lattice reads, and its walls' y+.

use super::*;

/// A pipe 20 cells across, its velocity inlet at Reynolds 5000: its
/// nodes' velocities have the planned mean and stresses. Whitened by the
/// planned factor M (u' = M v), the measured v's covariance is the
/// identity, averaged over the nodes and 30,000 steps.
#[test]
fn the_eddies_carry_the_stresses() {
    eddies_carry_the_stresses([1.0, 0.0, 0.0]);
}

/// (Its own test, so the two axes run at once.)
#[test]
fn the_eddies_carry_the_stresses_obliquely() {
    eddies_carry_the_stresses([0.5f64.sqrt(), 0.5f64.sqrt(), 0.0]);
}

/// The stress test along `axis` (oblique: the eddies cross the box's
/// side faces; made again at a uniform point of the box carried back
/// upstream, the eddies were denser where the box is longest along the
/// flow, the diagonal 1.093 / 1.066 / 1.040).
fn eddies_carry_the_stresses(axis: V3) {
    let u = 250.0; // mm/s: Reynolds 5000
    let mut st = pipe_along(20.0, 2.0, u, axis);
    st.ports[0].drive = Drive::Speed(u);
    let mut lb = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap();
    let (_, plan) = lb.gpu.port_velocities();
    let nodes: Vec<[f32; 24]> = plan.nodes.clone();
    assert!(plan.re_tau[0].is_some() && plan.re_tau[1].is_none(), "{:?}", plan.re_tau);
    let rec = |n: &[f32; 24]| n[7].to_bits() as usize;
    // M and its inverse per node
    let m: Vec<[[f64; 3]; 3]> = nodes.iter().map(|n| std::array::from_fn(|i| std::array::from_fn(|j| n[8 + 4 * i + j] as f64))).collect();
    let inv: Vec<[[f64; 3]; 3]> = m.iter().map(invert).collect();
    // the profile the plan gives brings, through the links, the speed
    // times the section's area (cells): sum W . mean = u A
    let c = lb.lattice.c();
    let brought = nodes.iter().map(|n| (0..3).map(|a| n[4 + a] as f64 * n[20 + a] as f64).sum::<f64>()).sum::<f64>() * c;
    let held = u * lb.sections.iter().filter(|s| s.port == 0).map(|s| s.area()).sum::<f64>() / (lb.lattice.dx * lb.lattice.dx);
    assert!((brought / held - 1.0).abs() < 1e-3, "planned link flux {brought} against {held}");
    let (mut cov, mut mean, mut samples, mut worst) = ([[0.0f64; 3]; 3], [0.0f64; 3], 0usize, 0.0f64);
    for _ in 0..300 {
        lb.run(100);
        let (v, _) = lb.gpu.port_velocities();
        // the port's flux through its links, the planned every step
        // (Poletto et al.'s rescaling; W . u a node, `inflow::plan`)
        let flux = |u: &dyn Fn(&[f32; 24]) -> [f64; 3]| nodes.iter().map(|n| (0..3).map(|a| u(n)[a] * n[20 + a] as f64).sum::<f64>()).sum::<f64>();
        let off = flux(&|n| v[rec(n)].map(|x| x as f64)) / flux(&|n| [n[4] as f64, n[5] as f64, n[6] as f64]) - 1.0;
        worst = worst.max(off.abs());
        for (k, n) in nodes.iter().enumerate() {
            let up: [f64; 3] = std::array::from_fn(|a| (v[rec(n)][a] - n[4 + a]) as f64);
            let w: [f64; 3] = std::array::from_fn(|i| (0..3).map(|j| inv[k][i][j] * up[j]).sum());
            for i in 0..3 {
                mean[i] += w[i];
                for j in 0..3 {
                    cov[i][j] += w[i] * w[j];
                }
            }
            samples += 1;
        }
    }
    let cov = cov.map(|r| r.map(|v| v / samples as f64));
    let mean = mean.map(|v| v / samples as f64);
    eprintln!("whitened inflow along {axis:.3?}, {} nodes, Re_tau {:.0}: mean {mean:.3?}, covariance {cov:.3?}", nodes.len(), lb.gpu.port_velocities().1.re_tau[0].unwrap());
    eprintln!("  the flux off the planned by at most {worst:.2e} a step");
    assert!(worst < 1e-5, "the flux is off by {worst:e}");
    for i in 0..3 {
        assert!(mean[i].abs() < 0.05, "mean {mean:?}");
        for j in 0..3 {
            let want = if i == j { 1.0 } else { 0.0 };
            assert!((cov[i][j] - want).abs() < 0.08, "covariance {cov:?}");
        }
    }
}

fn invert(m: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let d = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0]) + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    std::array::from_fn(|i| {
        std::array::from_fn(|j| {
            let (a, b) = ((j + 1) % 3, (j + 2) % 3);
            let (c, e) = ((i + 1) % 3, (i + 2) % 3);
            (m[a][c] * m[b][e] - m[a][e] * m[b][c]) / d
        })
    })
}

/// `water`'s flow, solved steady to 1e-6 at the speed scale `u` (mm/s).
fn developed(fluid: Tape, lo: V3, hi: V3, h: f64, g: V3, u: f64) -> (Setup, Solution) {
    let s = water(fluid, lo, hi, h, g, u);
    let sol = solve(&s, &Ctx::new(0.0, vec![])).unwrap_or_else(|e| panic!("{e}"));
    assert!(sol.report.converged, "not steady in {} steps", sol.report.steps);
    (s, sol)
}

/// A setup's wall records: node (mm) and `Wall`, those with a wall link.
fn walls_of(s: &Setup) -> Vec<(V3, Wall)> {
    let d = Domain::new(s, &Ctx::new(0.0, vec![])).unwrap();
    let [nx, ny, _] = d.dims;
    d.vox
        .rec
        .cell
        .iter()
        .zip(Wall::of(&d.vox.rec))
        .filter(|(_, w)| w.area > 0.0)
        .map(|(&c, w)| (geometry::node(s.lo, s.h, [c as usize % nx, (c as usize / nx) % ny, c as usize / (nx * ny)]), w))
        .collect()
}

/// A plane channel's first-node y+ is its stress's at the node: driven
/// by g, the stress at z from its middle is rho g z, so its nodes 9.5
/// cells from the middle (20 across, h 0.1 mm) read u_tau sqrt(g 0.95
/// mm), at the distance of its walls: 0.5 cell (half way) or 0.3 (the
/// walls 9.8 cells out). Every node alike. (Measured, AMD 8060S and RTX
/// 3090: within 1e-6. The wall's own stress, g a, is 1 / (1 - d / a) of
/// it: y+ 2.5% more half way.)
#[test]
fn a_channels_first_node_y_plus_is_its_stress_at_the_node() {
    let (h, g) = (0.1, 20.0);
    for q in [0.5, 0.3] {
        let a = (10.0 - (0.5 - q)) * h;
        let fluid = field(|gr, [_, _, z]| {
            let z = gr.un(UnOp::Abs, z);
            let c = gr.constant(a);
            gr.sub(z, c)
        });
        let (_, sol) = developed(fluid, [0.0, 0.0, -12.0 * h], [4.0 * h, 4.0 * h, 12.0 * h], h, [g, 0.0, 0.0], g * a * a / 2.0);
        let y = sol.report.bodies[0].y_plus.unwrap();
        let want = q * h * (g * 9.5 * h).sqrt();
        eprintln!("channel, walls {q} cell from the nodes: y+ {y:?} against {want:.6}");
        assert_eq!(y.unknown, 0);
        for v in [y.min, y.mean, y.max] {
            assert!((v / want - 1.0).abs() < 1e-4, "y+ {y:?} against {want:.6}");
        }
    }
}

/// The field outside (`out`) or inside a cylinder along x of radius r
/// about (y, z) = c.
fn cylinder(r: f64, c: [f64; 2], out: bool) -> Tape {
    field(|gr, [_, y, z]| {
        let p = [y, z];
        let s: Vec<_> = (0..2)
            .map(|k| {
                let o = gr.constant(c[k]);
                let d = gr.sub(p[k], o);
                gr.un(UnOp::Square, d)
            })
            .collect();
        let s = gr.add(s[0], s[1]);
        let l = gr.un(UnOp::Sqrt, s);
        let rr = gr.constant(r);
        if out { gr.sub(rr, l) } else { gr.sub(l, rr) }
    })
}

/// A round pipe off the grid (radius 2 mm, 8 cells, its axis 0.23 and
/// 0.11 mm off), driven along its axis: its nodes' y+ against
/// Hagen-Poiseuille's stress at each node, g rho / 2 at rho from the
/// axis, at the node's distance (`Wall::reach`), weighted alike (each
/// node's wall area): the stress at a curved staircase of interpolated
/// walls (measured, AMD 8060S: +0.057%; the distances' own error is
/// `a_nodes_distance_is_along_its_nearest_link`'s).
#[test]
fn a_pipes_first_node_y_plus_is_hagen_poiseuilles_at_its_nodes() {
    let (r, h, c, g) = (2.0, 0.25, [0.23, 0.11], 1.0);
    let w = r + 2.0 * h;
    let (s, sol) = developed(cylinder(r, c, false), [0.0, -w, -w], [4.0 * h, w, w], h, [g, 0.0, 0.0], g * r * r / 4.0);
    let y = sol.report.bodies[0].y_plus.unwrap();
    let (mut sum, mut area) = (0.0, 0.0);
    for (p, wall) in walls_of(&s) {
        let rho = (p[1] - c[0]).hypot(p[2] - c[1]);
        sum += wall.area * wall.reach.unwrap() * h * (g * rho / 2.0).sqrt();
        area += wall.area;
    }
    let want = sum / area;
    eprintln!("pipe off the grid: y+ {y:?}, Hagen-Poiseuille's at its nodes {want:.5} ({:+.5})", y.mean / want - 1.0);
    assert!(y.unknown == 0 && (y.mean / want - 1.0).abs() < 0.002, "mean y+ {:.5} against {want:.5}", y.mean);
}

/// A node's distance is its nearest wall crossing along a link: exact
/// where a link is normal to the wall, never under the true one, and
/// over a plane wall at most sqrt 2 of it (a node nearly a cell from a
/// wall a little off an axis, which only a diagonal link reaches;
/// sampled over every normal); a wall facing (1, 1, 1) reads sqrt(3/2)
/// at every node (+22.5%), one facing (1, 2, 0) +5.4%. Planes facing
/// (0, 0, 1), (0, 1, 1), (1, 1, 1), (1, 2, 0), (1, 2, 3); and outside a
/// cylinder of radius 2.0001 and 2 (before the fix a nearly tangent
/// link's tangent plane read the node at (2, 1), 0.236 out, 0.0098 and 3e-8
/// away).
#[test]
fn a_nodes_distance_is_along_its_nearest_link() {
    let h = 1.0;
    for n in [[0.0, 0.0, 1.0], [0.0, 1.0, 1.0], [1.0, 1.0, 1.0], [1.0, 2.0, 0.0], [1.0, 2.0, 3.0]] {
        let k = 1.0 / ink_core::v3::norm(n);
        let n = n.map(|v| v * k);
        // fluid below the plane n . p = 0.3
        let f = field(|gr, [x, y, z]| {
            let t: Vec<_> = [x, y, z]
                .iter()
                .zip(n)
                .map(|(v, a)| {
                    let a = gr.constant(a);
                    gr.mul(*v, a)
                })
                .collect();
            let s = gr.add(t[0], t[1]);
            let s = gr.add(s, t[2]);
            let c = gr.constant(0.3);
            gr.sub(s, c)
        });
        let mut s = water(f, [-4.0; 3], [4.0; 3], h, [0.0; 3], 1.0);
        s.faces = [[Face::Wall; 2]; 3];
        let (mut worst, mut best) = (0.0f64, f64::INFINITY);
        // (away from the box's faces, which close links half way)
        for (p, w) in walls_of(&s).into_iter().filter(|(p, _)| p.iter().all(|v| v.abs() < 2.6)) {
            let true_d = 0.3 - ink_core::v3::dot(p, n);
            let ratio = w.reach.unwrap() / true_d;
            worst = worst.max(ratio);
            best = best.min(ratio);
        }
        eprintln!("a plane facing {n:.3?}: distances {best:.6}-{worst:.6} of the true");
        assert!(best > 1.0 - 1e-6 && worst < 2f64.sqrt() + 1e-6, "facing {n:?}: {best}-{worst} of the true distance");
        if n[2] == 1.0 {
            assert!((worst - 1.0).abs() < 1e-6, "a plane along the grid: {worst}");
        }
    }
    for r in [2.0001, 2.0] {
        // nodes on the integers
        let s = water(cylinder(r, [0.0, 0.0], true), [-0.5, -5.5, -5.5], [0.5, 5.5, 5.5], 1.0, [0.0; 3], 1.0);
        let (mut worst, mut best, mut at) = (0.0f64, f64::INFINITY, None);
        for (p, w) in walls_of(&s) {
            let true_d = p[1].hypot(p[2]) - r;
            let ratio = w.reach.unwrap() / true_d;
            (worst, best) = (worst.max(ratio), best.min(ratio));
            if (p[1] - 2.0).abs() < 1e-9 && (p[2] - 1.0).abs() < 1e-9 {
                at = Some((w.reach.unwrap(), true_d));
            }
        }
        eprintln!("outside a cylinder of radius {r}: distances {best:.4}-{worst:.4} of the true; the node at (2, 1): {at:?}");
        assert!(at.is_some_and(|(d, t)| d >= t && d < 1.2 * t), "the node at (2, 1): {at:?}");
        assert!(best > 0.999 && worst < 2f64.sqrt(), "radius {r}: {best}-{worst} of the true distance");
    }
}

/// Walls each reported at its own distance: a CSG edge
/// whose field is scaled (min(-y, -z) and min(-100 y, -z): the node at
/// (0.5, 0.5) is 0.707 from the edge either way), a wall where the
/// field's gradient is 0 (z^3), a wall at a periodic seam (x - 4.2 on x
/// from 0.1 to 8.1, periodic), and a sheet thinner than a cell (0.05 -
/// |z - 0.8|, its near nodes 0.25 and 0.65 from it).
#[test]
fn every_wall_is_reported_at_its_own_distance() {
    let edge = |k: f64| {
        field(move |gr, [_, y, z]| {
            let ky = gr.constant(-k);
            let a = gr.mul(y, ky);
            let b = gr.un(UnOp::Neg, z);
            gr.min(a, b)
        })
    };
    let at = |s: &Setup, q: V3| walls_of(s).into_iter().find(|(p, _)| ink_core::v3::norm(ink_core::v3::sub(*p, q)) < 1e-9).map(|(_, w)| w);
    let corner: Vec<Wall> = [1.0, 100.0].map(|k| at(&water(edge(k), [0.0, -2.0, -2.0], [1.0, 2.0, 2.0], 1.0, [0.0; 3], 1.0), [0.5, 0.5, 0.5]).unwrap()).to_vec();
    eprintln!("a CSG edge, its field as written and x100: {corner:?}");
    for w in &corner {
        assert!((w.reach.unwrap() - 0.5f64.hypot(0.5)).abs() < 1e-6 && w.area == corner[0].area, "{corner:?}");
    }
    // z^3: fluid below z = 0, driven along x
    let cube = field(|gr, [_, _, z]| {
        let sq = gr.un(UnOp::Square, z);
        gr.mul(z, sq)
    });
    let (s, sol) = developed(cube, [0.0, 0.0, -3.0], [2.0, 2.0, 0.5], 0.5, [1.0, 0.0, 0.0], 1.0);
    let y = sol.report.bodies[0].y_plus.unwrap();
    let near = walls_of(&s).into_iter().filter(|(p, _)| (p[2] + 0.25).abs() < 1e-9).collect::<Vec<_>>();
    eprintln!("z^3: y+ {y:?}, {} wall nodes 0.25 from z = 0", near.len());
    assert!(y.unknown == 0 && y.mean > 0.0 && !near.is_empty() && near.iter().all(|(_, w)| (w.reach.unwrap() * 0.5 - 0.25).abs() < 1e-6));
    // a seam: fluid from 0.1 to 4.2 along x, its other wall where x wraps
    let seam = field(|gr, [x, _, _]| {
        let c = gr.constant(4.2);
        gr.sub(x, c)
    });
    let s = water(seam, [0.1, 0.0, 0.0], [8.1, 1.0, 1.0], 1.0, [0.0; 3], 1.0);
    let reach: Vec<(f64, f64)> = walls_of(&s).into_iter().map(|(p, w)| (p[0], w.reach.unwrap())).collect();
    eprintln!("a periodic seam: (x, distance) {reach:?}");
    assert!(reach.iter().any(|(x, d)| (x - 0.6).abs() < 1e-9 && (d - 0.5).abs() < 1e-6), "the seam's wall: {reach:?}");
    assert!(reach.iter().any(|(x, d)| (x - 3.6).abs() < 1e-9 && (d - 0.6).abs() < 1e-6), "the plain wall: {reach:?}");
    // a thin sheet across z
    let sheet = field(|gr, [_, _, z]| {
        let c = gr.constant(0.8);
        let d = gr.sub(z, c);
        let a = gr.un(UnOp::Abs, d);
        let t = gr.constant(0.05);
        gr.sub(t, a)
    });
    let mut s = water(sheet, [0.0, 0.0, -2.0], [1.0, 1.0, 3.0], 1.0, [1.0, 0.0, 0.0], 1.0);
    s.faces[2] = [Face::Wall; 2];
    let reach: Vec<(f64, f64)> = walls_of(&s).into_iter().map(|(p, w)| (p[2], w.reach.unwrap())).collect();
    eprintln!("a thin sheet: (z, distance) {reach:?}");
    assert!(reach.iter().any(|(z, d)| (z - 0.5).abs() < 1e-9 && (d - 0.25).abs() < 1e-6), "{reach:?}");
    assert!(reach.iter().any(|(z, d)| (z - 1.5).abs() < 1e-9 && (d - 0.65).abs() < 1e-6), "{reach:?}");
}

/// Fluid at rest under a body force, the pressure balancing it (between
/// plane walls half way from their nodes, 20 cells apart, the
/// acceleration across them), has no stress: to fp32's round-off, against
/// the stress the same acceleration drives along the walls (measured:
/// 1.0e-8 of it on an AMD 8060S). Run 20,000
/// steps (2.5 diffusion times across) and averaged over 1,000 (a solve
/// at rest is never steady to 1e-6 of its own round-off). (With the
/// walls 0.3 cell from the nodes the lattice is not at rest: interpolated
/// walls off the grid under a body force drive a spurious flow, 1.6e-3
/// mm/s here, and the report reads its stress, 1.5e-4 of the driven
/// one's.)
#[test]
fn a_fluid_at_rest_under_a_body_force_has_no_stress() {
    let fluid = field(|gr, [_, _, z]| {
        let a = gr.un(UnOp::Abs, z);
        let c = gr.constant(10.0);
        gr.sub(a, c)
    });
    let s = water(fluid, [0.0, 0.0, -12.0], [4.0, 4.0, 12.0], 1.0, [0.0, 0.0, 1.0], 1.0);
    let mut lb = Lbm::new(&s, &Ctx::new(0.0, vec![])).unwrap();
    lb.run(20_000);
    lb.reset_means();
    for _ in 0..50 {
        lb.run(20);
        lb.sample();
    }
    let y = lb.y_plus(false)[0].unwrap();
    // the y+ the same g gives along the walls: rho g 9.5 at the nodes
    let driven = 0.5 * 9.5f64.sqrt();
    let stress = (y.max / driven).powi(2);
    eprintln!("at rest under g across its walls: y+ {y:?}; stress {stress:.2e} of the driven");
    assert!(y.unknown == 0 && stress < 1e-7, "{y:?}: {stress:.2e} of the driven stress");
}

/// A sheet thinner than a cell between two channels driven alike, one 10
/// cells across and one 6.6: each side's nodes read their own channel's
/// stress (rho g times the distance from its middle: 4.5 and 3 cells),
/// nothing of the other side's, a cell away across the sheet.
#[test]
fn each_side_of_a_thin_wall_reads_its_own_stress() {
    let (h, g) = (0.1, 20.0);
    // in cells: walls at z 0 and 10 (half way from the nodes), the sheet
    // to 10.2, the narrow channel's wall at 16.8 (0.3 cell from its nodes)
    let fluid = field(|gr, [_, _, z]| {
        let k = gr.constant(1.0 / h);
        let zz = gr.mul(z, k);
        let lo = gr.un(UnOp::Neg, zz);
        let top = gr.constant(16.8);
        let hi = gr.sub(zz, top);
        let m = gr.constant(10.1);
        let d = gr.sub(zz, m);
        let d = gr.un(UnOp::Abs, d);
        let t = gr.constant(0.1);
        let sheet = gr.sub(t, d);
        let a = gr.max(lo, hi);
        gr.max(a, sheet)
    });
    let (_, sol) = developed(fluid, [0.0, 0.0, -2.0 * h], [4.0 * h, 4.0 * h, 19.0 * h], h, [g, 0.0, 0.0], g * 0.25 / 2.0);
    let want = [0.5 * h * (g * 4.5 * h).sqrt(), 0.3 * h * (g * 3.0 * h).sqrt()];
    let mut got: Vec<YPlus> = sol.report.bodies.iter().filter_map(|b| b.y_plus).collect();
    got.sort_by(|a, b| b.mean.total_cmp(&a.mean));
    eprintln!("either side of a thin sheet: y+ {got:?} against {want:.6?}");
    assert_eq!(got.len(), 2, "{got:?}");
    for (y, w) in got.iter().zip(want) {
        for v in [y.min, y.mean, y.max] {
            assert!((v / w - 1.0).abs() < 1e-4, "y+ {y:?} against {w:.6}");
        }
    }
}

/// A gap one node across (|z| < 0.6 cell) is reported with its walls'
/// y+, not dropped (its node's pushes cancel: it was once left
/// out; its wall area is two faces), at its walls' true distance, 0.6
/// cell, and with a y+ small against what the walls' own stress, rho g
/// times the half gap, gives there. Its node is the gap's middle, where
/// the flow has no strain; what it reads is the lattice's, between walls
/// under a body force, not a stress the flow has (measured, AMD 8060S:
/// y+ 0.0866 at tau 1 (speed scale 0.2), 0.0403 at tau 0.8 (0.5), against
/// the walls' 0.465).
#[test]
fn a_gap_one_node_across_reports_its_y_plus() {
    let fluid = field(|gr, [_, _, z]| {
        let a = gr.un(UnOp::Abs, z);
        let c = gr.constant(0.6);
        gr.sub(a, c)
    });
    // nu 1 mm^2/s, g 1 mm/s^2, cells of 1 mm: the walls' stress g 0.6
    let walls = 0.6 * 0.6f64.sqrt();
    for u in [0.2, 0.5] {
        let (s, sol) = developed(fluid.clone(), [0.0, 0.0, -2.5], [4.0, 4.0, 2.5], 1.0, [1.0, 0.0, 0.0], u);
        let y = sol.report.bodies[0].y_plus.unwrap();
        let reach: Vec<f64> = walls_of(&s).iter().map(|(_, w)| w.reach.unwrap()).collect();
        eprintln!("a gap one node across, tau {:.3}: y+ {y:?} (the walls' {walls:.3}); distances {reach:?}", sol.report.lattice.unwrap().tau);
        assert!(y.unknown == 0 && reach.iter().all(|d| (d - 0.6).abs() < 1e-6), "{y:?}, distances {reach:?}");
        assert!(y.max < 0.25 * walls, "{y:?} against the walls' {walls}");
    }
}

/// Fluid accelerating uniformly under a body force, with no walls (along
/// (1, 2, 0), periodic along x and y between free-slip faces, which a
/// uniform flow along them passes as it is; every record keeping its
/// node's stress), reads no stress in any component. Its non-equilibrium
/// is -(F u + u F) / 2 (Guo's forcing at the velocity with half the
/// force), which the stress's +(F u + u F) / 2 takes out. The bar tells
/// the two signs of that term apart: under a hundredth of (1 - om / 2)
/// |F u + u F|, what the other sign reads (2.78e-7
/// against 1.7e-19 replayed on the CPU); it is not a bound on round-off.
/// Measured (AMD 8060S): 5.7e-10, 1.2e-3 of it.
#[test]
fn a_flow_with_no_strain_has_no_stress() {
    let fluid = field(|gr, _| gr.constant(-1.0));
    let mut s = water(fluid, [0.0; 3], [4.0; 3], 1.0, [0.004, 0.008, 0.0], 1.0);
    s.faces[2] = [Face::Slip; 2];
    let mut d = Domain::new(&s, &Ctx::new(0.0, vec![])).unwrap();
    for b in d.vox.rec.wall_port.iter_mut() {
        *b |= 1;
    }
    let mut lb = Lbm::on(&s, d, None, None).unwrap();
    lb.run(2000);
    lb.reset_means();
    lb.sample();
    let l = lb.lattice;
    let f = s.accel.map(|a| a * l.dt * l.dt / l.dx);
    let u = lb.fields(false).0[0].map(|v| v as f64 / l.c());
    let scale = (1.0 - 0.5 / l.tau) * 2.0 * ink_core::v3::norm(f) * ink_core::v3::norm(u);
    let worst = lb
        .gpu
        .records()
        .iter()
        .flat_map(|m| {
            let [xx, yy, ..] = m.stress;
            m.stress.into_iter().chain([-(xx + yy)]).map(|v| (v as f64).abs())
        })
        .fold(0.0, f64::max);
    eprintln!("uniform acceleration: velocity {u:?} (lattice), stress at most {worst:.2e}, {:.2e} of (1 - om/2)|Fu + uF| = {scale:.2e}", worst / scale);
    assert!(lb.boundary_cells > 0 && worst < 1e-2 * scale, "stress {worst:.2e} in a flow with no strain ({scale:.2e} with the other sign)");
}
