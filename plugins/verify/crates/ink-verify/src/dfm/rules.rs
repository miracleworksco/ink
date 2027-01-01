//! Manufacturing data for the built-in checks. The accompanying `rules.json` records
//! units, sources and which values are estimates. [`DfmRules::from_path`] accepts the
//! same tables from a shop at run time.

use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::OnceLock;

const PUBLISHED: &str = include_str!("rules.json");

/// Injection-moulding rules for one resin (`plastics` table).
#[derive(Clone, Debug, PartialEq)]
pub struct PlasticRule {
    pub name: String,
    pub draft_deg: f64,
    pub rib_per_wall: f64,
    pub root_radius_per_wall: f64,
    pub boss_od_per_screw: f64,
    pub boss_id_per_screw: f64,
}

/// Published laser limits for one SendCutSend 5052-H32 gauge in mm.
#[derive(Clone, Debug, PartialEq)]
pub struct LaserRow {
    pub stock: String,
    pub thickness: f64,
    pub relief_depth: Option<f64>,
    pub hole: f64,
    pub advised: Option<f64>,
    pub edge: f64,
    pub bridge: f64,
}

/// One vendor bend-table row (`sheet-bends` table).
#[derive(Clone, Debug, PartialEq)]
pub struct SheetBendRow {
    pub name: String,
    pub material: String,
    pub thickness_mm: f64,
    pub angle_deg: f64,
    pub k: f64,
    pub inside_radius_mm: f64,
    pub min_flange_mm: f64,
}

/// One gauge row (`gauge-rules` table): radius and flange as published, for its thickness.
#[derive(Clone, Debug, PartialEq)]
pub struct GaugeRow {
    pub family: String,
    pub gauge: String,
    pub thickness_mm: f64,
    pub min_radius_mm: f64,
    pub min_flange_mm: f64,
}

/// Bend limits resolved for one material and thickness, with where they came from.
#[derive(Clone, Debug, PartialEq)]
pub struct BendLimits {
    pub min_inside_radius_mm: f64,
    pub k_factor: Option<f64>,
    /// Vendor tooling minimum flange (mm), when a bend-table row matches.
    pub vendor_min_flange_mm: Option<f64>,
    pub source: String,
}

/// All rule tables the DFM checks use.
#[derive(Clone, Debug, PartialEq)]
pub struct DfmRules {
    pub plastics: BTreeMap<String, PlasticRule>,
    pub sheet_bends: Vec<SheetBendRow>,
    pub sendcutsend_5052: Vec<LaserRow>,
    pub gauge_rules: Vec<GaugeRow>,
    pub source: String,
}

impl DfmRules {
    /// Built-in limits, also available without an installed parts library.
    pub fn published() -> &'static DfmRules {
        static RULES: OnceLock<DfmRules> = OnceLock::new();
        RULES.get_or_init(|| Self::parse(PUBLISHED, "ink-verify/src/dfm/rules.json (embedded)").expect("embedded DFM rules must parse"))
    }

    /// Read a rules file at run time.
    pub fn from_path(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
        Self::parse(&text, &path.display().to_string())
    }

    pub fn parse(text: &str, source: &str) -> Result<Self, String> {
        let root: Value = serde_json::from_str(text).map_err(|e| format!("{source}: invalid JSON: {e}"))?;
        let num = |v: &Value, k: &str, ctx: &str| -> Result<f64, String> { v.get(k).and_then(Value::as_f64).ok_or_else(|| format!("{source}: {ctx} is missing number '{k}'")) };
        let table = |k: &str| -> Result<&serde_json::Map<String, Value>, String> { root.get(k).and_then(Value::as_object).ok_or_else(|| format!("{source}: missing table '{k}'")) };

        let mut plastics = BTreeMap::new();
        for (name, v) in table("plastics")? {
            let ctx = format!("plastics.{name}");
            plastics.insert(
                name.clone(),
                PlasticRule {
                    name: name.clone(),
                    draft_deg: num(v, "draft-deg", &ctx)?,
                    rib_per_wall: num(v, "rib/wall", &ctx)?,
                    root_radius_per_wall: num(v, "root-radius/wall", &ctx)?,
                    boss_od_per_screw: num(v, "boss-od/screw", &ctx)?,
                    boss_id_per_screw: num(v, "boss-id/screw", &ctx)?,
                },
            );
        }

        let mut sheet_bends = Vec::new();
        for (name, v) in table("sheet-bends")? {
            let ctx = format!("sheet-bends.{name}");
            let angle_deg = match v.get("angle") {
                None => 90.0,
                Some(a) => a.as_f64().filter(|x| x.is_finite() && *x > 0.0).ok_or_else(|| format!("{source}: {ctx} has invalid number 'angle'"))?,
            };
            sheet_bends.push(SheetBendRow {
                name: name.clone(),
                material: v.get("material").and_then(Value::as_str).unwrap_or(name).to_string(),
                thickness_mm: num(v, "thickness", &ctx)?,
                angle_deg,
                k: num(v, "k", &ctx)?,
                inside_radius_mm: num(v, "inside-radius", &ctx)?,
                min_flange_mm: num(v, "min-flange", &ctx)?,
            });
        }

        let mut gauge_rules = Vec::new();
        for (family, gauges) in table("gauge-rules")? {
            let Some(gauges) = gauges.as_object() else { continue };
            for (gauge, v) in gauges {
                let ctx = format!("gauge-rules.{family}.{gauge}");
                gauge_rules.push(GaugeRow {
                    family: family.clone(),
                    gauge: gauge.clone(),
                    thickness_mm: num(v, "thickness", &ctx)?,
                    min_radius_mm: num(v, "min-radius-estimate", &ctx)?,
                    min_flange_mm: num(v, "min-flange", &ctx)?,
                });
            }
        }
        if plastics.is_empty() || sheet_bends.is_empty() || gauge_rules.is_empty() {
            return Err(format!("{source}: plastics, sheet-bends and gauge-rules must all be non-empty"));
        }
        let mut sendcutsend_5052 = vec![];
        if root.get("sendcutsend-5052").is_some() {
            for (name, v) in table("sendcutsend-5052")? {
                sendcutsend_5052.push(LaserRow {
                    relief_depth: v.get("relief-depth").map(|_| num(v, "relief-depth", name)).transpose()?,
                    stock: name.clone(),
                    thickness: num(v, "thickness", name)?,
                    hole: num(v, "min-hole", name)?,
                    advised: v.get("recommended-hole").map(|_| num(v, "recommended-hole", name)).transpose()?,
                    edge: num(v, "min-edge", name)?,
                    bridge: num(v, "min-bridge", name)?,
                });
            }
        }
        Ok(Self { plastics, sheet_bends, gauge_rules, sendcutsend_5052, source: source.to_string() })
    }

    /// Resin rule for a material name (`"abs"`, `"polycarbonate"`, `"PA6-FDM"`, ...). Returns the
    /// rule and whether the name was recognised (unknown names fall back to the ABS row).
    pub fn plastic(&self, material: Option<&str>) -> (&PlasticRule, bool) {
        if let Some(m) = material {
            let key = resin_key(m);
            if let Some(r) = self.plastics.get(&key) {
                return (r, true);
            }
        }
        let fallback = self.plastics.get("ABS").or_else(|| self.plastics.values().next()).expect("non-empty plastics table");
        (fallback, false)
    }

    /// Is this a sheet metal the bend tables hold?
    pub fn knows_sheet(&self, material: Option<&str>) -> bool {
        material.is_some_and(|m| sheet_family(m) != SheetFamily::Unknown)
    }

    /// Minimum inside bend radius, K-factor and vendor flange for `material` at thickness `t`
    /// and bend angle `angle_deg` (`None` = unknown angle).
    ///
    /// Use tooling data only for the listed grade and temper, thickness to the nearest
    /// micrometre (including rounded inch conversions), and angle within 1° of the measured bend.
    /// Otherwise the gauge table's radius-over-thickness ratio for the family is applied to `t`.
    /// Alloys the catalog does not cover (6061, 7075, titanium, copper, ...) get the catalog's
    /// own 1 t prototype assumption, named as such in `source`.
    pub fn bend_limits(&self, material: Option<&str>, t: f64, angle_deg: Option<f64>) -> BendLimits {
        let fam = material.map(sheet_family).filter(|f| *f != SheetFamily::Unknown);
        let designation = |s: &str| {
            s.split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|w| !w.is_empty() && !w.eq_ignore_ascii_case("aluminum") && !w.eq_ignore_ascii_case("aluminium") && !w.eq_ignore_ascii_case("sheet"))
                .collect::<String>()
                .to_ascii_lowercase()
        };
        let requested = designation(material.unwrap_or(""));
        if let Some(fam) = fam {
            let best = angle_deg.and_then(|ang| {
                self.sheet_bends
                    .iter()
                    .filter(|r| {
                        let listed = designation(&r.material);
                        (requested == listed || (listed == "316stainless" && requested == "stainless316"))
                            && (r.thickness_mm * 1000.0).round() == (t * 1000.0).round()
                            && (r.angle_deg - ang).abs() <= 1.0
                    })
                    .min_by(|a, b| {
                        (a.angle_deg - ang)
                            .abs()
                            .total_cmp(&(b.angle_deg - ang).abs())
                            .then_with(|| (a.thickness_mm - t).abs().total_cmp(&(b.thickness_mm - t).abs()))
                            .then_with(|| a.name.cmp(&b.name))
                    })
            });
            if let Some(r) = best {
                return BendLimits {
                    min_inside_radius_mm: r.inside_radius_mm,
                    k_factor: Some(r.k),
                    vendor_min_flange_mm: Some(r.min_flange_mm),
                    source: format!("sheet-bends.{}", r.name),
                };
            }
            let gauge_family = match fam {
                SheetFamily::Aluminum => "aluminum",
                SheetFamily::Stainless => "stainless",
                SheetFamily::Steel | SheetFamily::Unknown => "steel",
            };
            if let Some(g) = self.gauge_rules.iter().filter(|g| g.family == gauge_family).min_by(|a, b| (a.thickness_mm - t).abs().total_cmp(&(b.thickness_mm - t).abs())) {
                let ratio = g.min_radius_mm / g.thickness_mm;
                return BendLimits {
                    min_inside_radius_mm: ratio * t,
                    k_factor: None,
                    vendor_min_flange_mm: None,
                    source: format!("gauge-rules.{}.{} ({ratio:.2} t)", g.family, g.gauge),
                };
            }
        }
        BendLimits {
            min_inside_radius_mm: t,
            k_factor: None,
            vendor_min_flange_mm: None,
            source: format!("gauge-design-estimated (1 t prototype radius; no catalog table for '{}')", material.unwrap_or("unspecified material")),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SheetFamily {
    Aluminum,
    Stainless,
    Steel,
    Unknown,
}

/// What a plastic is filled with is not what it is.
fn is_filled(material: &str) -> bool {
    material.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| ["filled", "infused", "filament"].iter().any(|f| w.eq_ignore_ascii_case(f)))
}

/// Of the stock words Ink knows in the name, are all metals? An oxide's name says one too, so this is no proof that it is one.
pub(super) fn names_metal(material: &str) -> bool {
    !is_filled(material) && ink::materials::stock_class(material) == Some("metal")
}

/// By whole words: `alumina` is no aluminium, a steel-filled nylon no steel, and 3041 no 304.
fn sheet_family(material: &str) -> SheetFamily {
    let lower = material.to_ascii_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_ascii_alphanumeric()).collect();
    let said = |any: &[&str]| words.iter().any(|w| any.contains(w));
    if is_filled(material) || ink::materials::stocks(material).iter().any(|s| s.class != "metal") {
        return SheetFamily::Unknown;
    }
    // The catalog's aluminium rows mean bend-friendly 5052-H32: the metal alone, or that grade in any temper (H32, T6, O).
    let temper = |w: &str| w.strip_prefix(['h', 't', 'o', 'f']).is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()));
    let is_5052 = |w: &str| w.strip_prefix("aa").unwrap_or(w).strip_prefix("5052").is_some_and(|rest| rest.is_empty() || temper(rest));
    let other_grade = words.iter().any(|w| w.contains(|c: char| c.is_ascii_digit()) && !temper(w) && !is_5052(w));
    if said(&["stainless", "304", "304l", "316", "316l"]) {
        SheetFamily::Stainless
    } else if !other_grade && (said(&["aluminum", "aluminium", "alu"]) || words.iter().any(|w| is_5052(w))) {
        SheetFamily::Aluminum
    } else if said(&["steel", "mild", "crs", "galv", "galvanized", "galvanised"]) {
        SheetFamily::Steel
    } else {
        SheetFamily::Unknown
    }
}

/// Map a free-form resin name onto a `plastics` table key.
fn resin_key(material: &str) -> String {
    let m = material.trim().to_ascii_uppercase().replace(['_', ' '], "-");
    let (base, fdm) = match m.strip_suffix("-FDM") {
        Some(b) => (b.to_string(), true),
        None => (m.clone(), false),
    };
    let base = match base.as_str() {
        "POLYCARBONATE" => "PC",
        "NYLON" | "PA" | "PA-6" | "NYLON-6" => "PA6",
        "ACETAL" | "DELRIN" | "POLYACETAL" => "POM",
        other => other,
    };
    if fdm { format!("{base}-FDM") } else { base.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_tables_parse_and_resolve() {
        let r = DfmRules::published();
        assert_eq!(r.plastic(Some("abs")).0.name, "ABS");
        assert_eq!(r.plastic(Some("polycarbonate")).0.name, "PC");
        assert_eq!(r.plastic(Some("delrin")).0.name, "POM");
        assert!(!r.plastic(Some("unobtainium")).1);
        let row = r.bend_limits(Some("5052-H32"), 1.6002, Some(90.0));
        assert!(row.source.contains("5052-H32-0.063in"), "{row:?}");
        assert_eq!(r.bend_limits(Some("Aluminum 5052 H32"), 1.6, Some(90.0)).source, row.source);
        for (grade, t) in [("5052-H34", 1.6002), ("5052-O", 1.6002), ("5052-H32", 1.0), ("5052-H32", 1.601)] {
            let fallback = r.bend_limits(Some(grade), t, Some(90.0));
            assert!(fallback.k_factor.is_none() && fallback.vendor_min_flange_mm.is_none(), "{fallback:?}");
        }
        let off_angle = r.bend_limits(Some("5052-H32"), 1.6002, Some(45.0));
        assert!(!off_angle.source.contains("sheet-bends.") && off_angle.vendor_min_flange_mm.is_none(), "{off_angle:?}");
        let gauge = r.bend_limits(Some("aluminum-5052"), 2.0, Some(90.0));
        assert!((gauge.min_inside_radius_mm - 2.0).abs() < 1e-9, "{gauge:?}");
        for odd in ["6061-T6", "titanium", "copper"] {
            let l = r.bend_limits(Some(odd), 1.6002, Some(90.0));
            assert!(l.source.contains("1 t") && (l.min_inside_radius_mm - 1.6002).abs() < 1e-12, "{l:?}");
        }
    }
}
