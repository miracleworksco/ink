//! Evidence belongs to a citation. Coverage belongs to the loaded model.
//! A vendor reference never proves that the reconstruction matches it.
use serde_json::{Map, Value as J, json};

fn tier(source: &J, reviewed: bool) -> (&'static str, u8) {
    let linked = source["url"].as_str().is_some_and(|s| s.starts_with("https://") || s.starts_with("http://"));
    if !source["sha256"].as_str().is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())) {
        return if linked { ("linked", 1) } else { ("unknown", 0) };
    }
    match source["tier"].as_str().filter(|_| reviewed) {
        Some("vendor-cad") => ("vendor-cad", 4),
        Some("manufacturer-table") => ("manufacturer-table", 4),
        Some("standard") => ("standard", 4),
        Some("drawing") => ("drawing", 3),
        Some("listing") => ("listing", 2),
        Some("visual") => ("visual", 1),
        _ => ("fingerprinted", 2),
    }
}

fn price(o: &J) -> bool {
    let positive = |v: &J| v.as_f64().is_some_and(|n| n > 0.);
    ["each-usd", "price-per-pack-usd", "pack-price-usd", "price-usd", "price-eur"].iter().any(|k| positive(&o[k]))
        || ["price", "price-observation", "price-observed", "price_observed"].iter().any(|k| {
            let p = &o[k];
            positive(p)
                || ["each", "pack", "amount", "per-lb", "each-link", "package-price", "price"].iter().any(|key| positive(&p[key]))
                || ["amount-text", "amount_text"].iter().any(|key| p[key].as_str().and_then(|s| s.parse::<f64>().ok()).is_some_and(|v| v.is_finite() && v > 0.))
                || p["tiers"].as_array().is_some_and(|ts| ts.iter().any(|t| positive(&t["unit_price"]) || positive(&t["price"])))
        })
}

/// A matching envelope or MPN does not transfer a manufacturer's ratings to another brand.
/// Compare stated identities only. Supplier names and SKU suffixes are not manufacturer evidence.
pub fn substitution_warning(record: &J, offer: &Map<String, J>) -> Option<String> {
    let maker = record["manufacturer"].as_str()?.trim();
    let ratings = record.get("load-ratings").or_else(|| record.get("ratings"))?;
    if maker.is_empty() || ratings.is_null() {
        return None;
    }
    let brand = ["brand", "manufacturer"]
        .iter()
        .filter_map(|key| offer.get(*key)?.as_str())
        .map(str::trim)
        .find(|name| !name.is_empty() && !maker.eq_ignore_ascii_case(name) && !maker.split('/').any(|alias| alias.trim().eq_ignore_ascii_case(name)));
    let reason = match brand {
        Some(name) => format!("listed as {name}"),
        None if offer.get("manufacturer-verified") == Some(&J::Bool(false)) => "maker unverified".into(),
        None => return None,
    };
    let text = |k: &str| offer.get(k).and_then(J::as_str).unwrap_or("");
    let source = record["source-fields"]
        .as_object()
        .into_iter()
        .flatten()
        .find_map(|(key, field)| if key.starts_with("load-ratings.") || key.starts_with("ratings.") { field.get("source").unwrap_or(field).as_str() } else { None })
        .unwrap_or("part record");
    let mut limits = Vec::new();
    if let Some(load) = ratings["C0-N"].as_f64() {
        limits.push(format!("static load {load} N"));
    }
    if let Some(speed) = ratings["limiting-speed-rpm"]["grease"].as_f64() {
        limits.push(format!("grease limit {speed} rpm"));
    }
    let limits = if limits.is_empty() { String::new() } else { format!(" ({})", limits.join(", ")) };
    Some(format!("{} {} {reason}. Check this offer’s ratings against the {maker} ratings{limits} from {source} before purchase.", text("supplier"), text("number")))
}

/// What a seller's listing or a record says of whether the part is still sold: `Ok` of one in stock, or `Err` with how it says that it is
/// discontinued. The words are the catalog's own, so only plain ones count: `in stock`, `Discontinued by Pololu`.
fn sale(o: &Map<String, J>) -> Option<Result<(), String>> {
    let seen = ["price-observed", "price_observed", "price-observation", "price_observation"].iter().filter_map(|k| o.get(*k)?.get("availability"));
    let ended = |s: &str| {
        let s = s.rsplit('/').next().unwrap_or(s).trim().trim_end_matches('.');
        s.to_lowercase().starts_with("discontinued").then(|| Err(s.to_owned()))
    };
    let stocked = |s: &str| matches!(s.rsplit([',', '/']).next().unwrap_or(s).trim().to_lowercase().as_str(), "in stock" | "in-stock" | "instock");
    let availability = o.get("availability").into_iter().chain(seen).filter_map(J::as_str).find_map(|s| if stocked(s) { Some(Ok(())) } else { ended(s) });
    availability.or_else(|| ["status", "lifecycle"].iter().filter_map(|k| o.get(*k)?.as_str()).find_map(ended)).or_else(|| match o.get("discontinued")? {
        J::Bool(true) => Some(Err("discontinued".into())),
        // A day, or a year.
        J::String(s) if s.starts_with(|c: char| c.is_ascii_digit()) => Some(Err(format!("discontinued {s}"))),
        _ => None,
    })
}

/// Who says that no more of the part is sold, and in what words: this seller, or else the record. A seller that says it has
/// some is believed over the record. Out of stock is not an end.
pub fn discontinued(record: &J, offer: &Map<String, J>) -> Option<String> {
    let text = |v: Option<&J>| v.and_then(J::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    let named = |parts: [Option<String>; 2]| parts.into_iter().flatten().collect::<Vec<_>>().join(" ");
    let (who, says) = match sale(offer) {
        Some(Ok(())) => return None,
        Some(Err(says)) => (named([text(offer.get("supplier")), text(offer.get("number")).or_else(|| text(offer.get("sku")))]), says),
        None => match [Some(record), record.get("listing")].into_iter().flatten().filter_map(J::as_object).find_map(sale)? {
            Ok(()) => return None,
            Err(says) => (named([text(record.get("manufacturer")), text(record.get("mpn"))]), says),
        },
    };
    Some(if who.is_empty() { says } else { format!("{who}: {says}") })
}

/// Why an offer is not the part a design was checked with, and what to look for instead.
pub struct Unfit {
    pub why: String,
    pub instead: String,
}

/// The base materials, each by the names sellers and makers give it.
const MATERIALS: &[(&str, &[&str])] = &[
    ("stainless", &["stainless", "inox", "ss", "sus304", "sus316", "sus316l", "sus440c", "aisi304", "aisi316", "316l", "440c"]),
    // Steels by JIS G 4051 (S45C), EN ISO 683-1 (C45) and EN ISO 683-17 (100Cr6).
    ("steel", &["steel", "s45c", "c45", "100cr6"]),
    ("aluminum", &["aluminum", "aluminium"]),
    ("brass", &["brass"]),
    ("bronze", &["bronze"]),
    ("copper", &["copper"]),
    ("titanium", &["titanium"]),
    ("nitrile", &["nitrile", "buna", "nbr"]),
    ("epdm", &["epdm"]),
    ("fkm", &["fkm", "viton"]),
    ("silicone", &["silicone", "vmq"]),
    ("neoprene", &["neoprene", "chloroprene"]),
    ("polyurethane", &["polyurethane", "urethane", "tpu"]),
    ("nylon", &["nylon", "polyamide", "pa6", "pa66"]),
    ("acetal", &["acetal", "delrin", "pom"]),
    ("ptfe", &["ptfe", "teflon"]),
    ("polypropylene", &["polypropylene"]),
    ("polyethylene", &["polyethylene", "uhmw", "hdpe"]),
    ("polycarbonate", &["polycarbonate"]),
    ("pvc", &["pvc"]),
    ("peek", &["peek"]),
];

/// What a `material` field says, in words: a string, or an object's entries that name it.
fn material_words(material: &J) -> String {
    match material {
        J::String(s) => s.trim().to_owned(),
        J::Object(o) => ["base", "material", "designation", "description", "body", "compound"].iter().filter_map(|k| o.get(*k)?.as_str()).collect::<Vec<_>>().join(", "),
        _ => String::new(),
    }
}

/// Whether two stated materials are different ones: no base material in common, stainless against plain steel whatever
/// else they share, or two grades (6061, 7075). A finish names no base. A text that names no base in the table, or says its
/// grade is unspecified or unknown, is not judged.
fn another_material(a: &str, b: &str) -> bool {
    let read = |text: &str| {
        let mut words: Vec<String> = Vec::new();
        // `1.4305` is a number of its own kind, not grade 4305.
        for word in text.to_lowercase().split(|c: char| !c.is_alphanumeric() && c != '.').map(|w| w.trim_matches('.')).filter(|w| !w.is_empty()) {
            match word {
                "plated" | "coated" => drop(words.pop()),
                _ => words.push(word.to_owned()),
            }
        }
        let mut bases: Vec<&str> = MATERIALS.iter().filter(|(_, names)| words.iter().any(|w| names.contains(&w.as_str()))).map(|(base, _)| *base).collect();
        if bases.contains(&"stainless") {
            bases.retain(|b| *b != "steel");
        }
        // `440C`, `316L`, `SUS304`: the number is the grade.
        let grade = |w: &String| {
            let w = ["aisi", "sus"].iter().find_map(|p| w.strip_prefix(p)).unwrap_or(w);
            let w = w.strip_suffix(['c', 'l']).unwrap_or(w);
            ((3..=4).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_digit())).then(|| w.to_owned())
        };
        let grades: Vec<String> = words.iter().filter_map(grade).collect();
        let stated = !bases.is_empty() && !words.iter().any(|w| w == "unspecified" || w == "unknown");
        stated.then_some((bases, grades))
    };
    let (Some((bases_a, grades_a)), Some((bases_b, grades_b))) = (read(a), read(b)) else { return false };
    let stainless_and_steel = |a: &[&str], b: &[&str]| a.contains(&"stainless") && b.contains(&"steel");
    !bases_a.iter().any(|b| bases_b.contains(b))
        || stainless_and_steel(&bases_a, &bases_b)
        || stainless_and_steel(&bases_b, &bases_a)
        || (!grades_a.is_empty() && !grades_b.is_empty() && !grades_a.iter().any(|g| grades_b.contains(g)))
}

/// A field's unit, by the end of its name: what it measures, and its scale and offset to compare it by.
const UNITS: &[(&str, &str, f64, f64)] = &[
    ("degC", "temperature", 1.0, 0.0),
    ("degF", "temperature", 5.0 / 9.0, -160.0 / 9.0),
    ("N", "force", 1.0, 0.0),
    ("kN", "force", 1000.0, 0.0),
    ("lbf", "force", 4.448_221_6, 0.0),
    ("Nm", "torque", 1.0, 0.0),
    ("V", "voltage", 1.0, 0.0),
    ("mV", "voltage", 0.001, 0.0),
    ("kV", "voltage", 1000.0, 0.0),
    ("A", "current", 1.0, 0.0),
    ("mA", "current", 0.001, 0.0),
    ("W", "power", 1.0, 0.0),
    ("MPa", "pressure", 1.0, 0.0),
    ("bar", "pressure", 0.1, 0.0),
    ("psi", "pressure", 0.006_894_757, 0.0),
    ("rpm", "speed", 1.0, 0.0),
];

/// One stated figure: where it stands, its number as printed and as compared, its unit, and the condition stated beside it.
struct Figure<'a> {
    place: String,
    measures: &'static str,
    printed: f64,
    value: f64,
    unit: &'a str,
    at: Vec<&'a J>,
}

impl Figure<'_> {
    fn say(&self) -> String {
        format!("{} {} {}", self.place.replace(['.', '-'], " "), self.printed, if self.unit.starts_with("deg") { self.unit.replace("deg", "°") } else { self.unit.into() })
    }
}

/// Words for what a part takes or loses, where more is not better.
const COSTS: &[&str] = &["leakage", "drop", "dropout", "draw", "consumption", "quiescent", "standby", "friction"];

/// Every number with a unit under `node` whose place says it is a rating, a maximum or a minimum. `rated`: the whole block is ratings.
/// What the part takes or loses is left out: its leakage, or the current and power of its supply.
fn figures<'a>(node: &'a J, place: &str, rated: bool, out: &mut Vec<Figure<'a>>) {
    let Some(entries) = node.as_object() else { return };
    let join = |key: &str| if place.is_empty() { key.to_owned() } else { format!("{place}.{key}") };
    for (key, value) in entries {
        if key.ends_with("-at") || key.starts_with("condition") {
            continue;
        }
        let Some(printed) = value.as_f64() else {
            figures(value, &join(key), rated, out);
            continue;
        };
        let Some((stem, unit)) = key.rsplit_once('-') else { continue };
        let Some((unit, measures, scale, offset)) = UNITS.iter().find(|u| u.0 == unit) else { continue };
        let place = join(stem);
        let says = |words: &[&str]| place.split(['.', '-']).any(|w| words.contains(&w));
        let cost = says(COSTS) || (["current", "power"].contains(measures) && says(&["supply", "input"]));
        if !cost && (rated || says(&["max", "min", "rated", "rating"])) {
            let at = entries.iter().filter(|(k, _)| k.starts_with("condition") || k.strip_suffix("-at") == Some(key)).map(|(_, v)| v).collect();
            out.push(Figure { place, measures, printed, value: printed * scale + offset, unit, at });
        }
    }
}

/// Why `offer` is not the part `record` describes and a design was checked with: it states another material, or a rating or
/// limit weaker than the record's at the same place. What an offer leaves unsaid is not judged, nor are two figures stated
/// at different conditions.
pub fn weaker_offer(record: &J, offer: &Map<String, J>) -> Option<Unfit> {
    let text = |v: Option<&J>| v.and_then(J::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    let who = [text(offer.get("supplier")), text(offer.get("number")).or_else(|| text(offer.get("sku")))].into_iter().flatten().collect::<Vec<_>>().join(" ");
    // The very part, where the record names one. What the figure asks for, where it does not.
    let exact = text(record.get("manufacturer")).zip(text(record.get("mpn"))).map(|(maker, number)| format!("{maker} {number}"));
    let unfit = |why: String, asked: String| Unfit { why: format!("{who} {why}"), instead: exact.clone().unwrap_or(asked) };
    let (ours, theirs) = (material_words(&record["material"]), offer.get("material").map(material_words).unwrap_or_default());
    if another_material(&ours, &theirs) {
        return Some(unfit(format!("is {theirs}, the part checked is {ours}"), format!("one in {ours}")));
    }
    for (block, rated) in [("load-ratings", true), ("limits", false), ("electrical", false)] {
        let (mut ours, mut theirs) = (Vec::new(), Vec::new());
        figures(&record[block], "", rated, &mut ours);
        figures(offer.get(block).unwrap_or(&J::Null), "", rated, &mut theirs);
        for their in &theirs {
            let Some(our) = ours.iter().find(|o| o.place == their.place && o.measures == their.measures && o.at == their.at) else { continue };
            // The low end of a range it works in. The least force or current a part is sure to give is a floor: more is better.
            let least = ["temperature", "voltage", "pressure"].contains(&our.measures) && our.place.split(['.', '-']).any(|w| w == "min");
            // Makers round, and more so between pounds and newtons or °F and °C.
            let slack = if our.measures == "temperature" { 1.0 } else { 0.02 * our.value.abs() };
            let short = if least { their.value - our.value } else { our.value - their.value };
            if short > slack {
                let asked = format!("one with {} or {}", our.say(), if least { "lower" } else { "higher" });
                return Some(unfit(format!("states {}, the part checked has {} {}", their.say(), our.printed, our.unit.replace("deg", "°")), asked));
            }
        }
    }
    None
}

/// Mark disputed listings with the BOM's checks while we still have the full record.
/// The compact view omits them. The full view keeps the evidence and why each was omitted.
pub(crate) fn evidence(record: &J, offers: &mut [J], notes: &Map<String, J>, sources: &Map<String, J>) -> J {
    let resolve = |s: &J| match s.as_str().and_then(|id| sources.get(id)) {
        Some(source) => tier(source, true),
        None => tier(s, false),
    };
    let refs = record["sources"].as_array().into_iter().flatten().chain(record.get("source"));
    let (best, mut points) = refs.clone().map(resolve).max_by_key(|t| (t.1, t.0 != "fingerprinted")).unwrap_or(("unknown", 0));
    let mut fields = Map::new();
    for (path, citation) in ["source_fields", "source-fields"].iter().filter_map(|k| record[k].as_object()).flatten() {
        let source = citation.get("source").unwrap_or(citation);
        let index = refs.clone().position(|s| s == source);
        let (kind, _) = resolve(source);
        fields.insert(path.clone(), json!({"tier":kind, "source_index":index}));
    }
    let mut warnings = Vec::new();
    for offer in offers.iter_mut().filter_map(J::as_object_mut) {
        let substitution = substitution_warning(record, offer);
        if let Some(reason) = weaker_offer(record, offer).map(|unfit| unfit.why).or_else(|| substitution.clone()).or_else(|| discontinued(record, offer)) {
            offer.insert("purchase-warning".into(), J::String(reason));
        }
        warnings.extend(substitution);
    }
    let conflicts = !warnings.is_empty() || record.get("source-conflicts").is_some() || notes.values().any(|v| v.get("source-conflicts").is_some());
    if conflicts {
        points = points.saturating_sub(1);
    }
    let envelope = record["product"] == "envelope";
    if envelope {
        points = points.min(1);
    }
    let estimated = record.get("estimated").is_some() || notes.values().any(|v| v.get("estimated").is_some());
    let cited = fields.iter().any(|(k, v)| {
        matches!(k.split('.').next(), Some("dimensions" | "geometry"))
            && !matches!(v["tier"].as_str(), Some("unknown" | "linked" | "visual"))
            && k.split('.').try_fold(record, |v, key| v.get(key)).is_some_and(|v| !v.is_null())
    });
    let cad = refs.clone().any(|s| resolve(s).0 == "vendor-cad");
    let geometry = if envelope {
        "envelope"
    } else if cad {
        "vendor-cad-reference"
    } else if cited {
        "has-dimension-citation"
    } else {
        "unverified"
    };
    let mut supplier = false;
    let mut priced = false;
    for o in offers {
        if o["url"].as_str().is_some_and(|s| s.starts_with("https://") || s.starts_with("http://"))
            && ["supplier", "number"].iter().all(|k| o[k].as_str().is_some_and(|s| !s.trim().is_empty()))
        {
            supplier = true;
            priced |= price(o);
        }
    }
    let coverage = u8::from((cited || cad) && !envelope) + u8::from(supplier) + u8::from(priced);
    let mut result = json!({
        "score": null,
        "provenance": {"points": points, "best_source": best, "fields": fields, "estimates": estimated,
                       "conflicts": conflicts},
        "coverage": {"points": coverage, "geometry": geometry, "step_comparison": record.get("step-comparison").is_some(), "supplier": supplier, "price": if priced {"recorded"} else {"unknown"},
                     "mass": "unchecked", "frames": null, "rating_rules": null},
    });
    if !warnings.is_empty() {
        result["provenance"]["substitutions"] = json!(warnings);
    }
    result
}

/// Use only the model's own frames and executable rules. A recorded
/// datasheet weight alone cannot fill a hole in a nested assembly.
pub fn grade(summary: &Map<String, J>, loaded: &Map<String, J>, complete: bool) -> J {
    let mut trust = summary.get("trust").cloned().unwrap_or_default();
    let disputed = summary.get("notes").and_then(|n| n.get("mass-disagreement")).is_some();
    let frames = ["bodies", "assemblies"].iter().filter_map(|k| loaded.get(*k)?.as_object()).flat_map(|m| m.values()).any(|v| v.as_object().is_some_and(|o| !o.is_empty()));
    let rated = loaded.contains_key("rated");
    let model = u64::from(frames) + u64::from(rated) + u64::from(complete && !disputed);
    let coverage = &mut trust["coverage"];
    coverage["mass"] = json!(if !complete {
        "missing"
    } else if disputed {
        "disputed"
    } else {
        "covered"
    });
    coverage["frames"] = json!(frames);
    coverage["rating_rules"] = json!(rated);
    let points = coverage["points"].as_u64().unwrap_or_default() + model;
    coverage["points"] = json!(points);
    trust["score"] = json!(trust["provenance"]["points"].as_u64().unwrap_or_default() + points);
    trust
}

/// Keep matches small enough for the agent's bounded response. Omit
/// unclaimed evidence, but always disclose missing or disputed mass.
pub(crate) fn compact(t: &J) -> J {
    let (p, c) = (&t["provenance"], &t["coverage"]);
    let mut out = json!({"score":t["score"]});
    if p["conflicts"] == true {
        out["conflicts"] = J::Bool(true);
    }
    if p["points"] != 0 {
        out["provenance"] = p["points"].clone();
    }
    if c["points"] != 0 {
        out["coverage"] = c["points"].clone();
    }
    if c["mass"] != "covered" {
        out["mass"] = if c["mass"] == "unchecked" { J::Null } else { J::Bool(false) };
        if c["mass"] == "disputed" {
            out["disputed"] = J::Bool(true);
        }
    }
    out
}
