//! The two generic tools, `ink` (reads) and `ink_write` (file writes and approved vendor calls):
//! a command and a free options object each, and the server's instructions.

use serde_json::{Value as J, json};

use super::{READ, TIMEOUT_S, ToolMode, WRITE};
use crate::plugin;
use ink::lang::command::{Args, Opt, Writes};

/// Every command a tool runs: ink's own, its packages', then its plugins'.
pub fn commands() -> Vec<&'static str> {
    let own = crate::commands(crate::registry()).into_iter().map(|(c, _)| c).filter(|&c| !matches!(c, "mcp" | "plugins"));
    own.chain(plugin::commands().map(|(_, c)| c.name.as_str())).collect()
}

pub fn instructions(mode: ToolMode) -> String {
    match mode {
        ToolMode::Default => "Use ink_help for schemas and recipes. Units are mm, g, N, MPa, s and deg. \
            Search before modeling hardware and batch import paths for local frames. A successful call means execution only. \
            Before handoff run ink_check with stage proof, then answer its not_checked. Report blockers and what is left."
            .into(),
        ToolMode::Minimal => format!(
            "Use `{READ}` for reads and `{WRITE}` for writes with command, file and options. \
            Ask command help for options. To check a design use command check with stage proof, then answer its not_checked. Report blockers and what is left."
        ),
        ToolMode::Full => {
            let order = if plugin::runs("verify") { " Use verify draft-sequence for build order." } else { "" };
            format!(
                "Use typed tools or ink and ink_write with command, file and options. Ask spec for section Tour when you need language syntax. \
                t is time in seconds (default 0). Set require_proven to demand proof of the requested checks. \
                To check a design use ink_check with stage proof, then answer its not_checked. Report blockers and what is left.{order}"
            )
        }
    }
}

/// Concise one-line summary for MCP tool descriptions (no repeated CLI man-page prose).
pub(super) fn brief(cmd: &str) -> &'static str {
    match cmd {
        "check" => "Load the model. With stage proof: is it sound, and what is left to ask?",
        "describe" => "Measure placed bodies and check file claims. Feature hints and mesh topology can miss detail.",
        "eval" => "Field value, gradient, and param/t rates at points.",
        "bounds" => "Proven outer box. May exceed part size.",
        "mass" => "Mass, volume, centre of mass, and inertia.",
        "slice" => "Cross-section loops in a plane (or DXF with out).",
        "mesh" => "STL/3MF with mesh_extents (mm) and optional print-check, or GLB.",
        "components" => "Proven cavity count and mesh shells.",
        "interfere" => "Do any parts overlap, or come closer than min-clearance? Read all_pairs_proven_clear within verification_scope.",
        "require" => "Check specific claims with witnesses. For collisions use command interfere.",
        "ray" => "First ray hits (point, normal, target).",
        "distance" => "Proven minimum distance between two targets.",
        "render" => "Labelled PNG views (inline, or to file with out).",
        "print-check" => "Fast FDM printability check (+z up).",
        "spec" => "Language reference: contents, section (e.g. Tour), or form.",
        "std" => "Standard library: contents, section, or definition.",
        "doctor" => "Diagnose local ink installation, engine, plugins, catalog, and platform health.",
        "shop" => "Shop Profile memory: options.action read/list/presets; remember/init/use on ink_write.",
        _ => crate::registry().command(cmd).map(|c| c.help).or_else(|| crate::COMMANDS.iter().find(|c| c.0 == cmd).map(|c| c.1)).unwrap_or(""),
    }
}

pub fn reads_words() -> bool {
    commands().iter().any(|c| crate::words(crate::registry(), c).is_some()) || plugin::commands().any(|(_, c)| c.reads_words)
}

/// render's `out`: given, the file it writes; not given, the tool's own picture, shown and removed.
pub const OWN_PICTURE: (&str, &str) = ("render", "out");

pub fn opts_of(cmd: &str) -> Vec<Opt> {
    let all = crate::commands(crate::registry());
    let opts = all.into_iter().find(|c| c.0 == cmd).map_or(&[][..], |c| c.1);
    opts.iter().map(|o| if (cmd, o.name) == OWN_PICTURE { Opt::writes(o.name) } else { *o }).collect()
}

pub fn writes_file(a: &Args) -> bool {
    opts_of(&a.cmd).iter().any(|o| match o.writes {
        Writes::No => false,
        Writes::File => a.opts.contains_key(o.name),
        Writes::FileOrOwn => true,
    })
}

/// Whether lists name `cmd`. One that is an old name runs wherever it is called, and is offered nowhere.
pub(crate) fn offered(cmd: &str) -> bool {
    crate::help::old_name(cmd).is_none() && plugin::command(cmd).is_none_or(|(_, p)| p.now.is_none())
}

fn tool_commands(write: bool) -> Vec<&'static str> {
    let any = |c: &str, w: fn(Writes) -> bool| opts_of(c).iter().any(|o| w(o.writes));
    commands()
        .into_iter()
        .filter(|c| match plugin::command(c) {
            Some((_, p)) => p.on_tool(write),
            None if *c == "shop" => true,
            None if write => any(c, |w| w != Writes::No),
            None => !any(c, |w| w == Writes::FileOrOwn),
        })
        .collect()
}

/// The calls that write a file, among those with no tool of their own.
fn to_write(own: &[&str]) -> String {
    let calls: Vec<String> = tool_commands(true)
        .into_iter()
        .filter(|c| !own.contains(c))
        .filter(|c| offered(c))
        .map(|c| {
            let opts = opts_of(c);
            let given: Vec<&str> = opts.iter().filter(|o| o.writes == Writes::File).map(|o| o.name).collect();
            match plugin::command(c).map(|(_, p)| &p.writes) {
                Some(plugin::Writes::ByAction { writes, .. }) => return format!("{c} {}", writes.join("/")),
                Some(_) => return c.to_string(),
                None if c == "shop" => return format!("{c} {}", crate::cli::shop::WRITES.join("/")),
                None => {}
            }
            match opts.iter().any(|o| o.writes == Writes::FileOrOwn) {
                true => c.to_string(),
                false => format!("{c} given {}", given.join(" or ")),
            }
        })
        .collect();
    calls.join(", ")
}

/// Each command's line is said once: `ink_write` leaves out one `ink` has, and beside the declared
/// tools both leave out a command with a tool of its own.
fn description(write: bool, declared: bool) -> String {
    let own = if declared { super::ops::commands() } else { Vec::new() };
    let mut d = match write {
        false => format!("Read with ink (options in \"options\", units mm/g/N/MPa/s/deg). A call that writes a file ({}) is `{WRITE}`'s.", to_write(&own)),
        true => format!("Write or overwrite a file, or contact suppliers after explicit approval. Commands and arguments are `{READ}`'s."),
    };
    if declared && !write {
        d += "\nA command with an ink_ tool of its own does what that says.";
    }
    let read = tool_commands(false);
    let mut mine = tool_commands(write);
    mine.retain(|c| offered(c) && !own.contains(c) && !(write && plugin::command(c).is_none() && read.contains(c)));
    for (name, _, _) in crate::COMMANDS.iter().filter(|c| mine.contains(&c.0) && c.0 != "help") {
        d += &format!("\n{name}: {}", brief(name));
    }
    for c in crate::registry().commands().filter(|c| mine.contains(&c.name)) {
        d += &format!("\n{}: {}", c.name, c.help);
    }
    for (_, c) in plugin::commands().filter(|(_, c)| mine.contains(&c.name.as_str())) {
        d += &format!("\n{}: {}", c.name, if write { &c.write_help } else { &c.read_help });
    }
    if write { d } else { d + "\nhelp: file COMMAND gives its options." }
}

/// `declared`: whether the tools of one command each (`ops`) are listed beside it.
pub fn tool(write: bool, declared: bool) -> J {
    let title = if write { "Write files with ink" } else { "Query models with ink" };
    let mut t = json!({
        "name": if write { WRITE } else { READ },
        "title": title,
        "description": description(write, declared),
        "annotations": {"readOnlyHint": !write, "destructiveHint": write, "idempotentHint": true, "openWorldHint": plugin::runs("pcb")},
        "inputSchema": {
            "type": "object",
            "properties": {
                "command": {"type": "string", "enum": tool_commands(write).into_iter().filter(|c| offered(c)).collect::<Vec<_>>()},
                "file": {"type": "string", "description": if reads_words() { "The .ink file (none for help, spec, std and commands that read words)." } else { "The .ink file (none for help, spec and std)." }},
                "query": {"type": "string", "description": "The words for a command that reads words, not a file."},
                "options": {"type": "object", "description": "Use true for flags and string lists to repeat options."},
                "timeout_s": {"type": "number", "description": format!("Return completed work after this many seconds (default {TIMEOUT_S}).")},
            },
            "required": ["command"],
            "additionalProperties": false,
        },
    });
    if !reads_words() {
        t["inputSchema"]["properties"].as_object_mut().unwrap().remove("query");
    }
    if write {
        let by: serde_json::Map<String, J> = tool_commands(true)
            .into_iter()
            .map(|c| {
                let opts = opts_of(c);
                let given: Vec<&str> = opts.iter().filter(|o| o.writes == Writes::File).map(|o| o.name).collect();
                let writes = match plugin::command(c).map(|(_, p)| &p.writes) {
                    None if c == "shop" => json!({"always": false, "given": [], "actions": crate::cli::shop::WRITES, "read_actions": crate::cli::shop::READS}),
                    Some(plugin::Writes::ByAction { writes, reads: None }) => json!({"always": false, "given": [], "actions": writes}),
                    Some(plugin::Writes::ByAction { writes, reads: Some(reads) }) => json!({"always": false, "given": [], "actions": writes, "read_actions": reads}),
                    Some(w) => json!({"always": *w == plugin::Writes::Yes, "given": []}),
                    None => json!({"always": opts.iter().any(|o| o.writes == Writes::FileOrOwn), "given": given}),
                };
                (c.to_string(), writes)
            })
            .collect();
        t["_meta"] = json!({"ink/writes": by});
    }
    t
}
