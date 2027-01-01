//! Command and option metadata, help text, and argument validation.

use ink::InkError;
use ink::lang::Registry;
use ink::lang::command::{Args, Opt, Run};

use crate::{builtin, builtin_tool, builtins, cli, plugin, registry};

pub const COMMANDS: &[(&str, &str, &[Opt])] = &[
    (
        "check",
        "With --stage proof: is it sound, and what is left to ask? Without: load the model, its own params, defs, fns (replaces_std: those taking a std name), bodies, assemblies with frames, claims and warnings, and each import in brief.",
        &[
            Opt::reads("load"),
            Opt::reads("imports"),
            Opt::reads("name"),
            Opt::reads("polygon-level"),
            Opt::reads("brake-profile"),
            Opt::reads("cable-clearance"),
            Opt::reads("target"),
            Opt::reads("die-opening"),
            Opt::reads("stage"),
            Opt::reads("readiness"),
            Opt::reads("deadline-ms"),
            Opt::reads("pose"),
            Opt::reads("dfm-process"),
            Opt::reads("min-bend-radius"),
        ],
    ),
    (
        "inspect",
        "What parts are there, and where? Bodies and placed instances at one pose, with the material, catalog part and motion of each. A bare body is in its own coordinates. Use root/part for its placement.",
        &[
            Opt::reads("targets"),
            Opt::reads("frames"),
            Opt::reads("ports"),
            Opt::reads("bounds"),
            Opt::reads("world"),
            Opt::reads("pose"),
            Opt::reads("construction"),
            Opt::reads("fingerprint"),
        ],
    ),
    (
        "describe",
        "Measure placed bodies and check file claims. Features are hints and topology is sampled. --target selects geometry only. Use render for a picture and check --stage proof for the assembly.",
        &[Opt::reads("target"), Opt::reads("res"), Opt::reads("contacts")],
    ),
    (
        "eval",
        "The field's value, inside or not, gradient, and rates of change with t and each param that moves it (d_dparams; zeros with --all-params), at points. Attributes where keys names them (attrs.spec).",
        &[Opt::reads("target"), Opt::reads("points"), Opt::reads("keys"), Opt::reads("all-params")],
    ),
    (
        "bounds",
        "Each target's proven outer bounds: an envelope standing a cell or several off the part (`envelope` says so), not its dimensions. For those measure a face with ink ray, or see mesh_extents in ink mesh.",
        &[Opt::reads("target")],
    ),
    (
        "mass",
        "Mass, volume and centre of mass, estimated to 2%. Density is the target's, its material's or its published mass's; with none, mass and total mass are null. Inertia and principal axes where keys names them.",
        &[Opt::reads("target"), Opt::reads("density"), Opt::reads("res"), Opt::reads("keys")],
    ),
    (
        "slice",
        "Cross-section loops in a plane: kind, area, perimeter, min, max. Their points where keys names them.",
        &[Opt::reads("target"), Opt::reads("axis"), Opt::reads("at"), Opt::reads("res"), Opt::reads("accuracy"), Opt::reads("cut-only"), Opt::reads("keys"), Opt::writes("out")],
    ),
    (
        "mesh",
        "Write STL, 3MF or GLB. Check watertight and warnings even when export succeeds. Use -o part.stl -o part.3mf for both print files and reports in outputs. STL and 3MF give mesh_extents (min/max XYZ in mm), sampled deviation and missed detail.",
        &[
            Opt::reads("target"),
            Opt::writes_or_own("out"),
            Opt::reads("res"),
            Opt::reads("max-res"),
            Opt::reads("accuracy"),
            Opt::reads("strict"),
            Opt::reads("print-check"),
            Opt::reads("max-overhang"),
            Opt::reads("max-bridge"),
            Opt::reads("layer-height"),
            Opt::reads("bead-width"),
        ],
    ),
    ("components", "Count cavities by proof, as (cavities f < n) does, and list a mesh's shells.", &[Opt::reads("target"), Opt::reads("res")]),
    (
        "interfere",
        "Do any parts overlap over the motion, or come closer than --min-clearance? It passes, and exits 0, only where every pair is proven clear at the pose or over the sweep asked. Where the file says two parts meet, they may (--no-contact-zones: not even there). It asks of two parts at a time: whether a screw holds, and turns through every part it is in, is ink verify fastener-fit's to say. Loose parts are named in loose.",
        &[
            Opt::reads("target"),
            Opt::reads("min-clearance"),
            Opt::reads("no-contact-zones"),
            Opt::reads("keepout-box"),
            Opt::reads("keepout-cyl"),
            Opt::reads("res"),
            Opt::reads("accuracy"),
            Opt::reads("t-span"),
        ],
    ),
    (
        "require",
        "What the file's requirements answer: each (require ...) yes, no, not settled, not available or stopped, with why and what it rests on (rests_on), down to the line or tool that gave each number.",
        &[Opt::reads("name"), Opt::reads("imports"), Opt::reads("plain"), Opt::reads("all"), Opt::reads("res"), Opt::reads("t-span"), Opt::reads("keys")],
    ),
    (
        "ray",
        "Where rays first hit each target: nearest.point, nearest.normal, nearest.name.",
        &[Opt::reads("target"), Opt::reads("rays"), Opt::reads("from"), Opt::reads("dir"), Opt::reads("accuracy"), Opt::reads("keys")],
    ),
    (
        "distance",
        "How far apart are two targets, and where? ink distance FILE A B: a proven lower bound and a witness pair of points. --min-clearance MM also says whether they keep that far apart.",
        &[Opt::reads("a"), Opt::reads("b"), Opt::reads("min-clearance"), Opt::reads("accuracy"), Opt::reads("res")],
    ),
    (
        "render",
        "Labelled PNG from iso, top, front and right, or one view, with the res each target was meshed at. Clean by default: where a mesh may miss material is in left_out and warnings; --show-unresolved (--diagnostics) also boxes it on the PNG.",
        &[
            Opt::reads("target"),
            Opt::writes_or_own("out"),
            Opt::reads("view"),
            Opt::reads("cut"),
            Opt::reads("hide"),
            Opt::reads("only"),
            Opt::reads("verbose"),
            Opt::reads("clean"),
            Opt::reads("load-pose"),
            Opt::reads("picture-only"),
            Opt::reads("no-labels"),
            Opt::reads("no-note"),
            Opt::reads("show-unresolved"),
            Opt::reads("diagnostics"),
            Opt::reads("at-time"),
            Opt::reads("highlight-overhangs"),
            Opt::reads("max-overhang"),
            Opt::reads("size"),
            Opt::reads("res"),
        ],
    ),
    (
        "print-check",
        "FDM advice for each target, +z up, bed at its lowest point. Checks bed contact, overhangs past max-overhang (flat ceilings held at both ends pass up to max-bridge), floating islands and rings.",
        &[Opt::reads("target"), Opt::reads("max-overhang"), Opt::reads("max-bridge"), Opt::reads("layer-height"), Opt::reads("bead-width"), Opt::reads("res")],
    ),
    ("spec", "The language reference: its headings, a section, or all of it.", &[Opt::reads("contents"), Opt::reads("section"), Opt::reads("all")]),
    ("std", "The standard library: sections and signatures, a section or named definitions, or all of it.", &[Opt::reads("contents"), Opt::reads("section"), Opt::reads("all")]),
    ("shop", "The user's Shop Profile, Markdown memory in ~/.ink/profiles: read, list, presets, init, use, remember (ink help shop).", &[]),
    ("plugins", "External plugins: list what is built in and found, install one from a folder or by name, uninstall one (ink help plugins).", &[]),
    ("doctor", "Diagnose local ink installation, engine, plugins, catalog, agent skill, writable dirs, and platform readiness.", &[Opt::reads("json")]),
    ("mcp", "Serve these commands over MCP (stdio): claude mcp add ink -- ink mcp [--tools=default|full|minimal]", &[Opt::reads("tools")]),
    ("help", "This text.", &[]),
];

pub const OPTION_HELP: &[(&str, &str, &str)] = &[
    (
        "param",
        r#"["w=40", "h=5"]"#,
        "Set a param (repeatable). require and interfere also take a range, w=38:42. A text param takes text, name=Grace; one with a comma is a JSON string, name=\"Lovelace, Ada\".",
    ),
    (
        "stage",
        r#""edit""#,
        "edit checks one pose (default budget 2000 ms). proof runs the declared motion, requirements and loose parts. Neither certifies release. With --target, one assembly alone: the answer says what was not checked, and is never passed.",
    ),
    ("readiness", "true", "With --stage proof, add offline attachments, native sheet checks and order preflight. Read coverage and coverage_line for scope."),
    ("deadline-ms", "2000", "Budget for a staged check in milliseconds, including load."),
    ("pose", "0", "Moment in seconds for edit or inspect (alias --t, default 0)."),
    (
        "dfm-process",
        r#""sheet-metal""#,
        "Edit only. Also ask whether the parts can be made this way, as ink verify dfm --process does: 3d-print (or 3dp), cnc, sheet-metal, molded-plastic. An ink without verify checks sheet bends and a print's mesh.",
    ),
    ("min-bend-radius", "0.9906", "Minimum inside radius in mm for sheet-metal, overriding the stock-thickness default."),
    ("targets", r#"["root/a","root/b"]"#, "Bodies, assemblies or instance paths. Repeat or separate with commas or spaces. * matches any run of characters."),
    ("frames", "true", "Include named local frames."),
    ("ports", "true", "inspect: include each part's ports, where every pin is, and what the pins do."),
    ("world", "true", "Include world frames alongside local frames."),
    ("bounds", "true", "Include placed outer bounds in mm, as for ink bounds."),
    ("contacts", "true", "Measure gaps and overlaps for every pair of selected parts at this pose. Cost grows with the number of pairs."),
    ("construction", "true", "inspect: include structured shape construction IR (primitives, profiles, transforms, booleans, cables, threads, materials), and the files read."),
    ("fingerprint", "true", "inspect: include what each placed part is, as one number: its shape, its place, and this ink. The same number, the same part, whatever it is called."),
    ("t", "1.5", "The moment, s (default 0)."),
    ("nominal", "true", "require, interfere: ignore declared tolerances."),
    ("compact", "true", "No whitespace (the MCP tool's default)."),
    ("timeout", "60", "Seconds until searches stop (or a time, 2min). The command answers with what finished, marked stopped."),
    (
        "target",
        r#""root/arm""#,
        "A body (lid in its own frame), assembly, def or instance path (root/lid as assembled). Several go between commas, or repeat it. Default root, else the first top-level assembly with instances, else every body.",
    ),
    ("res", "0.5", "Cell size, mm. Commands that sample use it as given (default from the target's size); require, interfere and distance refine undecided cells down to it."),
    ("keys", r#""value,inside""#, "Keep only these keys of each record (a dot steps into an object: nearest.point), including ones left out by default."),
    ("cut-only", "true", "slice: omit marks and require resolved, closed cutting contours."),
    ("all-params", "true", "eval: every param's rate (d_dparams), 0 or not. By default only those not 0 at some point, and those keys names (d_dparams.w)."),
    ("load", "true", "Only what loading decides: skips body bounds, surface sampling, published-mass checks and solves over tolerance bands."),
    ("imports", "true", "check: the imports in full. require: the claims its imports require too."),
    ("points", "[[0, 0, 0]]", "Points x,y,z (repeatable), or [[x,y,z],...], @file.json, or - (stdin)."),
    ("density", r#""1.24g/cm3""#, "A density (a number, g/mm3 unless it gives a unit) or the attribute naming one."),
    ("axis", r#""z""#, "The plane's normal: x, y or z."),
    ("at", "5", "The plane's position along axis, mm (default the middle)."),
    (
        "accuracy",
        "0.02",
        "How far simplifying may move the outline or mesh from the samples, mm (default: slice res / 2, STL and 3MF res / 30, GLB res / 4; 0 keeps it uniform). distance: how closely the two bounds meet, mm.",
    ),
    ("out", r#""part.stl""#, "The file written (-o for short), its format its extension's: mesh .stl/.3mf/.glb, slice .dxf (cut at the model's accuracy), render .png."),
    ("max-res", "1", "mesh: caps the cell size ink picks for a target (not a given --res)."),
    ("t-span", r#""0:2""#, "A:B or A,B (optional units, e.g. 0s:1s or 0,1): check claims that read t at every moment in [A, B] (default: the file's t-span)."),
    (
        "name",
        r#""fit""#,
        "require: only this requirement. check: only this def's value, whole (to see a value, def it). Repeatable: those named, the file loaded once. * matches any run of characters.",
    ),
    ("die-opening", "10", "check: V-die opening in mm, overriding the nominal eight stock thicknesses."),
    (
        "brake-profile",
        r#""oshcut-5052""#,
        "check: press-brake rules for named native sheets. oshcut-5052 for 0.063 inch 5052-H32, standard (generic), or auto (default): the first where the sheet states its alloy, gauge, radius and K, else the second.",
    ),
    ("cable-clearance", "4", "check: measure unretained cable spans against moving parts at this pose, in mm."),
    ("polygon-level", "0.5", "With check --name on (vec x y bulge) vertices, return the raw arc polygon sublevel in mm. Regularized 'not' keeps the boundary."),
    ("plain", "true", "require: the answer in words, not JSON."),
    ("rays", "[[[0, 0, 50], [0, 0, -1]]]", "Rays [[[ox,oy,oz],[dx,dy,dz]],...], or @file.json, or - (stdin)."),
    ("from", "[0, 0, 50]", "One ray's origin, x,y,z or [x,y,z], with dir."),
    ("dir", "[0, 0, -1]", "One ray's direction, x,y,z or [x,y,z], with from."),
    ("a", r#""root/arm""#, "The first target, as the first name after the file."),
    ("b", r#""root/base""#, "The second target, as the second name after the file."),
    ("min-clearance", "0.5", "The least gap asked for, mm. Closer fails, and what is not proven is unknown, never clear."),
    ("no-contact-zones", "true", "interfere: ask of the solids alone. No (contact ...) in the file and no fastener's own thread or seat excuses an overlap."),
    (
        "keepout-box",
        r#""hand:0,0,50:80,80,90:1""#,
        "NAME:X,Y,Z:X,Y,Z[:MM], a box between two corners of the whole design's space that every part must stay out of, by MM if given (repeatable).",
    ),
    ("keepout-cyl", r#""cable:0,0,0:0,0,1:6:40""#, "NAME:X,Y,Z:DX,DY,DZ:R:LENGTH[:MM], a cylinder from a point along an axis, kept out of like a box (repeatable)."),
    ("view", r#""back""#, "One view: iso top front right back left bottom, or [x,y,z] to look from."),
    ("cut", r#""z=25""#, "AXIS[=AT]: cut away the half toward the camera."),
    (
        "hide",
        r#""lid""#,
        "Leave out an instance and what is under it (repeatable). A whole path (root/top/lid) takes precedence over a path from the target drawn (top/lid). One name matches every instance so named or of that body.",
    ),
    (
        "only",
        r#""top/lid""#,
        "render: draw only this instance and what is under it (repeatable), named as --hide names; --hide then leaves out of those. The views frame what is drawn.",
    ),
    ("verbose", "true", "render: each legend entry's unresolved.regions in full (by default region_count and the worst_region)."),
    (
        "clean",
        "true",
        "render: the default, kept for older callers: no magenta boxes or unresolved-region banner on the PNG; left_out and warnings still report them. Not with --show-unresolved or --diagnostics.",
    ),
    (
        "no-note",
        "true",
        "render: leave off the strip under the picture that names what is not shown in it or is only a guess, for a film. not_available and warnings still say so.",
    ),
    ("load-pose", "true", "render: a still at t = 0. Settle wires there without following them through the motion or sampling playback."),
    (
        "picture-only",
        "true",
        "render: skip the report on details the mesh may miss. Can speed up complex views. Returns not_checked instead of unresolved and left_out. Incompatible with --verbose, --show-unresolved and --diagnostics.",
    ),
    ("no-labels", "true", "render: leave the views' names off the picture, for a preview or a cover image."),
    (
        "show-unresolved",
        "true",
        "render: box possible missed material or gaps in magenta and report seam and undecided cell counts when space permits (by default the PNG is clean; left_out and warnings report them always).",
    ),
    ("diagnostics", "true", "render: the same as --show-unresolved."),
    ("at-time", "1.5", "render: moment to render, s (alias for --t; cannot be combined with --t)."),
    ("highlight-overhangs", "true", "render: faces leaning past --max-overhang, above the first layer, in red: print-check's overhangs and bridges."),
    ("strict", "true", "Reject the export if a mesh omits known material or has boundary or nonmanifold edges. Other warnings remain advisory."),
    ("print-check", "true", "FDM advice per exported STL/3MF part, +z up, each on its own bed. See print_check.targets for issues and detail."),
    ("max-overhang", "45", "The steepest overhang printed unsupported, deg from vertical (default 45). render: highlights overhangs."),
    ("max-bridge", "15", "The longest flat ceiling printed from wall to wall unsupported, mm (default 15; 0 for none)."),
    ("layer-height", "0.2", "FDM layer height, mm (default 0.2)."),
    ("bead-width", "0.4", "FDM bead width, mm (default 0.4)."),
    ("size", "1024", "The image's side, px, 64 to 4096. Above 1024, automatic meshing allows more detail within the view budget. --res sets it explicitly."),
    ("contents", "true", "The headings (default)."),
    ("section", r#""Motion""#, "Look up a title, path or name (ink spec --section Tour, ink std --section box), or search by words."),
    ("all", "true", "All of it."),
    ("json", "true", "doctor: emit machine-readable JSON diagnostics."),
    ("tools", r#""minimal""#, "mcp: tool surface to list — default (common operations), full (legacy and specialist tools) or minimal (ink + ink_write)."),
];

const EXAMPLES: &[(&str, &str, &str)] = &[
    ("interfere", "target", r#""root""#),
    ("check", "name", r#""reach""#),
    ("require", "keys", r#""verdict,strength""#),
    ("ray", "keys", r#""nearest.point""#),
    ("mass", "keys", r#""mass,inertia""#),
    ("slice", "keys", r#""kind,points""#),
    ("slice", "out", r#""part.dxf""#),
    ("render", "out", r#""part.png""#),
    ("render", "target", r#""root""#),
    ("render", "hide", r#""base""#),
    ("std", "section", r#""belts and chains""#),
];

const OPTION_W: usize = {
    let (mut w, mut i) = (0, 0);
    while i < OPTION_HELP.len() {
        if OPTION_HELP[i].0.len() > w {
            w = OPTION_HELP[i].0.len();
        }
        i += 1;
    }
    w
};

pub(crate) fn option(cmd: &str, k: &str) -> (&'static str, &'static str) {
    let (ex, help) = OPTION_HELP.iter().find(|o| o.0 == k).map_or(("", ""), |o| (o.1, o.2));
    if (cmd, k) == ("interfere", "accuracy") {
        return (
            ex,
            "How deep a point may lie inside both parts and still pass. Flat faces may overlap by twice this. Defaults to the finest part tolerance, counting an unstated tolerance as 0.001 mm (0.05 mm for a disjoint claim).",
        );
    }
    (EXAMPLES.iter().find(|e| (e.0, e.1) == (cmd, k)).map_or(ex, |e| e.2), help)
}

const FORMATS: &[(&str, &str)] = &[("mesh", ".stl, .3mf or .glb"), ("slice", ".dxf"), ("render", ".png"), ("share", ".inkb")];

fn writes(cmd: &str) -> String {
    match FORMATS.iter().find(|f| f.0 == cmd) {
        Some((_, exts)) => format!("'{cmd}' writes {exts}, by --out's extension"),
        None => format!("'{cmd}' writes the format --out's extension names"),
    }
}

pub(super) fn usage_of(cmd: &str) -> Result<String, InkError> {
    if let Some(text) = cli::capabilities::topic(cmd) {
        return Ok(text);
    }
    if cmd == "shop" {
        return Ok(cli::shop::USAGE.to_string());
    }
    if cmd == "plugins" {
        return Ok(cli::plugins::USAGE.to_string());
    }
    if let Some(c) = registry().commands().find(|c| c.name == cmd) {
        return Ok(format!("ink {cmd}: {}\n", c.help));
    }
    if let Some(t) = builtin_tool(cmd) {
        let about = if t.summary.is_empty() { String::new() } else { format!("\n{}", t.summary) };
        let also = if t.aliases.is_empty() { String::new() } else { format!("\nAlso: ink {}", t.aliases.join(", ink ")) };
        let guide = t.spec_section.map_or(String::new(), |s| format!("\nFull guide: ink spec --section {s}"));
        let actions = actions(t.name);
        let help = if actions.is_empty() { t.help } else { "one question to an action" };
        return Ok(format!("ink {}: {help}\nBuilt in{about}{also}{guide}\n{actions}", t.name));
    }
    if let Some((p, c)) = plugin::command(cmd) {
        let about = if p.summary.is_empty() { String::new() } else { format!(": {}", p.summary) };
        let guide = p.spec_section.as_ref().map_or(String::new(), |s| format!("Full guide: ink spec --section {s}\n"));
        return Ok(format!("ink {cmd}: {}\nFrom plugin {} ({}){about}\n{guide}", c.help, p.name, p.executable.display()));
    }
    let Some((_, help, own)) = COMMANDS.iter().find(|c| c.0 == cmd) else {
        let names: Vec<&str> =
            COMMANDS.iter().map(|c| c.0).chain(registry().commands().map(|c| c.name)).chain(builtin::names()).chain(plugin::commands().map(|(_, c)| c.name.as_str())).collect();
        let hint = pointer(cmd, &names).or_else(|| ink::lang::closest(cmd, names.iter().copied()));
        return Err(InkError { hint, ..InkError::msg(format!("no command '{cmd}'")) });
    };
    let no_file = NO_FILE.contains(&cmd);
    let now = old_name(cmd).map_or_else(String::new, |now| format!("This is an old name: {now} answers it, and judges this one.\n"));
    let mut s = format!("usage: ink {cmd}{} [options]\n{help}\n{now}", if no_file { "" } else { " <file.ink>" });
    let shared = MODEL_OPTIONS.iter().chain(PROCESS_OPTIONS).filter(|_| !no_file);
    let opts: Vec<&str> = own.iter().map(|o| o.name).chain(shared.copied()).collect();
    if !opts.is_empty() {
        s += "\noptions:\n";
    }
    for k in opts {
        s += &format!("  --{k:<W$} {}\n", option(cmd, k).1, W = OPTION_W);
    }
    Ok(s)
}

/// What each action of a tool answers. Those that say it in the same words are on one line; where all do, the tool's own help is that.
fn actions(tool: &str) -> String {
    let ops: Vec<(&str, &str)> = crate::mcp::registry::all().iter().filter_map(|o| Some((o.id.strip_prefix(tool)?.strip_prefix('.')?, o.summary()))).collect();
    let mut said: Vec<(&str, Vec<&str>)> = Vec::new();
    for &(action, words) in ops.iter().filter(|o| o.0 != "help") {
        match said.iter_mut().find(|s| s.0 == words) {
            Some(same) => same.1.push(action),
            None => said.push((words, vec![action])),
        }
    }
    if said.len() < 2 {
        return String::new();
    }
    let lines: String = said.iter().map(|(words, actions)| format!("  {:<16} {words}\n", actions.join(", "))).collect();
    format!("\n{lines}")
}

/// A package's or plugin's own words up to the first full stop, on one line. `ink help NAME` says the rest.
fn gist(help: &str) -> String {
    let line = help.split_whitespace().collect::<Vec<_>>().join(" ");
    line.split_once(". ").map_or(line.as_str(), |(first, _)| first.trim_end_matches('.')).to_string()
}

pub(super) fn usage() -> String {
    let mut s = String::from(
        "ink - an implicit geometry kernel for AI agents\n\nusage: ink <command> <file.ink> [options]\nink help <command> says its options and what each does. Answers are JSON; help, spec and std print text.\n\nask of a design:\n",
    );
    for q in &cli::stage::readiness::QUESTIONS {
        s += &format!("  {}\n      {}\n", q.ask, q.answer().map_or_else(|why| why, str::to_string));
    }
    s += "\ncommands:\n  capabilities --json  Installed commands, operations and MCP profiles.\n";
    let line = |name: &str, help: &str| format!("  {name:<11} {help}\n");
    for (name, help, _) in COMMANDS.iter().filter(|c| old_name(c.0).is_none()) {
        s += &line(name, help);
    }
    for (i, c) in registry().commands().enumerate() {
        if i == 0 {
            s += "\npackage commands:\n";
        }
        s += &line(c.name, &gist(c.help));
    }
    if !builtins().is_empty() {
        s += "\nbuilt-in tools (ink help COMMAND: what each does):\n";
        for t in builtins().iter().filter(|t| t.now.is_none()) {
            s += &line(t.name, &gist(t.help));
        }
    }
    if plugin::external().next().is_some() {
        s += "\nplugins (ink help COMMAND: where each comes from):\n";
        for (_, c) in plugin::external().filter(|(_, c)| c.now.is_none()) {
            s += &line(&c.name, &gist(&c.help));
        }
    }
    s += "\nEvery command takes --json, and --compact for JSON without whitespace. Every command on a file takes --param NAME=VALUE and --t SECONDS; every search --timeout.\nUnits are mm, g, N, MPa, N mm, degC, s, deg, or as given: --res 0.01in (ink spec --section Units).\n\nNew to ink? Run ink spec --section Tour\n";
    s
}

/// The command that answers what `cmd` asks, in an `ink` that has it: `cmd` still runs, and no list has it.
pub(crate) fn old_name(cmd: &str) -> Option<&'static str> {
    (cmd == "print-check" && plugin::runs("verify")).then_some("ink verify dfm FILE --process 3d-print")
}

/// First-party plugins and the command names users may try.
const PLUGINS: &[(&str, &[&str])] = &[("bom", &["bom"]), ("buy", &["buy"]), ("drawings", &["drawing", "draw"]), ("hw", &["hw"]), ("step", &["step"]), ("verify", &["verify"])];

/// Words for a job that name no command, and the commands that do it, each with what it gives.
const MEANS: &[(&[&str], &[(&str, &str)])] = &[
    (&["export", "save", "convert"], &[("mesh", "STL, 3MF or GLB"), ("slice", "a DXF cross-section"), ("step", "STEP"), ("drawing", "a PDF, PNG, SVG and DXF drawing")]),
    (
        &["stats", "info", "measure", "size"],
        &[
            ("bounds", "bounding box"),
            ("mass", "mass, volume, centre of mass"),
            ("components", "cavities and shells"),
            ("check", "what the model defines"),
            ("verify", "build order, walls, screws, making"),
        ],
    ),
    (
        &["fea", "sim", "simulate", "stress", "structural", "analysis"],
        &[
            ("solve", "stress, deflection, modes, heat"),
            ("require", "pass/fail of the file's requirements"),
            ("topology", "a stiff layout in a volume budget"),
            ("flow", "fluid flow and heat"),
            ("effort", "actuator effort along a motion"),
        ],
    ),
    (&["cad"], &[("step", "STEP"), ("drawing", "a PDF, PNG, SVG and DXF drawing")]),
    (&["drawings", "blueprint"], &[("drawing", "a PDF, PNG, SVG and DXF drawing")]),
];

/// Why `cmd` does not run here, and where it does. None where it runs.
pub(crate) fn lacking(cmd: &str) -> Option<String> {
    if COMMANDS.iter().any(|c| c.0 == cmd) || registry().command(cmd).is_some() || plugin::runs(cmd) {
        return None;
    }
    Some(pointer(cmd, &[]).unwrap_or_else(|| format!("`ink {cmd}` is not in this ink")))
}

/// Suggest available commands first and respect distribution-specific plugin instructions.
fn pointer(cmd: &str, names: &[&str]) -> Option<String> {
    pointer_with(cmd, names, crate::cli::plugins::plugin_hint)
}

/// Whether `tool` is an installed built-in or plugin command whose declared CLI actions include `action`.
fn has_plugin_action(tool: &str, action: &str) -> bool {
    if let Some(t) = builtin_tool(tool) {
        return match t.writes {
            crate::BuiltinWrites::ByAction { writes, reads: Some(reads) } => writes.contains(&action) || reads.contains(&action),
            _ => crate::mcp::registry::find(&format!("{}.{action}", t.name)).is_some(),
        };
    }
    plugin::command(tool).and_then(|(_, c)| c.actions()).is_some_and(|acts| acts.contains(&action))
}

fn pointer_with(cmd: &str, names: &[&str], hint: impl Fn(&str) -> Option<&'static str>) -> Option<String> {
    if matches!(cmd, "solve" | "flow" | "effort" | "topology") && !names.contains(&cmd) {
        return Some(format!("`ink {cmd}` requires the simulation build. Run `cargo build --release` in sim/ and use sim/target/release/ink."));
    }
    let lacks = |c: &str| PLUGINS.iter().find(|p| p.1.contains(&c) && !p.1.iter().any(|c| names.contains(c)));
    let missing = |name: &str, plugin: &str| match hint(plugin) {
        Some(how) => format!("`ink {name}` is the {plugin} plugin, which this ink lacks.\n{how}"),
        None if matches!(plugin, "drawings" | "step") => format!(
            "`ink {name}` needs the {plugin} plugin. Use the CLI bundled with the desktop download at https://inkbuild.com/download. It runs offline with the app closed. Look for resources/ink/bin/ink.exe on Windows, Contents/Resources/ink/bin/ink on macOS or resources/ink/bin/ink on Linux."
        ),
        None => format!("`ink {name}` requires the {plugin} plugin, available at https://inkbuild.com."),
    };
    if let Some((tool, action)) = cmd.split_once('.')
        && action.starts_with(|c: char| c.is_ascii_alphanumeric())
        && action.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        if names.contains(&tool) && has_plugin_action(tool, action) {
            return Some(format!("use `ink {tool} {action}` (see `ink help {tool}`)"));
        }
        if let Some(p) = lacks(tool) {
            let base = missing(tool, p.0);
            let sep = if base.contains('\n') { '\n' } else { ' ' };
            return Some(format!("{base}{sep}If it provides `{action}`, use `ink {tool} {action}`."));
        }
    }
    if let Some(p) = lacks(cmd) {
        return Some(missing(cmd, p.0));
    }
    let (_, to) = MEANS.iter().find(|m| m.0.contains(&cmd))?;
    let here = to.iter().filter(|t| names.contains(&t.0)).map(|(c, what)| format!("ink help {c} ({what})"));
    let add = to.iter().filter_map(|(c, what)| {
        lacks(c).map(|p| match hint(p.0) {
            Some(_) => format!("ink help {c} ({what}; not in this ink, that says how to add it)"),
            None => format!("ink {c} ({what}, at https://inkbuild.com)"),
        })
    });
    let ways: Vec<String> = here.chain(add).collect();
    (!ways.is_empty()).then(|| format!("'{cmd}' is no command; for that: {}", ways.join(", ")))
}

pub const NO_FILE: &[&str] = &["help", "std", "spec", "doctor", "mcp", "shop", "plugins"];
const PROCESS_OPTIONS: &[&str] = &["compact", "timeout"];
pub const MODEL_OPTIONS: &[&str] = &["param", "t", "nominal"];
const REPEATED: &[&str] = &["param", "keys"];
const REPEATED_BY: &[(&str, &str)] = &[
    ("check", "name"),
    ("require", "name"),
    ("render", "hide"),
    ("render", "only"),
    ("inspect", "targets"),
    ("interfere", "keepout-box"),
    ("interfere", "keepout-cyl"),
    ("spec", "section"),
    ("std", "section"),
    ("eval", "points"),
];

/// Commands that answer of one target, or of a pair they name.
const ONE_TARGET: &[&str] = &["check", "effort"];

pub(super) fn repeats(cmd: &str, k: &str) -> bool {
    REPEATED.contains(&k) || k == "target" && !ONE_TARGET.contains(&cmd) || REPEATED_BY.contains(&(cmd, k))
}

pub fn words(reg: &Registry, cmd: &str) -> Option<&'static ink::lang::command::Command> {
    reg.command(cmd).filter(|c| matches!(c.run, Run::Words { .. }))
}

pub fn no_file(reg: &Registry, cmd: &str) -> bool {
    NO_FILE.contains(&cmd) || words(reg, cmd).is_some()
}

pub fn commands(reg: &Registry) -> Vec<(&'static str, &'static [Opt])> {
    COMMANDS.iter().map(|c| (c.0, c.2)).chain(reg.commands().map(|c| (c.name, c.options))).collect()
}

/// The options `cmd` takes beside its own.
fn shared(reg: &Registry, cmd: &str) -> impl Iterator<Item = &'static str> {
    let core_no_file = NO_FILE.contains(&cmd);
    let no_file = core_no_file || words(reg, cmd).is_some();
    PROCESS_OPTIONS.iter().filter(move |_| !core_no_file).chain(MODEL_OPTIONS.iter().filter(move |_| !no_file)).copied()
}

/// `raw` with each option as its command names it (crate::spelling).
pub(super) fn spelled(reg: &Registry, raw: Vec<String>) -> Vec<String> {
    let Some((cmd, own)) = raw.first().and_then(|w| commands(reg).into_iter().find(|(c, _)| c == w)) else { return raw };
    crate::spelling::words(&raw, |k| own.iter().map(|o| o.name).chain(shared(reg, cmd)).any(|o| o == k))
}

/// `ink CMD --help` (or `-h`, anywhere after CMD) is `ink help CMD`, for every command that does
/// not read `--help` itself (`ink parts` does): the flag is a question, not an unknown option.
pub(super) fn help_asked(reg: &Registry, a: &Args) -> Option<Args> {
    let dash_h = |w: &String| w == "-h";
    if !a.opts.contains_key("help") && !a.file.iter().chain(&a.extra).any(dash_h) {
        return None;
    }
    if commands(reg).iter().find(|(c, _)| *c == a.cmd)?.1.iter().any(|o| o.name == "help") {
        return None;
    }
    let file = match a.cmd.as_str() {
        // `ink --help eval`: the flag takes the command as its value.
        "help" => a.file.clone().filter(|f| !dash_h(f)).or_else(|| a.get("help").filter(|v| *v != "true").map(str::to_string)),
        cmd => Some(cmd.to_string()),
    };
    Some(Args { cmd: "help".into(), file, opts: Default::default(), extra: Vec::new() })
}

pub(super) fn check(reg: &Registry, a: &Args) -> Result<(), InkError> {
    let all = commands(reg);
    let Some((_, own)) = all.iter().find(|(c, _)| *c == a.cmd) else {
        if matches!(a.cmd.as_str(), "--help" | "-h") {
            return Ok(());
        }
        let names: Vec<&str> = all.iter().map(|(c, _)| *c).chain(builtin::names()).chain(plugin::external().map(|(_, c)| c.name.as_str())).collect();
        let left = match a.cmd.as_str() {
            "assert" => Some("`ink assert` is now `ink require`: the same file, with (assert ...) written (require ...)"),
            "optimize" => Some("`ink optimize` left in 0.2 with (solve ...) and (optimize ...): the constraint solver and optimiser return as a package"),
            _ => None,
        };
        let hint = left
            .map(str::to_string)
            .or_else(|| pointer(&a.cmd, &names))
            .or_else(|| ink::lang::closest(&a.cmd, names.iter().copied()))
            .unwrap_or_else(|| format!("commands: {}", names.join(" ")));
        return Err(InkError { hint: Some(hint), ..InkError::msg(format!("unknown command '{}'", a.cmd)) });
    };
    let core_no_file = NO_FILE.contains(&a.cmd.as_str());
    let reads_words = words(reg, &a.cmd).is_some();
    let no_file = core_no_file || reads_words;
    let x = match (reads_words, no_file, a.cmd.as_str()) {
        (true, _, _) => None,
        (_, _, "inspect") if a.get("targets").is_some() => None,
        (_, _, "distance") if a.get("a").is_none() && a.get("b").is_none() => a.extra.get(2),
        // Bare words name sections. A model is still told that these commands read none.
        (_, _, "spec" | "std") => a.file.iter().chain(&a.extra).find(|w| w.ends_with(".ink")),
        (false, true, cmd) if cmd != "help" => a.file.as_ref(),
        _ => a.extra.first(),
    };
    if let Some(x) = x {
        let hint = match a.cmd.as_str() {
            "spec" => "ink spec describes the language and takes no file; use ink spec (its headings) or ink spec --section NAME; use ink check FILE to inspect a model".into(),
            "std" => "use ink std NAME to read a definition or ink std to list sections and signatures".into(),
            _ if no_file => format!("usage: ink {} [options]; options start with --", a.cmd),
            _ => format!("usage: ink {} <file.ink> [options]; options start with --", a.cmd),
        };
        return Err(InkError {
            hint: Some(hint),
            ..InkError::msg(format!("unexpected argument '{x}': '{}' takes {}", a.cmd, if no_file { "no positional arguments" } else { "one file" }))
        });
    }
    if a.cmd == "check" && a.flag("readiness")? && a.get("stage") != Some("proof") {
        return Err(InkError::msg("--readiness needs --stage proof"));
    }
    if a.cmd == "check"
        && a.get("stage").is_none()
        && let Some(k) = ["deadline-ms", "pose", "dfm-process", "min-bend-radius"].into_iter().find(|k| a.get(k).is_some())
    {
        return Err(InkError::msg(format!("--{k} needs --stage edit or proof")));
    }
    let known: Vec<String> = shared(reg, &a.cmd).chain(own.iter().map(|o| o.name)).map(|k| format!("--{k}")).collect();
    let mut keys: Vec<&String> = a.opts.keys().collect();
    keys.sort();
    for k in keys {
        // Every command takes these, whichever kind it is: what prints JSON anyway, and what prints words.
        let of_all = matches!(k.as_str(), "json" | "compact") && a.cmd != "mcp" && a.flag(k)?;
        if !of_all && !known.iter().any(|o| o[2..] == **k) {
            let elsewhere: Vec<&str> = all.iter().filter(|(_, o)| o.iter().any(|o| o.name == k)).map(|(c, _)| *c).collect();
            let hint = match elsewhere.is_empty() {
                true if k == "format" && own.iter().any(|o| o.name == "out") => writes(&a.cmd),
                false => format!("--{k} is an option of {}, not of '{}'", elsewhere.join(", "), a.cmd),
                true if known.is_empty() => format!("'{}' takes no options", a.cmd),
                true => ink::lang::closest(&format!("--{k}"), known.iter().map(String::as_str)).unwrap_or_else(|| format!("'{}' takes {}", a.cmd, known.join(" "))),
            };
            return Err(InkError { hint: Some(hint), ..InkError::msg(format!("unknown option --{k} for '{}'", a.cmd)) });
        }
        let given = &a.opts[k];
        if k == "out" && given.iter().any(String::is_empty) {
            return Err(InkError { hint: Some(format!("-o FILE: {}", writes(&a.cmd))), ..InkError::msg("--out (-o) takes a file, given none") });
        }
        if matches!(k.as_str(), "hide" | "only") && given.iter().any(String::is_empty) {
            return Err(InkError::msg(format!("--{k} takes a target, given none")));
        }
        if given.len() > 1 && !repeats(&a.cmd, k) {
            if a.cmd == "mesh" && k == "out" && given.len() == 2 && given.iter().any(|v| v.ends_with(".stl")) && given.iter().any(|v| v.ends_with(".3mf")) {
                continue;
            }
            let values: Vec<String> = given.iter().map(|v| format!("'{v}'")).collect();
            let theirs: Vec<String> = REPEATED_BY.iter().map(|(c, o)| format!("{c}'s --{o}")).collect();
            return Err(InkError {
                hint: Some(format!(
                    "give it once: a call per value (only --{} repeat, and {}, plus mesh's --out for one .stl and one .3mf)",
                    REPEATED.join(" and --"),
                    theirs.join(", ")
                )),
                ..InkError::msg(format!("--{k} takes one value, given {}: {}", given.len(), values.join(", ")))
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kernel() -> Vec<&'static str> {
        COMMANDS.iter().map(|c| c.0).collect()
    }

    #[test]
    fn a_job_word_points_at_the_commands_doing_it_not_a_near_spelling() {
        let names = kernel();
        assert_eq!(
            pointer("export", &names).unwrap(),
            "'export' is no command; for that: ink help mesh (STL, 3MF or GLB), ink help slice (a DXF cross-section), ink step (STEP, at https://inkbuild.com), ink drawing (a PDF, PNG, SVG and DXF drawing, at https://inkbuild.com)"
        );
        assert_eq!(
            pointer("stats", &names).unwrap(),
            "'stats' is no command; for that: ink help bounds (bounding box), ink help mass (mass, volume, centre of mass), ink help components (cavities and shells), ink help check (what the model defines), ink verify (build order, walls, screws, making, at https://inkbuild.com)"
        );
        assert_eq!(pointer("info", &names), pointer("stats", &names).map(|h| h.replace("'stats'", "'info'")));

        // With the simulation commands, fea and sim name them; without, what the kernel has.
        let sim: Vec<&str> = names.iter().copied().chain(["solve", "topology", "flow", "effort"]).collect();
        for word in ["fea", "sim"] {
            assert_eq!(
                pointer(word, &sim).unwrap(),
                format!(
                    "'{word}' is no command; for that: ink help solve (stress, deflection, modes, heat), ink help require (pass/fail of the file's requirements), ink help topology (a stiff layout in a volume budget), ink help flow (fluid flow and heat), ink help effort (actuator effort along a motion)"
                )
            );
            assert_eq!(pointer(word, &names).unwrap(), format!("'{word}' is no command; for that: ink help require (pass/fail of the file's requirements)"));
        }

        // A plugin's command it has is `ink help`'s; one it lacks points to the hosted plugin.
        let with_step: Vec<&str> = names.iter().copied().chain(["step"]).collect();
        let export = pointer("export", &with_step).unwrap();
        assert!(export.contains("ink help step (STEP)") && !export.contains("install step"), "{export}");
        for (cmd, plugin) in [("step", "step"), ("drawing", "drawings")] {
            assert_eq!(
                pointer(cmd, &names).unwrap(),
                format!(
                    "`ink {cmd}` needs the {plugin} plugin. Use the CLI bundled with the desktop download at https://inkbuild.com/download. It runs offline with the app closed. Look for resources/ink/bin/ink.exe on Windows, Contents/Resources/ink/bin/ink on macOS or resources/ink/bin/ink on Linux."
                )
            );
        }
        // A distribution with its own word on STEP: that, and never an install that cannot work.
        let said = |n: &str| (n == "step").then_some("Build it in: HOW");
        assert_eq!(pointer_with("step", &names, said).unwrap(), "`ink step` is the step plugin, which this ink lacks.\nBuild it in: HOW");
        assert_eq!(
            pointer_with("cad", &names, said).unwrap(),
            "'cad' is no command; for that: ink help step (STEP; not in this ink, that says how to add it), ink drawing (a PDF, PNG, SVG and DXF drawing, at https://inkbuild.com)"
        );
        assert_eq!(pointer_with("cad", &with_step, said), pointer("cad", &with_step));
        assert_eq!(
            pointer("cad", &with_step).unwrap(),
            "'cad' is no command; for that: ink help step (STEP), ink drawing (a PDF, PNG, SVG and DXF drawing, at https://inkbuild.com)"
        );
        assert_eq!(pointer("drawings", &names).unwrap(), "'drawings' is no command; for that: ink drawing (a PDF, PNG, SVG and DXF drawing, at https://inkbuild.com)");
        assert_eq!(pointer("frobnicate", &names), None);
        assert_eq!(pointer("frobnicate.bar", &names), None);
        assert_eq!(pointer("check.xyz", &names), None);
        assert_eq!(pointer("slice.export", &names), None);
        assert_eq!(pointer("render.export", &names), None);
        assert_eq!(pointer("verify.--help", &names), None);
        assert_eq!(pointer("verify.dfm.extra", &names), None);

        // Dotted plugin IDs reuse missing-plugin guidance and give conditional spaced spelling.
        assert_eq!(
            pointer("verify.dfm", &names).unwrap(),
            "`ink verify` requires the verify plugin, available at https://inkbuild.com. If it provides `dfm`, use `ink verify dfm`."
        );
        assert_eq!(
            pointer("verify.wall", &names).unwrap(),
            "`ink verify` requires the verify plugin, available at https://inkbuild.com. If it provides `wall`, use `ink verify wall`."
        );
        assert_eq!(
            pointer("verify.fastener-fit", &names).unwrap(),
            "`ink verify` requires the verify plugin, available at https://inkbuild.com. If it provides `fastener-fit`, use `ink verify fastener-fit`."
        );
        assert_eq!(
            pointer_with("step.export", &names, said).unwrap(),
            "`ink step` is the step plugin, which this ink lacks.\nBuild it in: HOW\nIf it provides `export`, use `ink step export`."
        );
        // When the plugin is present, only a declared plugin action is guided as a command; bogus actions are not.
        assert_eq!(pointer("step.bogus", &with_step), None);
    }

    #[test]
    fn help_for_export_names_mesh_and_slice() {
        let recipe = usage_of("export").unwrap();
        assert!(recipe.contains("ink help mesh (STL, 3MF or GLB)") && recipe.contains("ink help slice") && recipe.contains("--out spacer.3mf"), "{recipe}");
        let e = usage_of("convert").unwrap_err();
        let hint = e.hint.unwrap_or_default();
        assert!(e.message == "no command 'convert'" && hint.contains("ink help mesh (STL, 3MF or GLB)") && hint.contains("ink help slice"), "{hint}");
        let fea = usage_of("fea").unwrap_err().hint.unwrap_or_default();
        assert!(fea.contains("ink help require") && !fea.contains("did you mean"), "{fea}");
    }
}
