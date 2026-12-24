//! Placed targets share the graph, pose, and memoized bounds of one view.
use crate::*;

pub(crate) fn run(s: &mut Session, a: &Args) -> Result<J, InkError> {
    let world = a.flag("world")?;
    let frames = a.flag("frames")? || world;
    let bounds = a.flag("bounds")?;
    let construction = a.flag("construction")?;
    if !a.extra.is_empty() && a.opts.get("targets").is_some_and(|t| t.len() > 1) {
        return Err(InkError::msg("use one space-separated --targets list or repeat --targets once per target"));
    }
    let mut targets = Vec::new();
    for raw in a.opts.get("targets").into_iter().flatten().chain(&a.extra) {
        if raw.trim_start().starts_with('[') {
            let names: Vec<String> = serde_json::from_str(raw).map_err(|_| InkError::msg("--targets expects names or a JSON array of names"))?;
            targets.extend(names);
        } else {
            targets.extend(raw.split(',').map(|name| name.trim().to_owned()));
        }
    }
    if a.get("targets").is_none() {
        if let Some(root) = s.doc.default_target_name() {
            targets.push(root.into());
        } else {
            targets.extend(s.doc.default_items()?.into_iter().map(|i| i.label));
        }
    }
    if targets.is_empty() || targets.iter().any(|t| t.is_empty() || t == "true") {
        return Err(InkError::msg("--targets needs one or more names"));
    }
    let mut rows = Vec::new();
    for path in targets {
        if ink::stop::reached() {
            break;
        }
        let row = inspect(s, &path, frames, world, bounds, construction).unwrap_or_else(|e| json!({"target": path, "ok": false, "error": e.to_json()}));
        rows.push(row);
    }
    Ok(json!({"revision": format!("{:032x}", s.doc.sources()), "pose": s.ctx.t, "targets": rows}))
}

fn inspect(s: &mut Session, path: &str, frames: bool, world: bool, bounds: bool, construction: bool) -> Result<J, InkError> {
    let items = s.doc.items(path)?;
    let mut row = json!({"target": path, "ok": true});
    if let Some(target) = s.doc.target(path)
        && let Some(assembly) = s.doc.assembly(&target.def)
    {
        row["assembly"] = json!(target.def);
        let named = assembly.frames.clone();
        placement(s, &mut row, target.at, &named, frames, world)?;
    }
    let mut parts = Vec::new();
    for item in &items {
        let mut part = json!({"path": item.label});
        if let Some((body, at)) = &item.instance {
            part["body"] = json!(body);
            let named = s.doc.body(body).unwrap().frames.clone();
            placement(s, &mut part, *at, &named, frames, world)?;
        }
        made_of(s, &mut part, item);
        parts.push(part);
    }
    if bounds {
        let mut report = bounds_for_items(s, &items, f64::INFINITY)?;
        for (part, b) in parts.iter_mut().zip(report["targets"].as_array_mut().unwrap()) {
            part["bounds"] = b.take();
        }
        row["union"] = report["union"].take();
        row["envelope"] = report["envelope"].take();
        let fields = s.doc.placed_reads(&items);
        ink::lang::command::inexact_reads(s, &mut row, &fields);
    }
    row["instances"] = J::Array(parts);
    if construction {
        let fields = s.doc.placed_reads(&items);
        s.want(&fields)?;
        let c = s.doc.construction_for(path, &s.ctx).map_err(InkError::msg)?;
        row["construction"] = c.to_json();
    }
    Ok(row)
}

/// What a placed part is: its stated `material`, the `catalog` part it is, and that it `moves`. Each only where it is so.
fn made_of(s: &Session, out: &mut J, item: &Item) {
    match item.attrs.iter().find(|(k, _)| k == "material").map(|(_, v)| v) {
        Some(Value::Str(name)) => out["material"] = json!(name),
        Some(Value::Data(d)) => out["material"] = json!(d.value()["name"].as_str().unwrap_or("custom")),
        _ => {}
    }
    let body = item.instance.as_ref().and_then(|(name, _)| s.doc.body(name)).filter(|b| !s.doc.is_own_file(&b.file) && s.doc.record_of(b.scope()).is_some());
    if let Some(stem) = body.and_then(|b| Path::new(&*b.file).file_stem()?.to_str()) {
        out["catalog"] = json!(stem);
    }
    let placed = item.instance.iter().flat_map(|(_, at)| at.t.iter().chain(at.r.iter().flatten()).copied());
    if ink::claims::reads_t(s, &placed.chain([item.shape]).collect::<Vec<_>>()) {
        out["moves"] = json!(true);
    }
}

fn placement(s: &mut Session, out: &mut J, at: Xf, named: &[(String, Xf)], frames: bool, world: bool) -> Result<(), InkError> {
    let named = if frames { named } else { &[] };
    let fields: Vec<_> = std::iter::once(&at).chain(named.iter().map(|(_, xf)| xf)).flat_map(|xf| xf.t.iter().chain(xf.r.iter().flatten()).copied()).collect();
    s.want(&fields)?;
    out["placement"] = s.frame_json(&at);
    if frames {
        out["frames"] = json!({});
        for (name, local) in named {
            let mut frame = json!({"local": s.frame_json(local)});
            if world {
                let placed = s.doc.compose(local, &at);
                frame["world"] = s.frame_json(&placed);
            }
            out["frames"][name] = frame;
        }
    }
    Ok(())
}
