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
