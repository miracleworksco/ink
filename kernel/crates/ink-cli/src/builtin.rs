//! Built-in tools: commands a distribution links into its own `ink` binary rather than finding
//! as an external plugin (`*.ink-plugin.json`). Each answers `ink NAME ARGS...` in-process,
//! is listed by `ink --help`, `ink help NAME`, `ink spec` and `ink doctor`, and, when
//! `mcp_exposed`, by `ink mcp` as a plugin's command would be, run by this binary again.
//! A built-in tool's name or alias is never an external plugin's.

use std::sync::OnceLock;

/// Which MCP tool runs a built-in tool's call: as a plugin manifest's `writes`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuiltinWrites {
    /// Only reads: the `ink` tool's.
    No,
    /// Always writes: the `ink_write` tool's.
    Yes,
    /// Writes when its first word is one of `writes`; with `reads` given, only reads when it is one
    /// of those, and any other first word is refused on both tools.
    ByAction { writes: &'static [&'static str], reads: Option<&'static [&'static str]> },
}

/// One built-in tool, `ink NAME ARGS...`.
#[derive(Clone, Copy, Debug)]
pub struct BuiltinTool {
    /// Its command, `ink NAME`.
    pub name: &'static str,
    /// The capability `ink doctor` reports it as.
    pub capability: &'static str,
    /// Other commands that run it (`ink draw` for `ink drawing`); the CLI's only, not MCP's.
    pub aliases: &'static [&'static str],
    /// The command that is now the way to ask what this answers. It still runs, and no list for people has it.
    pub now: Option<&'static str>,
    /// One line on what it is, for `ink help NAME`.
    pub summary: &'static str,
    /// What the command does, for `ink --help` and `ink help NAME`.
    pub help: &'static str,
    /// The `ink` (read) MCP tool's line on it.
    pub read_help: &'static str,
    /// The `ink_write` MCP tool's line on it.
    pub write_help: &'static str,
    pub writes: BuiltinWrites,
    /// Its MCP call takes `query` words.
    pub reads_words: bool,
    /// Dot paths into its JSON answer whose values are PNGs to show.
    pub image_fields: &'static [&'static str],
    /// Its guide's section in `ink spec`, and the guide.
    pub spec_section: Option<&'static str>,
    pub spec_text: Option<&'static str>,
    /// Whether `ink mcp` offers it (a daemon such as an engine is not a call).
    pub mcp_exposed: bool,
    /// Runs it on the arguments after its name; its exit code.
    pub run: fn(&[String]) -> i32,
}

static BUILTINS: OnceLock<&'static [BuiltinTool]> = OnceLock::new();

pub(crate) fn set(tools: &'static [BuiltinTool]) {
    BUILTINS.set(tools).ok();
}

/// The built-in tools this binary was given (`main_with_builtins`): none for the kernel's `ink`.
pub fn builtins() -> &'static [BuiltinTool] {
    BUILTINS.get().copied().unwrap_or(&[])
}

/// The built-in tool `cmd` names, by its name or an alias.
pub fn builtin_tool(cmd: &str) -> Option<&'static BuiltinTool> {
    builtins().iter().find(|t| t.name == cmd || t.aliases.contains(&cmd))
}

/// Every command a built-in tool answers: names, then aliases.
pub(crate) fn names() -> impl Iterator<Item = &'static str> {
    builtins().iter().map(|t| t.name).chain(builtins().iter().flat_map(|t| t.aliases.iter().copied()))
}

/// `ink NAME ARGS...` for a built-in tool, in this process: a leading `--` is dropped, as a plugin's.
pub(crate) fn run(tool: &BuiltinTool, args: &[String]) -> i32 {
    let args = match args.split_first() {
        Some((first, rest)) if first == "--" => rest,
        _ => args,
    };
    (tool.run)(args)
}

/// A built-in tool for tests: `name` answers with its exit code 7.
#[cfg(test)]
pub(crate) const fn test_tool(name: &'static str, writes: BuiltinWrites, spec_section: Option<&'static str>, spec_text: Option<&'static str>) -> BuiltinTool {
    fn seven(_: &[String]) -> i32 {
        7
    }
    BuiltinTool {
        name,
        capability: name,
        now: None,
        aliases: &[],
        summary: "",
        help: "a built-in tool",
        read_help: "",
        write_help: "",
        writes,
        reads_words: true,
        image_fields: &[],
        spec_section,
        spec_text,
        mcp_exposed: true,
        run: seven,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_built_in_tool_runs_in_process_past_one_leading_separator() {
        let t = test_tool("verify", BuiltinWrites::No, None, None);
        fn count(args: &[String]) -> i32 {
            args.len() as i32
        }
        let t = BuiltinTool { run: count, ..t };
        let words = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(run(&t, &words(&["--", "check", "a.ink"])), 2);
        assert_eq!(run(&t, &words(&["check", "--", "a.ink"])), 3);
        assert_eq!(run(&t, &[]), 0);
    }
}
