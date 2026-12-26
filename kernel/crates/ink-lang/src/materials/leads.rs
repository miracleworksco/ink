//! Detect when a weighed part leaves out an attached cable or motor leads, reading only
//! what the model (`(port ... (leads ...))`) and catalog record (`spec`) already hold.

use super::*;
use crate::load_reads::{Read, ReadSet};
use serde_json::Value as J;

/// Existing cable/lead metadata read from a catalog JSON record (`(attr spec ...)` or BOM record).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LeadsInfo {
    /// Full product weight (`mass-g`), if present and positive.
    pub record_mass_g: Option<f64>,
    /// Short human description of the attached cable/leads (e.g. `"2 m cable"`, `"2 m PVC lead"`),
    /// read from existing `electrical.*`, `estimated.leads`, or `source-fields.mass-g`.
    pub cable_desc: Option<String>,
    /// When the record's own `mass-g` explicitly excludes attached cable/leads/wires, the record's wording.
    pub mass_excludes_leads: Option<String>,
}

/// Extract the `(attr spec ...)` JSON record attached to a placed item or body.
pub fn spec_json(attrs: &[(String, Value)]) -> Option<&J> {
    attrs.iter().find_map(|(k, v)| match v {
        Value::Data(d) if k == "spec" => Some(d.value()),
        _ => None,
    })
}

/// Format a mass in grams cleanly (`20.7`, `74.9`, `105`).
pub fn fmt_grams(g: f64) -> String {
    let r = (g * 10.0).round() / 10.0;
    if (r - r.round()).abs() < 1e-6 { format!("{:.0}", r.round()) } else { format!("{r:.1}") }
}

fn fmt_length_mm(mm: f64) -> String {
    if mm >= 1000.0 && (mm % 100.0).abs() < 1e-6 {
        let m = mm / 1000.0;
        if (m - m.round()).abs() < 1e-6 { format!("{:.0} m", m.round()) } else { format!("{m:.1} m") }
    } else if (mm - mm.round()).abs() < 1e-6 {
        format!("{:.0} mm", mm.round())
    } else {
        format!("{mm:.1} mm")
    }
}

fn has_word(hay: &str, words: &[&str]) -> bool {
    hay.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric() && c != '-').any(|tok| words.contains(&tok))
}

fn positive_f64(v: &J) -> Option<f64> {
    v.as_f64().filter(|x| x.is_finite() && *x > 0.0)
}

fn source_mass_texts(record: &J) -> Vec<&str> {
    let mut out = Vec::new();
    if let Some(sf) = record.get("source-fields").and_then(J::as_object).and_then(|o| o.get("mass-g")) {
        if let Some(s) = sf.as_str() {
            out.push(s);
        } else if let Some(o) = sf.as_object() {
            for k in ["location", "note"] {
                if let Some(s) = o.get(k).and_then(J::as_str) {
                    out.push(s);
                }
            }
        }
    }
    out
}

fn text_excludes_leads(text: &str) -> bool {
    let lo = text.to_ascii_lowercase();
    // Bare connectors/plugs sold without cable, or statements confirming leads ARE included.
    if lo.contains("plug as sold, without cable") || lo.contains("including wire") || lo.contains("including cable") || lo.contains("includes production leads") {
        return false;
    }
    const PHRASES: &[&str] = &[
        "without cable",
        "without cables",
        "without wire",
        "without wires",
        "without lead",
        "without leads",
        "without harness",
        "without enclosure or wires",
        "excludes cable",
        "excludes cables",
        "excludes wire",
        "excludes wires",
        "excludes lead",
        "excludes leads",
        "excluding cable",
        "excluding cables",
        "excluding wire",
        "excluding wires",
        "excluding lead",
        "excluding leads",
    ];
    PHRASES.iter().any(|p| lo.contains(p))
}

/// Parse existing cable/lead cues from a catalog JSON record without requiring new schema fields.
pub fn leads_info(record: &J) -> LeadsInfo {
    let record_mass_g = record.get("mass-g").and_then(positive_f64);
    let est_leads = record.get("estimated").and_then(J::as_object).and_then(|e| e.get("leads")).and_then(J::as_str).map(str::trim).filter(|s| !s.is_empty());
    let elec = record.get("electrical").and_then(J::as_object);
    let sf_mass = source_mass_texts(record);

    let cable_desc = elec
        .and_then(|e| {
            if let Some(mm) = e.get("cable-length-mm").and_then(positive_f64) {
                return Some(format!("{} cable", fmt_length_mm(mm)));
            }
            if let Some(m) = e.get("cable-length-m").and_then(positive_f64) {
                return Some(format!("{} cable", fmt_length_mm(m * 1000.0)));
            }
            if let Some(mm) = e.get("lead-length-mm").and_then(positive_f64) {
                return Some(format!("{} lead", fmt_length_mm(mm)));
            }
            if let Some(term) = e.get("termination").and_then(J::as_str).map(str::trim).filter(|s| !s.is_empty())
                && has_word(term, &["lead", "leads", "cable", "wire", "wires", "pigtail"])
            {
                return Some(term.to_owned());
            }
            None
        })
        .or_else(|| est_leads.map(|_| "supplied cable/leads".to_owned()))
        .or_else(|| {
            sf_mass
                .iter()
                .any(|s| {
                    let lo = s.to_ascii_lowercase();
                    lo.contains("supplied cable") || lo.contains("including supplied") || (lo.contains("pre-wired") && lo.contains("cable"))
                })
                .then(|| "supplied cable".to_owned())
        });

    let mass_excludes_leads = est_leads
        .filter(|s| text_excludes_leads(s))
        .map(str::to_owned)
        .or_else(|| sf_mass.iter().copied().find(|s| text_excludes_leads(s)).map(str::to_owned))
        .or_else(|| record.get("mass-condition").and_then(J::as_str).filter(|s| text_excludes_leads(s)).map(str::to_owned));

    LeadsInfo { record_mass_g, cable_desc, mass_excludes_leads }
}

/// Assemblies containing this placement, from its parent outward.
fn parents<'a>(doc: &'a Doc, it: &'a Item) -> impl Iterator<Item = (&'a str, &'a Assembly)> {
    it.label.rmatch_indices('/').filter_map(move |(i, _)| {
        let path = &it.label[..i];
        let (root, sub) = path.split_once('/').unwrap_or((path, ""));
        Some((path, doc.assembly(doc.part_at(root, sub)?)?))
    })
}

/// Every pin comes with a lead. Only count supplied wires weighed in this selection.
fn missing_pins(doc: &Doc, it: &Item, port: &crate::ports::Port, is_published: bool, selected: Option<&[Item]>) -> Vec<String> {
    let mut missing: Vec<_> = port.pins.iter().map(|p| format!("{}/{}", port.name, p.name)).collect();
    // `wiring.rs` gives `(supplied)` wires 0 density whenever their source part has a published mass.
    if is_published || port.unknown_leads {
        return missing;
    }
    for (path, asm) in parents(doc, it) {
        for wiring in &asm.wirings {
            for wire in &wiring.wires {
                let Some(supplied_part) = wire.supplied.as_deref() else { continue };
                if wire.refused.is_some() || wire.make.weight <= 0.0 {
                    continue;
                }
                let source = format!("{path}/{supplied_part}");
                if (it.label == source || it.label.strip_prefix(&source).is_some_and(|r| r.starts_with('/')))
                    && selected.is_none_or(|items| {
                        wire.bodies().all(|n| {
                            let label = format!("{path}/{}/{n}", wiring.name);
                            items.iter().any(|i| i.label == label)
                        })
                    })
                {
                    if port.pins.len() == 1 && wire.on[0].at == port.name {
                        return Vec::new();
                    }
                    missing.retain(|p| *p != wire.on[0].at);
                }
            }
        }
    }
    missing
}

/// Describe unrouted `(port ... (leads ...))` on `it`'s body, if any.
pub fn unrouted_leads_desc(doc: &Doc, ctx: &Ctx, it: &Item, is_published: bool) -> Option<String> {
    missing_leads(doc, ctx, it, is_published, None)
}

fn missing_leads(doc: &Doc, ctx: &Ctx, it: &Item, is_published: bool, selected: Option<&[Item]>) -> Option<String> {
    let body = it.instance.as_ref().and_then(|(n, _)| doc.body(n)).or_else(|| doc.body(&it.label))?;
    let mut parts = Vec::new();
    for port in &body.ports.ports {
        if !port.unknown_leads && port.leads.is_none() {
            continue;
        }
        let pins = missing_pins(doc, it, port, is_published, selected);
        if pins.is_empty() {
            continue;
        }
        let len = port.leads.as_ref().and_then(|leads| leads.length).map(|n| doc.scalar(n, ctx)).filter(|v| v.is_finite() && *v > 0.0);
        let length = len.map_or_else(|| "attached".to_string(), fmt_length_mm);
        let at = if pins.len() == port.pins.len() { format!("port '{}'", port.name) } else { pins.join(", ") };
        parts.push(format!("{length} leads on {at}"));
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

impl Doc {
    /// A known component keeps its own weight. When weighing the assembly that
    /// states an unused total, the component weights alone cannot verify it.
    pub(crate) fn unused_mass_note(&self, it: &Item, target: &str) -> Option<String> {
        let (path, _) = parents(self, it).find(|(path, a)| {
            // As in targets_like, the highest matching path selects its whole subtree.
            a.mass.as_ref().is_some_and(|m| m.density.is_none()) && path.match_indices('/').map(|(i, _)| &path[..i]).chain([*path]).any(|p| crate::matches(target, p))
        })?;
        Some(format!("{path}: model only. Each part has its own weight. The stated assembly mass is unused. Verify the total."))
    }

    /// A shape-of field may be named or transformed. Follow its source rather
    /// than matching equal solids or densities, which can be different products.
    pub(crate) fn field_mass_notes(&mut self, reads: ReadSet) -> R<Vec<String>> {
        let mut notes = Vec::new();
        let mut todo = reads.as_deref().unwrap_or_default().to_vec();
        let mut seen = std::collections::HashSet::new();
        while let Some(r) = todo.pop() {
            let Read::Shape(i) = r else { continue };
            if !seen.insert(i) {
                continue;
            }
            let path = self.load_reads.paths[i].clone();
            for it in self.items(&path).map_err(InkError::msg)? {
                if let Some(note) = self.unused_mass_note(&it, &path)
                    && !notes.contains(&note)
                {
                    notes.push(note);
                }
                if let Some(note) = self.own_mass_note(&it, &[]) {
                    if !notes.contains(&note) {
                        notes.push(note);
                    }
                } else if let Some(sources) = self.copied_shapes(&it) {
                    todo.extend_from_slice(&sources);
                }
            }
        }
        Ok(notes)
    }

    // A new body can borrow both shape and density. Using another part as a
    // cutter for a body of independent material does not borrow its weight.
    fn copied_shapes(&self, it: &Item) -> ReadSet {
        let (body, _) = it.instance.as_ref()?;
        let shapes = self.load_reads.shapes.get(body)?;
        let density = it.attrs.iter().find_map(|(k, v)| match v {
            Value::Field(f, _) if k == "density" => Some(*f),
            _ => None,
        });
        let key = if density.is_some() { "density" } else { "material" };
        let source = self.load_reads.attrs.get(&(body.clone(), key.into()));
        let params = density.into_iter().flat_map(|f| self.params_read(&[f])).map(Read::Param);
        let reads = self.reads_behind(source.into_iter().flat_map(|r| r.iter().copied()).chain(params));
        (reads.contains(&Read::Density) || reads.contains(&Read::Material)).then(|| shapes.clone())
    }

    pub fn model_mass_note(&mut self, it: &Item, items: &[Item]) -> R<Option<String>> {
        if let Some(note) = self.own_mass_note(it, items) {
            return Ok(Some(note));
        }
        let Some(reads) = self.copied_shapes(it) else { return Ok(None) };
        let notes = self.field_mass_notes(Some(reads))?;
        Ok((!notes.is_empty()).then(|| notes.join(" ")))
    }

    /// Weighing the drawn solid at its material density need not weigh the product.
    /// Keep the integral and its bounds, but tell a caller relying on a purchase.
    fn own_mass_note(&self, it: &Item, items: &[Item]) -> Option<String> {
        let body = self.body(&it.instance.as_ref()?.0)?;
        let spec = spec_json(&it.attrs);
        let record = spec.filter(|r| r.get("mass-g").is_some()).or_else(|| self.body_record(body)).or(spec);
        let info = record.map(leads_info).unwrap_or_default();
        let has_leads = body.ports.ports.iter().any(|p| p.leads.is_some() || p.unknown_leads);
        if !has_leads && info.record_mass_g.is_none() && info.mass_excludes_leads.is_none() && info.cable_desc.is_none() {
            return None;
        }
        let name = record.and_then(|r| r["mpn"].as_str()).unwrap_or(&it.label);
        if let Some(why) = info.mass_excludes_leads {
            return Some(format!("{name}: the published weight excludes leads. {why} Verify the complete wired weight."));
        }

        // A share of a published mass need not equal the total. In a mixed
        // assembly, its other bodies already subtract this material's weight.
        let published = self.density_by_mass(&it.attrs).is_some();
        let allocated = parents(self, it).find_map(|(path, a)| {
            let m = a.mass.as_ref()?;
            let rho = m.density?;
            // The balance only contributes if the target includes it here.
            let includes = |i: &Item| i.label.strip_prefix(path).is_some_and(|s| s.starts_with('/')) && self.density_by_mass(&i.attrs) == Some(rho);
            (a.scope == body.scope && items.iter().any(includes)).then_some(m.mass)
        });
        if !published
            && allocated.is_none()
            && has_leads
            && let Some(desc) = missing_leads(self, &Ctx::new(0., self.load_params()), it, false, Some(items))
        {
            let weight = info.record_mass_g.map_or(String::new(), |g| format!(" The catalog lists {g} g."));
            return Some(format!("{name}: model only.{weight} Include the {desc} in the weight of this target."));
        }

        let Some(grams) = info.record_mass_g else {
            let cable = info.cable_desc?;
            return (!has_leads && !published && allocated.is_none()).then(|| format!("{name}: model only. Check that the weight includes the {cable}."));
        };
        let record = record?;
        if published || allocated.is_some() {
            let own = it.attrs.iter().find_map(|(k, v)| match v {
                Value::Field(f, _) if k == "mass" => Some(*f),
                _ => None,
            });
            let weight = allocated.or(own)?;
            if self.g.as_const(weight) == Some(grams) || info.cable_desc.is_none() {
                return None;
            }
        } else if info.cable_desc.is_none() && (record["source-fields"]["mass-g"].is_null() || self.other_size(body, record)) {
            return None;
        }
        let cable = info.cable_desc.map_or(String::new(), |s| format!(" (check the {s})"));
        Some(format!("{name}: model only. The catalog lists {grams} g{cable}. Verify the complete product weight before using this result."))
    }

    // Only an explicit reference size distinguishes a cut from the stock.
    // An ordinary geometry input could just move the product.
    fn other_size(&self, body: &Body, record: &J) -> bool {
        let Some(sizes) = record["mass-params"].as_object() else { return false };
        let file = &self.files[body.scope.file as usize];
        sizes.iter().any(|(key, value)| {
            let Some(at) = value.as_f64() else { return false };
            let Some(BoundName::Param(k)) = file.bindings.get(key).map(|b| &b.value) else { return false };
            let param = &self.params[*k];
            self.overrides.iter().find(|(n, _)| n == &param.name).map_or(param.default, |(_, v)| v.value) != at
        })
    }
}

/// Explain what cable or motor leads `ink mass` left out for a weighed target, if any.
pub fn omitted_leads_for_mass(doc: &Doc, ctx: &Ctx, it: &Item, own_mass_g: f64, product_mass_g: f64, own_published_g: Option<f64>, is_published: bool) -> Option<String> {
    if !(own_mass_g.is_finite() && own_mass_g > 0.0) {
        return None;
    }
    let info = spec_json(&it.attrs).map(leads_info);
    let port_desc = unrouted_leads_desc(doc, ctx, it, is_published);

    if let Some(ref info) = info {
        // Case A1: body states its own published mass (e.g. connector head only), materially below the record's full cabled mass.
        if let (Some(pub_g), Some(full_g)) = (own_published_g, info.record_mass_g)
            && pub_g < full_g * 0.95
            && let Some(cable) = info.cable_desc.as_deref().or(port_desc.as_deref())
        {
            return Some(format!("leaves out its {cable}: model weighs {} g; record's full cabled mass is {} g", fmt_grams(pub_g), fmt_grams(full_g)));
        }

        // Case A2: body is weighed by drawn material/density only (no published mass), materially below the record's full cabled mass.
        if !is_published
            && let Some(full_g) = info.record_mass_g
            && product_mass_g < full_g * 0.95
            && let Some(cable) = info.cable_desc.as_deref().or(port_desc.as_deref())
        {
            return Some(format!("leaves out its {cable}: modeled body weighs {} g; record's full cabled mass is {} g", fmt_grams(product_mass_g), fmt_grams(full_g)));
        }

        // Case C: record's published mass itself explicitly excludes attached cable/leads/wires.
        if let Some(ref why) = info.mass_excludes_leads {
            return Some(format!("published mass ({} g) leaves out cable/leads: {why}", fmt_grams(own_mass_g)));
        }
    }

    // Case B: density-weighed body with unrouted `(leads ...)` and no full cabled mass in the record.
    if !is_published
        && info.as_ref().and_then(|i| i.record_mass_g).is_none()
        && let Some(cable) = port_desc
    {
        return Some(format!("leaves out its {cable}: modeled body only (no full cabled mass in record)"));
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_existing_record_leads_fields() {
        let evc = json!({
            "mass-g": 74.9,
            "electrical": {"cable-length-mm": 2000},
            "estimated": {"leads": "The supplied cable is 4.3 mm across with a PUR jacket..."},
            "source-fields": {"mass-g": {"location": "Mechanical data, complete product including supplied cable"}}
        });
        let info = leads_info(&evc);
        assert_eq!(info.record_mass_g, Some(74.9));
        assert_eq!(info.cable_desc.as_deref(), Some("2 m cable"));
        assert_eq!(info.mass_excludes_leads, None);

        let in5129 = json!({
            "mass-g": 113.3,
            "electrical": {"termination": "2 m PVC lead"}
        });
        let info = leads_info(&in5129);
        assert_eq!(info.cable_desc.as_deref(), Some("2 m PVC lead"));
        assert_eq!(info.mass_excludes_leads, None);

        let mn2212 = json!({
            "mass-g": 54,
            "estimated": {"leads": "T-MOTOR publishes 54 g without cable (65 g with cable); flexible motor leads are omitted."}
        });
        let info = leads_info(&mn2212);
        assert!(info.mass_excludes_leads.as_deref().is_some_and(|s| s.contains("without cable")));

        // Motors whose mass explicitly includes wire must NOT trigger mass_excludes_leads.
        let gm2804 = json!({
            "mass-g": 42.3,
            "mass-condition": "Manufacturer nominal assembled motor including wire; geometry omits flexible cable and connector."
        });
        assert_eq!(leads_info(&gm2804).mass_excludes_leads, None);

        // Bare plug sold without cable must NOT trigger mass_excludes_leads.
        let mennekes = json!({
            "mass-g": 170,
            "estimated": {"leads": "Plug as sold, without cable."}
        });
        assert_eq!(leads_info(&mennekes).mass_excludes_leads, None);
    }
}
