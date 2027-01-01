//! `ink-bom` and `ink-bench`'s command lines, as a library: their binaries are thin wrappers, and
//! a binary that builds them in runs them in-process.

mod bom;

/// Runs `ink-bom ARGS...` (the arguments after the program name) and returns its exit code.
pub fn run_bom(args: &[String], registry: fn() -> &'static ink::lang::Registry) -> i32 {
    bom::run_cli(args.iter().map(std::ffi::OsString::from).collect(), Some(registry))
}

/// [`run_bom`] on the process's own arguments, which may not be UTF-8.
pub fn run_bom_os(args: Vec<std::ffi::OsString>) -> i32 {
    bom::run_cli(args, None)
}

/// Runs `ink-bench ARGS...`, the old name of `ink shop` (the arguments after the program name) and returns its exit code.
pub fn run_bench(args: &[String]) -> i32 {
    ink_cli::run_bench(args, env!("CARGO_PKG_VERSION"))
}
