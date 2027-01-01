//! `ink-verify`: exact-SDF assembly verification, DFA, and DFM for Ink.
//!
//! Exit codes are a contract: `0` passed or nothing to check, `3` failed or incomplete, `1` usage, input
//! or file error. With `--json`, stdout carries exactly one JSON document (errors included);
//! human-readable text and diagnostics never mix into it.

#[path = "access.rs"]
mod access;
#[path = "checks.rs"]
mod checks;
#[path = "dfm.rs"]
mod dfm;
#[path = "kernel.rs"]
mod kernel;
#[path = "motion.rs"]
mod motion;
#[path = "spatial.rs"]
mod spatial;

use access::{cmd_service_access, cmd_tool_access};
use checks::{cmd_report, cmd_retention, cmd_verify, cmd_wall};
use dfm::cmd_dfm;
use ink_verify_cli::args::Args;
use ink_verify_cli::info::cmd_info;
use ink_verify_cli::output::Out;
use ink_verify_cli::self_test::cmd_doctor;
use ink_verify_cli::{Cli, CommandSpec};
use motion::{cmd_sequence, cmd_swept};
use spatial::{cmd_draft_sequence, cmd_free_directions};

const USAGE: &str = "\
ink-verify — exact answers about an Ink assembly, one question each

Usage: ink-verify <command> [args] [options]";

const OPTIONS: &str = "\
Common options:
  --json                 One JSON document on stdout
  -q, --quiet            No human output (exit code only)
  --precision P          draft | standard | fine | press_fit | metrology
  --target NAME          Assembly/target inside the .ink file
  --at-time S, --t S     Evaluate the assembly at time S (seconds)
  --param KEY=VAL        Repeat or separate with commas. Use JSON quotes for text containing commas.
  --report FILE          Write a visual report (.html dashboard, .svg drawing, or .json overlay)

Options take `--flag value` or `--flag=value`. Vectors are `x,y,z`; directions also accept
x, +x, -x, y, -y, z, -z. Part lists accept `a,b` or a repeated flag.
Exit codes: 0 passed (or nothing to check), 3 failed or incomplete, 1 an error.
Run `ink-verify <command> --help` for that command's options.";

const COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("doctor", "Is this install's arithmetic exact? A self-test", "doctor [--json]", &[]).no_scene().no_precision().now("ink doctor"),
    CommandSpec::new("cables", "Do moving parts keep clear of the cables (4 mm by default)?", "cables <file.ink> [--min-clearance MM]", &[("min-clearance", true)]).no_precision().now("ink check FILE --cable-clearance MM"),
    CommandSpec::new("attachments", "What evidence is there that each part is fixed to the next: threads, seats, capture, drive?", "attachments <file.ink>", &[]).no_precision(),
    CommandSpec::new(
        "fastener-fit",
        "Thread engagement, bottoming, head seat, driver approach and bearing seats. Check for clashes with ink interfere FILE",
        "fastener-fit <file.ink> [--part A,B] [--max-head-gap MM] [--no-tool-access] [--no-washers] [--no-bearings]",
        &[
            ("part", true),
            ("max-head-gap", true),
            ("no-tool-access", false),
            ("no-washers", false),
            ("no-bearings", false),
        ],
    )
    .no_precision(),
    CommandSpec::new("info", "What parts are there? Bounds, catalog part and material of each", "info <file.ink> [--target T] [--at-time S] [--json]", &[]).no_precision().now("ink inspect FILE --bounds"),
    CommandSpec::new(
        "retention",
        "Does anything come off when it is lifted? Each part must be held by a fastener, a fit or the parts round it",
        "retention <file.ink> [--lift MM]",
        &[("lift", true)],
    )
    .no_precision(),
    CommandSpec::new(
        "report",
        "What `ink interfere` answers of a design, drawn as a page. Also: report wall|verify ... --report FILE",
        "report <file.ink> --report FILE [--min-clearance MM] [--t-span A:B] [--accuracy MM] [--no-contact-zones] \
         [--keepout-box NAME:x0,y0,z0:x1,y1,z1[:gap]]... [--keepout-cyl NAME:ox,oy,oz:ax,ay,az:R:L[:gap]]... [--timeout S]\n\
         \x20 The options are ink interfere's own (ink help interfere).",
        &[
            ("report", true),
            ("min-clearance", true),
            ("t-span", true),
            ("accuracy", true),
            ("no-contact-zones", false),
            ("keepout-box", true),
            ("keepout-cyl", true),
            ("timeout", true),
        ],
    )
    .no_precision(),
    CommandSpec::new("pair", "How far apart are these two parts, and where?", "pair <file.ink> <part_a> <part_b> [--min-clearance MM] [--max-dist MM]", &[("min-clearance", true), ("max-dist", true)])
        .now("ink distance FILE A B"),
    CommandSpec::new(
        "swept",
        "Can this part be pulled out this way without hitting anything?",
        "swept <file.ink> --part NAME [--part NAME2]... --dir D --travel MM [--pitch MM --axis-origin X,Y,Z] \
         [--min-clearance MM] [--sliding PART]... [--ignore PART]...",
        &[("part", true), ("dir", true), ("travel", true), ("pitch", true), ("axis-origin", true), ("min-clearance", true), ("sliding", true), ("ignore", true)],
    ),
    CommandSpec::new(
        "sequence",
        "Does this written build order work, step by step?",
        "sequence <file.ink> [<manifest.json>] [--init-manifest [--dir D] [--travel MM]] [--min-clearance MM]",
        &[("init-manifest", false), ("dir", true), ("travel", true), ("min-clearance", true)],
    ),
    CommandSpec::new(
        "init-sequence",
        "Write a build order to edit, one straight step for each part, for sequence to prove",
        "init-sequence <file.ink> <manifest.json> [--dir D] [--travel MM]",
        &[("dir", true), ("travel", true)],
    ),
    CommandSpec::new(
        "wall",
        "Where is a wall thinner than this?",
        "wall <file.ink> [--part NAME] [--min-wall MM] [--samples N] [--max-opening-deg DEG] [--report FILE]",
        &[("part", true), ("min-wall", true), ("samples", true), ("max-opening-deg", true), ("report", true)],
    ),
    CommandSpec::new("verify", "Do all the checks in this manifest pass?", "verify <manifest.json> [--report FILE]", &[("report", true)]).no_scene(),
    CommandSpec::new(
        "free-directions",
        "Which ways can this part come out?",
        "free-directions <file.ink> --part NAME[,NAME2] [--placed A,B] [--prefer D]... [--no-local] \
         [--min-clearance MM] [--margin MM]",
        &[("part", true), ("placed", true), ("prefer", true), ("no-local", false), ("min-clearance", true), ("margin", true)],
    ),
    CommandSpec::new(
        "draft-sequence",
        "Can it be put together, and in what order? Names what is stuck, and what is only forced",
        "draft-sequence <file.ink> [--base A,B] [--group NAME=A,B]... [--prefer D]... [--no-local] [--min-clearance MM] [--timeout S]",
        &[("base", true), ("group", true), ("prefer", true), ("no-local", false), ("min-clearance", true), ("timeout", true)],
    ),
    CommandSpec::new(
        "tool-access",
        "Can a tool reach each screw and turn it, with everything else in place?",
        "tool-access <file.ink> (--spec REQ.json | (--part NAME[,NAME2...] | --all-fasteners) [--tool TOOL|auto] [--straight] [--axis D] [--point X,Y,Z]) \
         [--installed A,B] [--ignore A,B] [--clock DEG] [--drive-phase DEG] [--swing either|ccw|cw|both] [--min-clearance MM]\n\
         \x20 --tool: auto | hex:<af> | hex-cap:<M> | hex-driver:<af> | hex-driver-cap:<M> | ball-hex:<af> | phillips:<0|1|2> | pozidriv:<0-4> | torx:<size> | ratchet:<1/4|3/8>:<af> | \
         wrench:<af> | wrench-flip:<af> | pinch:<width>[:<clear>]\n\
         \x20 --installed and --ignore take part names or full subassembly paths (e.g. root/guard includes all its parts).\n\
         \x20 --straight verifies a straight axial tool-insertion cylinder along each fastener's head axis (hex driver, screwdriver, or nut driver).\n\
         \x20 --all-fasteners or multiple --part targets evaluate in parallel against one loaded scene.\n\
         \x20 --spec cannot be combined with --part/--all-fasteners/--tool/--straight/--axis/--point; --installed/--clock/--drive-phase/--swing/\
         --min-clearance/--precision override the spec, and --ignore appends to it.",
        &[
            ("spec", true),
            ("part", true),
            ("all-fasteners", false),
            ("tool", true),
            ("straight", false),
            ("axis", true),
            ("point", true),
            ("installed", true),
            ("ignore", true),
            ("clock", true),
            ("drive-phase", true),
            ("swing", true),
            ("min-clearance", true),
        ],
    ),
    CommandSpec::new(
        "service-access",
        "What must come off to reach this part?",
        "service-access <file.ink> (--spec REQ.json | --part NAME) [--fixed A,B] [--ignore A,B] [--ignore-pair A:B]... \
         [--dir D]... [--max-removals N] [--min-clearance MM]\n\
         \x20 --spec cannot be combined with --part; the other options override or extend the spec.",
        &[("spec", true), ("part", true), ("fixed", true), ("ignore", true), ("ignore-pair", true), ("dir", true), ("max-removals", true), ("min-clearance", true)],
    ),
    CommandSpec::new(
        "dfm",
        "Can its parts be made: printed, milled, turned, cut and bent, or molded?",
        "dfm [check] <file.ink> [--process 3d-print|cnc|sheet-metal|molded-plastic] [--part A,B] [--include-cots] [--material NAME] \
         [--setups SPEC]... [--tech fdm|sla|sls|mjf] [--nozzle MM] [--min-wall MM] [--min-hole MM] [--max-overhang DEG] [--max-bridge MM] [--build-dir AXIS] \
         [--thickness MM] [--min-bend-radius MM] [--brake-profile auto|standard|oshcut-5052] [--sheet-spec DESIGN.json] [--min-draft DEG] [--pull-dir AXIS] [--samples N]\n\
         \x20 With no --process, each part is judged by the one it states, (attr process ...).\n\
         \x20 With no --build-dir, a print with a fault standing as it is placed in an assembly is tried on its own six sides, and the answer says which way up it prints.\n\
         \x20 Molded plastic uses the resin minimum draft and +z by default. AXIS accepts ±x, ±y, ±z or dx,dy,dz.\n\
         \x20 --min-bend-radius replaces the catalog minimum inside radius for every selected sheet bend. Use the shop's tooling value for this stock.\n\
         \x20 --brake-profile plans native sheets' forming order with that brake's tooling, as `ink check --brake-profile` does. oshcut-5052 also requires its stock, 0.9906 mm radius and K 0.4. auto (default) takes it for a sheet that states exactly those, else standard.\n\
         \x20 cnc judges each part as its (attr process ...) says, turned or milled. cnc-turn or cnc-mill picks those parts alone.\n\
         \x20 --setups (cnc): the only tool directions allowed. Without it, each setup past two is a warning. top | 2-side | 6-face | ±x | ±y | ±z | +x,-x,+y,-y,+z,-z | x,y,z (comma-separated or repeatable).",
        &[
            ("process", true),
            ("part", true),
            ("include-cots", false),
            ("material", true),
            ("setups", true),
            ("tech", true),
            ("nozzle", true),
            ("min-wall", true),
            ("min-hole", true),
            ("max-overhang", true),
            ("max-bridge", true),
            ("build-dir", true),
            ("thickness", true),
            ("min-bend-radius", true),
            ("brake-profile", true),
            ("sheet-spec", true),
            ("min-draft", true),
            ("pull-dir", true),
            ("samples", true),
        ],
    )
    .no_precision(),
];

fn dispatch(spec: &CommandSpec, args: &Args, out: &Out) -> Result<ink_verify_cli::CheckVerdict, String> {
    match spec.name {
        "doctor" => cmd_doctor(args, out),
        "info" => cmd_info(args, out),
        "cables" => kernel::cmd_cables(args, out),
        "attachments" => checks::cmd_attachments(args, out),
        "fastener-fit" => checks::cmd_fastener_fit(args, out),
        "retention" => cmd_retention(args, out),
        "report" => cmd_report(args, out),
        "pair" => kernel::cmd_pair(args, out),
        "swept" => cmd_swept(args, out),
        "sequence" | "init-sequence" => cmd_sequence(args, out),
        "wall" => cmd_wall(args, out),
        "verify" => cmd_verify(args, out),
        "free-directions" => cmd_free_directions(args, out),
        "draft-sequence" => cmd_draft_sequence(args, out),
        "tool-access" => cmd_tool_access(args, out),
        "service-access" => cmd_service_access(args, out),
        "dfm" => cmd_dfm(args, out),
        _ => unreachable!("every COMMANDS entry is dispatched"),
    }
}

/// Where a question that was asked here is asked now, with the file it was asked of.
fn moved(was: &str, rest: &[String]) -> String {
    let file = rest.iter().find(|a| a.ends_with(".ink")).map_or("FILE", String::as_str);
    format!(
        "'{was}' is gone. Whether parts clash, or stand too close, at rest and through the motion: ink interfere {file} [--t S | --t-span A:B] [--min-clearance MM]. Whether anything lifts off: ink verify retention {file}"
    )
}

/// The actions that only write, as the checks that write them: `report wall|verify ... --report FILE` and
/// `init-sequence ...` (`sequence ... --init-manifest`).
/// When invoked via Core's plugin system (`INK_PLUGIN_COMMAND`), read-only actions refuse
/// file-writing flags so the read-only MCP `ink` tool cannot write files on disk.
fn rewrite_with_plugin(mut raw: Vec<String>, as_plugin: bool) -> Result<Vec<String>, String> {
    let gone = |word: &str| matches!(word, "check" | "poses");
    match raw.first().map(String::as_str) {
        Some(word) if gone(word) => return Err(moved(word, &raw[1..])),
        Some(file) if !file.starts_with('-') && file.ends_with(".ink") => return Err(moved("ink verify FILE", &raw)),
        // (Its own --help says what it takes, not what sequence does.)
        Some("init-sequence") if !raw.iter().any(|a| matches!(a.as_str(), "-h" | "--help")) => {
            raw[0] = "sequence".into();
            raw.push("--init-manifest".into());
        }
        Some("report") => {
            match raw.get(1).map(String::as_str) {
                Some(word) if gone(word) => return Err(format!("'report {word}' is now: ink verify report FILE.ink --report FILE, with ink interfere's options")),
                Some("wall" | "verify") => _ = raw.remove(0),
                _ => {}
            }
            let asked = |a: &String| matches!(a.as_str(), "-h" | "--help" | "--report") || a.starts_with("--report=");
            if !raw.iter().any(asked) {
                return Err("'report' writes a report: give --report FILE (.html, .htm, .svg or .json)".into());
            }
        }
        Some(cmd @ ("wall" | "verify")) if as_plugin && raw.iter().any(|a| a == "--report" || a.starts_with("--report=")) => {
            return Err(format!("'{cmd}' is read-only through `ink verify`; use `ink verify report {cmd} ... --report FILE` to write a report"));
        }
        Some("sequence") if as_plugin && raw.iter().any(|a| a == "--init-manifest" || a.starts_with("--init-manifest=")) => {
            return Err("'sequence' is read-only through `ink verify`; use `ink verify init-sequence ...` to write a manifest".into());
        }
        _ => {}
    }
    Ok(raw)
}

fn rewrite(raw: Vec<String>) -> Result<Vec<String>, String> {
    rewrite_with_plugin(raw, std::env::var_os("INK_PLUGIN_COMMAND").is_some())
}

/// `ink-verify`'s command line.
pub const CLI: Cli = Cli { bin: "ink-verify", usage: USAGE, options: OPTIONS, commands: COMMANDS, dispatch, rewrite };

/// Runs `ink-verify ARGS...` (the arguments after the program name) and returns its exit code.
pub fn run_verify(args: &[String]) -> i32 {
    i32::from(CLI.run_code(args.iter().map(std::ffi::OsString::from).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(args: &[&str]) -> Vec<String> {
        args.iter().map(|x| (*x).to_owned()).collect()
    }

    #[test]
    fn a_question_asked_elsewhere_now_is_named_with_its_command() {
        for asked in [&["check", "a.ink", "--json"][..], &["poses", "a.ink"], &["a.ink", "--json"]] {
            let err = rewrite_with_plugin(s(asked), true).unwrap_err();
            assert!(err.contains("ink interfere a.ink") && err.contains("ink verify retention a.ink") && !err.contains('\n'), "{asked:?}: {err}");
        }
        assert!(rewrite_with_plugin(s(&["report", "poses", "a.ink", "--report", "o.html"]), true).unwrap_err().contains("ink verify report FILE.ink"));
    }

    #[test]
    fn a_report_is_written_only_when_asked() {
        assert_eq!(rewrite_with_plugin(s(&["report", "wall", "a.ink", "--report", "o.html"]), true).unwrap(), s(&["wall", "a.ink", "--report", "o.html"]));
        assert_eq!(rewrite_with_plugin(s(&["report", "a.ink", "--report=o.html"]), true).unwrap(), s(&["report", "a.ink", "--report=o.html"]));
        assert!(rewrite_with_plugin(s(&["report", "a.ink"]), true).unwrap_err().contains("--report FILE"));
        assert!(rewrite_with_plugin(s(&["wall", "a.ink", "--report", "out.html"]), true).unwrap_err().contains("read-only"));
    }
}
