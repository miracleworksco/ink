//! ISO 10303-242 (AP242) semantic PMI: datums, linear tolerances, GD&T geometric
//! tolerances, and cosmetic thread annotations — authored directly into AP242 STEP
//! Part 21 entities and parsed back cleanly on `ink step inspect` / `read_step`.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use solidcore_step::p21::{self, Exchange, Param};

/// Semantic PMI authored on a single Ink body / STEP product.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ProductPmi {
    /// Product material name, as specified in the model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
    /// General bilateral linear tolerance (`±tolerance_mm`), from `(attr tolerance ...)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tolerance_mm: Option<f64>,
    /// Datum features (`datum-A` frames or `(attr datums ...)`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub datums: Vec<DatumPmi>,
    /// Geometric tolerances (`(attr gdt ...)`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gdt: Vec<GdtPmi>,
    /// Cosmetic thread callouts (`(attr threads ...)` and `--threads nominal|tap-drill`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub threads: Vec<ThreadPmi>,
}

impl ProductPmi {
    pub fn is_empty(&self) -> bool {
        self.material.is_none() && self.tolerance_mm.is_none() && self.datums.is_empty() && self.gdt.is_empty() && self.threads.is_empty()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DatumPmi {
    /// Datum identifier (e.g. `"A"`, `"B"`).
    pub label: String,
    /// Source frame or feature description (e.g. `"datum-A"`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub feature: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TolerancePmi {
    pub name: String,
    pub lower_mm: f64,
    pub upper_mm: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct GdtPmi {
    /// Canonical characteristic name: `flatness`, `perpendicularity`, `parallelism`,
    /// `position`, `circularity`, `concentricity`, `cylindricity`, `straightness`,
    /// `circular-runout`, `total-runout`, `surface-profile`, `symmetry`.
    pub characteristic: String,
    pub tolerance_mm: f64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub feature: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub datums: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ThreadPmi {
    /// Feature or frame name (e.g. `"mount-0"` or `"thread-iso"`).
    pub feature: String,
    /// Thread designation (e.g. `"M6x1-6H"`, `"M8x1.25"`).
    pub designation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nominal_diameter_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pitch_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product: Option<String>,
}

/// All semantic PMI read back from a STEP file.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct StepPmiSummary {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub datums: Vec<DatumPmi>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tolerances: Vec<TolerancePmi>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub gdt: Vec<GdtPmi>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub threads: Vec<ThreadPmi>,
}

impl StepPmiSummary {
    pub fn is_empty(&self) -> bool {
        self.datums.is_empty() && self.tolerances.is_empty() && self.gdt.is_empty() && self.threads.is_empty()
    }
}

/// Map a canonical Ink GD&T characteristic name to its ISO 10303-242 entity type.
fn gdt_step_entity(characteristic: &str) -> Option<&'static str> {
    match characteristic.trim().to_ascii_lowercase().as_str() {
        "flatness" => Some("FLATNESS_TOLERANCE"),
        "perpendicularity" | "perp" => Some("PERPENDICULARITY_TOLERANCE"),
        "parallelism" | "parallel" => Some("PARALLELISM_TOLERANCE"),
        "position" | "true-position" => Some("POSITION_TOLERANCE"),
        "circularity" | "roundness" => Some("ROUNDNESS_TOLERANCE"),
        "concentricity" | "coaxiality" => Some("CONCENTRICITY_TOLERANCE"),
        "cylindricity" => Some("CYLINDRICITY_TOLERANCE"),
        "straightness" => Some("STRAIGHTNESS_TOLERANCE"),
        "runout" | "circular-runout" => Some("CIRCULAR_RUNOUT_TOLERANCE"),
        "total-runout" => Some("TOTAL_RUNOUT_TOLERANCE"),
        "profile" | "surface-profile" => Some("SURFACE_PROFILE_TOLERANCE"),
        "symmetry" => Some("SYMMETRY_TOLERANCE"),
        _ => None,
    }
}

/// Inverse of [`gdt_step_entity`].
fn step_entity_to_gdt(entity: &str) -> Option<&'static str> {
    match entity {
        "FLATNESS_TOLERANCE" => Some("flatness"),
        "PERPENDICULARITY_TOLERANCE" => Some("perpendicularity"),
        "PARALLELISM_TOLERANCE" => Some("parallelism"),
        "POSITION_TOLERANCE" => Some("position"),
        "ROUNDNESS_TOLERANCE" => Some("circularity"),
        "CONCENTRICITY_TOLERANCE" => Some("concentricity"),
        "CYLINDRICITY_TOLERANCE" => Some("cylindricity"),
        "STRAIGHTNESS_TOLERANCE" => Some("straightness"),
        "CIRCULAR_RUNOUT_TOLERANCE" => Some("circular-runout"),
        "TOTAL_RUNOUT_TOLERANCE" => Some("total-runout"),
        "SURFACE_PROFILE_TOLERANCE" => Some("surface-profile"),
        "SYMMETRY_TOLERANCE" => Some("symmetry"),
        _ => None,
    }
}

/// Parse one `(attr gdt ...)` string:
/// - `"CHARACTERISTIC:TOLERANCE[:DATUM...]"` (e.g. `"flatness:0.05"`, `"perpendicularity:0.02:A"`)
/// - `"FEATURE:CHARACTERISTIC:TOLERANCE[:DATUM...]"` (e.g. `"bore:position:0.1:A:B"`)
pub fn parse_gdt_spec(spec: &str) -> Option<GdtPmi> {
    let parts: Vec<&str> = spec.split(':').map(str::trim).collect();
    if parts.len() < 2 {
        return None;
    }
    let (feature, char_raw, tol_raw, datum_slice) = if gdt_step_entity(parts[0]).is_some() {
        ("", parts[0], parts[1], &parts[2..])
    } else if parts.len() >= 3 && gdt_step_entity(parts[1]).is_some() {
        (parts[0], parts[1], parts[2], &parts[3..])
    } else {
        return None;
    };
    let tol: f64 = tol_raw.trim_start_matches(['±', 'Ø', 'ø']).parse().ok()?;
    if !tol.is_finite() || tol <= 0.0 {
        return None;
    }
    let entity = gdt_step_entity(char_raw)?;
    let characteristic = step_entity_to_gdt(entity)?.to_string();
    let datums = datum_slice.iter().filter(|d| !d.is_empty()).map(|d| d.to_ascii_uppercase()).collect();
    Some(GdtPmi { characteristic, tolerance_mm: tol, feature: feature.to_string(), datums, product: None })
}

/// Escape a STEP Part 21 string literal (single quotes doubled; non-ASCII via `\X2\...\X0\`).
fn step_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        match ch {
            '\'' => out.push_str("''"),
            '\\' => out.push_str("\\\\"),
            c if c.is_ascii() && !c.is_ascii_control() => out.push(c),
            '×' => out.push('x'),
            c => {
                let code = c as u32;
                if code <= 0xFFFF {
                    out.push_str(&format!("\\X2\\{code:04X}\\X0\\"));
                }
            }
        }
    }
    out.push('\'');
    out
}

fn step_real(v: f64) -> String {
    // Part 21 REAL requires a decimal point. Preserve every significant digit.
    let s = v.to_string();
    if s.contains('.') { s } else { format!("{s}.0") }
}

/// Append ISO 10303-242 semantic PMI entities to an already-serialized AP242 STEP file.
///
/// Matches each product's `PRODUCT_DEFINITION_SHAPE` by product order and appends
/// `DATUM_FEATURE`/`DATUM`/`SHAPE_ASPECT_RELATIONSHIP`, `PLUS_MINUS_TOLERANCE`,
/// geometric tolerance entities (with `DATUM_REFERENCE` when datums are referenced), and
/// cosmetic thread `PROPERTY_DEFINITION_REPRESENTATION` records right before `ENDSEC;`.
pub fn append_ap242_pmi(step_text: &str, products: &[&ProductPmi]) -> Result<String, String> {
    if products.iter().all(|pmi| pmi.is_empty()) {
        return Ok(step_text.to_string());
    }

    let ex = p21::parse(step_text).map_err(|e| format!("AP242 PMI parse failed on generated STEP: {e}"))?;

    let mut next_id = ex.entities.keys().copied().max().unwrap_or(0) + 1;
    let mut alloc = || {
        let id = next_id;
        next_id += 1;
        id
    };

    // Locate the shared LENGTH_UNIT and GEOMETRIC_REPRESENTATION_CONTEXT(3).
    let length_unit = ex
        .entities
        .iter()
        .find_map(|(&id, e)| e.records.iter().any(|r| r.name == "LENGTH_UNIT").then_some(id))
        .ok_or_else(|| "AP242 PMI: STEP file has no LENGTH_UNIT".to_string())?;
    let rep_context = ex
        .entities
        .iter()
        .find_map(|(&id, e)| e.records.iter().any(|r| r.name == "GEOMETRIC_REPRESENTATION_CONTEXT").then_some(id))
        .ok_or_else(|| "AP242 PMI: STEP file has no GEOMETRIC_REPRESENTATION_CONTEXT".to_string())?;

    // IDs increase in writer order. Skip the extra shapes for assembly occurrences.
    let shapes: Vec<_> = ex.entities.iter().filter_map(|(&id, e)| (e.name() == "PRODUCT_DEFINITION_SHAPE" && product_name_for_pds(&ex, id).is_some()).then_some(id)).collect();
    if shapes.len() != products.len() {
        return Err("AP242 PMI: product count differs from generated product shapes".into());
    }
    let mut lines: Vec<String> = Vec::new();
    for (pds_id, pmi) in shapes.into_iter().zip(products) {
        // MATERIAL_DESIGNATION applies to the product definition, not an
        // occurrence or a particular shell of a multi-solid part.
        if let Some(name) = pmi.material.as_deref().filter(|s| !s.is_empty()) {
            let product = ex.get(pds_id).and_then(|p| p.params().get(2)).and_then(Param::as_ref_id).ok_or("AP242 material: missing product definition")?;
            lines.push(format!("#{}=MATERIAL_DESIGNATION({},(#{product}));", alloc(), step_str(name)));
        }
        // 1. General linear tolerance (`PLUS_MINUS_TOLERANCE`).
        if let Some(tol) = pmi.tolerance_mm.filter(|t| t.is_finite() && *t > 0.0) {
            let sa = alloc();
            let ds = alloc();
            let lo = alloc();
            let hi = alloc();
            let tv = alloc();
            let pmt = alloc();
            lines.push(format!("#{sa}=SHAPE_ASPECT('general_tolerance','Ink general linear tolerance',#{pds_id},.F.);"));
            lines.push(format!("#{ds}=DIMENSIONAL_SIZE(#{sa},'general_tolerance');"));
            lines.push(format!("#{lo}=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE({}),#{length_unit});", step_real(-tol)));
            lines.push(format!("#{hi}=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE({}),#{length_unit});", step_real(tol)));
            lines.push(format!("#{tv}=TOLERANCE_VALUE(#{lo},#{hi});"));
            lines.push(format!("#{pmt}=PLUS_MINUS_TOLERANCE(#{tv},#{ds});"));
        }

        // 2. Datums (`DATUM_FEATURE`, `DATUM`, `SHAPE_ASPECT_RELATIONSHIP`).
        // Also ensure any datum referenced by GD&T exists as a `DATUM`.
        let mut datum_ids: BTreeMap<String, u64> = BTreeMap::new();
        let mut emit_datum = |raw_label: &str, raw_feat: &str| {
            let label = raw_label.trim().to_ascii_uppercase();
            if label.is_empty() || datum_ids.contains_key(&label) {
                return;
            }
            let df = alloc();
            let dm = alloc();
            let rel = alloc();
            let feat = if raw_feat.is_empty() { format!("datum-{label}") } else { raw_feat.to_string() };
            lines.push(format!("#{df}=DATUM_FEATURE({},{},#{pds_id},.T.);", step_str(&label), step_str(&feat)));
            lines.push(format!("#{dm}=DATUM({},{},#{pds_id},.F.,{});", step_str(&label), step_str(&feat), step_str(&label)));
            lines.push(format!("#{rel}=SHAPE_ASPECT_RELATIONSHIP('datum feature','',#{df},#{dm});"));
            datum_ids.insert(label, dm);
        };
        for d in &pmi.datums {
            emit_datum(&d.label, &d.feature);
        }
        for g in &pmi.gdt {
            for dref in &g.datums {
                emit_datum(dref, "");
            }
        }

        // 3. Geometric tolerances (`FLATNESS_TOLERANCE`, `PERPENDICULARITY_TOLERANCE`, etc.).
        for g in &pmi.gdt {
            let Some(step_ent) = gdt_step_entity(&g.characteristic) else {
                continue;
            };
            if !g.tolerance_mm.is_finite() || g.tolerance_mm <= 0.0 {
                continue;
            }
            let feat_name = if g.feature.is_empty() { g.characteristic.clone() } else { g.feature.clone() };
            let sa = alloc();
            let mag = alloc();
            lines.push(format!("#{sa}=SHAPE_ASPECT({},{},#{pds_id},.T.);", step_str(&feat_name), step_str(&g.characteristic)));
            lines.push(format!("#{mag}=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE({}),#{length_unit});", step_real(g.tolerance_mm)));

            let mut drefs = Vec::new();
            for (prec, dlabel) in g.datums.iter().enumerate() {
                let key = dlabel.trim().to_ascii_uppercase();
                if let Some(&did) = datum_ids.get(&key) {
                    let dr = alloc();
                    lines.push(format!("#{dr}=DATUM_REFERENCE({},#{did});", prec + 1));
                    drefs.push(format!("#{dr}"));
                }
            }
            let gt = alloc();
            if drefs.is_empty() {
                lines.push(format!("#{gt}={step_ent}({},{},#{mag},#{sa});", step_str(&feat_name), step_str(&g.characteristic)));
            } else {
                // ISO 10303-21 complex entity records must be ordered alphabetically.
                let mut recs = vec![
                    ("GEOMETRIC_TOLERANCE", format!("GEOMETRIC_TOLERANCE({},{},#{mag},#{sa})", step_str(&feat_name), step_str(&g.characteristic))),
                    ("GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE", format!("GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE(({}))", drefs.join(","))),
                    (step_ent, format!("{step_ent}()")),
                ];
                recs.sort_by_key(|(k, _)| *k);
                let body: Vec<String> = recs.into_iter().map(|(_, s)| s).collect();
                lines.push(format!("#{gt}=({});", body.join(" ")));
            }
        }

        // 4. Cosmetic threads (`SHAPE_ASPECT` + `PROPERTY_DEFINITION` + `REPRESENTATION`).
        for t in &pmi.threads {
            let feat = if t.feature.is_empty() { "thread".to_string() } else { t.feature.clone() };
            let sa = alloc();
            let pd = alloc();
            let dri = alloc();
            lines.push(format!("#{sa}=SHAPE_ASPECT({},'cosmetic_thread',#{pds_id},.T.);", step_str(&feat)));
            lines.push(format!("#{pd}=PROPERTY_DEFINITION('cosmetic_thread',{},#{sa});", step_str(&t.designation)));
            lines.push(format!("#{dri}=DESCRIPTIVE_REPRESENTATION_ITEM('thread_designation',{});", step_str(&t.designation)));
            let mut items = vec![format!("#{dri}")];
            if let Some(d) = t.nominal_diameter_mm.filter(|v| v.is_finite() && *v > 0.0) {
                let md = alloc();
                lines.push(format!("#{md}=MEASURE_REPRESENTATION_ITEM('nominal_diameter',LENGTH_MEASURE({}),#{length_unit});", step_real(d)));
                items.push(format!("#{md}"));
            }
            if let Some(p) = t.pitch_mm.filter(|v| v.is_finite() && *v > 0.0) {
                let mp = alloc();
                lines.push(format!("#{mp}=MEASURE_REPRESENTATION_ITEM('pitch',LENGTH_MEASURE({}),#{length_unit});", step_real(p)));
                items.push(format!("#{mp}"));
            }
            let rep = alloc();
            let pdr = alloc();
            lines.push(format!("#{rep}=REPRESENTATION('cosmetic_thread',({}),#{rep_context});", items.join(",")));
            lines.push(format!("#{pdr}=PROPERTY_DEFINITION_REPRESENTATION(#{pd},#{rep});"));
        }
    }

    if lines.is_empty() {
        return Ok(step_text.to_string());
    }

    // Splice before the closing `ENDSEC;` of the DATA section.
    let data_pos = step_text.find("DATA;").ok_or_else(|| "AP242 PMI: missing DATA; section".to_string())?;
    let end_rel = step_text[data_pos..].rfind("ENDSEC;").ok_or_else(|| "AP242 PMI: missing DATA ENDSEC;".to_string())?;
    let insert_at = data_pos + end_rel;

    let mut out = String::with_capacity(step_text.len() + lines.len() * 80);
    out.push_str(&step_text[..insert_at]);
    for line in &lines {
        out.push_str(line);
        out.push('\n');
    }
    out.push_str(&step_text[insert_at..]);
    Ok(out)
}

/// Resolve a `PRODUCT_DEFINITION_SHAPE` entity id to its `PRODUCT` name.
fn product_name_for_pds(ex: &Exchange, pds_id: u64) -> Option<String> {
    let pds = ex.get(pds_id)?;
    let pd_id = pds.params().get(2)?.as_ref_id()?;
    let pd = ex.get(pd_id)?;
    let pdf_id = pd.params().get(2)?.as_ref_id()?;
    let pdf = ex.get(pdf_id)?;
    let prod_id = pdf.params().get(2)?.as_ref_id()?;
    let prod = ex.get(prod_id)?;
    if prod.name() != "PRODUCT" {
        return None;
    }
    prod.params().get(1).or_else(|| prod.params().first()).and_then(Param::as_str).map(str::to_string)
}

fn shape_aspect_info(ex: &Exchange, sa_id: u64) -> (String, Option<String>) {
    let Some(sa) = ex.get(sa_id) else {
        return (String::new(), None);
    };
    let params = sa.params();
    let name = params.first().and_then(Param::as_str).unwrap_or("").to_string();
    let prod = params.get(2).and_then(Param::as_ref_id).and_then(|pds| product_name_for_pds(ex, pds));
    (name, prod)
}

fn measure_with_unit_val(ex: &Exchange, id: u64) -> Option<f64> {
    let e = ex.get(id)?;
    if let Some(rec) = e.records.iter().find(|r| r.name == "MEASURE_WITH_UNIT" || r.name.ends_with("MEASURE_WITH_UNIT")) {
        return rec.params.first().and_then(Param::as_f64);
    }
    e.params().first().and_then(Param::as_f64)
}

/// Parse ISO 10303-242 semantic PMI entities from a Part 21 exchange.
pub fn parse_step_pmi(ex: &Exchange) -> StepPmiSummary {
    let mut summary = StepPmiSummary::default();
    let mut datum_label_by_id: HashMap<u64, String> = HashMap::new();

    // Pass 1: Datums.
    for (&id, e) in &ex.entities {
        if let Some(rec) = e.records.iter().find(|r| r.name == "DATUM") {
            let label = rec.params.get(4).or_else(|| rec.params.first()).and_then(Param::as_str).unwrap_or("").trim().to_string();
            let feature = rec.params.get(1).and_then(Param::as_str).unwrap_or("").to_string();
            let product = rec.params.get(2).and_then(Param::as_ref_id).and_then(|pds| product_name_for_pds(ex, pds));
            if !label.is_empty() {
                datum_label_by_id.insert(id, label.clone());
                summary.datums.push(DatumPmi { label, feature, product });
            }
        }
    }

    // Pass 2: Plus-minus tolerances, geometric tolerances, and cosmetic threads.
    for e in ex.entities.values() {
        // Plus-minus tolerance.
        if e.name() == "PLUS_MINUS_TOLERANCE" {
            let p = e.params();
            if let (Some(tv_id), Some(dim_id)) = (p.first().and_then(Param::as_ref_id), p.get(1).and_then(Param::as_ref_id)) {
                if let Some(tv) = ex.get(tv_id) {
                    let tp = tv.params();
                    let lo = tp.first().and_then(Param::as_ref_id).and_then(|i| measure_with_unit_val(ex, i));
                    let hi = tp.get(1).and_then(Param::as_ref_id).and_then(|i| measure_with_unit_val(ex, i));
                    if let (Some(lo), Some(hi)) = (lo, hi) {
                        let (name, product) = ex
                            .get(dim_id)
                            .map(|dim| {
                                let dp = dim.params();
                                let sa_id = dp.first().and_then(Param::as_ref_id);
                                let (sa_name, prod) = sa_id.map(|i| shape_aspect_info(ex, i)).unwrap_or_default();
                                let dname = dp.get(1).and_then(Param::as_str).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or(sa_name);
                                (dname, prod)
                            })
                            .unwrap_or_default();
                        summary.tolerances.push(TolerancePmi { name, lower_mm: lo, upper_mm: hi, product });
                    }
                }
            }
            continue;
        }

        // Geometric tolerance (standalone subtype or complex entity).
        if let Some(char_name) = e.records.iter().find_map(|r| step_entity_to_gdt(&r.name)) {
            let gt_params = e.records.iter().find(|r| r.name == "GEOMETRIC_TOLERANCE").map(|r| r.params.as_slice()).unwrap_or_else(|| e.params());
            let mag = gt_params.get(2).and_then(Param::as_ref_id).and_then(|i| measure_with_unit_val(ex, i));
            let sa_id = gt_params.get(3).and_then(Param::as_ref_id);
            let (sa_name, product) = sa_id.map(|i| shape_aspect_info(ex, i)).unwrap_or_default();
            let feature = gt_params.first().and_then(Param::as_str).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or(sa_name);

            let mut datums = Vec::new();
            if let Some(wdr) = e.records.iter().find(|r| r.name == "GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE") {
                if let Some(list) = wdr.params.first().and_then(Param::as_list) {
                    for item in list {
                        if let Some(dr_id) = item.as_ref_id() {
                            if let Some(dr) = ex.get(dr_id) {
                                if let Some(did) = dr.params().get(1).and_then(Param::as_ref_id) {
                                    if let Some(lbl) = datum_label_by_id.get(&did) {
                                        datums.push(lbl.clone());
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if let Some(tol) = mag {
                summary.gdt.push(GdtPmi { characteristic: char_name.to_string(), tolerance_mm: tol, feature, datums, product });
            }
            continue;
        }

        // Cosmetic thread property representation.
        if e.name() == "PROPERTY_DEFINITION_REPRESENTATION" {
            let p = e.params();
            let Some(pd_id) = p.first().and_then(Param::as_ref_id) else {
                continue;
            };
            let Some(rep_id) = p.get(1).and_then(Param::as_ref_id) else {
                continue;
            };
            let Some(pd) = ex.get(pd_id) else { continue };
            if pd.params().first().and_then(Param::as_str) != Some("cosmetic_thread") {
                continue;
            }
            let (feature, product) = pd.params().get(2).and_then(Param::as_ref_id).map(|sa| shape_aspect_info(ex, sa)).unwrap_or_default();
            let mut designation = pd.params().get(1).and_then(Param::as_str).unwrap_or("").to_string();
            let mut nominal_diameter_mm = None;
            let mut pitch_mm = None;
            if let Some(rep) = ex.get(rep_id) {
                if let Some(items) = rep.params().get(1).and_then(Param::as_list) {
                    for it in items {
                        let Some(it_id) = it.as_ref_id() else { continue };
                        let Some(ent) = ex.get(it_id) else { continue };
                        match ent.name() {
                            "DESCRIPTIVE_REPRESENTATION_ITEM" if ent.params().first().and_then(Param::as_str) == Some("thread_designation") => {
                                if let Some(s) = ent.params().get(1).and_then(Param::as_str) {
                                    designation = s.to_string();
                                }
                            }
                            "MEASURE_REPRESENTATION_ITEM" => {
                                let k = ent.params().first().and_then(Param::as_str);
                                let v = ent.params().get(1).and_then(Param::as_f64);
                                match k {
                                    Some("nominal_diameter") => nominal_diameter_mm = v,
                                    Some("pitch") => pitch_mm = v,
                                    _ => {}
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            if !designation.is_empty() {
                summary.threads.push(ThreadPmi { feature, designation, nominal_diameter_mm, pitch_mm, product });
            }
        }
    }

    summary
}

#[test]
fn annotations_follow_the_second_of_two_identically_named_products() {
    let input = "ISO-10303-21;HEADER;ENDSEC;DATA;
#1=LENGTH_UNIT();#2=GEOMETRIC_REPRESENTATION_CONTEXT(3);
#3=PRODUCT('a','pad','',());#4=PRODUCT_DEFINITION_FORMATION('','',#3);
#5=PRODUCT_DEFINITION('','',#4,$);#6=PRODUCT_DEFINITION_SHAPE('','',#5);
#7=PRODUCT('b','pad','',());#8=PRODUCT_DEFINITION_FORMATION('','',#7);
#9=PRODUCT_DEFINITION('','',#8,$);#10=PRODUCT_DEFINITION_SHAPE('','',#9);
ENDSEC;END-ISO-10303-21;";
    let second = ProductPmi { tolerance_mm: Some(0.01), ..Default::default() };
    let out = append_ap242_pmi(input, &[&ProductPmi::default(), &second]).unwrap();
    let ex = p21::parse(&out).unwrap();
    assert!(ex.duplicates.is_empty());
    let sa = ex.entities.values().find(|e| e.name() == "SHAPE_ASPECT").unwrap();
    assert_eq!(sa.params()[2].as_ref_id(), Some(10));
}
