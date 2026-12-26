//! The heat solve on small grids: exchangers, strips and squares, and how its iterations settle.

use super::*;

/// Cells of 1 mm in an nx x ny x 1 box: `fluid`, the faces along x
/// `open` (by the cell below), and no ports.
fn cells(n: [usize; 3], fluid: Vec<bool>, open_x: Vec<bool>) -> Cells {
    let total = fluid.len();
    Cells { n, h: 1.0, o: [0.0; 3], periodic: [false; 3], fluid, port: vec![false; total], open: [open_x, vec![false; total], vec![false; total]] }
}

/// A conjugate counterflow exchanger, nx x 5 cells of 1 mm: passages in
/// rows 1 and 3 at `speed` and -1.5 `speed` mm/s, solid between and
/// round them, a 1 W heater on row 0 at 3 < x < 8. Solved to `tol`.
fn exchanger(nx: usize, speed: f64, k_fluid: f64, k_solid: f64, tol: f64) -> (Vec<f64>, HeatReport) {
    let ny = 5;
    let total = nx * ny;
    let fluid: Vec<bool> = (0..total).map(|i| i / nx == 1 || i / nx == 3).collect();
    let open_x: Vec<bool> = (0..total).map(|i| fluid[i] && i % nx < nx - 1).collect();
    let g = cells([nx, ny, 1], fluid, open_x);
    let (mut u, mut source) = (vec![vec![0.0; total]; 3], vec![0.0; total]);
    for (y, v) in [(1, speed), (3, -1.5 * speed)] {
        for x in 0..nx - 1 {
            u[0][x + nx * y] = v;
        }
        source[nx * y] = v;
        source[nx * y + nx - 1] = -v;
    }
    let ht = Heat {
        solid: field(|g, _| g.constant(-1.0)),
        k_solid,
        k_fluid,
        cp_fluid: 1000.0,
        inlet_temperature: 25.0,
        // |x - 5.5| < 2.4 below y = 1
        sources: vec![(
            "heater".into(),
            field(|g, [x, y, _]| {
                use ink_core::graph::UnOp;
                let c = g.constant(5.5);
                let d = g.sub(x, c);
                let d = g.un(UnOp::Abs, d);
                let w = g.constant(2.4);
                let a = g.sub(d, w);
                let one = g.constant(1.0);
                let b = g.sub(y, one);
                g.max(a, b)
            }),
            1.0,
        )],
    };
    heat(&g, &ht, &Ctx::new(0.0, vec![]), &u, &source, 1000.0, tol).unwrap()
}

/// The exchanger 16 cells long at 80 and -120 mm/s, k 10 in the fluid
/// and 18.5 in the solid. Its corrections contract slowly where the
/// passages trade heat, and two successive changes do not tell how far
/// is left: a stop at rho / (1 - rho) times the last change within 1e-4
/// of the rise (0.0021 C) left a fluid cell 0.0038 C short, and one at
/// the last change within it (each solve to 1e-9) 0.0048 C after 6
/// corrections. Settled to its tolerance, the whole equation's residual,
/// the answer is where further corrections leave it: within 1e-6 of its
/// rise of the answer settled to 1e-13.
#[test]
fn a_counterflow_exchanger_settles_where_further_corrections_leave_it() {
    let (t, r) = exchanger(16, 80.0, 10.0, 18.5, HEAT_TOL);
    let (want, _) = exchanger(16, 80.0, 10.0, 18.5, 1e-13);
    let rise = want.iter().fold(0.0f64, |m, v| m.max(v - 25.0));
    let off = t.iter().zip(&want).fold(0.0f64, |m, (a, b)| m.max((a - b).abs()));
    eprintln!("{} corrections, residual {:e}: {off:e} C from the answer settled to 1e-13 (rise {rise} C)", r.corrections, r.residual);
    assert!(r.solved && r.settled && r.residual <= HEAT_TOL, "{r:?}");
    assert!(off <= 1e-6 * rise, "{off:e} C off, rise {rise} C");
}

/// The exchanger 32 cells long at 20 and -30 mm/s, k 3 in the fluid and
/// 50 in the solid. Each correction's solve stopped at the answer's
/// tolerance, so the residual the next began from was that plus what
/// the correction changed: it sat at 1.27e-6 for 1000 corrections and
/// failed, as a pipe of air in an aluminium sleeve did on 0.5 mm cells
/// (3 placements in 4, at 1.1e-5). Of 300 exchangers (6 lengths, 10
/// speeds, 5 pairs of k) 2 failed so and the rest settled just under
/// 1e-6; each solve to 1% of its start, all settle, in 36% fewer
/// corrections and 25% more iterations.
#[test]
fn a_solve_leaves_its_corrections_room() {
    let (_, r) = exchanger(32, 20.0, 3.0, 50.0, HEAT_TOL);
    eprintln!("{} corrections, {} iterations, residual {:e}", r.corrections, r.iterations, r.residual);
    assert!(r.settled && r.residual <= HEAT_TOL && r.corrections < 100, "{r:?}");
}

/// The exchanger 64 cells long at 160 and -240 mm/s, k 0.1 in the
/// fluid and 167 in the solid: its first solve breaks down (alpha
/// infinite after 106 iterations). A block that broke down was
/// stopped there, its true residual 0.618 against 0.00447, and the
/// solve failed (master's one solve over the grid solved it); it
/// restarts from its true residual now.
#[test]
fn a_solve_that_breaks_down_restarts_from_its_true_residual() {
    let (_, r) = exchanger(64, 160.0, 0.1, 167.0, HEAT_TOL);
    eprintln!("{} corrections, {} iterations, residual {:e}", r.corrections, r.iterations, r.residual);
    assert!(r.settled && r.residual <= HEAT_TOL, "{r:?}");
}

/// Two blocks of two cells, solved together: one a Laplacian with no
/// solution (insulated, its sources not summing to 0), whose solve
/// breaks down; the other [[2, -1], [-1, 2]] x = [1, 0]. The healthy one
/// solves as it does alone, to [2/3, 1/3]: no value of the broken one
/// crosses (with the broken one's infinite alpha reaching the shared
/// V-cycle, 0 x NaN across the cut face took the healthy one's step,
/// and its residual stayed 1).
#[test]
fn a_block_that_breaks_down_reaches_no_other() {
    let n = [2, 2, 1];
    let apply = |x: &[f64], y: &mut [f64]| {
        y[0] = x[0] - x[1];
        y[1] = x[1] - x[0];
        y[2] = 2.0 * x[2] - x[3];
        y[3] = 2.0 * x[3] - x[2];
    };
    let solve = |block: Vec<u32>, cf: Vec<f32>, b: Vec<f64>| {
        let blocks = block.iter().filter(|k| **k != u32::MAX).count() / 2;
        let mg = BlockMg::new(n, [cf, vec![0.0; 4], vec![0.0; 4]], vec![1e-12; 4], block.clone());
        let mut x = vec![0.0; 4];
        let (_, res) = bicgstab(&apply, &|r: &[f64]| mg.vcycle(r), &b, &mut x, &block, &vec![1e-9; blocks], 20);
        (x, res)
    };
    let (both, res) = solve(vec![0, 0, 1, 1], vec![0.0, 1.0, 0.0, 1.0], vec![1.0, 1.0, 1.0, 0.0]);
    let (alone, _) = solve(vec![u32::MAX, u32::MAX, 0, 0], vec![0.0, 0.0, 0.0, 1.0], vec![0.0, 0.0, 1.0, 0.0]);
    eprintln!("together {both:?} (residuals {res:?}); alone {alone:?}");
    assert!(res[1] <= 1e-9 && (both[2] - 2.0 / 3.0).abs() < 1e-12 && (both[3] - 1.0 / 3.0).abs() < 1e-12, "{both:?}");
    assert_eq!((both[2].to_bits(), both[3].to_bits()), (alone[2].to_bits(), alone[3].to_bits()));
}

/// A square duct 4 x 4 cells of water (0.5 mm cells) in an 8 x 8
/// aluminium block 800 cells long, plug flow at 1 m/s (cell Peclet
/// number 3,481), heated on top. With the multigrid alone as its
/// preconditioner each solve ran its 2000 iterations and ended further
/// off than it began (the first at 1.5e6 times its start), and the
/// corrections ran away to 1e154: refused after 20-25 minutes (and,
/// since a solve returns no further off than it began, after its first
/// solve, 5 s). With its DILU sweep: settled in 11 corrections, 18
/// iterations, 0.1 s on a desktop workstation.
#[test]
fn a_long_fast_passage_settles() {
    let (nx, h) = (800, 0.5);
    let n = [nx, 8, 8];
    let total = nx * 64;
    let water = |q: [usize; 3]| (2..6).contains(&q[1]) && (2..6).contains(&q[2]);
    let fluid: Vec<bool> = (0..total).map(|l| water(ijk(l, n))).collect();
    let open = std::array::from_fn(|a| {
        (0..total)
            .map(|l| {
                let mut q = ijk(l, n);
                q[a] += 1;
                fluid[l] && q[a] < n[a] && water(q)
            })
            .collect()
    });
    let g = Cells { n, h, o: [0.0; 3], periodic: [false; 3], fluid: fluid.clone(), port: vec![false; total], open };
    let (mut u, mut source) = (vec![vec![0.0; total]; 3], vec![0.0; total]);
    for l in (0..total).filter(|&l| fluid[l]) {
        match ijk(l, n)[0] {
            0 => source[l] = 1000.0 * h * h,
            x if x + 1 == nx => source[l] = -1000.0 * h * h,
            _ => {}
        }
        if ijk(l, n)[0] + 1 < nx {
            u[0][l] = 1000.0;
        }
    }
    let ht = Heat {
        solid: field(|g, _| g.constant(-1.0)),
        k_solid: 167.0,
        k_fluid: 0.6,
        cp_fluid: 4184.06,
        inlet_temperature: 25.0,
        // the top layer of cells, z > 3.5 mm
        sources: vec![(
            "top".into(),
            field(|g, [_, _, z]| {
                let c = g.constant(3.5);
                g.sub(c, z)
            }),
            10.0,
        )],
    };
    let (_, r) = heat(&g, &ht, &Ctx::new(0.0, vec![]), &u, &source, 998.207, HEAT_TOL).unwrap();
    let imbalance = (r.power_in - r.power_out) / r.power_in;
    eprintln!("{} corrections, {} iterations, residual {:e}, imbalance {imbalance:e}", r.corrections, r.iterations, r.residual);
    assert!(r.solved && r.settled && r.residual <= HEAT_TOL && r.iterations < 100, "{r:?}");
    assert!(imbalance.abs() <= r.residual * (total as f64).sqrt(), "{r:?}");
}

/// Upwind advection down a chain of 200 cells, A = I - S,
/// unpreconditioned: BiCGSTAB's iterate runs away from the answer, its
/// true residual 1.2e17 times where it began after 20 iterations. A
/// solve that ends further off than it began returns where it began.
#[test]
fn a_solve_returns_no_further_off_than_it_began() {
    let n = 200;
    let apply = |x: &[f64], y: &mut [f64]| {
        for i in 0..n {
            y[i] = x[i] - if i > 0 { x[i - 1] } else { 0.0 };
        }
    };
    let b: Vec<f64> = (0..n).map(|i| 1.0 + (i % 3) as f64).collect();
    let x0: Vec<f64> = (0..n).map(|i| 0.5 * i as f64).collect();
    let mut x = x0.clone();
    let mut r = vec![0.0; n];
    apply(&x0, &mut r);
    let r: Vec<f64> = r.iter().zip(&b).map(|(r, b)| b - r).collect();
    let began = seg_norm(&r, &vec![0; n], 1)[0];
    let (_, res) = bicgstab(&apply, &|r: &[f64]| r.to_vec(), &b, &mut x, &vec![0; n], &[1e-9 * began], 20);
    eprintln!("began at {began:e}, ended at {:e}", res[0]);
    assert!(res[0] <= began && x == x0, "{res:?}");
}

/// Passages of 2 fluid cells under 2 heated solid cells, each its own
/// block (an empty row between): solved together, every block steps in
/// the same sweep, so the iterations (each a sweep of every cell) do not
/// grow with their number (6 at each; with the multigrid alone, whose
/// aggregates meet each block at its own offset, 29, 33, 33), and the
/// work is O(cells): 4x from 512 to 2,048 blocks, where a solve per
/// block over the whole grid is 16x. (Each
/// block solved over the whole grid took 13.7, 56 and 249 ms for 512,
/// 1,024 and 2,048 such blocks with nothing to solve.)
#[test]
fn many_blocks_cost_what_their_cells_do() {
    let run = |blocks: usize| {
        let n = [2, 3 * blocks, 1];
        let total = 6 * blocks;
        let row = |i: usize| i / 2 % 3;
        let fluid: Vec<bool> = (0..total).map(|i| row(i) == 0).collect();
        let open_x: Vec<bool> = (0..total).map(|i| fluid[i] && i % 2 == 0).collect();
        let g = cells(n, fluid, open_x);
        let (mut u, mut source) = (vec![vec![0.0; total]; 3], vec![0.0; total]);
        for b in 0..blocks {
            u[0][6 * b] = 10.0;
            source[6 * b] = 10.0;
            source[6 * b + 1] = -10.0;
        }
        // solid: the row above each passage (1 < y mod 3 < 2), heated
        let ht = Heat {
            solid: field(|g, [_, y, _]| {
                use ink_core::graph::UnOp;
                let (three, third) = (g.constant(3.0), g.constant(1.0 / 3.0));
                let q = g.mul(y, third);
                let f = g.un(UnOp::Floor, q);
                let m = g.mul(f, three);
                let r = g.sub(y, m);
                let c = g.constant(1.5);
                let d = g.sub(r, c);
                let d = g.un(UnOp::Abs, d);
                let h = g.constant(0.4);
                g.sub(d, h)
            }),
            k_solid: 1.0,
            k_fluid: 0.6,
            cp_fluid: 1000.0,
            inlet_temperature: 25.0,
            sources: vec![("heat".into(), field(|g, _| g.constant(-1.0)), blocks as f64)],
        };
        let (t, r) = heat(&g, &ht, &Ctx::new(0.0, vec![]), &u, &source, 1000.0, HEAT_TOL).unwrap();
        assert!(r.solved && r.settled, "{r:?}");
        assert!(t.iter().any(|v| *v > 25.0), "nothing heated");
        r.iterations
    };
    let its: Vec<usize> = [512, 1024, 2048].map(run).to_vec();
    eprintln!("512, 1024, 2048 blocks: {its:?} iterations");
    let work = |k: usize| its[k] as f64 * (512 << k) as f64;
    assert!(its[0] > 0 && work(2) <= 5.0 * work(0), "{its:?}");
}

/// A 2 x 2 grid, one passage of two fluid cells at 10 mm/s under two
/// of solid, all of it heated by `power` W.
fn square(power: f64) -> (Vec<f64>, HeatReport) {
    let g = cells([2, 2, 1], vec![true, true, false, false], vec![true, false, false, false]);
    let u = vec![vec![10.0, 0.0, 0.0, 0.0], vec![0.0; 4], vec![0.0; 4]];
    let source = [10.0, -10.0, 0.0, 0.0];
    let ht = Heat {
        solid: field(|g, _| g.constant(-1.0)),
        k_solid: 1.0,
        k_fluid: 0.6,
        cp_fluid: 1000.0,
        inlet_temperature: 25.0,
        sources: vec![("heater".into(), field(|g, _| g.constant(-1.0)), power)],
    };
    heat(&g, &ht, &Ctx::new(0.0, vec![]), &u, &source, 1000.0, HEAT_TOL).unwrap()
}

/// A rod of 1 mm cells from a heater to a cooled cell, cut by a gap 0.3 mm wide between two cells' middles:
/// the gap's still fluid carries the heat in series with the rod, wherever between the middles it lies. It
/// once conducted as the rod's metal, for no cell's middle lies in it.
#[test]
fn a_gap_no_cell_lies_in_does_not_conduct_as_metal() {
    // Six cells: fluid flowing across (z, through one cell) at the rod's far end cools it.
    let n = [7, 2, 1];
    let rise = |gap: Option<f64>| {
        let fluid: Vec<bool> = (0..14).map(|l| l % 7 == 6).collect();
        let mut g = cells(n, fluid, vec![false; 14]);
        g.open[1][6] = true;
        let (mut u, mut source) = (vec![vec![0.0; 14]; 3], vec![0.0; 14]);
        (u[1][6], source[6], source[13]) = (1000.0, 1000.0, -1000.0);
        let solid = field(|g, [x, _, _]| match gap {
            None => g.constant(-1.0),
            Some(at) => {
                let (lo, hi) = (g.constant(at), g.constant(at + 0.3));
                let (a, b) = (g.sub(x, lo), g.sub(hi, x));
                g.min(a, b)
            }
        });
        let heater = field(|g, [x, _, _]| {
            let one = g.constant(1.0);
            g.sub(x, one)
        });
        let ht = Heat { solid, k_solid: 200.0, k_fluid: 0.6, cp_fluid: 4000.0, inlet_temperature: 25.0, sources: vec![("heater".into(), heater, 1.0)] };
        heat(&g, &ht, &Ctx::new(0.0, vec![]), &u, &source, 1000.0, HEAT_TOL).unwrap().0[0]
    };
    // 1 W through 2 mm2 of 0.3 mm at 0.6 W/(m K), less the metal it replaces.
    let want = 0.3 / 2.0 * (1.0 / 0.6e-3 - 1.0 / 200e-3);
    let whole = rise(None);
    for at in [2.55, 2.85, 3.1] {
        let more = rise(Some(at)) - whole;
        assert!((more - want).abs() < 1e-3 * want, "a gap at {at}: {more} C more, not {want}");
    }
}

/// 1e155 W: its residuals' squares overflow. Summed plainly, every norm
/// was infinite, inf <= inf passed and inf / inf (NaN) dropped out of
/// the largest: solved, settled, residual 0, 25 C everywhere, 0 W
/// carried out. Now norms are scaled (as dnrm2), a norm or ratio not
/// finite never passes, and each block's rise is solved over its
/// largest source (a power of 2, exact): 1e155 W solves as 1 W does.
/// 1e-155 W solves too, but its rise rounds away against 25 C, and the
/// answer is judged on the temperatures returned: refused.
#[test]
fn a_heat_whose_squares_overflow_solves_as_any_other() {
    let (_, one) = square(1.0);
    let (_, r) = square(1e155);
    eprintln!("1e155 W: {r:?}");
    assert!(r.settled && r.residual <= HEAT_TOL && (r.power_out / 1e155 / one.power_out - 1.0).abs() < 1e-9 && r.iterations == one.iterations, "{r:?}");
    assert!((one.power_in - one.power_out).abs() <= 2.0 * one.residual * one.power_in, "{one:?}");
    assert!(((r.max_solid.0 - 25.0) / 1e155 / (one.max_solid.0 - 25.0) - 1.0).abs() < 1e-9, "{r:?}");
    let (_, r) = square(1e-155);
    assert!(!r.settled, "{r:?}");
}

/// [[2, -1], [-1, 2]] x = [1, 1] from 0: the alpha half-step is exact
/// (s = 0, so omega is 0 / 0). It was taken for a breakdown and thrown
/// away, the block stopped at 0 (residual sqrt 2); it is BiCGSTAB's
/// early exit, x = [1, 1].
#[test]
fn an_exact_half_step_is_taken() {
    let apply = |x: &[f64], y: &mut [f64]| {
        y[0] = 2.0 * x[0] - x[1];
        y[1] = 2.0 * x[1] - x[0];
    };
    let mut x = vec![0.0; 2];
    let (_, res) = bicgstab(&apply, &|r: &[f64]| r.to_vec(), &[1.0, 1.0], &mut x, &[0, 0], &[1e-9], 100);
    assert!(res[0] <= 1e-9 && (x[0] - 1.0).abs() < 1e-12 && (x[1] - 1.0).abs() < 1e-12, "{x:?} {res:?}");
}

/// Three fluid cells at 0.001 mm/s under three heated solid ones (k 1000
/// and 0.01), 1e-6 W: a correction's solve targeted 7.8e-17, below what
/// f64 resolves there, ran its 2000 iterations and failed, and the
/// answer was refused though its temperatures met the equation to 6.6e-10.
/// A solve stops now where its true residual stops falling, and the
/// answer stands on the whole equation's residual whatever a solve reached.
#[test]
fn a_solve_does_not_chase_its_round_off() {
    let g = cells([3, 2, 1], vec![true, true, true, false, false, false], vec![true, true, false, false, false, false]);
    let speed = 0.001;
    let u = vec![vec![speed, speed, 0.0, 0.0, 0.0, 0.0], vec![0.0; 6], vec![0.0; 6]];
    let source = [speed, 0.0, -speed, 0.0, 0.0, 0.0];
    let ht = Heat {
        solid: field(|g, _| g.constant(-1.0)),
        k_solid: 0.01,
        k_fluid: 1000.0,
        cp_fluid: 1000.0,
        inlet_temperature: 25.0,
        sources: vec![("heater".into(), field(|g, _| g.constant(-1.0)), 1e-6)],
    };
    let (_, r) = heat(&g, &ht, &Ctx::new(0.0, vec![]), &u, &source, 1000.0, HEAT_TOL).unwrap();
    eprintln!("{r:?}");
    assert!(r.settled && r.residual <= HEAT_TOL && r.iterations < 2000, "{r:?}");
}

/// 1e306 W: the rise is solved (over its scale) but 25 C plus it is
/// not finite. The answer is judged on what is returned: it was settled
/// at a residual of 8.8e-14 with the solid infinite and NaN W carried
/// out; it is a failure, its temperatures not representable.
#[test]
fn a_rise_past_f64_fails() {
    let (t, r) = square(1e306);
    eprintln!("{r:?} {t:?}");
    assert!(!r.settled && !r.representable, "{r:?}");
}

/// Two fluid cells at 1e-5 mm/s under two heated solid ones (k 100 and
/// 1), 1e-6 W. A floor on each solve's target at its residual's
/// round-off bound (gamma_8 (|b| + |A| |T|), which bounds the error in
/// evaluating a residual, not the residual a solve can reach) stopped
/// the corrections short: 1,000 of them took no step and the answer
/// failed at 3.6e-9. A solve stops now where its true residual no
/// longer falls, and the corrections where one changes nothing.
#[test]
fn a_slow_passage_settles_in_a_few_iterations() {
    let g = cells([2, 2, 1], vec![true, true, false, false], vec![true, false, false, false]);
    let u = vec![vec![1e-5, 0.0, 0.0, 0.0], vec![0.0; 4], vec![0.0; 4]];
    let source = [1e-5, -1e-5, 0.0, 0.0];
    let ht = Heat {
        solid: field(|g, _| g.constant(-1.0)),
        k_solid: 1.0,
        k_fluid: 100.0,
        cp_fluid: 1000.0,
        inlet_temperature: 25.0,
        sources: vec![("heater".into(), field(|g, _| g.constant(-1.0)), 1e-6)],
    };
    let (_, r) = heat(&g, &ht, &Ctx::new(0.0, vec![]), &u, &source, 1000.0, HEAT_TOL).unwrap();
    eprintln!("{r:?}");
    assert!(r.settled && r.residual <= HEAT_TOL && r.iterations <= 20, "{r:?}");
}

/// Two passages of the 2 x 2 square apart (an empty row between), one
/// heated by 1e155 W and one by 1 W: each block is solved over its own
/// largest source, so each reads what it reads alone. (Over the largest
/// source of all, the 1 W block's products underflowed; it stayed at
/// 25 C and the solve failed, residual 1.)
#[test]
fn blocks_of_any_magnitudes_solve_as_alone() {
    let total = 10;
    // rows 0 and 3 fluid, rows 1 and 4 solid, row 2 empty
    let fluid: Vec<bool> = (0..total).map(|i| i / 2 == 0 || i / 2 == 3).collect();
    let open_x: Vec<bool> = (0..total).map(|i| i == 0 || i == 6).collect();
    let g = cells([2, 5, 1], fluid, open_x);
    let (mut u, mut source) = (vec![vec![0.0; total]; 3], vec![0.0; total]);
    for l in [0, 6] {
        u[0][l] = 10.0;
        source[l] = 10.0;
        source[l + 1] = -10.0;
    }
    // |y - c| - 0.5 < 0: the solid row at c
    let row = |c: f64| {
        field(move |g, [_, y, _]| {
            use ink_core::graph::UnOp;
            let c = g.constant(c);
            let d = g.sub(y, c);
            let d = g.un(UnOp::Abs, d);
            let h = g.constant(0.5);
            g.sub(d, h)
        })
    };
    let ht = Heat {
        solid: field(|g, [_, y, _]| {
            use ink_core::graph::UnOp;
            let (c1, c4, h) = (g.constant(1.5), g.constant(4.5), g.constant(0.5));
            let (a, b) = (g.sub(y, c1), g.sub(y, c4));
            let (a, b) = (g.un(UnOp::Abs, a), g.un(UnOp::Abs, b));
            let m = g.min(a, b);
            g.sub(m, h)
        }),
        k_solid: 1.0,
        k_fluid: 0.6,
        cp_fluid: 1000.0,
        inlet_temperature: 25.0,
        sources: vec![("big".into(), row(1.5), 1e155), ("small".into(), row(4.5), 1.0)],
    };
    let (t, r) = heat(&g, &ht, &Ctx::new(0.0, vec![]), &u, &source, 1000.0, HEAT_TOL).unwrap();
    let (big, _) = square(1e155);
    let (small, _) = square(1.0);
    eprintln!("{r:?}\ntogether {t:?}\nalone {big:?} {small:?}");
    assert!(r.settled, "{r:?}");
    for (k, want) in [(0, &big), (6, &small)] {
        for i in 0..4 {
            let rel = (t[k + i] - 25.0) / (want[i] - 25.0) - 1.0;
            assert!(rel.abs() < 1e-12, "cell {i} of the block at {k}: {} against {}", t[k + i], want[i]);
        }
    }
}

/// Two fluid cells at 1e-5 mm/s under two heated solid ones (k 100 and
/// 0.01), 1e-6 W, inlet 0 C: BiCGSTAB's true residual plateaus and then
/// falls. Stopped at its first check with no progress, a solve ended
/// there and the corrections with it, unsettled at 3.55e-9 after 13
/// iterations (master: 5 iterations, 1.14e-12). A block restarts once
/// from a check that shows no progress and stops only after a whole
/// restart cycle with none.
#[test]
fn a_plateau_in_the_residual_is_not_stagnation() {
    let g = cells([2, 2, 1], vec![true, true, false, false], vec![true, false, false, false]);
    let u = vec![vec![1e-5, 0.0, 0.0, 0.0], vec![0.0; 4], vec![0.0; 4]];
    let source = [1e-5, -1e-5, 0.0, 0.0];
    let ht = Heat {
        solid: field(|g, _| g.constant(-1.0)),
        k_solid: 0.01,
        k_fluid: 100.0,
        cp_fluid: 1000.0,
        inlet_temperature: 0.0,
        sources: vec![("heater".into(), field(|g, _| g.constant(-1.0)), 1e-6)],
    };
    let (_, r) = heat(&g, &ht, &Ctx::new(0.0, vec![]), &u, &source, 1000.0, HEAT_TOL).unwrap();
    eprintln!("{r:?}");
    assert!(r.settled && r.residual <= HEAT_TOL && r.iterations <= 20, "{r:?}");
}

/// Sources of 1e308, 1e308 and -1e308 W over the same cells: each is
/// finite, their sum (power_in) is not, and the answer read accepted.
/// Every reported value must be finite.
#[test]
fn an_infinite_total_power_is_not_representable() {
    let g = cells([2, 2, 1], vec![true, true, false, false], vec![true, false, false, false]);
    let u = vec![vec![10.0, 0.0, 0.0, 0.0], vec![0.0; 4], vec![0.0; 4]];
    let source = [10.0, -10.0, 0.0, 0.0];
    let all = || field(|g, _| g.constant(-1.0));
    let ht = Heat {
        solid: all(),
        k_solid: 1.0,
        k_fluid: 0.6,
        cp_fluid: 1000.0,
        inlet_temperature: 25.0,
        sources: vec![("a".into(), all(), 1e308), ("b".into(), all(), 1e308), ("c".into(), all(), -1e308)],
    };
    let (_, r) = heat(&g, &ht, &Ctx::new(0.0, vec![]), &u, &source, 1000.0, HEAT_TOL).unwrap();
    eprintln!("{r:?}");
    assert!(!r.settled && !r.representable, "{r:?}");
}

/// An 8 x 2 grid of 1 mm cells: a passage at `speed` mm/s (k 0.02)
/// under uniformly heated solid (k 200), 1 uW, fluid in at `inlet` C.
fn strip(speed: f64, inlet: f64) -> (Vec<f64>, HeatReport) {
    let nx = 8;
    let fluid: Vec<bool> = (0..2 * nx).map(|i| i < nx).collect();
    let open_x: Vec<bool> = (0..2 * nx).map(|i| i < nx - 1).collect();
    let g = cells([nx, 2, 1], fluid, open_x);
    let (mut u, mut source) = (vec![vec![0.0; 2 * nx]; 3], vec![0.0; 2 * nx]);
    for x in 0..nx - 1 {
        u[0][x] = speed;
    }
    source[0] = speed;
    source[nx - 1] = -speed;
    let ht = Heat {
        solid: field(|g, _| g.constant(-1.0)),
        k_solid: 200.0,
        k_fluid: 0.02,
        cp_fluid: 1000.0,
        inlet_temperature: inlet,
        sources: vec![("heater".into(), field(|g, _| g.constant(-1.0)), 1e-6)],
    };
    heat(&g, &ht, &Ctx::new(0.0, vec![]), &u, &source, 1000.0, HEAT_TOL).unwrap()
}

/// The strip at 1000 mm/s: its rise is small against 25 C, and adding
/// 25 C rounds it. The residual was taken before that, 8.6e-10, where
/// the temperatures returned met the equation to 1.6e-8; it is taken from
/// them now.
#[test]
fn the_residual_is_the_returned_temperatures() {
    let (t, r) = strip(1000.0, 25.0);
    eprintln!("{r:?} {t:?}");
    assert!(r.settled && r.residual <= HEAT_TOL && r.residual > 1e-9, "{r:?}");
}

/// The strip at 1e-4 mm/s, a low Peclet number: its limited corrections
/// chatter near 1e-9 of the sources, which a tolerance of 1e-9 never
/// met (1,000 corrections, 7,824 iterations, refused at 4.9e-9). Settled
/// at Fluent's 1e-6, from inlets at 25 C and 0 C.
#[test]
fn a_low_peclet_passage_settles() {
    for inlet in [25.0, 0.0] {
        let (_, r) = strip(1e-4, inlet);
        eprintln!("inlet {inlet} C: {r:?}");
        assert!(r.settled && r.residual <= HEAT_TOL && r.corrections < 100, "inlet {inlet} C: {r:?}");
    }
}

/// The energy balance is the equation's residual summed: each face's
/// term leaves one cell and enters the other, so (in - out) / in is the
/// residual's sum over the sources', at most sqrt(cells) |r| / |b|
/// (and |b| = sum b, one cell heated). A strip 4,096 cells long at
/// 0.1 mm/s (k 0.6), heated in its first solid cell, settles at 1.3e-7
/// and carries out 5.0e-7 too much: 4 times its residual, 0.043 of the
/// bound. (Of 45 such strips, 64 to 4,096 long, the most was 5.7e-7;
/// of ducts, sleeves, pin fins and heat sinks to 1,048,576 cells, 4.4e-8.)
#[test]
fn the_energy_balance_is_the_residual_summed() {
    let nx = 4096;
    let total = 2 * nx;
    let fluid: Vec<bool> = (0..total).map(|i| i < nx).collect();
    let open_x: Vec<bool> = (0..total).map(|i| i < nx - 1).collect();
    let g = cells([nx, 2, 1], fluid, open_x);
    let (mut u, mut source) = (vec![vec![0.0; total]; 3], vec![0.0; total]);
    for x in 0..nx - 1 {
        u[0][x] = 0.1;
    }
    source[0] = 0.1;
    source[nx - 1] = -0.1;
    let ht = Heat {
        solid: field(|g, _| g.constant(-1.0)),
        k_solid: 0.6,
        k_fluid: 0.6,
        cp_fluid: 1000.0,
        inlet_temperature: 25.0,
        sources: vec![(
            "heater".into(),
            field(|g, [x, _, _]| {
                let one = g.constant(1.0);
                g.sub(x, one)
            }),
            1.0 / 1024.0,
        )],
    };
    let (_, r) = heat(&g, &ht, &Ctx::new(0.0, vec![]), &u, &source, 1000.0, HEAT_TOL).unwrap();
    let imbalance = (r.power_in - r.power_out) / r.power_in;
    eprintln!("residual {:e}, imbalance {imbalance:e}", r.residual);
    assert!(r.settled && imbalance.abs() <= r.residual * (total as f64).sqrt(), "{r:?}");
}
