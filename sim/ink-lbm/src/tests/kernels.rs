//! The lattice's kernels, its reads from the GPU, and what it builds.

use super::*;

/// A round pipe 8 cells across, along the grid and across it, with a
/// port at each end: no gap is under two cells, so none is warned of;
/// a slit between two blocks' corners is.
/// A wall within half a link of a node beside a port's edge is closed
/// half a link out (the node beyond is the port's, outside the
/// lattice), as in a gap, but that is the port's edge, not a gap (it
/// warned of 20 to 60 links on every pipe).
#[test]
fn a_plain_pipe_warns_of_no_gap() {
    let ctx = Ctx::new(0.0, vec![]);
    for axis in [[1.0, 0.0, 0.0], [0.6, 0.8, 0.0]] {
        let d = Domain::new(&pipe_along(8.0, 4.0, 10.0, axis), &ctx).unwrap();
        let moved: Vec<&String> = d.vox.warnings.iter().filter(|w| w.contains("had their wall moved")).collect();
        eprintln!("pipe along {axis:?}: {moved:?}");
        assert!(moved.is_empty(), "pipe along {axis:?}: {moved:?}");
    }
    // Two blocks corner to corner across a slit 0.3 mm (1.2 cells of
    // 0.25 mm, their faces off the nodes' half-way points) that
    // carries the flow: a gap, though its walls meet at
    // 90 degrees (it was not warned of when a gap's walls had to face
    // each other)
    let tape = |f: &dyn Fn(&mut Graph, [ink_core::graph::NodeId; 3]) -> ink_core::graph::NodeId| {
        let mut g = Graph::new();
        let p = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let r = f(&mut g, p);
        Tape::new(&g, r)
    };
    let fluid = tape(&|g, [x, y, z]| {
        let (ax, ay, az) = (g.un(UnOp::Abs, x), g.un(UnOp::Abs, y), g.un(UnOp::Abs, z));
        let k = |g: &mut Graph, v: f64| g.constant(v);
        let (c10, c5, c2, c03) = (k(g, 10.0), k(g, 5.0), k(g, 2.0), k(g, 0.3));
        let (dx, dy, dz) = (g.sub(ax, c10), g.sub(ay, c5), g.sub(az, c2));
        let duct = g.max(dx, dy);
        let duct = g.max(duct, dz);
        let a = g.max(x, y);
        let a = g.neg(a);
        let (bx, by) = (g.sub(c03, x), g.sub(c03, y));
        let b = g.max(bx, by);
        let b = g.neg(b);
        let f = g.max(duct, a);
        g.max(f, b)
    });
    let mut s = Setup::new(fluid, [-10.0098, -5.07, -2.0], [10.0, 5.0, 2.0], 0.25, 0.1, 880.0);
    // (along the blocks' edges periodic: no wall but theirs near them)
    s.faces[2] = [Face::Periodic; 2];
    let end = |at: f64, sign: f64| {
        tape(&move |g, [x, ..]| {
            let c = g.constant(at);
            let d = g.sub(x, c);
            let k = g.constant(sign);
            g.mul(k, d)
        })
    };
    s.ports.push(Port { name: "in".into(), region: end(-8.0, 1.0), drive: Drive::Flow(100.0) });
    s.ports.push(Port { name: "out".into(), region: end(8.0, -1.0), drive: Drive::Pressure(0.0) });
    let d = Domain::new(&s, &ctx).unwrap();
    let moved: Vec<&String> = d.vox.warnings.iter().filter(|w| w.contains("had their wall moved")).collect();
    eprintln!("corner slit: {moved:?}");
    assert!(!moved.is_empty(), "the slit is not warned of");
}

/// Two slabs of fluid apart, a wall 0.1 mm thick between them, on 1 mm
/// cells: the lower (y 0.4 to 0.6) holds a layer of nodes, the upper
/// (0.7 to 1.2) none. A port wholly in the upper slab touches no fluid
/// the lattice holds, and is refused: its fluid lies along the lower
/// nodes' links only past the wall between (which a gap's closure puts
/// half a link out, at 1.0, past the upper slab's fluid), so it joins
/// no node of the lower slab. (It did: preflight said the two ports
/// shared a body of fluid.) With the upper slab past half a link (1.1 to
/// 1.2) it was refused already.
#[test]
fn a_thin_port_joins_no_fluid_past_a_wall() {
    for low in [0.7, 1.1] {
        let mut g = Graph::new();
        let [x, y] = [g.var(Var::X), g.var(Var::Y)];
        let k = |g: &mut Graph, v: f64| g.constant(v);
        let slab = |g: &mut Graph, a: f64, b: f64| {
            let (a, b) = (k(g, a), k(g, b));
            let (lo, hi) = (g.sub(a, y), g.sub(y, b));
            g.max(lo, hi)
        };
        let (s1, s2) = (slab(&mut g, 0.4, 0.6), slab(&mut g, low, 1.2));
        let f = g.min(s1, s2);
        let fluid = Tape::new(&g, f);
        let region = |g: &mut Graph, xs: f64, ys: f64, sign: f64| {
            let (cx, cy, sg) = (k(g, xs), k(g, ys), k(g, sign));
            let (dx, dy) = (g.sub(x, cx), g.sub(cy, y));
            let (dx, dy) = (g.mul(sg, dx), g.mul(sg, dy));
            let r = g.max(dx, dy);
            Tape::new(g, r)
        };
        let mut s = Setup::new(fluid, [0.0; 3], [8.0, 2.0, 3.0], 1.0, 0.1, 1000.0);
        s.ports.push(Port { name: "upper".into(), region: region(&mut g, 1.0, 0.75, 1.0), drive: Drive::Pressure(10.0) });
        s.ports.push(Port { name: "lower".into(), region: region(&mut g, 7.0, 0.65, -1.0), drive: Drive::Pressure(0.0) });
        let got = preflight(&s, &Ctx::new(0.0, vec![]));
        eprintln!("upper slab from y = {low}: {got:?}");
        assert!(got.as_ref().is_err_and(|e| e.to_string().contains("port 'upper' touches no fluid")), "upper slab from y = {low}: {got:?}");
    }
}

/// A flow's lattices run the same kernels: a pipe of another length and
/// width, moved among the cells, builds none (each lattice's sizes are
/// the kernels' uniform, not their constants: lavapipe compiled each
/// lattice's kernels anew, `gpu::pipeline`).
#[test]
fn a_lattice_of_another_size_builds_no_kernel() {
    let ctx = Ctx::new(0.0, vec![]);
    let a = Lbm::new(&pipe_along(8.0, 4.0, 10.0, [1.0, 0.0, 0.0]), &ctx).unwrap();
    let mut s = pipe_along(10.0, 3.0, 10.0, [1.0, 0.0, 0.0]);
    s.lo = s.lo.map(|v| v - 0.37 * s.h);
    let b = Lbm::new(&s, &ctx).unwrap();
    assert_ne!(a.dims, b.dims);
    assert_eq!(b.gpu.compiled, 0, "{:?} built {} kernels {:?} had not", b.dims, b.gpu.compiled, a.dims);
}

/// A closed box 96 mm across (periodic along z) round a still cylinder
/// 8 mm in radius, on two levels: the finer round the cylinder, its
/// moving walls `spin` (rad/s, the cylinder's) or a lid (+y moving
/// `lid` mm/s, the coarser level's alone).
fn refined_closed(spin: f64, lid: f64, nu: f64) -> Setup {
    let mut g = Graph::new();
    let [x, y, _] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let x2 = g.un(UnOp::Square, x);
    let y2 = g.un(UnOp::Square, y);
    let r2 = g.add(x2, y2);
    let r = g.un(UnOp::Sqrt, r2);
    let c = g.constant(8.0);
    let f = g.sub(c, r);
    let near = g.constant(9.0);
    let region = g.sub(r, near);
    let mut st = Setup::new(Tape::new(&g, f), [-48.0, -48.0, 0.0], [48.0, 48.0, 4.0], 1.0, nu, 1000.0);
    st.faces[2] = [Face::Periodic; 2];
    st.faces[1][1] = Face::Moving([lid, 0.0, 0.0]);
    if spin != 0.0 {
        st.wall_motion = vec![WallMotion { region: Tape::new(&g, region), velocity: [0.0; 3], spin: [0.0, 0.0, spin], about: [0.0; 3] }];
    }
    st.levels = 2;
    st
}

/// A refined closed flow whose moving walls are a finer level's sets
/// its time step by their speed, as an unrefined one does: a cylinder
/// spinning at 100 mm/s at its surface in water on 1 mm cells started
/// at 16.7 cells a step (its levels' speed scale was the box faces'
/// alone, none), 0.05 now.
#[test]
fn a_refined_flows_moving_walls_set_its_time_step() {
    let st = refined_closed(100.0 / 8.0, 0.0, 1e-3);
    let lb = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap();
    let fine = lb.lattice;
    let u = 100.0 * fine.dt / fine.dx;
    assert!(lb.levels.is_some(), "not refined");
    assert!(u <= 1.01 * st.lattice_speed, "the spinning wall at {u:.3} cells a step on the finest level");
}

/// A refined closed flow driven by a lid only its coarser level meets
/// is held at its mass on every level (`Lbm::hold_mass`): the finest
/// level's walls are still, yet its step takes the correction (it was
/// held only where the finest level's own walls moved).
#[test]
fn a_refined_closed_cavity_is_held_at_its_mass() {
    let st = refined_closed(0.0, 100.0, 0.1);
    let mut lb = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap();
    assert!(lb.levels.is_some() && lb.hold, "a lid-driven refined cavity not held");
    let places = refine::places(&st, &Ctx::new(0.0, vec![])).unwrap();
    let finest = refine::level_setup(&st, places.last().unwrap(), places[0].grid[1], st.h);
    assert!(!moves_fluid(&[(&finest, &lb.vox, 0.0)]), "the finest level meets the lid");
    let m0 = lb.mass();
    for _ in 0..10 {
        lb.run(200);
        lb.hold_mass(m0);
    }
    lb.run(1);
    let mass = lb.mass() / m0 - 1.0;
    // (1.4e-7, RTX 3080; the finest level's step without the
    // correction 4.2e-6, none held 1.1e-4)
    eprintln!("refined closed cavity: mass {mass:+.2e} after 2001 steps");
    assert!(mass.abs() < 1e-6, "mass {mass:+.2e}");
}

/// A kernel that does not build is not kept: built again, it fails
/// again, saying why (kept, a retry took its invalid pipeline and
/// failed only at its dispatch).
#[test]
fn a_kernel_that_does_not_build_is_not_kept() {
    let lb = Lbm::new(&pipe_along(8.0, 4.0, 10.0, [1.0, 0.0, 0.0]), &Ctx::new(0.0, vec![])).unwrap();
    let k = shader::Kernel { src: "@compute @workgroup_size(1) fn main() { let x: u32 = 1.5; }".into(), bindings: vec![] };
    for _ in 0..2 {
        let b = gpu::pipeline(lb.gpu.device(), &k);
        assert!(b.new && b.error.is_some(), "built {} with error {:?}", b.new, b.error);
    }
}

/// The monitor's dispatch can run more workgroups than it sums (its
/// rows of 65535 across, the last part full: 16,777,216 cells took
/// 131,070 for 65,536): those past write nothing. Dispatched so here
/// on a small lattice, its sums are as an exact dispatch's. (Vulkan's
/// drivers drop a write past a buffer, so on them this passes without
/// the kernel's guard too; Metal, through naga's clamp, wrote them onto
/// the last workgroup's.)
#[test]
fn the_monitor_writes_no_workgroup_past_its_own() {
    let lb = Lbm::new(&pipe_along(8.0, 4.0, 10.0, [1.0, 0.0, 0.0]), &Ctx::new(0.0, vec![])).unwrap();
    lb.gpu.finish();
    let exact = lb.gpu.monitor_parts(1, 1);
    let n = exact.len() as u32;
    let past = lb.gpu.monitor_parts(n, 2);
    let exact = lb.gpu.monitor_parts(n, 1);
    assert!(n > 1 && exact.iter().flatten().all(|v| v.is_finite()));
    assert_eq!(past.iter().flatten().map(|v| v.to_bits()).collect::<Vec<_>>(), exact.iter().flatten().map(|v| v.to_bits()).collect::<Vec<_>>());
}

/// The step's bulk part runs a thread a bulk cell (fluid, no record),
/// not one a cell of the box: in a ball of fluid filling half its box,
/// the solid half's threads ended at once and left lavapipe's threads
/// given them idle.
#[test]
fn the_bulk_step_runs_only_the_bulk_cells() {
    let mut g = Graph::new();
    let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
    let sq: Vec<_> = [x, y, z].map(|v| g.un(UnOp::Square, v)).into();
    let rr = g.add(sq[0], sq[1]);
    let rr = g.add(rr, sq[2]);
    let rr = g.un(UnOp::Sqrt, rr);
    let r = g.constant(8.0);
    let f = g.sub(rr, r);
    let st = Setup::new(Tape::new(&g, f), [-10.0; 3], [10.0; 3], 1.0, 0.1, 1000.0);
    let lb = Lbm::new(&st, &Ctx::new(0.0, vec![])).unwrap();
    let (threads, bulk, recs, cells) = lb.gpu.bulk_threads();
    assert!(bulk > 0 && bulk < cells / 2, "{bulk} bulk cells of {cells}");
    let expected = if lb.gpu.adapter.contains(", Cpu)") && recs > 0 {
        bulk.next_multiple_of(shader::CPU_WG as usize) + recs.next_multiple_of(shader::CPU_WG as usize)
    } else {
        bulk.next_multiple_of(shader::WG as usize)
    };
    assert_eq!(threads, expected, "the step's threads, for {bulk} bulk + {recs} record cells of {cells}");
}

/// Every read records, after its copy and before the copy is read, the
/// barrier Vulkan requires for the host to see what the GPU wrote
/// (readback.rs): without it, NVIDIA's driver on a GB10 lets the first
/// words read be what the buffer held before, about once in 100,000
/// reads of 1 MiB. That takes a GB10 and a million reads to show; this
/// fails without the barrier on any Vulkan GPU (lavapipe included).
#[test]
fn every_read_records_the_host_read_barrier() {
    let mut lb = Lbm::new(&pipe(4.0, 2.0, 10.0), &Ctx::new(0.0, vec![])).unwrap();
    lb.init(|_| (0.0, [0.0; 3]));
    let (reads, barriers) = (gpu::READS.with(|r| r.get()), readback::barriers_recorded());
    lb.run(20);
    lb.fields(false);
    lb.gpu.monitor();
    lb.sample();
    lb.means();
    let reads = gpu::READS.with(|r| r.get()) - reads;
    let barriers = readback::barriers_recorded() - barriers;
    assert!(reads >= 3, "{reads} reads");
    let want = if readback::is_vulkan(lb.gpu.device_queue().0) { reads } else { 0 };
    assert_eq!(barriers, want, "{reads} reads recorded {barriers} host-read barriers");
}

/// A map completes only once the barrier's submission is done: wgpu
/// completes a map once the last submission using its buffer is, and
/// `make_host_visible` uses the buffer (a clear of no bytes) beside the
/// barrier. That the empty clear is a use shows as wgpu refusing it on
/// a buffer still mapped; were it not one (a wgpu that skips it), a map
/// could complete before the barrier ran, and this fails.
#[test]
fn the_host_read_barrier_holds_back_the_map() {
    let lb = Lbm::new(&pipe(4.0, 2.0, 10.0), &Ctx::new(0.0, vec![])).unwrap();
    let (device, queue) = lb.gpu.device_queue();
    let buf =
        device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 16, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    buf.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    readback::make_host_visible(device, queue, &[&buf]);
    let refused = pollster::block_on(scope.pop());
    assert!(refused.is_some(), "the barrier's submission does not use the buffer it is for: its map can complete before the barrier");
}

/// A lattice refused after its thread took the device's turn (too
/// little memory, kernels that do not build) passes the turn on: its
/// thread neither has nor waits for it, so the threads waiting get it
/// in turn, not left waiting for a lattice that never comes.
#[test]
fn a_lattice_refused_on_the_device_leaves_it_to_the_next() {
    gpu::REFUSE.set(true);
    let refused = Lbm::new(&pipe(10.0, 2.0, 50.0), &Ctx::new(0.0, vec![]));
    gpu::REFUSE.set(false);
    assert!(refused.is_err(), "the lattice was not refused");
    assert!(!gpu::in_a_turn(), "the refused lattice's thread kept the device's turn");
}

/// Lattices of different flows stepping at once on one device each
/// answer bit for bit as when stepped alone, their work taking turns on
/// it (`gpu::Turn`): a turbulent pipe (its eddies' sums), a duct fed by
/// flow rate past a moving wall under a body force (its ports' sums), a
/// laminar pipe, twelve at once.
#[test]
fn lattices_stepping_at_once_answer_as_each_alone() {
    let cut = |x: f64, below: bool| {
        field(move |g, p| {
            let c = g.constant(x);
            if below { g.sub(p[0], c) } else { g.sub(c, p[0]) }
        })
    };
    let mut turbulent = pipe(20.0, 3.0, 250.0);
    turbulent.ports[0].drive = Drive::Speed(250.0);
    let mut forced = Setup::new(field(|g, _| g.constant(-1.0)), [0.0; 3], [16.0, 8.0, 8.0], 1.0, 1e-3, 1000.0);
    forced.ports.push(Port { name: "in".into(), region: cut(1.0, true), drive: Drive::Flow(640.0) });
    forced.ports.push(Port { name: "out".into(), region: cut(15.0, false), drive: Drive::Pressure(0.0) });
    forced.faces[1][1] = Face::Moving([20.0, 0.0, 0.0]);
    forced.accel = [0.0, 0.0, -98.1];
    let laminar = pipe(10.0, 4.0, 50.0);
    let flows = [turbulent, forced, laminar];
    let ctx = Ctx::new(0.0, vec![]);
    let answer = |s: &Setup| {
        let mut lb = Lbm::new(s, &ctx).unwrap();
        for _ in 0..8 {
            lb.run(60);
            lb.sample();
            lb.gpu.monitor();
        }
        let (u, p) = lb.fields(false);
        let m = lb.means();
        let mut bits: Vec<u64> = u.iter().flatten().chain(&p).map(|v| v.to_bits() as u64).collect();
        bits.extend(m.flow.iter().chain(&m.pressure).chain(&m.force).map(|v| v.to_bits()));
        bits
    };
    let alone: Vec<Vec<u64>> = flows.iter().map(answer).collect();
    for round in 0..2 {
        let at_once: Vec<(usize, Vec<u64>)> = std::thread::scope(|sc| {
            let runs: Vec<_> = (0..12)
                .map(|k| {
                    (
                        k % flows.len(),
                        sc.spawn({
                            let (flows, answer) = (&flows, &answer);
                            move || answer(&flows[k % flows.len()])
                        }),
                    )
                })
                .collect();
            runs.into_iter().map(|(f, h)| (f, h.join().unwrap())).collect()
        });
        for (f, bits) in at_once {
            let off = bits.iter().zip(&alone[f]).filter(|(a, b)| a != b).count();
            assert!(off == 0, "round {round}: flow {f} stepped with eleven others: {off} of {} values differ from it alone", bits.len());
        }
    }
}

/// Asking for the GPU from many threads at once is safe: the adapters
/// are enumerated once per process. (Each ask enumerated them, and the
/// NVIDIA driver crashed in its adapter query when a process's first
/// asks came at once: a test binary died at its start, 3 runs in 16 on
/// an RTX 3090; 32 threads asking at once, 4 processes in 40.) The
/// crash is a process's first asks', so each try is a fresh process:
/// this test runs itself 20 times. Needs an adapter.
#[test]
fn many_threads_ask_for_the_gpu_at_once() {
    if std::env::var_os("INK_LBM_ASK_AT_ONCE").is_some() {
        let go = std::sync::Barrier::new(32);
        std::thread::scope(|s| {
            for _ in 0..32 {
                s.spawn(|| {
                    go.wait();
                    for _ in 0..20 {
                        gpu_available().unwrap();
                    }
                });
            }
        });
        return;
    }
    let me = std::env::current_exe().unwrap();
    // libtest's name for this test (its path less the crate's): a name that
    // matches none runs nothing, and passes.
    let name = format!("{}::many_threads_ask_for_the_gpu_at_once", module_path!().split_once("::").unwrap().1);
    for k in 0..20 {
        let out = std::process::Command::new(&me).args(["--exact", &name, "--quiet", "--test-threads", "1"]).env("INK_LBM_ASK_AT_ONCE", "1").output().unwrap();
        let ran = String::from_utf8_lossy(&out.stdout).contains("1 passed");
        assert!(out.status.success() && ran, "try {k}: {} ({})", out.status, String::from_utf8_lossy(&out.stderr));
    }
}

/// Records split across arrays (`gpu::plan`, as a binding limit makes
/// them: past 2^31 bytes on a GPU, 128 MiB on lavapipe) are read and
/// written whole by every kernel: a duct whose every cell is a boundary
/// cell, its records in six arrays, steps, samples and pushes exactly as
/// with one. (Needs an adapter.)
#[test]
fn records_split_across_arrays_step_as_one() {
    let mut g = Graph::new();
    let x = g.var(Var::X);
    let fluid = g.constant(-1.0);
    let fluid = Tape::new(&g, fluid);
    let region = |g: &mut Graph, at: f64, sign: f64| {
        let c = g.constant(at);
        let d = g.sub(x, c);
        let k = g.constant(sign);
        let r = g.mul(k, d);
        Tape::new(g, r)
    };
    let mut s = Setup::new(fluid, [0.0, -1.5, -1.5], [16.0, 1.5, 1.5], 1.0, 0.01, 1000.0);
    s.ports.push(Port { name: "in".into(), region: region(&mut g, 2.0, 1.0), drive: Drive::Velocity([10.0, 0.0, 0.0]) });
    s.ports.push(Port { name: "out".into(), region: region(&mut g, 14.0, -1.0), drive: Drive::Pressure(0.0) });
    let ctx = Ctx::new(0.0, vec![]);
    let run = |cap: Option<u64>| {
        let mut lb = Lbm::on(&s, Domain::new(&s, &ctx).unwrap(), cap, None).unwrap();
        for _ in 0..5 {
            lb.run(60);
            lb.sample();
        }
        lb.finish();
        let r: Vec<f32> = lb.gpu.records().iter().flat_map(|r| [r.force[0], r.force[1], r.force[2], r.flux, r.pressure]).collect();
        (lb.gpu.chunks(), lb.fields(true), lb.fields(false), r)
    };
    let one = run(None);
    // Metal caps only records. Elsewhere stress all bindings down to
    // the smallest limit the per-cell arrays allow (out, 16 bytes a cell).
    let cap = if cfg!(target_os = "macos") {
        let records = Domain::new(&s, &ctx).unwrap().vox.rec.sums();
        records.div_ceil(6) * 4 * crate::shader::STRIDE
    } else {
        16 * 16 * 3 * 3
    };
    let split = run(Some(cap as u64));
    #[cfg(target_os = "macos")]
    assert_eq!(split.0, 6);
    assert_eq!(one.0, 1);
    assert!(split.0 >= 3, "{} arrays", split.0);
    let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
    let flat3 = |v: &[[f32; 3]]| bits(&v.concat());
    assert_eq!(flat3(&one.1.0), flat3(&split.1.0), "mean velocity");
    assert_eq!(bits(&one.1.1), bits(&split.1.1), "mean pressure");
    assert_eq!(flat3(&one.2.0), flat3(&split.2.0), "velocity");
    assert_eq!(bits(&one.3), bits(&split.3), "records");
    assert!(one.2.0.iter().any(|u| u[0] > 1.0), "the duct flows");
}
