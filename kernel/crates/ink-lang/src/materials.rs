use super::*;

mod doc;
mod measure;
mod published;
mod stdlib;

pub use measure::weighed;
pub(crate) use published::Allocation;
#[cfg(test)]
use stdlib::library;
pub use stdlib::{LIB, Stock, Strength, fluids, instead, lookup, names, refused, stock_class, stocks, strength, which};

pub const UNUSED_MASS: &str = "gives no body a density: every body it places has its own (a material, a density, or an inner assembly's mass), \
    so they weigh what those say and this mass is not used";

pub fn material_property(attrs: &[(String, Value)], key: &str) -> Option<f64> {
    let m = match &attrs.iter().find(|(k, _)| k == "material")?.1 {
        Value::Str(n) => lookup(n)?,
        Value::Data(d) => d.value().clone(),
        _ => return None,
    };
    m.get(key)?.as_f64()
}

pub fn attr(g: &mut Graph, who: &str, attrs: &[(String, Value)], key: &str) -> Result<Option<NodeId>, InkError> {
    Ok(attr_value(g, who, attrs, key)?.map(|(f, _)| f))
}

type ScalarAttr = (NodeId, Option<Arc<units::Said>>);

fn attr_value(g: &mut Graph, who: &str, attrs: &[(String, Value)], key: &str) -> Result<Option<ScalarAttr>, InkError> {
    match attrs.iter().find(|(k, _)| k == key) {
        Some((_, Value::Field(f, said))) => Ok(Some((*f, said.clone()))),
        Some((_, other)) => Err(InkError::msg(format!("attr '{key}' of {who} is a {}, not a number or a field", other.kind()))),
        None => Ok(material_property(attrs, key).map(|v| (g.constant(v), None))),
    }
}

fn has_density(attrs: &[(String, Value)]) -> bool {
    attrs.iter().any(|(k, _)| k == "density") || material_property(attrs, "density").is_some()
}

fn give_density(body: &mut Body, rho: Value) {
    let mut attrs = (*body.attrs).clone();
    attrs.push(("density".into(), rho));
    body.attrs = Attrs::new(attrs);
}

pub fn required(g: &mut Graph, who: &str, attrs: &[(String, Value)], key: &str) -> Result<NodeId, InkError> {
    attr(g, who, attrs, key)?.ok_or_else(|| missing(who, attrs, key))
}

pub fn missing(who: &str, attrs: &[(String, Value)], key: &str) -> InkError {
    let names: Vec<&str> = attrs.iter().map(|(a, _)| a.as_str()).collect();
    let has = if names.is_empty() { "none".to_string() } else { names.join(", ") };
    let give = if key == "density" {
        ". Give its body (attr material NAME) or (attr density 7.85g/cm3) in the file that defines it, or give an assembly placing it a published (attr mass M)"
    } else {
        ""
    };
    InkError { hint: Some(format!("its attrs: {has}{give}")), ..InkError::msg(format!("{who} has no attr '{key}'")) }
}

pub const DENSITY_RANGE: (f64, f64) = (5e-8, 0.023);

pub const CONDUCTIVITY: crate::Magnitude = crate::Magnitude {
    name: "thermal conductivity (W/m/K)",
    range: (1e-5, 1e5),
    strict: false,
    zero: false,
    why: |v| format!("conductivity {v} is outside the supported material range; write its unit, e.g. 0.2W/m/K"),
};

pub const CAPACITY: crate::Magnitude = crate::Magnitude {
    name: "specific heat capacity (J/kg/K)",
    range: (1e-3, 2e4),
    strict: false,
    zero: false,
    why: |v| format!("capacity {v} is outside the supported specific heat range; write its unit, e.g. 4184J/kg/K"),
};

pub const DENSITY: crate::Magnitude = crate::Magnitude { name: "density (g/mm^3)", range: DENSITY_RANGE, strict: false, zero: true, why: density_message };

pub fn density_error(d: f64) -> Option<String> {
    DENSITY.error(d)
}

fn density_message(d: f64) -> String {
    let (_, hi) = DENSITY_RANGE;
    let why = if d < 0.0 {
        "is negative".to_string()
    } else if d > hi {
        format!("is denser than any material in g/mm^3, ink's density unit (osmium is 0.0226). If it is kg/m^3, write {d}kg/m3; if g/cm^3, {d}g/cm3")
    } else {
        "is lighter than any material in g/mm^3, ink's density unit (hydrogen is 9e-8). Converted twice? Write it with its unit, e.g. 7850kg/m3".to_string()
    };
    format!("density {d} {why}")
}

pub fn material_density_error(m: &serde_json::Value) -> Option<String> {
    m.get("density")?.as_f64().and_then(density_error).map(|e| format!("material's {e}"))
}

pub fn density_option(s: &str) -> Option<Result<f64, String>> {
    if !s.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '.' | '-' | '+')) {
        return None;
    }
    Some(crate::sexp::number_of(s, crate::units::Quantity::Density, "this").and_then(|d| density_error(d).map_or(Ok(d), Err)))
}

pub fn mass_density(d: &mut Doc, who: &str, attrs: &[(String, Value)], asked: Option<&str>) -> Result<Option<(NodeId, String)>, InkError> {
    let key = asked.unwrap_or("density");
    let f = match asked {
        Some(_) => required(&mut d.g, who, attrs, key)?,
        None => match attr(&mut d.g, who, attrs, key)? {
            Some(f) => f,
            None => return Ok(None),
        },
    };
    let published = d.published.iter().find(|(k, _)| d.g.var(Var::Param(*k as u32)) == f).map(|(_, what)| what.clone());
    let has = |k: &str| attrs.iter().find(|(a, _)| a == k).map(|(_, v)| v);
    let what = match (published, has(key), has("material"), d.g.as_const(f)) {
        (Some(what), ..) if key == "density" => format!(
            "{what}. Volume is measured to {}% where it settles; known masses are refined to that fraction of the remainder, at the configuration it is published for (the params' defaults, or its mass-params, but those the mass reads). Uniform density: \
             centre of mass is the centroid, inertia assumes that uniform distribution",
            query::ACCURACY * 100.0
        ),
        (_, None, Some(m), Some(d)) => {
            let name = if let Value::Str(n) = m { n.as_str() } else { "its material" };
            if key == "density" { format!("{name}: {d} g/mm^3") } else { format!("{name}'s {key}: {d}") }
        }
        _ => format!("attr '{key}'"),
    };
    Ok(Some((f, what)))
}

#[cfg(test)]
mod evidence_tests {
    use super::*;

    const STRENGTHS: [&str; 4] = ["yield", "tensile", "compressive", "bending"];

    #[test]
    fn every_scalar_has_a_source_or_an_explicit_gap() {
        let manifest: serde_json::Value = serde_json::from_str(include_str!("../../../std/material-sources.json")).unwrap();
        let materials = manifest["materials"].as_object().unwrap();
        assert_eq!(materials.len(), library().entries.len());
        for (name, value) in &library().entries {
            assert!(value["class"].as_str().is_some_and(|c| !c.is_empty()), "{name}");
            let record = &materials[name];
            assert_eq!(record["condition"], value["condition"], "{name}");
            let properties = record["properties"].as_object().unwrap();
            let scalars: Vec<_> = value.as_object().unwrap().iter().filter(|(_, v)| v.is_number()).collect();
            assert_eq!(scalars.len(), properties.len(), "{name}");
            for (key, _) in scalars {
                let evidence = &properties[key];
                let kind = evidence["kind"].as_str().unwrap();
                if kind == "unsourced" {
                    assert!(evidence["source"].is_null(), "{name}.{key}");
                    assert!(!STRENGTHS.contains(&key.as_str()), "unsupported strength: {name}.{key}");
                } else {
                    let source = &manifest["sources"][evidence["source"].as_str().unwrap()];
                    for field in ["title", "maker", "revision", "url", "retrieved", "sha256"] {
                        assert!(!source[field].as_str().unwrap().is_empty(), "{name}.{key}: {field}");
                    }
                }
                if STRENGTHS.contains(&key.as_str()) {
                    assert!(value["strength-kind"].as_str().unwrap().contains(&format!("{key}: {kind}")), "{name}.{key}");
                }
            }
        }
        for (alias, canonical) in &library().aliases {
            let mut a = lookup(alias).unwrap();
            let c = lookup(canonical).unwrap();
            a["name"] = c["name"].clone();
            assert_eq!(a, c, "{alias}");
            assert!(materials[canonical]["aliases"].as_array().unwrap().contains(&serde_json::json!(alias)));
        }
    }

    #[test]
    fn stock_identification_does_not_supply_grade_properties() {
        for (name, class) in [("aluminum", "metal"), ("carbon steel", "metal"), ("steel-1018", "metal"), ("Perspex", "plastic")] {
            assert_eq!(stock_class(name), Some(class));
            assert!(lookup(name).is_none());
        }
        assert_eq!(stock_class("steel-filled plastic"), None);
        assert_eq!(stock_class("copper-plated ABS"), Some("plastic"));
        assert_eq!(stock_class("zinc-plated steel"), Some("metal"));
    }

    #[test]
    fn a_strength_is_the_weakest_that_fits_the_description() {
        for (said, mpa, name) in [
            ("aluminum-6061", 260.0, "aluminum-6061-t6-extrusion"),
            ("anodized 6061 aluminum plates", 260.0, "aluminum-6061-t6-extrusion"),
            ("aluminum-6063", 160.0, "aluminum-6063-t5-extrusion"),
            ("aluminum-6063-t6", 195.0, "aluminum-6063-t6-extrusion"),
            ("Aluminium alloy / laminated silicon steel", 160.0, "aluminum-6063-t5-extrusion"),
            ("aluminum-mic6", 160.0, "aluminum-6063-t5-extrusion"),
            ("carbon steel / trivalent chromate", 399.0, "steel-a36-hot-rolled-plate"),
            ("Martensitic stainless steel", 485.0, "stainless-316l-ati"),
            ("abs", 32.0, "abs-tecaran-stock"),
            ("nylon-pa66", 84.0, "pa66-tecamid66-stock"),
            ("Nylon", 54.0, "pa12-tecamid12-stock"),
        ] {
            let s = strength(said).unwrap_or_else(|| panic!("{said}"));
            assert_eq!((s.mpa, s.name), (mpa, name), "{said}");
        }
        for unknown in ["", "titanium", "steel and NBR"] {
            assert_eq!(strength(unknown), None, "{unknown}");
        }
    }

    #[test]
    fn unsupported_strengths_are_not_silently_used_as_yield() {
        for (material, property) in [
            ("ptfe", "yield"),
            ("copper", "yield"),
            ("polystyrene", "tensile"),
            ("tungsten-carbide", "bending"),
            ("tungsten-carbide", "compressive"),
            ("glass", "tensile"),
            ("borosilicate-glass", "tensile"),
        ] {
            assert!(lookup(material).unwrap().get(property).is_none(), "{material}.{property}");
        }
        assert_eq!(lookup("glass").unwrap()["bending"].as_f64(), Some(45.0));
        assert_eq!(lookup("borosilicate-glass").unwrap()["bending"].as_f64(), Some(25.0));
    }
}
