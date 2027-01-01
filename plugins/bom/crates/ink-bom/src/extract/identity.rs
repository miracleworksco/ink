//! An import can lend a drawing its weight without being the part to buy.
//! Check every copy before using stock or answering a material requirement.
use super::{Extractor, core, in_parts_of, record_identity, sku};
use crate::{BuyItem, CatalogMatch, catalog::CatalogRecord, holds};
use ink::lang::{BeltLoop, Body, Item};
use serde_json::Value;
use std::collections::HashSet;
use std::path::Path;

/// Only the maker selling this member under its own number can answer its material note.
fn maker_material(r: &Value) -> Option<String> {
    let [offer] = r["suppliers"].as_array()?.as_slice() else { return None };
    let cited = r["sources"].as_array()?;
    let sources = offer["sources"].as_array()?;
    if offer["supplier"] != r["manufacturer"]
        || offer["number"] != r["mpn"]
        || sources.is_empty()
        || !sources.iter().all(|s| s.as_str().is_some_and(|s| !s.is_empty()) && cited.contains(s))
    {
        return None;
    }
    // The maker may put the grade first or last ("6061-T6 Aluminum").
    let words = |s| {
        let mut w = holds::words(s)?;
        w.sort_unstable();
        Some(w)
    };
    let note = r["material-note"].as_str()?;
    (words(note)? == words(offer["material"].as_str()?)?).then(|| note.into())
}

/// The same teeth. std's profiles and the catalog's list different extra facts
/// and round the drawing differently, so compare only what draws the belt.
pub(super) fn same_teeth(a: &Value, b: &Value) -> bool {
    fn near(a: &Value, b: &Value) -> bool {
        match (a, b) {
            (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| near(a, b)),
            (Value::Number(_), Value::Number(_)) => a.as_f64().zip(b.as_f64()).is_some_and(|(a, b)| (a - b).abs() < 1e-5),
            _ => a == b,
        }
    }
    ["pitch", "pitch-line-differential", "back", "tooth-height", "tooth", "tooth-polygon"].iter().all(|&k| near(&a[k], &b[k]))
}

/// The record's own material, or where it has none, a word of its maker's note.
pub(super) fn same_material(r: &Value, said: &str) -> bool {
    match r["material"].as_str() {
        Some(m) => m == said,
        None => r["material-note"].as_str().and_then(holds::words).zip(holds::words(said)).is_some_and(|(note, said)| said.iter().all(|w| note.contains(w))),
    }
}

impl Extractor<'_> {
    pub(super) fn catalog_match(&mut self, record: &CatalogRecord, line: &BuyItem, items: &[Item], indices: &[usize]) -> Result<Option<CatalogMatch>, String> {
        let routed = |b: &Body| self.doc.closed_belt(core(self.doc, b.shape), self.ctx);
        let guarded = matches!(record.family.as_deref(), Some("htd5-belt" | "htd5-pulley"))
            || !matches!(line.source.as_str(), "attr_buy" | "attr_cut_stock") && indices.iter().filter_map(|&k| self.item_body(&items[k])).any(|b| routed(b).is_some());
        let checked = |material| {
            line.catalog_path.as_ref().map(|path| CatalogMatch {
                catalog_path: path.clone(),
                manufacturer: line.manufacturer.clone(),
                mpn: line.mpn.clone(),
                vendor: line.vendor.clone(),
                sku: line.sku.clone(),
                material,
            })
        };
        let fallback = || Ok(if line.needs_catalog_match() { checked(None) } else { None });
        if !guarded && line.source != "shape_node_match" {
            return fallback();
        }
        let loaded = self.record_scopes.get(&record_identity(record)).and_then(|&file| {
            let imported = self.scope_records.get(&file)?.as_ref()?;
            let path = Path::new(record.path.as_deref()?);
            if imported.path != record.path || imported.offers != record.offers || !in_parts_of(&self.catalogs, path) {
                return None;
            }
            Some((file, self.doc.record_of(ink::lang::Scope { file })?))
        });
        let unknown = || format!("Cannot confirm the catalog shape and order number for {}.", line.name);
        let shipped = record.path.as_deref().is_some_and(|p| in_parts_of(&self.catalogs, Path::new(p)));
        // A design can read the record it buys by without importing its drawing.
        let read = (guarded && shipped && loaded.is_none() && line.source == "attr_spec")
            .then(|| self.item_attr_data(&items[*indices.first()?], self.item_body(&items[*indices.first()?]), "spec").cloned())
            .flatten();
        let Some((file, r)) = loaded.map(|(file, r)| (Some(file), r)).or(read.as_ref().map(|r| (None, r))) else {
            if guarded && !(shipped && matches!(line.source.as_str(), "attr_sku" | "attr_cut_stock")) {
                return Err(unknown());
            }
            return fallback();
        };
        // Each file that imports a part loads it again.
        let theirs: HashSet<u32> = self.scope_records.iter().filter(|(_, r)| r.as_ref().is_some_and(|r| r.path == record.path)).map(|(&f, _)| f).collect();
        let material = line.design_notes.iter().any(|n| n.starts_with("material-note: ")).then(|| file.and_then(|_| maker_material(r))).flatten();
        if !guarded && material.is_none() {
            return fallback();
        }
        let mut exact = !indices.is_empty();
        for &k in indices {
            let it = &items[k];
            let b = self.item_body(it).ok_or_else(unknown)?;
            let text = |key| self.item_attr_text(it, Some(b), key);
            if guarded && text("harness").as_deref() == Some("wire") {
                return Err(format!("{} is a wire. It cannot be {}.", it.label, line.name));
            }
            if text("status").is_some_and(|s| s.eq_ignore_ascii_case("concept")) {
                return Err(format!("{} is a concept. Confirm the installed part before buying.", it.label));
            }
            if !self.confirms_source(it, b, record, false)
                || text("mpn").is_some_and(|m| r["mpn"] != m)
                || text("manufacturer").is_some_and(|m| r["manufacturer"] != m)
                || text("material").is_some_and(|m| !same_material(r, &m))
                || self.item_attr_data(it, Some(b), "spec").is_some_and(|spec| spec != r)
            {
                if guarded {
                    return Err(format!("The design's part number, seller or material disagrees with {}.", line.name));
                }
                return fallback();
            }
            // The catalog's own body is the part, whatever facts its record leaves out.
            if theirs.contains(&b.scope().file) {
                continue;
            }
            if let Some(drawn) = routed(b) {
                let catalog = self.doc.bodies.iter().find(|m| Some(m.scope().file) == file).and_then(routed);
                if catalog.is_some_and(|belt| !same_teeth(belt.profile, drawn.profile)) {
                    return Err(unknown());
                }
                self.check_loop(b, r, drawn)?;
                continue;
            }
            let catalog = self.cores.get(&core(self.doc, b.shape)).map(|members| members.iter().any(|m| theirs.contains(&m.scope().file)));
            if catalog == Some(true) && self.retained_source(b).is_some_and(|(_, origin)| origin.path == record.path) {
                continue;
            }
            if !guarded {
                return fallback();
            }
            if catalog == Some(false) {
                return Err(format!("{} is drawn as another catalog part, not {}.", it.label, line.name));
            }
            // A numbered stand-in or a retained kit member can order its declared
            // stock, but cannot establish the material of an exact catalog shape.
            if !self.modified.contains_key(b.name.as_str())
                && (self.doc.contains_closed_belt(b.shape) || self.item_attr_data(it, Some(b), "spec").is_none() && !self.confirms_source(it, b, record, true))
            {
                return Err(unknown());
            }
            exact = false;
        }
        Ok(checked(material.filter(|_| exact)))
    }

    pub(super) fn check_loop(&self, b: &Body, r: &Value, drawn: BeltLoop<'_>) -> Result<(), String> {
        let BeltLoop { profile, width, teeth, length: path, end_phase } = drawn;
        let g = r.get("geometry").unwrap_or(&r["dimensions"]);
        let sku = r["mpn"].as_str().unwrap_or_default();
        let unknown = || format!("Cannot confirm the width, tooth count and pitch length of {sku}.");
        let nominal = g["pitch-length"].as_f64().ok_or_else(unknown)?;
        let pitch = profile["pitch"].as_f64().ok_or_else(unknown)?;
        // A project can put its own library at a catalog import path.
        if self.doc.files_read().iter().any(|(p, hash)| hash.is_some() && p.ends_with("parts/pulley/pulley.ink") && !in_parts_of(&self.catalogs, p)) {
            return Err(unknown());
        }
        // Makers name one tooth differently. A name we have no drawing of leaves only the sizes to check.
        let teeth_name = match (r["family"].as_str(), g["profile"].as_str()) {
            (Some("htd5-belt"), _) | (_, Some("HTD5")) => Some("HTD-5M".to_owned()),
            (_, Some("GT2")) => Some(format!("GT2-{pitch}MM")),
            (_, name) => name.map(str::to_owned),
        };
        let table = teeth_name.and_then(|name| self.parts_table("pulley/standards.json")?["belt-profiles"].get(name).cloned());
        if table.is_some_and(|t| !same_teeth(&t, profile)) {
            return Err(format!("The tooth profile does not match {sku}."));
        }
        let drive = serde_json::json!({"member":"timing-belt", "pitch":pitch, "width":width, "teeth":teeth, "length":path});
        if let Some(why) = sku::drive_member_mismatch(&drive, r, sku) {
            return Err(why);
        }
        let default = ink::lang::DRIVE_FIT_MM;
        if !(path.is_finite()
            && end_phase == 0.
            && nominal > 0.
            && g["width"].as_f64() == Some(width)
            && g["pitch"].as_f64() == Some(pitch)
            && g.get("tooth-height").is_none_or(|v| v.as_f64().is_some() && v.as_f64() == profile["tooth-height"].as_f64())
            && g["teeth"].as_f64() == Some(teeth.round())
            && teeth.round() * pitch == nominal
            && (teeth * pitch - nominal).abs() <= default)
        {
            return Err(unknown());
        }
        // A drive may state a fit allowance. Other loops have only Ink's
        // default closure check. Never infer a stretch limit from material.
        let claim = format!("drive:{}/closure", b.name);
        let fit = self.doc.asserts.iter().find(|a| a.name == claim).and_then(|a| a.terms.iter().find(|(k, _)| k == "hi")).map_or(default, |(_, n)| self.doc.scalar(*n, self.ctx));
        if !fit.is_finite() || (path - nominal).abs() > fit {
            return Err(format!(
                "{sku} has a {nominal} mm pitch length. Its {path:.3} mm path is outside the {fit} mm closure allowance. Check the centers, slack or tension before buying."
            ));
        }
        Ok(())
    }
}
