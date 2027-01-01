use super::*;
use ink::lang::heat_set::PilotFit;

/// The installation limits apply to the drawn pocket. A stated number
/// cannot substitute for it when the design identifies the host.
pub(super) fn read_mounts(s: &mut Session, design: &mut Design) {
    let names = design.rules.iter().filter(|r| r.about.what == "mounting-hole").map(|r| r.about.on.clone()).collect::<std::collections::BTreeSet<_>>();
    for name in names {
        let Some((facts, through)) = read(s, &name) else {
            continue;
        };
        let measured = |key: &str| facts.iter().any(|f| f.about.what == key);
        design.rules.retain_mut(|r| {
            if r.about.on != name {
                return true;
            }
            if r.about.what == "minimum-boss-od" && measured("wall-thickness") {
                return false;
            }
            if r.about.what == "minimum-hole-depth"
                && let Some(length) = through
                && let Says::Ordered(terms) = &mut r.says
            {
                terms[0] = Term::Number(length, "mm".into());
                r.from = "The insert must fit in the thickness of the through hole".into();
            }
            true
        });
        for mut f in facts {
            design.facts.retain(|old| {
                if old.about != f.about {
                    return true;
                }
                if let Some(v) = old.value
                    && f.value.is_some_and(|measured| measured != v)
                {
                    f.notes.push(format!("The stated {v} {} differs from the drawing.", old.unit));
                }
                false
            });
            design.facts.push(f);
        }
    }
}

fn read(s: &mut Session, name: &str) -> Option<(Vec<Fact>, Option<f64>)> {
    let top = name.split('/').next()?;
    let insert = s.doc.items(name).ok()?.into_iter().next()?;
    let rec = insert.attrs.iter().find_map(|(k, v)| match v {
        Value::Data(d) if k == "spec" => Some(d.value()),
        _ => None,
    })?;
    if rec["family"] != "heat-set" {
        return None;
    }
    let mount = ink::lang::heat_set::HeatSetMount::from_record(rec, |_| None)?;
    let inst = &rec["installation"];
    let outer = mount.outer_dia_mm;
    let need = mount.blind_depth_min_mm;
    let hosts: Vec<_> = s.doc.relations_under(top).into_iter().filter(|r| r.a == name && r.kind.as_ref().is_some_and(|k| k.name == "heat-set")).map(|r| r.b).collect();
    if hosts.is_empty() {
        // Standalone part ratings can be checked against stated dimensions.
        // In a design with a drawn host they cannot settle the actual fit.
        if s.doc.items(top).ok()?.iter().any(|part| !part.attrs.iter().any(|(key, _)| key == "spec")) {
            return Some(unread(name, "Name the host with (relate insert host (heat-set insert.spec)) to check the drawn hole."));
        }
        return None;
    }
    let [host] = hosts.as_slice() else {
        return Some(unread(name, "Check which piece holds the insert. Count both thicknesses only if the pieces are clamped together."));
    };
    let parts = s.doc.items(host).ok()?;
    let [part] = parts.as_slice() else {
        return Some(unread(name, "Name the single part that holds this insert."));
    };
    let attr = |k: &str| {
        part.attrs.iter().find_map(|(key, v)| match v {
            Value::Str(x) if k == key => Some(x.as_str()),
            _ => None,
        })
    };
    if matches!(attr("process"), Some("buy" | "bought" | "cots" | "purchased")) {
        return Some(unread(name, &format!("Check the insert seat supplied in {host}. Printed boss dimensions do not describe a bought part.")));
    }
    let fdm = attr("process") == Some("fdm");
    let plastic = match attr("material").and_then(ink::lang::heat_set::host_class) {
        Some("metal") => {
            let mut result = unread(name, "Check the insert mounting material first.");
            result.0.push(Fact {
                about: about("mounting-hole", name),
                held: Some(Verdict::No),
                strength: Some(Strength::Proven),
                from: format!("Heat setting requires a thermoplastic. {host} is metal ({}).", attr("material")?),
                ..Fact::default()
            });
            return Some(result);
        }
        Some("plastic") => true,
        _ => false,
    };
    let (pose, shape) = if let Some(at) = s.numbers(&insert.instance.as_ref()?.1).filter(|_| part.instance.as_ref().is_some_and(|(_, at)| s.placement_is_fixed(at))) {
        (at, s.doc.placed_field(part))
    } else {
        let Some(pair) = ink::lang::motion::carried(s, &insert, part) else {
            return Some(unread(name, "Check how the insert moves relative to its host."));
        };
        (pair.poses[0], pair.fields[1])
    };
    let field = ink::tape::Tape::new(&s.doc.g, shape);
    let err = mount.roundoff(pose.t);
    let seat = mount.measure(&|p| ink::eval::eval_point(&field, &s.ctx, pose.apply(p)), pose.t);
    let on = format!("{name} insertion");
    let Some(seat) = seat else {
        return Some(unread(name, &format!("Cannot follow the pilot and surrounding wall in {host} along the insert. Check the plate thickness and alignment.")));
    };
    let mut facts = Vec::new();
    let mut add = |key: &str, val: f64, open: bool, note: String| {
        let mut f = Fact::stated(about(key, &on), val, "mm", &format!("the hole drawn in {host}"));
        if key == "hole-depth" && seat.depth.is_none() && seat.through.is_none() {
            f.band = Some((val, f64::INFINITY));
        }
        if key == "material-thickness" && open && (seat.through.is_none() || seat.eased) {
            // The bore ends early. Its depth is not a measurement of stock thickness.
            f.value = None;
        }
        if open || !plastic || (key == "hole-diameter" && seat.offset > err) {
            f.held = Some(Verdict::NotSettled(Unsettled::Undecided));
        } else {
            f.strength = Some(Strength::Estimated)
        }
        f.notes.push(note);
        if !plastic {
            f.notes.push(format!("Check that {host} is a thermoplastic and state it with (attr material ...)."));
        }
        if key == "hole-diameter" && seat.offset > err {
            f.notes.push(format!("The insert is {:.6} mm off the hole axis.", seat.offset));
        }
        facts.push(f);
    };
    let d = seat.diameter;
    if let Some(nom) = inst["hole-diameter"].as_f64() {
        let exact = (d - nom).abs() <= err;
        let unknown = !seat.round || matches!(mount.pilot_fit(d, pose.t), ink::lang::heat_set::PilotFit::Unknown);
        let mut note = format!("The drawn hole is {d:.3} mm. The maker recommends {nom:.3} mm.");
        match mount.pilot_fit(d, pose.t) {
            PilotFit::TooWide(v) if v == outer => note.push_str(&format!(" The {outer:.3} mm insert has nothing to grip.")),
            PilotFit::TooWide(v) => note.push_str(&format!(" The maker allows at most {v:.3} mm.")),
            PilotFit::TooNarrow(v) => note.push_str(&format!(" The {v:.3} mm tip cannot enter.")),
            _ => {}
        }
        if inst["hole-diameter-max"].is_null() {
            note.push_str(" It states no tolerance.");
        }
        if !seat.round {
            note.push_str(" The bore varies around the insert.");
        }
        if unknown {
            note.push_str(mount.guidance(fdm));
        }
        add("hole-diameter", if exact { nom } else { d }, unknown, note);
    }
    let length = mount.installed_length_mm;
    let through = seat.through.map(|_| mount.through_min_mm.unwrap_or(length));
    if let Some(min) = through.or(need) {
        let depth = seat.through.or(seat.depth).unwrap_or(min);
        let depth = if (depth - min).abs() <= err { min } else { depth };
        let mut note = if through.is_some() {
            let mut s = format!("Through hole in {depth:.6} mm of material for a {length:.3} mm insert.");
            if mount.through_min_mm.is_some() {
                s.push_str(&format!(" The maker asks for at least {min:.3} mm."));
            }
            if depth < min {
                s.push_str(if seat.eased { " An opening below shortens the bore. Check the plate thickness." } else { " The plate is too thin." });
            }
            s
        } else {
            format!("Full diameter for {}{depth:.6} mm. The maker advises {min:.3} mm.", if seat.depth.is_none() { "at least " } else { "" })
        };
        if seat.continues {
            note.push_str(" A narrower hole continues below.");
        }
        if seat.opens {
            note.push_str(" The wall opens there.");
        }
        note.push_str(" Narrow side cuts may be missed.");
        if seat.interrupted {
            note = "The bore does not support the entire insert. Check the entrance and any grooves.".into();
        }
        // Falling short of the maker's advice does not prove the insert cannot fit.
        let fits = if through.is_some() { depth >= length - err } else { !seat.blocked };
        let open = fits && depth < min - err || seat.interrupted;
        if through.is_some() {
            add("material-thickness", depth, open, note.clone());
        } else if inst["material-thickness-min"].is_number() && depth < min - err {
            // A stated thickness cannot clear a short bore that opens into a slot or pocket.
            add("material-thickness", depth, true, format!("{note} Check the material thickness at the bore."));
        }
        add("hole-depth", depth, open, note);
    }
    if let Some(min) = mount.wall_limit(d) {
        let w = seat.wall;
        add(
            "wall-thickness",
            if (w - min).abs() <= err { min } else { w },
            w < min - err,
            format!("Wall around the hole measures {w:.3} mm at the sampled sections. Narrow cuts between sections may be missed. The maker advises {min:.3} mm."),
        );
    }
    // A maker's own rule for through holes already stands in the rating.
    Some((facts, through.filter(|_| mount.through_min_mm.is_none())))
}

/// Keep each rating in the evidence, but ask once about a repeated operation.
pub(super) fn questions(node: &mut Node) {
    let mut counts = std::collections::BTreeMap::new();
    for u in &node.under {
        let Under::Fact(r) = u else { continue };
        if !r.fact.open() {
            continue;
        }
        for term in &r.under {
            let Under::Fact(n) = term else { continue };
            if !n.asked.on.ends_with(" insertion") || !n.fact.open() {
                continue;
            }
            let what = match n.asked.what.as_str() {
                "hole-diameter" => "Check the finished pilot diameter against the maker’s size",
                "hole-depth" => "Check the depth at full diameter and clearance under the tip",
                "wall-thickness" => "Check the thinnest wall around the insert",
                _ => continue,
            };
            *counts.entry(what).or_insert(0) += 1;
        }
    }
    node.fact.notes.extend(counts.into_iter().filter(|(_, n)| *n > 1).map(|(what, n)| format!("{what} for {n} inserts.")));
}

fn unread(name: &str, why: &str) -> (Vec<Fact>, Option<f64>) {
    let facts = ["hole-diameter", "hole-depth", "wall-thickness", "boss-od"].map(|key| Fact {
        about: about(key, &format!("{name} insertion")),
        held: Some(Verdict::NotSettled(Unsettled::Undecided)),
        notes: vec![why.to_string()],
        ..Fact::default()
    });
    (facts.into(), None)
}
