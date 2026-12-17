//! The means: their samples, and the time they cover.

use super::*;

/// A manufactured period-four input on a real three-level lattice.
/// Its finest level takes four local steps per coarse step. Compare a
/// stride sample with a replay sampled after *every* local step, before
/// transfers overwrite ghosts. Endpoint sampling aliases this input.
#[test]
fn refined_samples_include_every_phase_of_a_period_four_input() {
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let sq: Vec<_> = [x, y, z].map(|v| g.un(UnOp::Square, v)).into();
    let rr = g.add(sq[0], sq[1]);
    let rr = g.add(rr, sq[2]);
    let rr = g.un(UnOp::Sqrt, rr);
    let r = g.constant(3.0);
    let f = g.sub(r, rr);
    let mut st = Setup::new(Tape::new(&g, f), [-32.0; 3], [32.0; 3], 1.0, 0.1, 1000.0);
    st.faces = [[Face::Free([10.0, 0.0, 0.0]); 2]; 3];
    st.initial_velocity = [10.0, 0.0, 0.0];
    st.levels = 3;
    // Prescribe the input rather than waiting for an oscillation to
    // grow: the sampling rule must hold independently of the physics.
    fn advance(lb: &mut Lbm, l: usize, ticks: &mut [usize], each: bool) {
        let k = lb.levels.as_ref().unwrap().coarse.len();
        if l < k {
            advance(lb, l + 1, ticks, each);
            advance(lb, l + 1, ticks, each);
        }
        let gpu = if l == k { &mut lb.gpu } else { &mut lb.levels.as_mut().unwrap().coarse[l].gpu };
        let phase = [0.02, -0.01, -0.02, 0.01][ticks[l] % 4];
        let eq = d3q27::equilibrium(0.001 * phase, [phase, 0.3 * phase, 0.0]);
        let n = gpu.buffer("kind").size() as usize / 4;
        for (j, value) in eq.iter().enumerate() {
            let (buf, at) = gpu.population(gpu.current(), j);
            gpu.queue().write_buffer(buf, at, bytemuck::cast_slice(&vec![*value as f32; n]));
        }
        gpu.run(1);
        ticks[l] += 1;
        if each {
            gpu.sample(1.0 / ticks[l] as f32, 1.0 / ticks[l] as f32);
        }
        if l < k {
            let lv = lb.levels.as_ref().unwrap();
            let fine = if l + 1 == k { &lb.gpu } else { &lv.coarse[l + 1].gpu };
            lv.couplings[l].run(&lv.coarse[l].gpu, fine);
        }
    }
    let run = |each| {
        let mut lb = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap();
        assert_eq!(lb.period(), 4);
        lb.open_window();
        let mut ticks = vec![0; 3];
        advance(&mut lb, 0, &mut ticks, each);
        assert_eq!(ticks, [1, 2, 4]);
        if !each {
            lb.steps = 4;
            lb.sample();
        }
        let mut out = [vec![], vec![], vec![]];
        for gpu in lb.levels.as_ref().unwrap().coarse.iter().map(|c| &c.gpu).chain([&lb.gpu]) {
            out[0].extend(gpu.window().into_iter().flatten());
            out[1].extend(gpu.records().iter().flat_map(|r| r.force));
            out[2].extend(gpu.records().iter().flat_map(|r| r.stress));
        }
        out
    };
    let (stride, local) = (run(false), run(true));
    assert!(stride.iter().flatten().chain(local.iter().flatten()).all(|v| v.is_finite()));
    let off: Vec<_> = stride.iter().zip(local).map(|(a, b)| a.iter().zip(b).map(|(a, b)| (*a - b).abs()).fold(0.0f32, f32::max)).collect();
    eprintln!("period-four refined stride vs every local step: fields {:.3e}, force {:.3e}, stress {:.3e} lattice units", off[0], off[1], off[2]);
    for (quantity, off) in ["fields", "force", "stress"].iter().zip(off) {
        assert!(off < 2e-7, "{quantity} stride aliases a local phase: {off}");
    }
}

/// An empty stride changes neither initialized pressure nor sampled
/// answers. Empty samples must not mix zero record sums into the means.
#[test]
fn an_empty_stride_keeps_the_initialized_pipe_pressure_and_sampled_answers() {
    let mut lb = Lbm::new(&pipe(4.0, 2.0, 10.0), &Ctx::new(0.0, vec![])).unwrap();
    lb.init(|_| (2.0, [0.0; 3]));
    lb.sample();
    assert!(lb.means().pressure.iter().all(|p| (*p - 2.0).abs() < 1e-6), "{:?}", lb.means().pressure);
    assert!(lb.series().iter().take(4).skip(1).step_by(2).all(|(p, _)| (*p - 2.0).abs() < 1e-6));
    assert_eq!(lb.running.samples, 0);
    lb.open_window();
    lb.run(8);
    lb.sample();
    let records = |lb: &Lbm| {
        lb.gpu.records().iter().flat_map(|r| r.force.into_iter().chain(r.stress).chain(r.window_stress).chain([r.flux, r.pressure])).map(f32::to_bits).collect::<Vec<_>>()
    };
    let before = (lb.series(), lb.fields(true), lb.gpu.window(), records(&lb));
    let n = (lb.running.samples, lb.window_samples());
    lb.gpu.sample(1.0, 1.0); // the low-level sampler is a no-op too
    lb.sample();
    assert_eq!(before.0, lb.series());
    let after = lb.fields(true);
    for (a, b) in before.1.0.iter().flatten().chain(&before.1.1).zip(after.0.iter().flatten().chain(&after.1)) {
        assert!(a.to_bits() == b.to_bits());
    }
    assert_eq!(before.2, lb.gpu.window());
    assert_eq!(before.3, records(&lb));
    assert_eq!(n, (lb.running.samples, lb.window_samples()));
}

/// A short, changing port-fed flow: a stride's port flux, pressure,
/// wall stress, force and fields must equal a per-step replay.
#[test]
fn port_and_stress_samples_are_means_over_the_stride() {
    let st = pipe(8.0, 2.0, 80.0);
    let run = |each| {
        let mut lb = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap();
        lb.run(3); // opening mid-stride must not pull these into the window
        lb.open_window();
        for i in 0..8 {
            lb.run(1);
            if each || i == 2 {
                lb.sample();
            }
            assert_eq!(lb.steps, i + 4);
        }
        if !each {
            lb.sample();
        }
        let mut out: Vec<f32> = lb.gpu.records().iter().flat_map(|r| r.force.into_iter().chain(r.stress).chain(r.window_stress).chain([r.flux, r.pressure])).collect();
        out.extend(lb.gpu.window().into_iter().flatten());
        // Series means must use the stride's port flux too (R_MI),
        // not the last step's R_M. Variances differ with block size.
        out.extend(lb.gpu.series().iter().map(|r| r[0]));
        out
    };
    let (stride, local) = (run(false), run(true));
    assert!(stride.iter().chain(&local).all(|v| v.is_finite()));
    // to 2e-7 of each value's size, at least 1 (a float's rounding: a
    // value past 2 rounds by 2.4e-7)
    let off = stride.iter().zip(local).map(|(a, b)| (*a - b).abs() / a.abs().max(b.abs()).max(1.0)).fold(0.0f32, f32::max);
    eprintln!("port/stress stride vs every step: {off:.3e} of the values");
    assert!(off < 2e-7, "port/stress sample is an endpoint: {off}");
}

/// A still or rolling wheel's two-step stride mean is independent of
/// its starting parity. Near tau 1/2 its instantaneous exchange swings
/// by 1.88 mN; endpoint samples read one side of it. Keep this regression
/// on the same wheel, now averaging the actual steps of each stride.
/// Needs an adapter.
#[test]
fn the_wall_force_reads_the_same_at_either_parity_of_the_step() {
    for spin in [false, true] {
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
        let m = g.constant(0.5);
        let region = g.sub(wheel, m);
        let v = 3800.0;
        let stream = Face::Free([-v, 0.0, 0.0]);
        let mut st = Setup::new(Tape::new(&g, f), [-40.757, -24.014, 0.0], [71.243, 23.986, 40.0], 1.0, 1.81e-5, 1.204);
        st.faces = [[stream; 2], [stream; 2], [Face::Moving([-v, 0.0, 0.0]), stream]];
        st.initial_velocity = [-v, 0.0, 0.0];
        if spin {
            st.wall_motion = vec![WallMotion { region: Tape::new(&g, region), velocity: [0.0; 3], spin: [0.0, v / 16.0, 0.0], about: [0.0, 0.0, 16.0] }];
        }
        let mut lb = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap();
        let kf = lb.density * (lb.lattice.dx * 1e-3).powi(4) / (lb.lattice.dt * lb.lattice.dt);
        lb.run(3000);
        let mut fs = vec![];
        for _ in 0..2 {
            lb.reset_means();
            lb.run(2);
            lb.sample();
            fs.push(lb.gpu.records().iter().fold([0.0; 3], |a, m| std::array::from_fn(|k| a[k] + m.force[k] as f64 * kf * 1e3)));
            lb.run(1); // the next stride starts at the other parity
        }
        lb.finish();
        eprintln!("{} wheel: two-step mean wall force at either starting parity: {:.4?}, {:.4?} mN", if spin { "rolling" } else { "still" }, fs[0], fs[1]);
        let d = (0..3).map(|k| (fs[0][k] - fs[1][k]).abs()).fold(0.0, f64::max);
        assert!(d < 0.01 * fs[0][0].abs(), "the force moved {d:.4} mN from one step to the next ({:.4?}, {:.4?})", fs[0], fs[1]);
    }
}

/// The force on the walls is the momentum they take, whole: a cylinder
/// of the field (radius 4 mm, along z, spinning at 2 rad/s) in a box
/// periodic every way (16 x 16 x 4 mm, 1 mm cells), a fluid of 10 mm^2/s
/// driven through it by a body force, steady: the cylinder holds the
/// body force on the fluid (rho g over the fluid nodes' volume) to 0.5%
/// (measured -0.20%, as before the two-step mean: interpolated
/// bounce-back's exchange; half of it, or one step's weight twice, would
/// read 50% or 200%). And a lattice set going again (`init`) after
/// it ran reads the same before stepping as one set going fresh:
/// no old populations, stride sums or means survive the restart.
#[test]
fn the_walls_hold_the_body_force_and_a_restart_reads_as_fresh() {
    let gx = 100.0; // mm/s^2
    let setup = || {
        let mut st = spinning_cylinder(1e-2, [0.0; 3], 2.0);
        st.accel = [gx, 0.0, 0.0];
        st
    };
    let lb = Lbm::new(&setup(), &Ctx::new(0.0, vec![])).unwrap();
    let fluid = lb.vox.kind.iter().filter(|k| **k & 3 != geometry::SOLID).count();
    lb.finish();
    let mut st = setup();
    st.max_steps = 200_000;
    let sol = solve(&st, &Ctx::new(0.0, vec![])).unwrap_or_else(|e| panic!("{e}"));
    let want = 1000.0 * gx * 1e-3 * fluid as f64 * 1e-9;
    let got = sol.report.force[0];
    eprintln!("the cylinder holds {got:.5e} N of a body force {want:.5e} N ({fluid} fluid nodes, {} steps, converged {})", sol.report.steps, sol.report.converged);
    assert!((got / want - 1.0).abs() < 5e-3, "the walls hold {got:.5e} N of {want:.5e}");
    // set going again after running, against fresh: the first sample
    let first = |run: usize| {
        let mut lb = Lbm::new(&setup(), &Ctx::new(0.0, vec![])).unwrap();
        lb.run(run);
        let p0 = lb.p_ref;
        lb.init(|x| (p0, [3.0, 0.1 * x[0], 0.0]));
        lb.sample();
        let f = lb.gpu.records().iter().fold([0.0f64; 3], |a, m| std::array::from_fn(|k| a[k] + m.force[k] as f64));
        lb.finish();
        f
    };
    let (fresh, again) = (first(0), first(500));
    eprintln!("first sample's wall force (lattice units): fresh {fresh:?}, set going again {again:?}");
    assert!(fresh.iter().zip(&again).all(|(a, b)| (a - b).abs() <= 1e-6 * a.abs().max(1e-12)), "{fresh:?} against {again:?}");
}

/// A summary solve opens a genuine turbulent averaging window, but
/// never executes per-step field accumulation. Its diagnostic speed
/// and cell Reynolds basis use that window's sampled state means.
#[test]
fn a_force_only_solve_collects_no_field_sums() {
    let mut st = pipe(20.0, 2.0, 250.0);
    st.ports[0].drive = Drive::Speed(250.0);
    st.max_steps = 33_600;
    st.field_results = false;
    // Inspect before a sample clears the totals: inspecting the
    // finished solve would also pass if sums had been collected.
    let mut lb = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap();
    lb.open_window();
    lb.run(7);
    assert!(lb.gpu.field_sums_empty());
    drop(lb);
    let sol = solve(&st, &Ctx::new(0.0, vec![])).unwrap();
    assert!(matches!(sol.report.regime, Regime::Unsteady { fields, .. } if fields > 0.0));
    assert!(sol.rms_speed.is_some(), "no averaging window was exercised");
    assert!(sol.report.max_speed.is_finite() && sol.report.max_speed > 0.0);
    let max = sol.mean_velocity.iter().filter(|v| v[0].is_finite()).map(|v| ink_core::v3::norm(v.map(|x| x as f64))).fold(0.0, f64::max);
    assert_eq!(sol.report.max_speed, max);
}

/// The cell means hold what the report says they cover. A pipe (20
/// cells across, fed at Reynolds 5000) is solved for 280 steps (a
/// first interval cut short), 33,600 (the window opening at the last
/// interval), 34,440 (a cut-short interval past it) and 39,200 (the
/// window closed again), and replayed from the stored populations:
/// each step in an averaging window, each sample outside it. Field
/// collection stays off in the replay, so it never reads stride sums.
/// These independent means cover the time the report states. That time
/// ends at the last step, or for the averaging window (an rms field)
/// at the last whole interval: the window gathers whole intervals. Its
/// first sample is a stride into it: no more time is stated than the
/// samples span. (Stated
/// from the averages' count or a whole interval, a span the cells did
/// not hold passed: a panic at 33,600, 0.086 s
/// stated for 0.043 s held at 280.)
/// (Each run its own test, so the four run at once.)
#[test]
fn the_cell_means_hold_the_time_the_report_states_after_a_short_first_interval() {
    cell_means_hold_the_time_the_report_states(280);
}

#[test]
fn the_cell_means_hold_the_time_the_report_states_as_the_window_opens() {
    cell_means_hold_the_time_the_report_states(33_600);
}

#[test]
fn the_cell_means_hold_the_time_the_report_states_past_a_short_interval() {
    cell_means_hold_the_time_the_report_states(34_440);
}

#[test]
fn the_cell_means_hold_the_time_the_report_states_once_the_window_closes() {
    cell_means_hold_the_time_the_report_states(39_200);
}

fn cell_means_hold_the_time_the_report_states(steps: usize) {
    // (fed turbulent by speed: a velocity port is
    // laminar, its flow a different one)
    let mut st = pipe(20.0, 2.0, 250.0);
    st.ports[0].drive = Drive::Speed(250.0);
    st.max_steps = steps;
    let sol = solve(&st, &Ctx::new(0.0, vec![])).unwrap_or_else(|e| panic!("{e}"));
    let Regime::Unsteady { fields, settled, .. } = sol.report.regime else { panic!("{:?}", sol.report.regime) };
    assert!(!settled);
    let mut lb = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap();
    assert_eq!(lb.lattice.dt, sol.report.lattice.unwrap().dt, "the solve retimed: no replay");
    let held = (fields / lb.lattice.dt).round() as usize;
    let (iv, stride) = interval(lb.dims, &lb.lattice);
    let end = if sol.rms_speed.is_some() { steps / iv * iv } else { steps };
    let (mut count, mut first) = (0usize, None);
    let mut sum = vec![[0.0f64; 3]; lb.cells()];
    let mut weight = 0usize;
    let trace = lb.gpu.device().create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (16 * lb.cells() * stride) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let add = |lb: &Lbm, sum: &mut Vec<[f64; 3]>, weight: &mut usize, snapshots: usize, span: usize| {
        // Independent population snapshots, batched to avoid one
        // CPU/GPU round trip per step; f64 summation on the CPU.
        let c = lb.lattice.c() as f32;
        for state in lb.gpu.recorded_states(&trace, snapshots).chunks(lb.cells()) {
            for (s, v) in sum.iter_mut().zip(state) {
                for k in 0..3 {
                    s[k] += (v[k] * c) as f64 * span as f64;
                }
            }
        }
        *weight += snapshots * span;
    };
    while lb.steps < steps {
        let span = iv.min(steps - lb.steps);
        let mut done = 0;
        while done < span {
            let m = stride.min(span - done);
            let take = lb.steps + m + held > end && lb.steps + m <= end;
            if take && first.is_none() {
                lb.reset_means();
            }
            if take && sol.rms_speed.is_some() {
                // Independent replay: read the *stored populations*
                // after each step, with field collection kept OFF.
                // Keep the solve's drive constant over its stride.
                let share = lb.ramp.share(lb.steps as f64 + 0.5 * m as f64) as f32;
                lb.gpu.drive(share);
                for j in 0..m {
                    lb.gpu.run(1);
                    lb.steps += 1;
                    lb.gpu.record_state(&trace, j);
                }
                lb.sample();
                add(&lb, &mut sum, &mut weight, m, 1);
            } else {
                lb.run(m);
                if take {
                    lb.sample();
                    lb.gpu.record_state(&trace, 0);
                    add(&lb, &mut sum, &mut weight, 1, m);
                }
            }
            done += m;
            if take {
                first.get_or_insert(lb.steps);
                count += 1;
            }
        }
    }
    assert_eq!(weight, held);
    let off = sum
        .iter()
        .zip(&sol.mean_velocity)
        .filter(|(_, m)| m[0].is_finite())
        .map(|(a, m)| (0..3).map(|k| (a[k] / weight as f64 - m[k] as f64).abs()).fold(0.0, f64::max))
        .fold(0.0, f64::max);
    eprintln!("{steps} steps: the cell means stated over {held} steps ({count} samples), {off:.2e} mm/s from the replay's");
    // (measured at most 2.75e-4 mm/s; a whole interval's error is 4.6 or more)
    assert!(count > 0 && off < 1e-3, "the cell means are {off} mm/s from the replay's over the {held} steps stated");
    // the walls' y+ over the same samples
    let (got, replayed) = (sol.report.bodies[0].y_plus.unwrap(), lb.y_plus(false)[0].unwrap());
    eprintln!("  first-node y+ {got:?}, replayed {replayed:?}");
    assert!((got.mean / replayed.mean - 1.0).abs() < 1e-3, "first-node y+ {got:?}, replayed over its samples {replayed:?}");
    let lead = first.unwrap() as i64 - (end as i64 - held as i64);
    assert!(lead > 0 && lead <= stride as i64, "{held} steps stated, the first sample {lead} steps into them (a stride is {stride})");
}

/// A retimed lattice steps as one built at its time step, to the bit:
/// its kernels and buffers serve any time step given its constants
/// (`gpu::Constants`), here a body force, a moving wall, a flow-rate
/// inlet's mass and a turbulent speed inlet's eddies. (A retime built
/// every kernel again, the constants written into their source: on
/// lavapipe with no shader cache about 5 s each, counted as stepping, so
/// a call stopped early or ran past its time limit.)
#[test]
fn a_retimed_lattice_steps_as_one_built_at_its_time_step() {
    let cut = |x: f64, below: bool| {
        field(move |g, p| {
            let c = g.constant(x);
            if below { g.sub(p[0], c) } else { g.sub(c, p[0]) }
        })
    };
    let duct = |inlet: Drive| {
        let mut s = Setup::new(field(|g, _| g.constant(-1.0)), [0.0; 3], [16.0, 8.0, 8.0], 1.0, 1e-3, 1000.0);
        s.ports.push(Port { name: "in".into(), region: cut(1.0, true), drive: inlet });
        s.ports.push(Port { name: "out".into(), region: cut(15.0, false), drive: Drive::Pressure(0.0) });
        s
    };
    let mut forced = duct(Drive::Flow(640.0));
    forced.faces[1][1] = Face::Moving([20.0, 0.0, 0.0]);
    // (a hundredth of Earth's gravity: at all of it this column of
    // water falls 25 mm/s faster a step for the 14 steps its pressure
    // takes to cross it, to lattice speed 0.85, past what the
    // collision's Galilean correction of D3Q27 holds, and diverged)
    forced.accel = [0.0, 0.0, -98.1];
    let turbulent = duct(Drive::Speed(500.0));
    let ctx = Ctx::new(0.0, vec![]);
    for s in [forced, turbulent] {
        let (mut a, mut b) = (Lbm::new(&s, &ctx).unwrap(), Lbm::new(&s, &ctx).unwrap());
        a.run(40);
        a.sample();
        let kernel = a.gpu.step_kernel();
        // (not by a power of 2: a stale constant would be scaled exactly)
        a.retime(0.6 * a.lattice.dt).unwrap();
        assert!(a.gpu.step_kernel() == kernel, "a retime built its kernels again");
        let c = constants(&b.vox, &a.lattice, b.density, b.accel, b.walls, &b.drives, b.p_ref, &b.sections, b.nu).unwrap();
        let lists: Vec<Vec<u32>> = b.pieces.iter().map(|p| p.1.clone()).collect();
        b.gpu = gpu::Gpu::new(&b.vox, geometry::Link::box_codes(s.faces), c, &lists, None, None).unwrap();
        b.lattice = a.lattice;
        // (and its drives as far up: a retime starts them where its
        // means were)
        b.ramp = a.ramp;
        let state = |lb: &mut Lbm| {
            lb.init(|x| (0.0, [10.0 + x[1], 0.0, 0.0]));
            lb.run(100);
            lb.sample();
            let (u, p) = lb.fields(false);
            (u.iter().flatten().chain(&p).map(|v| v.to_bits()).collect::<Vec<_>>(), lb.means().flow)
        };
        let (x, y) = (state(&mut a), state(&mut b));
        assert!(x.0 == y.0 && x.1 == y.1, "retimed, its flows {:?}; built at its time step, {:?}", x.1, y.1);
    }
    let mut lb = Lbm::new(&duct(Drive::Speed(500.0)), &ctx).unwrap();
    lb.retime(0.5 * lb.lattice.dt).unwrap();
    assert!(!lb.gpu.port_velocities().1.nodes.is_empty(), "the speed inlet brings no eddies in");
}

/// Restarting the lattice (`init`, `retime`) restarts its means and
/// what they cover, together (the span once outlived the
/// samples). Sampled over steps 40-80, then started again: no samples,
/// none covered (the subtraction overflowed), 20 at a sample 20 steps on.
/// Retimed after sampling: 20 steps covered after 20 more (it said 60).
/// And a solve that retimes on its last check states no time for cell
/// means that hold no sample (it stated 0.0132 s).
#[test]
fn restarting_the_lattice_restarts_what_its_means_cover() {
    let st = pipe(20.0, 2.0, 250.0);
    let mut lb = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap();
    let sampled = |lb: &mut Lbm| {
        lb.run(40);
        lb.reset_means();
        lb.run(20);
        lb.sample();
        lb.run(20);
        lb.sample();
        assert_eq!(lb.covered(false), 40);
    };
    sampled(&mut lb);
    lb.init(|_| (0.0, [250.0, 0.0, 0.0]));
    lb.run(20);
    assert_eq!(lb.covered(false), 0);
    lb.sample();
    assert_eq!(lb.covered(false), 20);
    let mut lb = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap();
    sampled(&mut lb);
    let dt = lb.lattice.dt;
    lb.retime(0.5 * dt).unwrap();
    assert_eq!(lb.covered(false), 0);
    lb.run(20);
    lb.sample();
    assert_eq!(lb.covered(false), 20);
    let mut st = pipe(20.0, 2.0, 250.0);
    st.max_steps = 280;
    st.density_spread = 0.001;
    let first = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap().lattice.dt;
    let sol = solve(&st, &Ctx::new(0.0, vec![])).unwrap_or_else(|e| panic!("{e}"));
    let Regime::Unsteady { fields, .. } = sol.report.regime else { panic!("{:?}", sol.report.regime) };
    let dt = sol.report.lattice.unwrap().dt;
    eprintln!("retimed {first:e} -> {dt:e} s a step; cell means stated over {fields} s");
    assert!(dt < first, "the solve did not retime");
    assert_eq!(fields, 0.0);
}
