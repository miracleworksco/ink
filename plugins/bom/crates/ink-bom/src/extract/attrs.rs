//! Attribute readers: text, flags, numbers, `attr spec` records, and `(data ...)` material values.

use super::Extractor;
use crate::catalog::CatalogRecord;
use crate::mass::Measure;
use ink::graph::NodeId;
use ink::lang::{Body, Doc, Item, Value};

/// What `ink mass` says a placed item weighs.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Weight {
    /// In grams, directly from the model (`own_published_mass` or 0 g).
    Mass(f64),
    /// In g/cm³, over the shape's volume; `by_mass` is true when derived from `(attr mass ...)`.
    Density(f64, bool),
    /// Spatial density field, integrated directly with `weighed_in_box`.
    Spatial(NodeId),
    /// `ink mass` refused this placed item.
    Refused,
    /// Model gives no density or mass for this item.
    Unsaid,
}

impl Weight {
    pub(super) fn is_from_model(self) -> bool {
        matches!(self, Weight::Mass(_) | Weight::Density(..) | Weight::Spatial(_))
    }

    pub(super) fn over(self, volume: Option<Measure>, spatial: impl FnOnce(NodeId) -> Option<Measure>) -> Option<Measure> {
        match self {
            Weight::Mass(g) => Some(Measure::stated(g)),
            Weight::Density(rho, _) => volume.map(|v| v.scaled(rho)),
            Weight::Spatial(rho) => spatial(rho),
            Weight::Refused | Weight::Unsaid => None,
        }
    }
}

impl Extractor<'_> {
    // A local body can attach a catalog JSON record without importing its model.
    // Only accept a complete, unique match among the document's actual inputs.
    pub(super) fn spec_path(&self, item: &Item, body: &Body) -> Option<String> {
        let spec = item.attrs.iter().chain(body.attrs.iter()).find_map(|(k, v)| match v {
            Value::Data(d) if k == "spec" => Some(d.value()),
            _ => None,
        })?;
        let mut matches = self.doc.files_read().iter().filter_map(|(file, hash)| {
            if !self.in_parts(file) {
                return None;
            }
            if hash.is_some() && file.extension()? == "json" && file.with_extension("ink").is_file() {
                let raw = std::fs::read(file).ok()?;
                let record = serde_json::from_slice::<serde_json::Value>(&raw).ok()?;
                return (record == *spec).then(|| file.to_string_lossy().into_owned());
            }
            if hash.is_none() && file.extension()? == "ink" {
                let member = ink::lang::family::member_of(file).ok().flatten()?;
                return (member.record == *spec).then(|| file.with_extension("json").to_string_lossy().into_owned());
            }
            None
        });
        let path = matches.next()?;
        matches.all(|p| p == path).then_some(path)
    }

    pub(super) fn item_attr_text(&self, it: &Item, body: Option<&Body>, key: &str) -> Option<String> {
        attr_text(it.attrs.as_slice(), key).or_else(|| body.and_then(|b| attr_text(b.attrs.as_slice(), key)))
    }

    /// What the design writes on a part in words that its line does not carry: every text but those that the line has `read` and those that
    /// only draw the part, name it or say where a figure is from. What the catalog's own file says of its product is no word of the design,
    /// and what a drive or a wiring says of the piece it draws is Ink's.
    pub(super) fn design_notes(&self, it: &Item, read: impl Fn(&str, &str) -> bool) -> Vec<String> {
        const DRAWN: &[&str] = &[
            "name",
            "color",
            "grain",
            "role",
            "bom",
            "harness",
            "geometry-status",
            "reference-kind",
            "hub-side",
            "approximation",
            "density-note",
            "material-label",
            "no-rating",
            "included-in",
            "catalog-record",
            "source",
            "coverage",
            "cable-plug",
            "gear",
            "seal-color",
            "from",
            "to",
        ];
        let body = self.item_body(it);
        if ["drive", "harness"].iter().any(|made| it.attrs.iter().chain(body.into_iter().flat_map(|b| b.attrs.iter())).any(|(k, _)| k == made)) {
            return Vec::new();
        }
        // (`ext.extrusion` drawn at a length here is still the body of the file imported as `ext`.)
        let of_catalog = body.filter(|b| self.doc.files_read().iter().any(|(read, _)| read.ends_with(self.doc.home_of(b)) && self.in_parts(read)));
        let own = |key: &str, says: &str| of_catalog.is_some_and(|b| attr_text(b.attrs.as_slice(), key).as_deref() == Some(says));
        let bodys = body.filter(|_| of_catalog.is_none()).into_iter().flat_map(|b| b.attrs.iter());
        let mut out: Vec<String> = Vec::new();
        for (key, _) in it.attrs.iter().chain(bodys).filter(|(k, v)| matches!(v, Value::Str(_)) && !DRAWN.contains(&k.as_str())) {
            // (The placed item's word stands over the body's.)
            let Some(says) = self.item_attr_text(it, body, key).filter(|says| !own(key, says) && !read(key, says)) else { continue };
            let line = format!("{key}: {says}");
            if !out.contains(&line) {
                out.push(line);
            }
        }
        out
    }

    pub(super) fn item_attr_number(&self, it: &Item, body: Option<&Body>, key: &str) -> Option<f64> {
        attr_number(self.doc, self.ctx, it.attrs.as_slice(), key).or_else(|| body.and_then(|b| attr_number(self.doc, self.ctx, b.attrs.as_slice(), key)))
    }

    pub(super) fn item_attr_data<'a>(&self, it: &'a Item, body: Option<&'a Body>, key: &str) -> Option<&'a serde_json::Value> {
        attr_data(it.attrs.as_slice(), key).or_else(|| body.and_then(|b| attr_data(b.attrs.as_slice(), key)))
    }

    pub(super) fn item_is_coil(&self, it: &Item, body: Option<&Body>) -> bool {
        it.attrs.iter().chain(body.into_iter().flat_map(|b| b.attrs.iter())).any(|(k, v)| k == "magnetic" && declares_coil(v))
    }

    /// What `ink mass` weighs the placed item by.
    pub(super) fn weight(&self, it: &Item, _body: Option<&Body>) -> Weight {
        if self.unweighed.contains_key(&it.label) {
            return Weight::Refused;
        }
        let density_field = it.attrs.iter().find_map(|(k, v)| match v {
            Value::Field(f, _) if k == "density" => Some(*f),
            _ => None,
        });
        if let Some(rho) = density_field {
            if let Some(g) = self.doc.own_published_mass(self.ctx, it, &it.attrs, rho) {
                return Weight::Mass(g);
            }
            if self.doc.g.depends_on_spatial(rho) {
                return Weight::Spatial(rho);
            }
            let d = self.doc.scalar(rho, self.ctx);
            if d == 0.0 {
                return Weight::Mass(0.0);
            }
            if d.is_finite() && d > 0.0 {
                return Weight::Density(1000.0 * d, self.doc.density_by_mass(&it.attrs).is_some());
            }
            return if self.skip_volume { Weight::Unsaid } else { Weight::Refused };
        }
        if let Some(d) = ink::lang::materials::material_property(&it.attrs, "density") {
            if d == 0.0 {
                return Weight::Mass(0.0);
            }
            if d.is_finite() && d > 0.0 {
                return Weight::Density(1000.0 * d, false);
            }
        }
        Weight::Unsaid
    }

    /// Why `it`'s weight was refused by `ink mass`, if it was.
    pub(super) fn mass_doubt(&self, it: &Item) -> Option<String> {
        self.unweighed.get(&it.label).cloned()
    }

    /// Density (g/cm³) the item or its body states: `attr density`, else its `(attr material (data ...))`'s own.
    pub(super) fn item_density(&self, it: &Item, body: Option<&Body>) -> Option<f64> {
        // Ink spreads a stated mass over the shape for weighing. That density says nothing about the stock.
        let stated = |attrs: &[(String, Value)]| attr_number(self.doc, self.ctx, attrs, "density").filter(|_| self.doc.density_by_mass(attrs).is_none());
        stated(&it.attrs)
            .or_else(|| body.and_then(|b| stated(&b.attrs)))
            .map(crate::fab::density_g_cm3)
            .or_else(|| material_data_density(it.attrs.as_slice()))
            .or_else(|| body.and_then(|b| material_data_density(b.attrs.as_slice())))
    }
}

/// Whether an `attr magnetic` value is, or among several holds, a `(current-coil ...)`: a vec of ink-sim's mark
/// for a source, its shape's name and its numbers. A `(permanent-magnet ...)` has the same form and another shape.
fn declares_coil(v: &Value) -> bool {
    let Value::Vec(xs) = v else { return false };
    match &xs[..] {
        [Value::Str(mark), Value::Str(shape), ..] if mark == "ink:magnetic-source" => matches!(shape.as_str(), "loop" | "solenoid" | "helmholtz" | "maxwell" | "path"),
        many => many.iter().any(declares_coil),
    }
}

pub(super) fn attr_number(doc: &Doc, ctx: &ink::eval::Ctx, attrs: &[(String, Value)], key: &str) -> Option<f64> {
    attrs.iter().find(|(k, _)| k == key).and_then(|(_, v)| match v {
        Value::Field(_, Some(s)) if matches!(key, "cut-length-mm" | "cut-length") && s.unit.quantity != ink::lang::Quantity::Length => None,
        Value::Field(f, _) if !doc.g.depends_on_spatial(*f) => Some(doc.scalar(*f, ctx)).filter(|x| x.is_finite() && *x > 0.0),
        _ => None,
    })
}

pub(super) fn attr_data<'a>(attrs: &'a [(String, Value)], key: &str) -> Option<&'a serde_json::Value> {
    attrs.iter().find_map(|(k, v)| match v {
        Value::Data(d) if k == key => Some(d.value()),
        _ => None,
    })
}

pub(super) fn spec_record(attrs: &[(String, Value)]) -> Option<CatalogRecord> {
    attrs.iter().find_map(|(k, v)| match v {
        Value::Data(d) if k == "spec" => CatalogRecord::parse(d.value(), None),
        _ => None,
    })
}

pub(super) fn attr_text(attrs: &[(String, Value)], key: &str) -> Option<String> {
    attrs.iter().find(|(k, _)| k == key).and_then(|(_, v)| match v {
        Value::Str(s) => Some(s.trim().to_owned()).filter(|s| !s.is_empty()),
        Value::Data(d) => {
            let v = d.value();
            v.as_str().map(str::to_owned).filter(|s| !s.trim().is_empty()).or_else(|| data_name(v))
        }
        _ => None,
    })
}

/// The name a data value gives itself: a naming key, else the fragment of its `evidence` reference
/// (`std/material-sources.json#pla-prusament-fff-horizontal`, as `std/materials.ink` entries carry).
fn data_name(v: &serde_json::Value) -> Option<String> {
    const KEYS: &[&str] = &["canonical-name", "name", "material", "alloy", "grade", "label", "id", "description"];
    KEYS.iter()
        .find_map(|k| data_field(v, k)?.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned))
        .or_else(|| data_field(v, "evidence")?.as_str()?.rsplit_once('#').map(|(_, n)| n.trim().to_owned()).filter(|n| !n.is_empty()))
}

/// Field `key` of a data value: an object's member, or the value of a `(data (key value) ...)`
/// form, which loads as a list of `[key, value]` pairs.
fn data_field<'v>(v: &'v serde_json::Value, key: &str) -> Option<&'v serde_json::Value> {
    match v {
        serde_json::Value::Object(o) => o.get(key),
        serde_json::Value::Array(pairs) => pairs.iter().find_map(|p| match p.as_array()?.as_slice() {
            [k, value] if k.as_str() == Some(key) => Some(value),
            _ => None,
        }),
        _ => None,
    }
}

/// Density (g/cm³) stated by a `(attr material (data ...))` value's own `density` field, written in
/// g/mm³ (Ink's internal unit), g/cm³, or kg/m³.
fn material_data_density(attrs: &[(String, Value)]) -> Option<f64> {
    attrs.iter().find(|(k, _)| k == "material").and_then(|(_, v)| match v {
        Value::Data(d) => data_field(d.value(), "density").and_then(serde_json::Value::as_f64).filter(|x| x.is_finite() && *x > 0.0).map(crate::fab::density_g_cm3),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn material_data_keeps_its_name_and_density() {
        let data = |v: serde_json::Value| vec![("material".to_owned(), Value::Data(ink::lang::Data::new(v)))];
        let a = data(serde_json::json!({"alloy": "17-4PH H1025", "density": 0.0078}));
        assert_eq!(attr_text(&a, "material").as_deref(), Some("17-4PH H1025"));
        assert_eq!(material_data_density(&a), Some(7.8));
        let std_entry = data(serde_json::json!({"evidence": "std/material-sources.json#pla-prusament-fff-horizontal", "density": 0.00124}));
        assert_eq!(attr_text(&std_entry, "material").as_deref(), Some("pla-prusament-fff-horizontal"));
        assert!((material_data_density(&std_entry).unwrap() - 1.24).abs() < 1e-9);
        assert_eq!(material_data_density(&data(serde_json::json!({"name": "walnut", "density": 660}))), Some(0.66));
        // `(attr material (data (alloy "C932 bronze") (density 8930kg/m3)))` loads as pairs.
        let pairs = data(serde_json::json!([["alloy", "C932 bronze"], ["density", 0.00893]]));
        assert_eq!(attr_text(&pairs, "material").as_deref(), Some("C932 bronze"));
        assert!((material_data_density(&pairs).unwrap() - 8.93).abs() < 1e-9);
    }
}
