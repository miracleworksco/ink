//! Compare declared lead with a screw record. Coupling fit remains unverified.
use crate::*;

fn parameter(s: &Session, def: &str, key: &str) -> Option<f64> {
    let (ns, _) = def.rsplit_once('.')?;
    let index = s.doc.param_index(&format!("{ns}.{key}"))?;
    Some(s.ctx.params[index])
}

// Plain NEMA shafts carry the same default thread dimensions. Only style 1
// actually draws the trapezoidal thread in catalog-stepper.
fn integral(it: &Item) -> Option<(&J, f64)> {
    let (_, Value::Data(spec)) = it.attrs.iter().find(|(key, _)| key == "spec")? else { return None };
    if spec.value()["family"] != "nema-stepper" {
        return None;
    }
    let g = &spec.value()["geometry"];
    let lead = g["screw-lead"].as_f64()?;
    (lead > 0. && g["shaft-style"].as_f64() == Some(1.)).then_some((spec.value(), lead))
}

fn screw(s: &Session, it: &Item) -> Option<f64> {
    if let Some((_, lead)) = integral(it) {
        return Some(lead);
    }
    let body = s.doc.body(&it.instance.as_ref()?.0)?;
    // The nut and shaft of an SFU assembly share a file record. Only the
    // catalog's screw body represents a screw, regardless of its instance name.
    if body.name.rsplit('.').next()? != "screw" {
        return None;
    }
    let g = &s.doc.body_record(body)?["geometry"];
    let lead = g["lead"].as_f64()?.abs();
    if let (Some(n), Some(starts)) = (g["starts"].as_f64(), parameter(s, &body.name, "starts")) {
        return Some(lead * starts / n);
    }
    Some(lead)
}

fn coupling(s: &mut Session, it: &Item) -> Option<String> {
    let def = &it.instance.as_ref()?.0;
    let body = s.doc.body(def)?;
    let record = s.doc.body_record(body)?;
    let family = record["family"].as_str().unwrap_or_default();
    let name = record["name"].as_str()?.to_ascii_lowercase();
    if family.contains("collar") || family.ends_with("-hub") || !(name.contains("coupling") || name.contains("coupler")) {
        return None;
    }
    let g = &record["geometry"];
    let common = g["bore"].as_f64().or_else(|| g["bore-radius"].as_f64().map(|r| 2. * r)).or_else(|| g["bore-width"].as_f64());
    let bore = |key: &str, radius: &str| parameter(s, def, key).or_else(|| g[key].as_f64()).or_else(|| g[radius].as_f64().map(|r| 2. * r)).or(common);
    let (a, b) = (bore("bore-a", "near-bore-radius")?, bore("bore-b", "far-bore-radius")?);
    let width = if g["bore-width"].is_number() { " across flats" } else { "" };
    // Jaws, clamp screws and halves from one catalog assembly share a record.
    let file = body.file.clone();
    let mut path = it.label.as_str();
    if let Some((parent, _)) = path.rsplit_once('/')
        && s.doc.target(parent).is_some_and(|t| t.file == file)
    {
        path = parent;
    }
    Some(format!("{path} ({a} mm and {b} mm{width})"))
}

pub(super) fn check(s: &mut Session, top: &str, whole: bool, open: &mut Vec<J>, failed: &mut Vec<String>) -> Result<(), String> {
    let relations = s.doc.relations_under(top);
    if !whole && !relations.iter().any(|r| r.kind.as_ref().is_some_and(|k| matches!(k.name.as_str(), "lead-screw" | "shaft-coupling"))) {
        return Ok(());
    }
    let items = s.doc.items(top)?;
    let under = |it: &Item, path: &str| it.label == path || it.label.strip_prefix(path).is_some_and(|tail| tail.starts_with('/'));
    let declared = |it: &Item| relations.iter().any(|r| r.kind.as_ref().is_some_and(|k| k.name == "lead-screw") && under(it, &r.a));
    let frame = |def: &str, name: &str| s.doc.body(def).is_some_and(|b| b.frames.iter().any(|(n, _)| n == name));
    let mut candidates: Vec<&Item> = Vec::new();
    for it in &items {
        let Some((def, at)) = &it.instance else { continue };
        if let Some((spec, _)) = integral(it) {
            // A split motor can bill both halves against one record. Even
            // if installed in separate groups, the product assembly can
            // identify its fixed case by the mount opposite the rotor.
            let case = |d: &str| frame(d, "mount") && !frame(d, "shaft");
            if case(def)
                && !declared(it)
                && s.doc.assemblies.iter().any(|asm| {
                    let [a, b] = asm.instances.as_slice() else { return false };
                    let (base, rotor) = if a.child == *def { (a, b) } else { (b, a) };
                    base.child == *def
                        && base.at == rotor.at
                        && !frame(&rotor.child, "mount")
                        && items.iter().any(|i| i.instance.as_ref().is_some_and(|(d, _)| d == &rotor.child) && integral(i).is_some_and(|(r, _)| r == spec))
                })
            {
                continue;
            }
            // Without that assembly, count only exact matches of origin
            // and shaft axis once, preferring the end of a declared drive.
            if let Some(prev) = candidates.iter_mut().find(|prev| {
                let Some((d, x)) = &prev.instance else { return false };
                d != def && x.t == at.t && x.r.map(|row| row[2]) == at.r.map(|row| row[2]) && integral(prev).is_some_and(|(r, _)| r == spec) && !(declared(prev) && declared(it))
            }) {
                if declared(it) || prev.instance.as_ref().is_some_and(|(d, _)| case(d)) && !declared(prev) {
                    *prev = it;
                }
                continue;
            }
        } else if screw(s, it).is_none() && !frame(def, "screw-start") {
            continue;
        }
        candidates.push(it);
    }
    if whole && items.len() > 1 {
        for it in candidates.iter().filter(|it| !declared(it)) {
            open.push(json!({"screw_motion":1,"ask":"Does the nut travel with the screw's rotation?",
                "why_not":format!("{} has a screw but no declared lead-screw drive. Use (relate shaft nut (lead-screw signed-lead)). For an integral screw, use the rotor of the catalog (drive angle) or put (attr spec record) on the separate rotor.",it.label)}));
        }
    }
    let mut joined = vec![];
    for r in relations {
        let Some(k) = r.kind else { continue };
        if k.name == "shaft-coupling" {
            joined.push(format!("{} to {}", r.a, r.b));
        }
        if k.name != "lead-screw" {
            continue;
        }
        let Some((_, Value::Field(node, _))) = k.data.iter().find(|(key, _)| key == "lead") else {
            open.push(json!({"leads":1,"ask":"Does the screw lead match the drive?",
                "why_not":format!("The drive from {} to {} states no lead. State it, and compare it with the screw's data sheet.", r.a, r.b)}));
            continue;
        };
        let screws: Vec<_> = candidates.iter().filter(|it| under(it, &r.a)).filter_map(|it| Some((&it.label, screw(s, it)?))).collect();
        let moving = ink::claims::reads_t(s, &[*node]);
        if screws.is_empty() {
            let stated = if moving { "the changing lead".to_owned() } else { format!("the {} mm per turn", s.doc.scalar(*node, &s.ctx).abs()) };
            open.push(json!({"leads":1,"ask":"Does the screw lead match the drive?",
                "why_not":format!("No screw with a recorded lead was found in {}, so {stated} stated for its drive to {} was compared with nothing. Read the lead from the screw's data sheet.", r.a, r.b)}));
            continue;
        }
        if let [(name, actual)] = screws.as_slice()
            && !moving
        {
            let stated = s.doc.scalar(*node, &s.ctx).abs();
            // Inch conversions and sums can differ in the last digits.
            if (stated - actual).abs() > 1e-12 * stated.max(*actual) {
                failed.push(format!("{name} advances {actual} mm per turn according to its part record, but the drive says {stated} mm per turn."));
            }
        } else {
            let found = screws.iter().map(|(name, lead)| format!("{name} ({lead} mm per turn)")).collect::<Vec<_>>().join(", ");
            let why = if moving { "The declared lead depends on time." } else { "More than one screw is on the input side." };
            open.push(json!({"leads":1,"ask":"Does the screw lead match the drive?", "why_not":format!("{why} Found {found}.")}));
        }
    }
    if !joined.is_empty() {
        joined.sort();
        joined.dedup();
        let mut hubs: Vec<_> = items.iter().filter_map(|it| coupling(s, it)).collect();
        hubs.sort();
        hubs.dedup();
        // A relation names the shafts and not always the coupling between them, so any it joins may be the one with no record.
        let bores = if hubs.is_empty() {
            "No coupling with recorded bores was found, so measure them.".to_owned()
        } else {
            format!("Recorded bores for {}. Measure any other coupling.", hubs.join(", "))
        };
        open.push(json!({"couplings":joined.len(),"ask":format!("Do the shaft couplings fit in {top}?"),
            "why_not":format!("Compare each bore with its shaft diameter and check the insertion depth. Joined by a coupling: {}. {bores}", joined.join(", "))}));
    }
    Ok(())
}
