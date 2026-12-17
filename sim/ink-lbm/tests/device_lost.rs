//! A GPU the driver loses mid-solve (its memory run out, a reset): in a
//! process of its own, as the device it loses is the process's.
// test: gpu

mod common;
use common::*;
use ink_lbm::{Error, Face, Setup, solve, solve_with};

/// Water through a periodic square duct under a body force.
fn duct() -> Setup {
    let fluid = tape(|g, [_, y, z]| {
        let y = g.un(ink_core::graph::UnOp::Abs, y);
        let z = g.un(ink_core::graph::UnOp::Abs, z);
        let m = g.max(y, z);
        let a = g.constant(2.0);
        g.sub(m, a)
    });
    let mut s = Setup::new(fluid, [0.0, -3.0, -3.0], [2.0, 3.0, 3.0], 0.5, 1e-3, 1000.0);
    s.faces[0] = [Face::Periodic; 2];
    s.accel = [100.0, 0.0, 0.0];
    s.speed = Some(50.0);
    s.max_steps = 20_000;
    s
}

/// (One test: each case loses the process's device.)
#[test]
fn a_gpu_lost_mid_solve_is_an_error_and_a_callers_panic_stays_its_own() {
    gpu();
    lost_by_one_of_four_solves();
    a_callers_panic_passes();
}

/// A solve's watch that loses the device and panics: before the solve has a
/// device (the cached one warm from another solve's) and after (its own,
/// lost). Before, the loss anywhere in the process made the caller's panic
/// a GPU error ("solve again"), hiding the caller's bug.
fn a_callers_panic_passes() {
    for at in [1, 3] {
        solve(&duct(), &ctx()).expect("a solve warms the device");
        let out = std::panic::catch_unwind(|| {
            let mut calls = 0;
            solve_with(&duct(), &ctx(), &mut |_| {
                calls += 1;
                if calls == at {
                    ink_lbm::lose_devices();
                    panic!("the caller's own bug");
                }
                true
            })
        });
        let p = out.err().unwrap_or_else(|| panic!("at call {at}: the caller's panic became an answer"));
        assert_eq!(p.downcast_ref::<&str>(), Some(&"the caller's own bug"), "at call {at}");
    }
}

fn lost_by_one_of_four_solves() {
    // Four solves share the process's device; one loses it mid-solve.
    // Before, wgpu's panic at the next poll or read-back ("Parent device is
    // lost", "map: BufferAsyncError") took each solve down, a read-back's
    // callback panicking again as the unwinding dropped its buffer aborted
    // the process, and the lost device stayed the process's, so every later
    // solve failed too.
    let solves: Vec<_> = (0..4)
        .map(|k| {
            std::thread::spawn(move || {
                let mut calls = 0;
                solve_with(&duct(), &ctx(), &mut |p| {
                    calls += 1;
                    if k == 0 && p.lattice.is_some() && calls == 3 {
                        ink_lbm::lose_devices();
                    }
                    true
                })
            })
        })
        .collect();
    let mut lost = 0;
    for s in solves {
        match s.join().expect("a solve answered") {
            Err(Error::Gpu(m)) if m.contains("lost") => lost += 1,
            Err(e) => panic!("{e}"),
            Ok(_) => {}
        }
    }
    assert!(lost >= 1 && !ink_lbm::losses().is_empty(), "{lost} solves lost the GPU");
    let sol = solve(&duct(), &ctx()).expect("the next solve opens another device");
    assert!(sol.report.steps > 0);
}
