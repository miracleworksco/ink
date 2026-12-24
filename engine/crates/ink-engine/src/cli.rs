//! `ink engine`: the engine as a command built into an `ink` binary, for every `ink` that
//! carries it (the public one, engine/crates/ink-bin, and any distribution built on it).

use ink_cli::{BuiltinTool, BuiltinWrites};

/// `ink engine` as `ink --help`, `ink help engine` and `ink doctor` describe it. It is a
/// daemon, not a call, so `ink mcp` does not offer it.
pub const BUILTIN: BuiltinTool = BuiltinTool {
    now: None,
    name: "engine",
    capability: "engine",
    aliases: &[],
    summary: "The live engine behind the viewer: .ink loading, file watch, checks, mass, catalog, an SSE/HTTP API and the live viewer's MCP server.",
    help: "Run the live engine daemon (--project DIR, --model FILE, --port N, --token T, --exit-on-stdin-eof); prints one ready JSON line.",
    read_help: "",
    write_help: "",
    writes: BuiltinWrites::No,
    reads_words: false,
    image_fields: &[],
    spec_section: None,
    spec_text: None,
    mcp_exposed: false,
    run: crate::run_cli,
};

/// Names this binary to what the engine runs (`ink check`, `ink mass`, a study's solve): sets
/// `INK_BIN` to it, unless the caller set it already.
///
/// # Safety
/// Call it from the process's first thread, before it starts another (it sets the environment).
pub unsafe fn name_this_binary() {
    if std::env::var_os("INK_BIN").is_none()
        && let Ok(exe) = std::env::current_exe()
    {
        // SAFETY: the caller's: no other thread reads the environment yet.
        unsafe { std::env::set_var("INK_BIN", ink_cli::winpath::clean_path(&exe)) };
    }
}

/// `ink engine ARGS...` (ARGS: those after the program name) run on this thread, and its exit
/// code; `None` for any other command. Called before the CLI starts its worker thread, so the
/// engine's tokio runtime is its own rather than one nested in ink's 256 MiB worker.
pub fn dispatch(args: &[String]) -> Option<i32> {
    let (first, rest) = args.split_first()?;
    (first == "engine").then(|| crate::run_cli(rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_engine_is_run_here() {
        let words = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(dispatch(&words(&["engine", "--version"])), Some(0));
        assert_eq!(dispatch(&words(&["engine", "--no-such-flag"])), Some(2));
        for other in [&["check", "engine"][..], &["--version"], &[]] {
            assert_eq!(dispatch(&words(other)), None, "{other:?}");
        }
    }
}
