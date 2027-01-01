//! Placed targets share the graph, pose, and memoized bounds of one view.
use crate::*;
use ink::lang::ports::{Ferrule, Ports};

pub(crate) fn run(s: &mut Session, a: &Args) -> Result<J, InkError> {
    let world = a.flag("world")?;
    let frames = a.flag("frames")? || world;
    let show = Show { frames, world, ports: a.flag("ports")? };
    let more = More { bounds: a.flag("bounds")?, construction: a.flag("construction")?, fingerprint: a.flag("fingerprint")? };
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
    // A refusal opens the bounds of its own target. Report them all once the batch is done.
    let mut refused = std::mem::take(&mut s.refused);
    let (mut failed, mut answered) = (None, false);
    for target in targets {
        // A `*` is each placement it matches.
        let paths = if target.contains('*') { s.doc.targets_like(&target).map_err(InkError::from) } else { Ok(vec![target.clone()]) };
        for path in paths.map_or_else(|e| vec![(target, Some(e))], |p| p.into_iter().map(|p| (p, None)).collect()) {
            if ink::stop::reached() {
                break;
            }
            let (path, no) = path;
            rows.push(match no.map_or_else(|| inspect(s, &path, &show, &more), Err) {
                Ok(row) => {
                    answered = true;
                    row
                }
                Err(e) => {
                    let row = json!({"target": path, "ok": false, "error": e.to_json()});
                    s.refused.push((path, e.clone()));
                    failed.get_or_insert(e);
                    row
                }
            });
            refused.append(&mut s.refused);
        }
    }
    s.refused = refused;
    // Where none of them is there, that is no answer.
    if let Some(e) = failed.filter(|_| !answered) {
        return Err(e);
    }
    let mut out = json!({"revision": format!("{:032x}", s.doc.sources()), "pose": s.ctx.t});
    out["targets"] = J::Array(rows);
    if (more.construction || more.fingerprint)
        && let Some(program) = ink::cache::program()
    {
        out["program"] = json!(format!("{program:032x}"));
    }
    if more.construction {
        // What was read to say so, for whoever reads the files again beside this record.
        let content = |key: &Option<u128>| key.map(|k| format!("{k:032x}"));
        out["files"] = s.doc.files_to_watch().map(|(path, key)| json!({"path": path, "content": content(key)})).collect();
    }
    Ok(out)
}

/// What is said of a target beside its parts' places.
struct More {
    bounds: bool,
    construction: bool,
    fingerprint: bool,
}

/// What each placed thing says beside where it is.
struct Show {
    frames: bool,
    world: bool,
    ports: bool,
}

fn inspect(s: &mut Session, path: &str, show: &Show, more: &More) -> Result<J, InkError> {
    let mut items = s.doc.items(path)?;
    let mut row = json!({"target": path, "ok": true});
    if let Some(target) = s.doc.target(path)
        && let Some(assembly) = s.doc.assembly(&target.def)
    {
        row["assembly"] = json!(target.def);
        let (named, ports) = (assembly.frames.clone(), assembly.ports.clone());
        let wirings = assembly.wirings.clone();
        placement(s, &mut row, &target.def, target.at, &named, &ports, show)?;
        if show.ports && !wirings.is_empty() {
            row["wiring"] = wirings.iter().map(|w| (w.name.clone(), wired(w))).collect::<serde_json::Map<_, _>>().into();
        }
        if show.ports
            && let Some(circuit) = super::wired::circuit(s, path)
        {
            row["circuit"] = circuit;
        }
    }
    let mut parts = Vec::new();
    for item in &items {
        let mut part = json!({"path": item.label});
        if let Some((def, at)) = &item.instance {
            part["body"] = json!(def);
            let body = s.doc.body(def).unwrap();
            let (named, ports) = (body.frames.clone(), body.ports.clone());
            if let Err(e) = placement(s, &mut part, def, *at, &named, &ports, show) {
                part["not_available"] = json!(e.message);
                s.refused.push((item.label.clone(), e));
            }
        }
        made_of(s, &mut part, item);
        parts.push(part);
    }
    if more.fingerprint {
        for (part, print) in parts.iter_mut().zip(fingerprints(s, &items)?) {
            part["fingerprint"] = json!(print.map(|p| format!("{p:032x}")));
        }
    }
    if more.bounds {
        fn refusals(s: &Session) -> HashMap<&str, &InkError> {
            // Keep the first reason when more than one check refused the same path.
            let mut reasons = HashMap::new();
            for (name, e) in &s.refused {
                reasons.entry(name.as_str()).or_insert(e);
            }
            reasons
        }
        let skipped = refusals(s);
        items.retain(|it| !skipped.contains_key(it.label.as_str()));
        items = s.available(items, |_| vec![]);
        let mut report = bounds_for_items(s, &items, f64::INFINITY)?;
        let unavailable = refusals(s);
        // Both filters preserve placement order. A refused instance has no row to consume.
        let mut bounds = report["targets"].as_array_mut().unwrap().iter_mut().peekable();
        for part in &mut parts {
            match bounds.next_if(|x| x["target"] == part["path"]) {
                Some(b) => part["bounds"] = b.take(),
                None => part["not_available"] = unavailable.get(part["path"].as_str().unwrap()).map_or(J::Null, |e| json!(e.message)),
            }
        }
        row["union"] = report["union"].take();
        row["envelope"] = report["envelope"].take();
        let fields = s.doc.placed_reads(&items);
        ink::lang::command::inexact_reads(s, &mut row, &fields);
    }
    row["instances"] = J::Array(parts);
    if more.construction {
        // How a target is built is one answer of all its parts.
        if s.available(items, |_| vec![]).len() == row["instances"].as_array().map_or(0, Vec::len) {
            row["construction"] = s.doc.construction_for(path, &s.ctx).map_err(InkError::msg)?.to_json();
        } else {
            row["construction"] = J::Null;
        }
    }
    Ok(row)
}

/// Of each item, all that `ink eval`, `ray`, `mesh`, `bounds` and `mass` answer from: its field where it is placed, its
/// body's own and the numbers that place it, its density (a weighing's cells follow it), the values all of them read, and
/// this program. Two alike are the same part in the same place, whatever each is called. None where that cannot be told.
fn fingerprints(s: &mut Session, items: &[Item]) -> Result<Vec<Option<u128>>, InkError> {
    use rayon::prelude::*;
    // Where one has no answer yet, or `ink bounds` refuses them all (a number out of Ink's range, though no part reads
    // it), there are no answers to tell apart. A density is worked out as for `ink mass`: one from a maker's mass is not
    // until it is asked for.
    let density = |it: &Item| it.attrs.iter().filter(|(k, _)| k == "density").filter_map(|(_, v)| if let Value::Field(f, _) = v { Some(*f) } else { None }).collect();
    if s.available(items.to_vec(), density).len() != items.len() || bounds_for_items(s, items, f64::INFINITY).is_err() {
        return Ok(vec![None; items.len()]);
    }
    let mut asked = Vec::with_capacity(items.len());
    for it in items {
        let who = s.doc.named(it);
        let density = ink::lang::materials::mass_density(&mut s.doc, &who, &it.attrs, None).map(|d| d.map(|(field, _)| field));
        let (field, local) = (s.doc.placed_field(it), s.local(it));
        let reads = s.doc.placed_reads(std::slice::from_ref(it));
        let measured = s.inexact(&reads, &[]).any();
        asked.push(density.ok().map(|density| (field, local.map(|l| (l.shape, l.at)), density, measured)));
    }
    let Some(program) = ink::cache::program() else { return Ok(vec![None; items.len()]) };
    let (g, ctx) = (&s.doc.g, &s.ctx);
    let of = |one: &Option<(u32, Option<(u32, crate::Rigid)>, Option<u32>, bool)>| {
        let (field, local, density, measured) = one.as_ref()?;
        let roots = [Some(*field), local.map(|l| l.0), *density];
        let tapes: Vec<Tape> = roots.iter().flatten().map(|&f| Tape::new(g, f)).collect();
        let tapes: Vec<&Tape> = tapes.iter().collect();
        let mut fp = ink::graph::Fingerprint::default();
        fp.str("placed part").word(u64::from(*measured));
        roots.iter().for_each(|r| _ = fp.word(u64::from(r.is_some())));
        local.iter().flat_map(|(_, at)| at.r.iter().flatten().chain(&at.t)).for_each(|v| _ = fp.f64(*v));
        let read = ctx.project(&tapes);
        // A value not worked out (a density's, which no shape reads) is none to tell apart by.
        if tapes.iter().flat_map(|t| t.params_read()).any(|k| read.params.get(k as usize).is_none_or(|v| v.is_nan())) {
            return None;
        }
        ink::cache::question(&mut fp, &tapes, &read)?;
        Some(ink::cache::key(program, fp.value()))
    };
    Ok(asked.par_iter().map(of).collect())
}

/// What a wiring came to: each wire's ends, what it is of, how long it is and what holds it.
fn wired(w: &ink::lang::wiring::Wiring) -> J {
    let end = |e: &Option<ink::lang::wiring::End>| e.as_ref().map_or("open".into(), |e| e.to_string());
    let wires = w.wires.iter().map(|x| {
        let mut one = json!({"of": x.make.stock, "length_mm": x.refused.is_none().then(|| n((x.length * 1e3).round() / 1e3))});
        if let Some(why) = &x.refused {
            one["not_laid"] = json!(why);
        }
        match x.make.size {
            Some(ink::lang::wiring::Size::Awg(awg)) => one["awg"] = json!(n(awg)),
            Some(ink::lang::wiring::Size::Mm2(mm2)) => one["mm2"] = json!(n(mm2)),
            None => {}
        }
        if let Some(c) = x.make.insulation_c {
            one["insulation_c"] = json!(n(c));
        }
        if let Some([maker, number]) = &x.make.part {
            one["part"] = json!({"manufacturer": maker, "mpn": number});
        }
        if let Some(v) = x.make.volts {
            one["volts"] = json!(n(v));
        }
        match &x.cores[..] {
            [only] if only.name.is_empty() => (one["from"], one["to"]) = (json!(end(&only.ends[0])), json!(end(&only.ends[1]))),
            [] => (one["from"], one["to"]) = (json!(x.on[0].to_string()), json!(x.on[1].to_string())),
            cores => one["cores"] = cores.iter().map(|c| (c.name.clone(), json!([end(&c.ends[0]), end(&c.ends[1])]))).collect::<serde_json::Map<_, _>>().into(),
        }
        if !x.holds.is_empty() {
            one["held_by"] = json!(x.holds.iter().map(|&h| &w.holds[h].name).collect::<Vec<_>>());
        }
        if let Some(u) = &x.unheld {
            one["longest_unheld"] = json!({"mm": n((u.mm * 1e3).round() / 1e3), "from": u.between[0], "to": u.between[1]});
        }
        if let Some(s) = &x.strays {
            one["led"] = json!(format!("rests {:.1} mm from where it was led, {}", s.mm, s.place));
        }
        if let Some(part) = &x.supplied {
            one["comes_with"] = json!(part);
        }
        if x.stretches.len() > 1 {
            let round = |v: f64| n((v * 1e3).round() / 1e3);
            one["stretches"] = x
                .stretches
                .iter()
                .map(|s| {
                    let mut out = json!({"body": s.body, "length_mm": round(s.length)});
                    if let Some((chain, [across, inside])) = &s.chain {
                        (out["in"], out["at_mm"]) = (json!(chain), json!([round(*across), round(*inside)]));
                    }
                    out
                })
                .collect();
        }
        (x.name.clone(), one)
    });
    let mut out = json!({"wires": wires.collect::<serde_json::Map<_, _>>()});
    if let Some([cold, warm]) = w.ambient_c {
        out["ambient_c"] = if cold == warm { json!(n(warm)) } else { json!([n(cold), n(warm)]) };
    }
    if !w.mates.is_empty() {
        out["mates"] = json!(w.mates.iter().map(|m| [m[0].to_string(), m[1].to_string()]).collect::<Vec<_>>());
    }
    if !w.plugs.is_empty() {
        out["plugs"] = w.plugs.iter().map(|p| (p.name.clone(), json!(p.part))).collect::<serde_json::Map<_, _>>().into();
    }
    out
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

/// What the body or assembly `def` states of its `pin`: itself, and as the pin of a part inside that it stands for.
fn pin_says(s: &Session, def: &str, pin: (usize, usize)) -> Vec<String> {
    let ports_of = |def: &str| s.doc.body(def).map(|b| &b.ports).or(s.doc.assembly(def).map(|a| &a.ports));
    let Some(ports) = ports_of(def) else { return Vec::new() };
    let mut says: Vec<String> = ports.facts.iter().filter_map(|f| ports.of_pin(pin, f, &|v| s.doc.scalar(v, &s.ctx))).collect();
    if let Some((part, there)) = &ports.ports[pin.0].pins[pin.1].of {
        let inside = part.split('/').try_fold(def, |at, step| Some(s.doc.assembly(at)?.instances.iter().find(|i| i.name == step)?.child.as_str()));
        let its = inside.and_then(ports_of).and_then(|p| p.pin(there));
        if let (Some(inside), Some(its)) = (inside, its) {
            says.extend(pin_says(s, inside, its));
        }
    }
    says
}

/// Where the body or assembly `def` stands, its frames and its ports.
fn placement(s: &mut Session, out: &mut J, def: &str, at: Xf, named: &[(String, Xf)], ports: &Ports, show: &Show) -> Result<(), InkError> {
    let named = if show.frames { named } else { &[] };
    let none = Ports::default();
    let ports = if show.ports { ports } else { &none };
    let entries = |xf: &Xf| -> Vec<u32> { xf.t.iter().chain(xf.r.iter().flatten()).copied().collect() };
    s.read(&entries(&at))?;
    let path = out["path"].as_str().or(out["target"].as_str()).unwrap_or_default().to_owned();
    // One of its frames that is refused withholds itself alone.
    let known = |s: &mut Session, one: &mut J, name: &str, xf: &Xf| {
        if let Err(e) = s.read(&entries(xf)) {
            one["not_available"] = json!(e.message);
            s.refused.push((format!("{path}/{name}"), e));
        }
    };
    out["placement"] = s.frame_json(&at);
    if !ports.ports.is_empty() {
        let mut said = json!({});
        for (k, p) in ports.ports.iter().enumerate() {
            let mut pins = json!({});
            for (i, pin) in p.pins.iter().enumerate() {
                let place = |s: &Session, f: &Xf| {
                    let f = s.frame_json(f);
                    json!({"at": f["origin"], "leaves": f["z"]})
                };
                let mut one = json!({});
                known(s, &mut one, &format!("{}/{}", p.name, pin.name), &pin.at);
                ink::lang::command::extend(&mut one, place(s, &pin.at));
                if show.world {
                    let placed = s.doc.compose(&pin.at, &at);
                    one["world"] = place(s, &placed);
                }
                if let Some((part, there)) = &pin.of {
                    one["of"] = json!(format!("{part}/{there}"));
                }
                let says = pin_says(s, def, (k, i));
                one["says"] = json!(if says.is_empty() { "says nothing of what it does".into() } else { says.join("; ") });
                pins[&pin.name] = one;
            }
            let mut port = json!({"pins": pins, "seats": p.seats});
            if let Some(mm) = p.lead {
                port["lead"] = json!(n(s.doc.scalar(mm, &s.ctx)));
            }
            if let Some(m) = &p.mates {
                port["mates"] = json!(m.part);
            }
            if let Some(c) = p.mates.as_ref().and_then(|m| m.crimp.as_ref()).or(p.crimp.as_ref()) {
                port["crimp"] = match &c.parts[..] {
                    [part] => json!({"part": part, "ways": c.ways}),
                    parts => json!({"parts": parts, "ways": c.ways}),
                };
                if c.all {
                    port["crimp"]["all"] = json!(true);
                }
            }
            if let Some(t) = &p.takes_wire {
                let mut choices = t.iter().map(|c| json!({"mm2": c.mm2, "awg": c.awg, "over_mm": c.over}));
                port["takes_wire"] = if t.len() == 1 { choices.next().unwrap() } else { json!({"contacts": choices.collect::<Vec<_>>()}) };
            }
            if let Some(strip) = p.termination.strip {
                port["takes_wire"]["strip_mm"] = json!(strip);
                port["takes_wire"]["maximum"] = json!(p.termination.maximum);
            }
            if let Some(policy) = &p.termination.ferrule {
                port["takes_wire"]["ferrules"] = json!(match policy {
                    Ferrule::Forbidden => "no",
                    Ferrule::Discouraged => "not-advised",
                });
            }
            if let Some(l) = &p.leads {
                port["leads"] = l.length.map_or(json!(true), |mm| json!(n(s.doc.scalar(mm, &s.ctx))));
            }
            said[&p.name] = port;
        }
        out["ports"] = said;
        let states = ports.states.iter().map(|w| format!("(states {})", w.join(" ")));
        let facts = ports.facts.iter().map(|f| ports.text(f, &|v| s.doc.scalar(v, &s.ctx)));
        let does: Vec<String> = states.chain(facts).collect();
        if !does.is_empty() {
            out["pins_do"] = json!(does);
        }
    }
    if show.frames {
        out["frames"] = json!({});
        for (name, local) in named {
            let mut frame = json!({});
            known(s, &mut frame, name, local);
            frame["local"] = s.frame_json(local);
            if show.world {
                let placed = s.doc.compose(local, &at);
                frame["world"] = s.frame_json(&placed);
            }
            out["frames"][name] = frame;
        }
    }
    Ok(())
}
