use crate::pack::Pack;
use crate::record::{Built, Data};
use crate::text::{needed_words, quantities, spaced_runs, tokens, words_in};
use crate::units::{UNITS, Unit, round, unit, unit_of};
use serde_json::{Map, Value as J, json};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::Write;
use std::sync::{Arc, OnceLock};

pub const FORMAT: u32 = 4;

/// Descriptive text can refine an identified part, but cannot identify one.
pub(crate) const CONTEXT: u8 = 1;

const PRODUCT: [Option<&str>; 6] = [None, Some("generic"), Some("envelope"), Some("design"), Some("reference"), Some("test")];
pub(crate) const FIRST_UNBUYABLE: usize = 3;

pub(crate) const ACCESSORY_WORDS: &[&str] = &[
    "spacer",
    "spacers",
    "adapter",
    "adapters",
    "bhcs",
    "shcs",
    "fhcs",
    "screw",
    "screws",
    "bolt",
    "bolts",
    "nut",
    "nuts",
    "washer",
    "washers",
    "standoff",
    "standoffs",
    "riser",
    "risers",
    "cover",
    "covers",
    "shim",
    "shims",
    "clip",
    "clips",
    "fastener",
];

pub(crate) const DOWNSTREAM_WORDS: &[&str] = &["gearbox", "gearboxes", "swerve", "mount", "mounts", "bracket", "brackets", "plate", "plates", "block", "blocks", "train"];

pub struct Part {
    pub rel: String,
    pub(crate) data: Data,
    pub(crate) head: Head,
    pub(crate) product_rank: usize,
    pub(crate) record_family: Option<String>,
    pub(crate) is_accessory: bool,
    pub(crate) is_downstream: bool,
    pub(crate) is_unbranded_variant: bool,
    pub(crate) family_template: Option<String>,
    pub held: bool,
    pub(crate) index: usize,
}

/// A part's summary as JSON text: its own, with where each of its pieces ends, or, read from a
/// pack (pack.rs), the pieces it joins (where their places are in the pack, and how many),
/// joined when first asked for, as a search shows few of its parts.
pub(crate) enum Head {
    Text(Box<str>, Box<[u32]>),
    Packed(Arc<Pack>, usize, usize, OnceLock<String>),
}

impl Head {
    /// `{"key":` (`,"key":` after the first), the key's value, ... `}`: the text
    /// `serde_json::to_string` writes of `m`, its sources resolved (`resolved`) but in its
    /// notes, and where each piece of it ends.
    fn of(m: &Map<String, J>, sources: &Map<String, J>) -> Head {
        let mut text = Vec::new();
        let mut ends = Vec::with_capacity(2 * m.len() + 1);
        for (n, (k, v)) in m.iter().enumerate() {
            text.push(if n == 0 { b'{' } else { b',' });
            _ = serde_json::to_writer(&mut text, k);
            text.push(b':');
            ends.push(text.len() as u32);
            if sources.is_empty() || k == "notes" {
                _ = serde_json::to_writer(&mut text, v);
            } else {
                resolved(&mut text, k, v, sources);
            }
            ends.push(text.len() as u32);
        }
        text.extend_from_slice(if m.is_empty() { b"{}" } else { b"}" });
        ends.push(text.len() as u32);
        Head::Text(String::from_utf8(text).unwrap_or_default().into_boxed_str(), ends.into())
    }

    fn text(&self) -> &str {
        match self {
            Head::Text(t, _) => t,
            Head::Packed(pack, at, n, text) => text.get_or_init(|| pack.joined(*at, *n)),
        }
    }

    /// The pieces its text joins; a packed summary's whole text, one piece.
    pub(crate) fn pieces(&self) -> Vec<&str> {
        match self {
            Head::Text(t, ends) => ends.iter().scan(0, |at, &end| Some(&t[std::mem::replace(at, end as usize)..end as usize])).collect(),
            Head::Packed(..) => vec![self.text()],
        }
    }
}

/// The source entry a "source" id names, or the value as it is.
fn entry<'a>(x: &'a J, sources: &'a Map<String, J>) -> &'a J {
    x.as_str().and_then(|id| sources.get(id)).unwrap_or(x)
}

/// `v`, key `k`'s value, as serde_json writes it once its sources are resolved as ink-parts
/// resolves a record's: a "source" string, or a string in a "sources" list, that names an entry
/// of `sources` is that entry, resolved in turn.
fn resolved(out: &mut Vec<u8>, k: &str, v: &J, sources: &Map<String, J>) {
    match (k, v) {
        ("source", v) => written(out, entry(v, sources), sources),
        ("sources", J::Array(xs)) => {
            out.push(b'[');
            for (i, x) in xs.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                written(out, entry(x, sources), sources);
            }
            out.push(b']');
        }
        _ => written(out, v, sources),
    }
}

fn written(out: &mut Vec<u8>, v: &J, sources: &Map<String, J>) {
    match v {
        J::Object(m) => {
            out.push(b'{');
            for (i, (k, x)) in m.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                _ = serde_json::to_writer(&mut *out, k);
                out.push(b':');
                resolved(out, k, x, sources);
            }
            out.push(b'}');
        }
        J::Array(xs) => {
            out.push(b'[');
            for (i, x) in xs.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                written(out, x, sources);
            }
            out.push(b']');
        }
        _ => _ = serde_json::to_writer(&mut *out, v),
    }
}

#[derive(Default)]
pub(crate) struct SearchData {
    pub(crate) words: BTreeMap<String, u8>,
    pub(crate) quantities: Vec<(f64, usize, u8)>,
    pub(crate) fields: Vec<(String, f64, Unit)>,
    pub(crate) ranges: BTreeMap<String, (f64, f64, Unit)>,
    pub(crate) dims: Vec<(String, f64)>,
}

impl SearchData {
    fn add(&mut self, s: &str, w: u8) {
        let split = spaced_runs(s);
        for t in tokens(&split) {
            let x = self.words.entry(t).or_insert(w);
            *x = (*x).max(w);
        }
        for (v, u) in quantities(&split) {
            match self.quantities.iter_mut().find(|(x, y, _)| *x == v && *y == u) {
                Some(q) => q.2 = q.2.max(w),
                None => self.quantities.push((v, u, w)),
            }
        }
    }

    fn identity(&mut self, key: &str, v: &J, w: u8) {
        match v {
            // Material lists often go on to name other components. Keep the
            // primary material searchable on its own and the rest as context.
            J::String(s) if key == "material" => {
                let head = s.split([',', ';', '(']).next().unwrap_or(s);
                let head = head.split_once(" with ").map_or(head, |(h, _)| h);
                let head = head.split_once(" and ").map_or(head, |(h, _)| h);
                self.add(head, w);
                if head.len() < s.len() {
                    self.add(&s[head.len()..], CONTEXT);
                }
            }
            J::String(s) => self.add(s, w),
            J::Array(xs) => xs.iter().for_each(|x| self.identity(key, x, w)),
            J::Object(m) => m.iter().filter(|(k, _)| !metadata(k)).for_each(|(_, x)| self.identity(key, x, w)),
            _ => {}
        }
    }
}

impl Part {
    pub fn family(&self) -> &str {
        self.rel.split('/').next().unwrap_or_default()
    }

    pub fn record_family(&self) -> Option<&str> {
        self.record_family.as_deref()
    }

    /// A member its directory's families.json generates (no file of its own on disk): the
    /// family file it is made from, `parts/DIR/FAMILY.ink`.
    pub fn family_template(&self) -> Option<&str> {
        self.family_template.as_deref()
    }

    pub fn summary(&self) -> Map<String, J> {
        // Joined for this alone where it is not yet: kept, every part shown once would stay unpacked.
        let text = match &self.head {
            Head::Packed(pack, at, n, text) if text.get().is_none() => Cow::Owned(pack.joined(*at, *n)),
            head => Cow::Borrowed(head.text()),
        };
        serde_json::from_str(&text).unwrap_or_default()
    }

    pub fn head(&self) -> &str {
        self.head.text()
    }

    fn new(rel: String, summary: Map<String, J>, data: SearchData, held: bool, sources: &Map<String, J>) -> Part {
        let text = |key| summary.get(key).and_then(J::as_str);
        let name_str = text("name").unwrap_or("");
        let stem = rel.rsplit('/').next().unwrap_or(&rel).strip_suffix(".ink").unwrap_or(&rel);
        let mpn = text("mpn");
        let record_family = text("family").map(str::to_string);
        let dir_family = rel.split('/').next().unwrap_or_default();
        let has_suppliers = summary.get("suppliers").and_then(J::as_array).is_some_and(|xs| !xs.is_empty());
        let is_unbranded_variant = text("product").is_none() && mpn.is_none() && text("manufacturer").is_none() && !has_suppliers;
        let said = [needed_words(name_str), primary_lead_words(name_str, stem, mpn), needed_words(text("kind").unwrap_or(""))];
        let d = &data;
        let data = Data::encode(Built { words: &d.words, quantities: &d.quantities, fields: &d.fields, ranges: &d.ranges, dims: &d.dims, said: [&said[0], &said[1], &said[2]] });
        Part {
            product_rank: PRODUCT.iter().position(|c| *c == text("product")).unwrap_or(PRODUCT.len()),
            is_accessory: is_accessory_part(name_str, record_family.as_deref(), dir_family),
            is_downstream: is_downstream_part(name_str, record_family.as_deref(), dir_family),
            is_unbranded_variant,
            family_template: text("family_template").map(str::to_string),
            record_family,
            head: Head::of(&summary, sources),
            rel,
            data,
            held,
            index: 0,
        }
    }

    pub fn of_record(rel: &str, stem: &str, fam: &str, record: Option<J>, notes: Map<String, J>) -> Part {
        Part::of_family_record(rel, stem, fam, record, notes, None)
    }

    /// `template`: for a member a families.json generates, its family file's path in the catalog (`DIR/FAMILY.ink`).
    pub fn of_family_record(rel: &str, stem: &str, fam: &str, record: Option<J>, notes: Map<String, J>, template: Option<&str>) -> Part {
        Part::of_record_in(rel, stem, fam, record.as_ref(), Map::new(), notes, template, &Map::new())
    }

    /// As `of_family_record`, of a record read where it is (a member's, in its families.json),
    /// the sources its directory's sources.json says (`sources`) resolved in its summary: each
    /// "source" id, and each id in a "sources" list, shown as the entry it names. `made`: what its
    /// model has by name, under what they are (`ports`, `holds`): shown, and each a field, how many.
    #[allow(clippy::too_many_arguments)]
    pub fn of_record_in(
        rel: &str,
        stem: &str,
        fam: &str,
        record: Option<&J>,
        made: Map<String, J>,
        notes: Map<String, J>,
        template: Option<&str>,
        sources: &Map<String, J>,
    ) -> Part {
        let name = rel.strip_suffix(".ink").unwrap_or(rel);
        let mut summary = Map::new();
        summary.insert("record".into(), json!(format!("parts/{name}.json")));
        if let Some(t) = template {
            summary.insert("virtual".into(), J::Bool(true));
            summary.insert("family_template".into(), json!(format!("parts/{t}")));
        }
        summary.insert("frame-of-reference".into(), J::Null);
        let mut built = SearchData::default();
        built.add(name, 2);
        built.add(stem, 4);
        built.add(fam, 5);
        let mut key = String::new();
        let mut offers = record.and_then(J::as_object).map(|r| offers(r, stem)).unwrap_or_default();
        let trust = crate::trust::evidence(record.unwrap_or(&J::Null), &mut offers, &notes, sources);
        // Of one with an offer, the offer says it.
        if offers.is_empty()
            && let Some(why) = record.and_then(|r| crate::trust::discontinued(r, &Map::new()))
        {
            summary.insert("purchase-warning".into(), J::String(why));
        }
        if let Some(J::Object(r)) = record {
            // Only explicit precautions belong here. A fuse in a bill of materials or
            // a geometry note about fused solids is not a warning.
            let warnings = [("electrical", "warning"), ("supply-bypass", "advice"), ("mechanical", "warning")]
                .into_iter()
                .filter_map(|(section, key)| r.get(section)?.get(key)?.as_str())
                .collect::<Vec<_>>();
            if !warnings.is_empty() {
                summary.insert("warning".into(), J::String(warnings.join(" ")));
            }
            // fastener/standards.json identifies DIN985 as kind "nylock".
            // Keep this on the standard, never on a material or generic hex nut.
            if r.get("family").and_then(J::as_str) == Some("DIN985") {
                built.add("nylock", 5);
            }
            for (k, v) in r {
                if let Some(w) = identity_weight(k) {
                    built.identity(k, v, w);
                }
                if [
                    "name",
                    "kind",
                    "family",
                    "manufacturer",
                    "mpn",
                    "vendor-designation",
                    "product",
                    "frame-of-reference",
                    "mounting-warning",
                    "sources",
                    "source",
                    "estimated",
                    "source-conflicts",
                    "load-ratings",
                    "step-comparison",
                ]
                .contains(&k.as_str())
                {
                    summary.insert(k.clone(), v.clone());
                }
                if k == "aliases"
                    && let J::Array(xs) = v
                {
                    for (field, value) in xs.iter().filter_map(J::as_object).flatten() {
                        if identity_weight(field).is_some() || field == "catalog-name" {
                            built.identity(field, value, 4);
                        }
                    }
                    summary.insert(k.clone(), v.clone());
                }
                if k == "suppliers" && v.is_array() {
                    summary.insert(k.clone(), J::Array(offers.clone()));
                }
                key.clear();
                key.push_str(k);
                leaves(&mut key, v, &mut built);
            }
            for (field, value) in offers.iter().filter_map(J::as_object).flatten() {
                if ["supplier", "number", "manufacturer", "mpn", "name", "designation"].contains(&field.as_str()) {
                    built.identity(field, value, 4);
                }
            }
            if !offers.is_empty() && !summary.contains_key("suppliers") {
                summary.insert("suppliers".into(), J::Array(offers.clone()));
            }
            for (section, g) in r.get_key_value("geometry").into_iter().chain(r.iter()) {
                if !metadata(section)
                    && let J::Object(g) = g
                {
                    built.dims = g.iter().filter_map(|(k, v)| Some((format!("{section}.{k}"), round(v.as_f64()?)))).take(6).collect();
                }
                if !built.dims.is_empty() {
                    break;
                }
            }
        }
        for (k, names) in made {
            built.fields.push((k.clone(), names.as_array().map_or(0, Vec::len) as f64, Unit::Plain));
            summary.insert(k, names);
        }
        summary.insert("trust".into(), trust);
        // Move estimates into the summary, most specific first. Only a
        // differing default needs to stay in the notes beside that value.
        let mut notes = notes;
        for key in ["geometry-table", "family"] {
            let Some(id) = record.and_then(|r| r.get(key)?.as_str()) else { continue };
            let Some(note) = notes.get_mut(id).and_then(J::as_object_mut) else { continue };
            let Some(mut estimate) = note.shift_remove("estimated") else { continue };
            if let Some(value) = summary.get_mut("estimated") {
                if let (J::Object(fields), J::Object(defaults)) = (&mut *value, &mut estimate) {
                    defaults.retain(|k, v| fields.entry(k.clone()).or_insert_with(|| v.clone()) != v);
                }
                if *value != estimate && !estimate.as_object().is_some_and(Map::is_empty) {
                    note.insert("estimated".into(), estimate);
                }
            } else {
                summary.insert("estimated".into(), estimate);
            }
            if note.is_empty() {
                notes.shift_remove(id);
            }
        }
        if !notes.is_empty() {
            summary.insert("notes".into(), J::Object(notes));
        }
        Part::new(rel.to_string(), summary, built, false, sources)
    }

    pub fn of_export(line: &str) -> Result<Part, String> {
        let J::Object(mut o) = serde_json::from_str(line).map_err(|e| format!("a part of the export is not JSON: {e}"))? else {
            return Err("a part of the export is not an object".into());
        };
        let rel = o.shift_remove("import").and_then(|i| i.as_str()?.strip_prefix("parts/").map(str::to_string)).ok_or("a part of the export has no import path")?;
        let field_unit = |u: Option<&J>| match u {
            None => Some(Unit::Plain),
            Some(J::Null) => Some(Unit::Unread),
            Some(u) => unit(u.as_str()?).map(Unit::Of),
        };
        let bad = || format!("parts/{rel}: its search data is not the export's");
        let words: BTreeMap<String, u8> = serde_json::from_value(o.shift_remove("words").unwrap_or_default()).map_err(|_| bad())?;
        let array = |v| if let Some(J::Array(rows)) = v { rows } else { Vec::new() };
        let quantities = array(o.shift_remove("quantities"))
            .iter()
            .map(|q| Some((q.get(0)?.as_f64()?, unit(q.get(1)?.as_str()?)?, q.get(2)?.as_u64()? as u8)))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(bad)?;
        let fields = array(o.shift_remove("fields"))
            .iter()
            .map(|f| Some((f.get(0)?.as_str()?.to_string(), f.get(1)?.as_f64()?, field_unit(f.get(2))?)))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(bad)?;
        let range_rows = if let Some(J::Object(rows)) = o.shift_remove("ranges") { rows } else { Map::new() };
        let ranges = range_rows
            .into_iter()
            .map(|(k, r)| Some((k, (r.get(0)?.as_f64()?, r.get(1)?.as_f64()?, field_unit(r.get(2))?))))
            .collect::<Option<BTreeMap<_, _>>>()
            .ok_or_else(bad)?;
        let dims: Vec<(String, f64)> = serde_json::from_value(o.shift_remove("dims").unwrap_or_default()).map_err(|_| bad())?;
        let held = o.get("held").is_some_and(|h| h == &J::Bool(true));
        Ok(Part::new(rel, o, SearchData { words, quantities, fields, ranges, dims }, held, &Map::new()))
    }

    pub fn export(&self, loaded: Map<String, J>) -> String {
        let mut o = self.entry(loaded);
        o.insert("words".into(), J::Object(self.data.words().map(|(w, k)| (w.to_string(), json!(k))).collect()));
        J::Object(o).to_string()
    }

    /// What ink.build's app lists of it: [path, shape, name, part, manufacturer], each null where it has none.
    pub fn row(&self) -> J {
        let m = self.summary();
        json!([self.rel, m.get("shape"), m.get("name"), m.get("part"), m.get("manufacturer")])
    }

    pub fn entry(&self, loaded: Map<String, J>) -> Map<String, J> {
        let mut o = Map::new();
        o.insert("import".into(), json!(format!("parts/{}", self.rel)));
        o.extend(self.summary());
        o.extend(loaded);
        if self.held {
            o.insert("held".into(), J::Bool(true));
        }
        let unit_json = |u: Unit| match u {
            Unit::Plain => None,
            Unit::Of(u) => Some(json!(UNITS[u].0)),
            Unit::Unread => Some(J::Null),
        };
        o.insert("quantities".into(), J::Array(self.data.quantities().map(|(v, u, w)| json!([v, UNITS[u].0, w])).collect()));
        o.insert("fields".into(), J::Array(self.data.fields().map(|(k, v, u)| J::Array([json!(k), json!(v)].into_iter().chain(unit_json(u)).collect())).collect()));
        o.insert(
            "ranges".into(),
            J::Object(self.data.ranges().map(|(k, (lo, hi, u))| (k.to_string(), J::Array([json!(lo), json!(hi)].into_iter().chain(unit_json(u)).collect()))).collect()),
        );
        o.insert("dims".into(), J::Array(self.data.dims().map(|(k, v)| json!([k, v])).collect()));
        o
    }
}

fn identity_weight(key: &str) -> Option<u8> {
    match key {
        "kind" | "type" => Some(5),
        "family" | "name" | "mpn" | "manufacturer-part-number" | "vendor-designation" | "designation" => Some(4),
        "manufacturer" | "brand" | "standard" | "series" | "material" | "size" | "variant" | "closure" | "profile" | "tags" => Some(3),
        _ => None,
    }
}

/// Leading substantive words of a part's primary `name` clause (before `,`, `(`, `" with "`, or
/// `" for "`) after stripping an optional leading MPN/part-number prefix
/// (e.g. `"WCP-0940 Kraken X60 motor with integrated Talon FX..."` -> `["kraken", "x60", "motor"]`).
fn primary_lead_words(name: &str, stem: &str, mpn: Option<&str>) -> Vec<String> {
    let mut rest = name.trim_start();
    let sep = |c: char| c.is_whitespace() || matches!(c, '-' | ':' | ',');
    for id in [mpn, Some(stem)].into_iter().flatten() {
        let id = id.trim();
        if !id.is_empty()
            && let Some(prefix) = rest.get(..id.len())
            && prefix.eq_ignore_ascii_case(id)
            && let Some(after) = rest.get(id.len()..)
            && after.starts_with(sep)
        {
            rest = after.trim_start_matches(sep);
            break;
        }
    }
    let head = rest.split([',', '(']).next().unwrap_or(rest);
    let head = head.split_once(" with ").map_or(head, |(h, _)| h);
    let head = head.split_once(" for ").map_or(head, |(h, _)| h);
    needed_words(head)
}

fn name_or_family_has_word(name: &str, record_family: Option<&str>, list: &[&str]) -> bool {
    let outside = name.split('(').next().unwrap_or(name);
    let outside = outside.split_once(" with ").map_or(outside, |(head, _)| head);
    let has_word = |s: &str| words_in(s).into_iter().any(|(w, _)| list.contains(&w.as_str()));
    has_word(outside) || record_family.is_some_and(has_word)
}

fn is_downstream_part(name: &str, record_family: Option<&str>, dir_family: &str) -> bool {
    matches!(dir_family, "frc-gearbox")
        || matches!(record_family, Some("frc-gearbox" | "gearbox" | "swerve" | "swerve-jointed" | "mechanism"))
        || name_or_family_has_word(name, record_family, DOWNSTREAM_WORDS)
}

fn is_accessory_part(name: &str, record_family: Option<&str>, dir_family: &str) -> bool {
    if matches!(dir_family, "fastener" | "fastener-imperial") {
        return true;
    }
    if matches!(dir_family, "coupling" | "shaft-collar" | "servo" | "bearing" | "pulley" | "gear" | "motor" | "bldc" | "frc-gearbox") {
        return false;
    }
    name_or_family_has_word(name, record_family, ACCESSORY_WORDS)
}

fn canonical_direct_storefront(manufacturer: &str) -> Option<&'static str> {
    match manufacturer.trim().to_ascii_lowercase().as_str() {
        "westcoast products" | "west coast products" | "wcp" => Some("WestCoast Products"),
        "rev robotics" | "rev" => Some("REV Robotics"),
        "andymark" | "andy mark" => Some("AndyMark"),
        "vex robotics" | "vexpro" | "vex" => Some("VEX Robotics"),
        "misumi" => Some("MISUMI"),
        "openbuilds" => Some("OpenBuilds"),
        "80/20" | "80/20 inc." | "80/20 llc" => Some("80/20"),
        "adafruit" | "adafruit industries" => Some("Adafruit"),
        "seeed studio" | "seeed" => Some("Seeed Studio"),
        "sparkfun" | "sparkfun electronics" => Some("SparkFun"),
        "pololu" | "pololu robotics" => Some("Pololu"),
        "gobilda" => Some("goBILDA"),
        "servocity" => Some("ServoCity"),
        "thorlabs" => Some("Thorlabs"),
        "ctr electronics" | "ctre" | "cross the road electronics" => Some("CTR Electronics"),
        "swerve drive specialties" | "sds" => Some("Swerve Drive Specialties"),
        "the thrifty bot" | "thrifty bot" => Some("The Thrifty Bot"),
        "robotis" => Some("ROBOTIS"),
        "motedis" => Some("Motedis"),
        "kb3d" => Some("KB3D"),
        "igus" => Some("igus"),
        "sdp/si" | "stock drive products" => Some("SDP/SI"),
        "limelight" => Some("Limelight"),
        "mcmaster-carr" | "mcmaster" => Some("McMaster-Carr"),
        "dfrobot" => Some("DFRobot"),
        _ => None,
    }
}

/// A record's offers, normalized once: its `suppliers` as they are, or, for a record with none,
/// the one offer its record-level `listing` (a URL, an `ordering-sku`, a plain `USD` price) and its
/// own manufacturer and MPN state. The seller is the listing's `supplier`, or the maker's own
/// storefront; with no ordering SKU a storefront sells by the maker's part number (WCP-1178, POLOLU-2257).
/// A distributor's offer carries the maker and MPN it sells. A product class (generic, envelope, ...) is no offer.
pub(crate) fn offers(r: &Map<String, J>, stem: &str) -> Vec<J> {
    if let Some(xs) = r.get("suppliers").and_then(J::as_array).filter(|xs| !xs.is_empty()) {
        return xs.clone();
    }
    if r.get("product").and_then(J::as_str).is_some() {
        return Vec::new();
    }
    fn text<'a>(m: &'a Map<String, J>, k: &str) -> Option<&'a str> {
        m.get(k).and_then(J::as_str).map(str::trim).filter(|s| !s.is_empty())
    }
    let own = |k: &str| text(r, k);
    let empty = Map::new();
    let l = r.get("listing").and_then(J::as_object).unwrap_or(&empty);
    let listed = |k: &str| text(l, k);
    let (maker, mpn) = (own("manufacturer"), own("mpn"));
    let storefront = maker.and_then(canonical_direct_storefront);
    let Some(supplier) = listed("supplier").or(storefront) else { return Vec::new() };
    let number = listed("ordering-sku").or_else(|| listed("number")).or_else(|| (Some(supplier) == storefront).then(|| storefront_sku(r, stem)).flatten());
    let mut o = Map::new();
    o.insert("supplier".into(), json!(supplier));
    if let Some(n) = number {
        o.insert("number".into(), json!(n));
    }
    if let Some(url) = listed("url") {
        o.insert("url".into(), json!(url));
    }
    if let Some(usd) = listed("price").and_then(plain_usd) {
        o.insert("price-usd".into(), json!(usd));
    }
    if Some(supplier) != storefront {
        if let Some(m) = maker {
            o.insert("manufacturer".into(), json!(m));
        }
        if let Some(m) = mpn {
            o.insert("mpn".into(), json!(m));
        }
    }
    // A seller with nothing to order by, and no page to order from, is no offer.
    if o.len() == 1 || !(o.contains_key("number") || o.contains_key("url")) {
        return Vec::new();
    }
    vec![J::Object(o)]
}

/// `USD 5.95` or `USD $30.00`, and nothing more: a pack's, a range's or a qualified price is no each price.
fn plain_usd(s: &str) -> Option<f64> {
    let n = s.strip_prefix("USD")?.trim_start();
    let n = n.strip_prefix('$').unwrap_or(n);
    (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit() || b == b'.')).then(|| n.parse::<f64>().ok()).flatten().filter(|v| v.is_finite() && *v > 0.0)
}

/// The maker's part number as its own storefront's SKU, when it can be one.
fn storefront_sku<'a>(r: &'a Map<String, J>, stem: &str) -> Option<&'a str> {
    let name_l = r.get("name").and_then(J::as_str).unwrap_or("").to_ascii_lowercase();
    let mpn = r.get("mpn").and_then(J::as_str)?.trim();
    let mpn_l = mpn.to_ascii_lowercase();
    if [name_l.as_str(), mpn_l.as_str(), &stem.to_ascii_lowercase()].iter().any(|s| s.contains("generic")) || name_l.contains("tube with") || mpn_l.contains("plus") {
        return None;
    }
    let valid_sku = !mpn.is_empty() && !mpn.chars().any(|c| c.is_whitespace() || matches!(c, '(' | ')' | '+' | ',' | ';')) && mpn.chars().any(|c| c.is_ascii_digit());
    valid_sku.then_some(mpn)
}

const METADATA_KEYS: &[&str] = &[
    "source",
    "sources",
    "url",
    "file",
    "sha256",
    "retrieved",
    "aliases",
    "suppliers",
    "note",
    "notes",
    "caveat",
    "caveats",
    "mounting-warning",
    "estimated",
    "appearance",
    "parameters",
    "changes",
    "frame",
    "frame-of-reference",
];

fn metadata(key: &str) -> bool {
    METADATA_KEYS.contains(&key)
        || key.starts_with("source-")
        || key.ends_with("-source")
        || key.ends_with("-sources")
        || key.ends_with("-note")
        || key.ends_with("-notes")
        || key.ends_with("-caveat")
        || key.ends_with("-caveats")
        || key.contains("provenance")
}

/// `key`, the path to `v`: written onto for what is under it, and as it was again after.
fn leaves(key: &mut String, v: &J, p: &mut SearchData) {
    if metadata(key.rsplit('.').next().unwrap_or(key)) {
        return;
    }
    let under = |key: &mut String, at: &dyn std::fmt::Display, x: &J, p: &mut SearchData| {
        let n = key.len();
        _ = write!(key, ".{at}");
        leaves(key, x, p);
        key.truncate(n);
    };
    match v {
        J::Object(m) => {
            if let Some(n) = m.get("nominal").and_then(J::as_f64) {
                p.fields.push((key.clone(), round(n), unit_of(key)));
            } else if let Some((lo, hi)) = [("lower", "upper"), ("min", "max")].into_iter().find_map(|(lo, hi)| Some((m.get(lo)?.as_f64()?, m.get(hi)?.as_f64()?)))
                && lo <= hi
            {
                p.ranges.insert(key.clone(), (round(lo), round(hi), unit_of(key)));
            }
            m.iter().for_each(|(k, x)| under(key, k, x, p));
        }
        J::Array(xs) if xs.iter().all(J::is_number) => xs.iter().for_each(|x| leaves(key, x, p)),
        J::Array(xs) => xs.iter().enumerate().filter(|(_, x)| x.is_object()).for_each(|(i, x)| under(key, &i, x, p)),
        J::Number(x) => p.fields.push((key.clone(), round(x.as_f64().unwrap_or(f64::NAN)), unit_of(key))),
        _ => {}
    }
}
