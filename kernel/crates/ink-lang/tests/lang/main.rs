//! ink-lang's integration tests, built as one binary: each file is a module, so a test is named `file::test`
//! (`cargo test -p ink-lang --test lang symmetry::`). A test that sets what the whole process shares
//! (`ink_kernel::stop`'s deadline) runs in a process of its own (`ran_alone`). `load_work` stays a binary of its
//! own: its allocator, which counts, is the whole program's.

mod ladder_retry_stopped;
mod load_fast_parity;
mod loose_stopped;
mod stopped_boxes;
mod stopped_placement;
mod symmetry;
mod wires_out_of_time;

/// Whether `test` (its path in this binary) has just run in a process of its own, and passed there. False in that
/// process, which runs it alone.
fn ran_alone(test: &str) -> bool {
    if std::env::var_os("INK_TEST_ALONE").is_some_and(|t| t == test) {
        return false;
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--include-ignored", "--nocapture", "--test-threads=1"])
        .env("INK_TEST_ALONE", test)
        .output()
        .unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success() && said.contains("1 passed"), "{test}, in a process of its own:\n{said}");
    true
}

/// This process's CPU time, s: the work it has done. Wall time counts what a loaded machine kept it waiting too.
#[cfg(all(any(target_os = "linux", target_os = "macos"), target_pointer_width = "64"))]
fn worked() -> f64 {
    #[repr(C)]
    struct Timespec {
        sec: i64,
        nsec: i64,
    }
    unsafe extern "C" {
        fn clock_gettime(clock: i32, t: *mut Timespec) -> i32;
    }
    const PROCESS_CPUTIME: i32 = if cfg!(target_os = "macos") { 12 } else { 2 };
    let mut t = Timespec { sec: 0, nsec: 0 };
    // SAFETY: writes the process's CPU clock into `t`, a C timespec on a 64-bit target.
    assert_eq!(unsafe { clock_gettime(PROCESS_CPUTIME, &mut t) }, 0, "the process's CPU clock");
    t.sec as f64 + t.nsec as f64 * 1e-9
}

#[cfg(not(all(any(target_os = "linux", target_os = "macos"), target_pointer_width = "64")))]
fn worked() -> f64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_secs_f64()
}
