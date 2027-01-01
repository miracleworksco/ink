//! The engine command registered by the unified Ink runtime.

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
