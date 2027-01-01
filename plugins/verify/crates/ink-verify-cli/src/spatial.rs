//! Spatial helpers: `free-directions` and `draft-sequence`.

use ink_verify::spatial::{DraftSequenceOptions, DraftStep, FreeDirectionsOptions, Past, SubassemblyGroup, draft_sequence, free_directions};
use ink_verify_cli::CheckVerdict;
use ink_verify_cli::args::Args;
use ink_verify_cli::output::{Out, to_value};

pub(crate) fn cmd_free_directions(args: &Args, out: &Out) -> Result<CheckVerdict, String> {
    let [file] = args.positionals(&["file.ink"])? else { unreachable!() };
    let parts = args.list("part");
    if parts.is_empty() {
        return Err("free-directions needs --part NAME".into());
    }
    let mut opts = FreeDirectionsOptions { include_local_axes: !args.flag("no-local"), ..Default::default() };
    opts.prefer_axes.extend(args.axes("prefer")?);
    if let Some(p) = args.precision_opt()? {
        opts.precision = p;
    }
    if let Some(c) = args.f64("min-clearance")? {
        opts.min_clearance_mm = c;
    }
    if let Some(m) = args.f64("margin")? {
        opts.exit_margin_mm = m;
    }
    let scene = args.load_scene(file)?;
    let parts = scene.parts_like(parts)?;
    let placed = args.flag("placed").then(|| scene.parts_like(args.list("placed"))).transpose()?;
    let res = free_directions(&scene, &parts, placed.as_deref(), &opts)?;
    // Nothing else is there to be in its way.
    let alone = res.moving.len() == placed.as_ref().map_or(scene.parts.len(), |p| p.iter().filter(|n| !res.moving.contains(n)).count() + res.moving.len());
    let verdict = if alone { CheckVerdict::NothingToCheck } else { res.has_clear_exit.into() };
    let open = if alone { vec!["no other part is in place, so nothing could stop it".to_string()] } else { Vec::new() };
    out.emit_open("free-directions", verdict, &open, to_value(&res), || {
        let mut s = format!(
            "free-directions [{}]: {} ({} clear, {} blocked, {:.1} ms)\n",
            res.moving.join(", "),
            if res.has_clear_exit { "CLEAR" } else { "TRAPPED" },
            res.clear_directions.len(),
            res.blocked_directions.len(),
            res.wall_ms
        );
        if let Some(best) = &res.best_exit {
            s += &format!("  best: {} ({:.3}, {:.3}, {:.3}), travel {:.1} mm\n", best.label, best.direction[0], best.direction[1], best.direction[2], best.travel_mm);
        }
        for p in &res.all_directions {
            if p.clear {
                s += &format!("  {:<10} {:<10} travel={:.1} mm\n", "CLEAR", p.label, p.travel_mm);
            } else {
                let by = p.blocked_by.as_deref().unwrap_or("-");
                let at = p.failure_t_mm.map_or_else(|| "-".into(), |t| format!("{t:.2} mm"));
                // An unresolved probe was not blocked: it got only as far as it was proven.
                let (by_label, at_label) = if p.status == "unresolved" { ("against", "beyond") } else { ("by", "at") };
                s += &format!("  {:<10} {:<10} {by_label}={by} {at_label}={at}\n", p.status.to_uppercase(), p.label);
            }
        }
        s
    })
}

pub(crate) fn cmd_draft_sequence(args: &Args, out: &Out) -> Result<CheckVerdict, String> {
    let [file] = args.positionals(&["file.ink"])? else { unreachable!() };
    let mut opts = DraftSequenceOptions { include_local_axes: !args.flag("no-local"), base_parts: args.list("base"), ..Default::default() };
    for raw in args.all("group") {
        let (name, members) = raw.split_once('=').ok_or_else(|| format!("invalid --group '{raw}'; expected NAME=PART1,PART2"))?;
        let parts: Vec<String> = members.split(',').map(str::trim).filter(|t| !t.is_empty()).map(str::to_string).collect();
        if name.trim().is_empty() || parts.is_empty() {
            return Err(format!("invalid --group '{raw}'; expected a non-empty name and parts"));
        }
        opts.subassemblies.push(SubassemblyGroup { name: name.trim().to_string(), parts });
    }
    opts.prefer_axes.extend(args.axes("prefer")?);
    if let Some(p) = args.precision_opt()? {
        opts.precision = p;
    }
    if let Some(c) = args.f64("min-clearance")? {
        opts.min_clearance_mm = c;
    }
    if let Some(s) = args.f64("timeout")? {
        opts.limit_s = s;
    }
    let scene = args.load_scene(file)?.with_loose_hardware();
    let res = draft_sequence(&scene, &opts)?;
    let alone = res.steps.is_empty() && res.stuck.is_empty() && res.status != "stopped";
    // Finding an order does not prove the paths between samples.
    let verdict = match res.status.as_str() {
        _ if alone => CheckVerdict::NothingToCheck,
        "found" | "incomplete" | "stopped" => CheckVerdict::Incomplete,
        _ => res.complete.into(),
    };
    let mut open = Vec::new();
    if alone {
        open.push("nothing goes on the base: it is all there is".into());
    }
    if res.n_not_proven + res.n_not_checked > 0 {
        unproven(&res.steps, &mut open);
    }
    out.emit_open("draft-sequence", verdict, &open, to_value(&res), || {
        let mut s = format!(
            "draft-sequence: {}. {} ({:.1} s)\n  base: {}\n",
            if alone { verdict.word().into() } else { res.status.to_uppercase() },
            res.summary,
            res.wall_ms / 1000.0,
            res.base_parts.join(", ")
        );
        list(&res.steps, "  ", &mut s);
        for st in &res.stuck {
            let word = if st.settled { "STUCK" } else { "NOT KNOWN" };
            s += &format!("  {word} {} on {}: goes furthest {}, {:.1} mm, to {}\n", st.unit, st.on, st.direction_label, st.goes_mm, past(&st.stopped_by));
        }
        s
    })
}

fn past(parts: &[Past]) -> String {
    let deep = |p: &Past| p.depth_mm.map_or_else(|| format!("{} ({})", p.part, p.why.as_deref().unwrap_or_default()), |mm| format!("{} by {mm:.2} mm", p.part));
    parts.iter().map(deep).collect::<Vec<_>>().join(", ")
}

fn unproven(steps: &[DraftStep], open: &mut Vec<String>) {
    for step in steps {
        if step.bends {
            open.push(format!("{} bends into place. Check its route with the installed parts.", step.unit));
        } else if !step.proven && step.forced.is_empty() {
            open.push(format!("{} was clear only at sampled points. Check the full path with ink verify sequence.", step.unit));
        }
        unproven(&step.steps, open);
    }
}

fn list(steps: &[DraftStep], indent: &str, s: &mut String) {
    for st in steps {
        let how = match () {
            _ if !st.forced.is_empty() => format!("  FORCED past {}", past(&st.forced)),
            _ if st.bends => "  bends into place, not checked".into(),
            _ if !st.proven => "  seen clear, not proven".into(),
            _ => String::new(),
        };
        let with = if st.steps.is_empty() { String::new() } else { format!(" with {} more, first put together:", st.steps.len()) };
        *s += &format!("{indent}step {:>2}: {}{with}  exit={}{how}\n", st.step + 1, st.unit, st.direction_label);
        list(&st.steps, &format!("{indent}    "), s);
    }
}
