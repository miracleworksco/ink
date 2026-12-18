//! `ink` with the live engine built in: ink-ext's command line (the kernel's packages and the
//! simulation packages), and `ink engine`, the daemon behind the viewer.

/// The engine's command, built into this binary.
static BUILTINS: &[ink_cli::BuiltinTool] = &[ink_engine::cli::BUILTIN];

fn main() {
    // SAFETY (each): the process's first thread, before it starts another.
    unsafe { ink_ext::flow::lavapipe_threads() };
    // The engine finds the `ink` it runs `ink check`, `ink mass` and solves with as this one.
    unsafe { ink_engine::cli::name_this_binary() };
    // The CLI accepts UTF-8. Lossy conversion could silently select a different file.
    let Ok(args) = std::env::args_os().skip(1).map(|a| a.into_string()).collect::<Result<Vec<_>, _>>() else {
        eprintln!("ink: arguments and paths must be valid UTF-8");
        std::process::exit(2);
    };
    // The engine runs its own tokio runtime, from this thread rather than ink's worker.
    if let Some(code) = ink_engine::cli::dispatch(&args) {
        std::process::exit(code);
    }
    ink_cli::main_with_builtins(ink_ext::registry(), ink_ext::SPEC, concat!("ink-bin ", env!("CARGO_PKG_VERSION")), Some(ink_ext::solvers), BUILTINS)
}
