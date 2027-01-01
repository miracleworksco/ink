fn main() {
    let mut argv = std::env::args_os();
    let stem = argv.next().map(|a| ink_runtime::argv0_stem(&a)).unwrap_or_default();
    // The CLI accepts UTF-8. Lossy conversion could silently select a different file.
    let Ok(args) = argv.map(|a| a.into_string()).collect::<Result<Vec<_>, _>>() else {
        eprintln!("ink: arguments and paths must be valid UTF-8");
        std::process::exit(2);
    };
    // A service outlives whoever reads its first line.
    if !matches!(args.first().map(String::as_str), Some("engine" | "mcp" | "mcp-worker" | "print-server" | "print-bridge")) {
        ink_runtime::end_quietly_when_the_reader_has_gone();
    }
    // SAFETY (all env writes below): the process's first thread, before it starts another.
    if let Some(code) = unsafe { ink_runtime::dispatch_argv0(&stem, &args) } {
        std::process::exit(code);
    }
    if args.len() == 1 && args[0] == "--version" {
        ink_runtime::print_version_and_exit();
    }
    if let Some(code) = unsafe { ink_runtime::dispatch_builtin(&args) } {
        std::process::exit(code);
    }
    let first = args.first().map(String::as_str);
    // Avoid cgroup/affinity reads on commands that never invoke Mesa lavapipe (`ink-lbm` / `ink-flow`).
    let may_run_flow = matches!(first, Some("flow" | "require" | "solve" | "topology" | "effort" | "mcp" | "mcp-worker"))
        || (first == Some("check") && args.iter().any(|a| a == "--stage" || a.starts_with("--stage=")));
    if may_run_flow {
        unsafe { ink_ext::flow::lavapipe_threads() };
    }
    // Pure static help/spec/std queries neither spawn child `ink` binaries nor resolve catalog imports.
    let pure_doc = matches!(first, Some("--help" | "-h" | "help" | "spec" | "std"));
    if !pure_doc {
        // Told to the tools and plugins this runs: one `ink` answers everything (ink-buy then asks
        // this binary for a BOM, never an installed ink-bom), and INK_BIN names it.
        unsafe { ink_runtime::prepare_runtime_env() };
    }
    if !matches!(first, Some("--help" | "-h" | "spec" | "std")) || args.len() > 1 {
        ink_runtime::register_operations();
    }
    ink_cli::set_plugin_hints(ink_runtime::PLUGIN_HINTS);
    // Only commands that actually read the concatenated language reference need `ink_hosted::spec()`.
    let needs_spec = match first {
        Some("spec" | "std" | "mcp" | "mcp-worker") => true,
        Some("help" | "--help" | "-h") => args.iter().skip(1).any(|a| a.starts_with("std.")),
        _ => false,
    };
    let spec = if needs_spec { ink_hosted::spec() } else { "" };
    ink_cli::main_with_builtins(ink_hosted::registry(), spec, ink_runtime::version_string(), Some(ink_ext::solvers), ink_runtime::BUILTINS)
}
