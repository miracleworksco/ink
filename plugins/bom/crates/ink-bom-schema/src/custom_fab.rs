//! Transparent, deterministic offline fabrication cost & mass estimation for custom parts.
//!
//! Strictly separated from verified COTS catalog prices and live vendor quotes: every estimate
//! carries `estimated: true` and an explicit formula basis, and is NEVER mixed into
//! `known_cots_order_cost_usd`, `live_priced_usd`, or `observed_catalog_usd`.

use serde::{Deserialize, Serialize};

use crate::print_time::PrinterClass;
use crate::{BomReport, FabProcess, MachinedPart, PcbFabItem, PrintPart, round_money};

/// Default offline disclaimer attached to every [`CustomFabEstimate`].
pub const CUSTOM_FAB_DISCLAIMER: &str =
    "Offline planning estimate only (estimated: true); strictly separate from verified COTS prices and live OSH Cut / Slant 3D / CNC vendor quotes.";

/// Filament waste, support, skirt/brim, and purge multiplier for FDM 3D printing.
pub const FDM_WASTE_FACTOR: f64 = 1.15;
/// Sheet-metal nesting scrap multiplier applied to the part blank mass.
pub const SHEET_NEST_SCRAP_FACTOR: f64 = 1.25;
/// CNC machine hourly shop rate (USD/hr) used for offline cycle-time planning.
pub const CNC_SHOP_RATE_USD_HR: f64 = 75.0;

/// Offline fabrication planning estimate for one custom part (`print_3d`, `cnc_laser`, or `pcb_fab`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CustomFabPartEstimate {
    /// Always `true`: marks this line as an offline planning estimate, never a firm vendor quote.
    pub estimated: bool,
    pub id: String,
    pub name: String,
    /// `"print_3d"` | `"sheet_metal"` | `"laser_cut"` | `"cnc_mill"` | `"cnc_turn"` | `"pcb_fab"`
    pub process_kind: String,
    /// Human-readable process label (marks assumed processes explicitly).
    pub process_label: String,
    pub material: String,
    /// Quantity required per single assembly build (`N = 1`).
    pub qty_per_unit: usize,
    /// Total quantity for the current batch (`qty_per_unit * batch_units`).
    pub quantity: usize,
    /// Finished local bounding envelope `[x, y, z]` in mm.
    pub envelope_mm: [f64; 3],
    /// Finished (or filament) mass per single part in grams, when measured or stated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit_mass_g: Option<f64>,
    /// Total finished (or filament) mass for `quantity` parts in grams, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_mass_g: Option<f64>,
    /// Raw stock / billet / blank / filament-with-waste input mass per part in grams, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_stock_mass_g: Option<f64>,
    /// Number of bends for formed sheet-metal parts, when measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bend_count: Option<usize>,
    /// Transparent cost breakdown across total `quantity` (USD): raw stock/filament, setup, and machine/process.
    pub material_cost_usd: f64,
    pub setup_cost_usd: f64,
    pub process_cost_usd: f64,
    /// Estimated per-part unit cost at `N = 1` build quantity (`qty_per_unit`).
    pub unit_cost_at_1_usd: f64,
    /// Estimated per-part unit cost at the current `batch_units` quantity (`quantity`).
    pub unit_cost_at_batch_usd: f64,
    /// Total estimated cost for `quantity` parts (USD; equals `material + setup + process`).
    pub total_cost_usd: f64,
    /// Estimated manufacturing lead time in business days for offline critical-path planning.
    pub est_lead_time_days: u32,
    /// Exact deterministic formula inputs & rates used for this part.
    pub basis: String,
}

/// Top-level offline custom fabrication cost & mass rollup (strictly separated from verified COTS).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CustomFabEstimate {
    /// Always `true`: marks this entire rollup as a deterministic offline planning estimate.
    pub estimated: bool,
    /// Currency of all offline planning figures (`"USD"`).
    pub currency: String,
    /// Number of complete assembly builds (`--units N`, `>= 1`).
    pub batch_units: usize,
    /// Verified/known USD COTS order cost kept untouched alongside the estimate for reference.
    pub cots_total_usd: f64,
    /// Total offline estimated custom fabrication cost across all custom parts at `batch_units`.
    pub estimated_custom_fab_usd: f64,
    /// Naive linear projection (`batch_units * single_assembly_custom_fab_usd`).
    pub linear_custom_fab_usd: f64,
    /// Setup-amortization & MOQ savings across `batch_units` (`linear - estimated`).
    pub batch_amortization_savings_usd: f64,
    /// Amortized custom fabrication estimate per single assembly build (`estimated / batch_units`).
    pub per_assembly_custom_fab_usd: f64,
    /// Combined offline planning total (`cots_total_usd + estimated_custom_fab_usd`).
    pub estimated_total_build_usd: f64,
    /// Subtotals by fabrication family (USD).
    pub print_3d_usd: f64,
    pub sheet_metal_usd: f64,
    pub cnc_machined_usd: f64,
    pub pcb_fab_usd: f64,
    /// Total finished/filament mass across all mechanical & printed custom parts (grams),
    /// or `None` if any mechanical/printed custom part lacks a measured mass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_custom_mass_g: Option<f64>,
    /// Total raw stock / billet / filament-with-waste mass across mechanical & printed custom parts (grams),
    /// or `None` if any mechanical/printed custom part lacks a stock mass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_raw_stock_mass_g: Option<f64>,
    /// Number of custom part line items included in this rollup.
    pub estimated_part_count: usize,
    /// Number of custom part line items that could not be estimated.
    pub unestimated_part_count: usize,
    /// Longest estimated custom-fab lead time (business days) driving the fabrication critical path.
    pub critical_path_lead_time_days: u32,
    /// Explicit note separating this offline planning estimate from live vendor quotes.
    pub disclaimer: String,
    /// Per-part deterministic breakdown (process, material, mass, N=1 vs N=units unit cost).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<CustomFabPartEstimate>,
}

/// Compute a deterministic offline [`CustomFabEstimate`] for a [`BomReport`].
///
/// Returns `None` when the report has no custom fabricated parts (`print_3d`, `cnc_laser`, `pcb_fab`).
/// `cots_total_usd` is recorded untouched for side-by-side `estimated_total_build_usd` planning only.
pub fn estimate_custom_fab_for_bom(report: &BomReport) -> Option<CustomFabEstimate> {
    estimate_custom_fab_parts(&report.print_3d, &report.cnc_laser, &report.pcb_fab, report.effective_batch_units(), report.summary.known_cots_order_cost_usd)
}

/// Compute a deterministic offline [`CustomFabEstimate`] directly from slices of custom parts.
///
/// Returns `None` when all three slices are empty.
pub fn estimate_custom_fab_parts(print_3d: &[PrintPart], cnc_laser: &[MachinedPart], pcb_fab: &[PcbFabItem], batch_units: usize, cots_total_usd: f64) -> Option<CustomFabEstimate> {
    if print_3d.is_empty() && cnc_laser.is_empty() && pcb_fab.is_empty() {
        return None;
    }
    let units = batch_units.max(1);
    let cots_total_usd = round_money(cots_total_usd.max(0.0));

    let mut parts = Vec::with_capacity(print_3d.len() + cnc_laser.len() + pcb_fab.len());
    let mut print_3d_usd = 0.0;
    let mut sheet_metal_usd = 0.0;
    let mut cnc_machined_usd = 0.0;
    let mut pcb_fab_usd = 0.0;
    let mut single_assembly_fab_usd = 0.0;

    let mut custom_mass_sum = 0.0;
    let mut custom_mass_complete = true;
    let mut raw_mass_sum = 0.0;
    let mut raw_mass_complete = true;
    let mut has_mass_parts = false;
    let mut critical_days = 0u32;

    for p in print_3d {
        let (est, single_total) = estimate_print_part(p, units);
        print_3d_usd += est.total_cost_usd;
        single_assembly_fab_usd += single_total;
        critical_days = critical_days.max(est.est_lead_time_days);
        has_mass_parts = true;
        match est.total_mass_g {
            Some(m) => custom_mass_sum += m,
            None => custom_mass_complete = false,
        }
        match est.raw_stock_mass_g {
            Some(m) => raw_mass_sum += m * est.quantity as f64,
            None => raw_mass_complete = false,
        }
        parts.push(est);
    }

    for m in cnc_laser {
        let (est, single_total) = estimate_machined_part(m, units);
        match m.process {
            FabProcess::SheetMetal | FabProcess::LaserCut => sheet_metal_usd += est.total_cost_usd,
            FabProcess::CncMill | FabProcess::CncTurn => cnc_machined_usd += est.total_cost_usd,
        }
        single_assembly_fab_usd += single_total;
        critical_days = critical_days.max(est.est_lead_time_days);
        has_mass_parts = true;
        match est.total_mass_g {
            Some(g) => custom_mass_sum += g,
            None => custom_mass_complete = false,
        }
        match est.raw_stock_mass_g {
            Some(g) => raw_mass_sum += g * est.quantity as f64,
            None => raw_mass_complete = false,
        }
        parts.push(est);
    }

    for b in pcb_fab {
        let (est, single_total) = estimate_pcb_part(b, units);
        pcb_fab_usd += est.total_cost_usd;
        single_assembly_fab_usd += single_total;
        critical_days = critical_days.max(est.est_lead_time_days);
        parts.push(est);
    }

    print_3d_usd = round_money(print_3d_usd);
    sheet_metal_usd = round_money(sheet_metal_usd);
    cnc_machined_usd = round_money(cnc_machined_usd);
    pcb_fab_usd = round_money(pcb_fab_usd);

    let estimated_custom_fab_usd = round_money(print_3d_usd + sheet_metal_usd + cnc_machined_usd + pcb_fab_usd);
    let linear_custom_fab_usd = round_money(round_money(single_assembly_fab_usd) * units as f64);
    let batch_amortization_savings_usd = round_money((linear_custom_fab_usd - estimated_custom_fab_usd).max(0.0));
    let per_assembly_custom_fab_usd = round_money(estimated_custom_fab_usd / units as f64);
    let estimated_total_build_usd = round_money(cots_total_usd + estimated_custom_fab_usd);

    Some(CustomFabEstimate {
        estimated: true,
        currency: "USD".to_owned(),
        batch_units: units,
        cots_total_usd,
        estimated_custom_fab_usd,
        linear_custom_fab_usd,
        batch_amortization_savings_usd,
        per_assembly_custom_fab_usd,
        estimated_total_build_usd,
        print_3d_usd,
        sheet_metal_usd,
        cnc_machined_usd,
        pcb_fab_usd,
        total_custom_mass_g: (has_mass_parts && custom_mass_complete).then(|| round1(custom_mass_sum)),
        total_raw_stock_mass_g: (has_mass_parts && raw_mass_complete).then(|| round1(raw_mass_sum)),
        estimated_part_count: parts.len(),
        unestimated_part_count: 0,
        critical_path_lead_time_days: critical_days,
        disclaimer: CUSTOM_FAB_DISCLAIMER.to_owned(),
        parts,
    })
}

fn qty_per_unit(quantity: usize, batch_units: usize) -> usize {
    let q = quantity.max(1);
    let u = batch_units.max(1);
    if u == 1 { q } else { (q / u).max(1) }
}

fn round1(x: f64) -> f64 {
    let r = (x * 10.0).round() / 10.0;
    if r == 0.0 { 0.0 } else { r }
}

fn positive_dims(e: [f64; 3]) -> [f64; 3] {
    let mut d = e.map(|v| if v.is_finite() && v > 0.0 { v } else { 0.0 });
    d.sort_by(f64::total_cmp);
    d
}

/// Whether a lowercase material names carbon fiber: `cfrp`, or the whole word `carbon` without
/// `steel` (so neither "1018 carbon steel" nor "polycarbonate" reads as carbon fiber).
fn names_carbon_fiber(lower: &str) -> bool {
    let has = |word: &str| lower.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == word);
    has("cfrp") || has("carbonfiber") || (has("carbon") && !has("steel"))
}

/// Filament $/kg, density g/cm³, and hourly printer rate $/hr for 3D-printed polymers.
fn fdm_material_rates(material: &str) -> (&'static str, f64, f64, f64) {
    let lower = material.to_ascii_lowercase();
    let has = |keys: &[&str]| keys.iter().any(|k| lower.contains(k));
    if has(&["pa-cf", "pa12-cf", "pa6-cf", "cf-nylon", "cf-petg"]) || names_carbon_fiber(&lower) {
        ("PA-CF / CF-Polymer", 75.0, 1.25, 4.00)
    } else if has(&["resin", "sla"]) {
        ("SLA Resin", 65.0, 1.15, 5.00)
    } else if has(&["nylon", "pa12", "pa66", "pa6", "pc-abs", "polycarbonate"]) {
        ("Nylon / Engineering", 55.0, 1.14, 4.00)
    } else if has(&["tpu", "tpe"]) {
        ("TPU / Flexible", 40.0, 1.21, 3.50)
    } else if has(&["asa", "abs", "hips"]) {
        ("ABS / ASA", 30.0, 1.07, 3.50)
    } else if has(&["petg"]) {
        ("PETG", 26.0, 1.27, 2.50)
    } else if has(&["pla"]) {
        ("PLA", 22.0, 1.24, 2.50)
    } else {
        ("FDM Polymer", 28.0, 1.24, 2.50)
    }
}

fn estimate_print_part(part: &PrintPart, batch_units: usize) -> (CustomFabPartEstimate, f64) {
    let q_total = part.quantity.max(1);
    let q_single = qty_per_unit(q_total, batch_units);
    let (mat_class, rate_kg, fallback_rho, machine_hr) = fdm_material_rates(&part.material);
    let tech = part.technology.as_deref().unwrap_or("fdm");
    let process_label = match tech {
        "sla" => "3D Print (SLA)".to_owned(),
        "sls" => "3D Print (SLS)".to_owned(),
        "mjf" => "3D Print (MJF)".to_owned(),
        _ => "3D Print (FDM)".to_owned(),
    };
    let lead_days = if tech == "fdm" { 2 } else { 4 };

    let dims = positive_dims(part.envelope_mm);
    let env_cm3 = (dims[0] * dims[1] * dims[2]) / 1000.0;

    // Prefer exact kernel-measured filament mass & print time; fall back transparently when --skip-volume ran.
    let (mass_for_cost_g, measured_mass_g, used_fallback) = if let Some(g) = part.est_filament_mass_g.filter(|g| g.is_finite() && *g > 0.0) {
        (g, Some(round1(g)), false)
    } else if let Some(vol) = part.solid_volume_cm3.filter(|v| v.is_finite() && *v > 0.0) {
        let g = vol * 0.38 * fallback_rho;
        (g, Some(round1(g)), false)
    } else {
        let g = (env_cm3 * 0.18 * fallback_rho).max(2.0);
        (g, None, true)
    };

    let stated_min = part.est_print_time_min.filter(|m| m.is_finite() && *m > 0.0);
    let modeled_min = || {
        let layers = (dims[0].max(1.0) / 0.2).ceil();
        // The split is unknown: all of it is charged as shell.
        PrinterClass::PRUSA_MINI.minutes(mass_for_cost_g / fallback_rho * 1000.0, 0.0, layers, &part.material)
    };
    // A size past what a number holds has no time, so its cost is not a number either, never $0.
    let time_min = stated_min.or_else(modeled_min).unwrap_or(f64::NAN);

    let raw_unit_g = round1(mass_for_cost_g * FDM_WASTE_FACTOR);
    let setup_usd = if tech == "fdm" { 3.00 } else { 8.00 };
    let mat_per_part = (mass_for_cost_g / 1000.0) * FDM_WASTE_FACTOR * rate_kg;
    let proc_per_part = (time_min / 60.0) * machine_hr;

    let mat_total = round_money(mat_per_part * q_total as f64);
    let proc_total = round_money(proc_per_part * q_total as f64);
    let setup_total = round_money(setup_usd);
    let total_cost = round_money(mat_total + setup_total + proc_total);

    let single_total = round_money(round_money(mat_per_part * q_single as f64) + setup_total + round_money(proc_per_part * q_single as f64));
    let unit_at_1 = round_money(single_total / q_single as f64);
    let unit_at_batch = round_money(total_cost / q_total as f64);

    let basis = format!(
        "offline planning estimate (not a live Slant 3D quote): {} {:.1} g × {:.2} waste × ${rate_kg:.0}/kg ({mat_class}) + {:.1} min @ ${machine_hr:.2}/hr + ${setup_usd:.2} setup amortized over qty {q_total}",
        if used_fallback { "envelope fallback" } else { "kernel filament" },
        mass_for_cost_g,
        FDM_WASTE_FACTOR,
        time_min,
    );

    let total_mass_g = part.total_filament_mass_g.filter(|g| g.is_finite() && *g >= 0.0).map(round1).or_else(|| measured_mass_g.map(|g| round1(g * q_total as f64)));

    (
        CustomFabPartEstimate {
            estimated: true,
            id: part.id.clone(),
            name: part.name.clone(),
            process_kind: "print_3d".to_owned(),
            process_label,
            material: part.material.clone(),
            qty_per_unit: q_single,
            quantity: q_total,
            envelope_mm: part.envelope_mm,
            unit_mass_g: measured_mass_g,
            total_mass_g,
            raw_stock_mass_g: measured_mass_g.map(|_| raw_unit_g),
            bend_count: None,
            material_cost_usd: mat_total,
            setup_cost_usd: setup_total,
            process_cost_usd: proc_total,
            unit_cost_at_1_usd: unit_at_1,
            unit_cost_at_batch_usd: unit_at_batch,
            total_cost_usd: total_cost,
            est_lead_time_days: lead_days,
            basis,
        },
        single_total,
    )
}

/// Sheet stock $/kg and reference density g/cm³.
fn sheet_material_rates(material: &str, class: Option<&str>) -> (&'static str, f64, f64) {
    let lower = material.to_ascii_lowercase();
    let has = |keys: &[&str]| keys.iter().any(|k| lower.contains(k));
    match class {
        Some("composite") if names_carbon_fiber(&lower) => return ("Carbon Fiber Sheet", 85.0, 1.55),
        Some("plastic" | "composite") => return ("Engineering Plastic/Composite", 18.0, 1.35),
        Some("wood") => return ("Wood/MDF", 5.0, 0.70),
        Some("metal") => {}
        None => return ("Unknown stock (generic estimate)", 12.0, 2.70),
        Some(_) => return ("No specific sheet rate (generic estimate)", 12.0, 2.70),
    }
    if has(&["titanium"]) {
        ("Titanium Sheet", 65.0, 4.43)
    } else if has(&["brass", "bronze", "copper"]) {
        ("Copper/Brass Sheet", 24.0, 8.50)
    } else if has(&["7075"]) {
        ("Aluminum 7075", 22.0, 2.81)
    } else if has(&["304", "316", "stainless", "17-4"]) {
        ("Stainless Steel", 14.0, 8.00)
    } else if has(&["5052", "6061", "6063", "aluminum", "aluminium"]) {
        ("Aluminum Sheet", 12.0, 2.70)
    } else if has(&["steel", "1018", "4130", "4140", "chromoly"]) {
        ("Steel Sheet", 6.0, 7.85)
    } else {
        ("Sheet Stock", 12.0, 2.70)
    }
}

/// Billet stock $/kg, reference density g/cm³, and machinability cycle multiplier.
fn cnc_material_rates(part: &MachinedPart) -> (&'static str, f64, f64, f64) {
    let lower = part.material.to_ascii_lowercase();
    let has = |keys: &[&str]| keys.iter().any(|k| lower.contains(k));
    match part.material_class.as_deref() {
        Some("plastic") if has(&["peek"]) => return ("PEEK Billet", 180.0, 1.32, 0.7),
        Some("plastic") => return ("Engineering Plastic", 22.0, 1.35, 0.6),
        Some("composite") if has(&["g10", "fr4", "fr-4", "garolite"]) => return ("Glass Laminate", 22.0, 1.35, 0.6),
        Some("wood") => return ("Hardwood/MDF", 6.0, 0.70, 0.5),
        Some("metal") => {}
        None => return ("Unknown stock (generic estimate)", 16.0, 2.70, 1.2),
        Some(_) => return ("No specific billet rate (generic estimate)", 16.0, 2.70, 1.2),
    }
    if has(&["titanium"]) {
        ("Titanium Billet", 95.0, 4.43, 3.2)
    } else if has(&["bronze", "oilite", "c932"]) {
        ("Bronze Bar/Billet", 28.0, 8.80, 1.4)
    } else if has(&["brass", "copper"]) {
        ("Brass/Copper Billet", 28.0, 8.50, 1.0)
    } else if has(&["7075"]) {
        ("Aluminum 7075", 26.0, 2.81, 1.0)
    } else if has(&["304", "316", "stainless", "17-4"]) {
        ("Stainless Billet", 18.0, 8.00, 2.2)
    } else if has(&["6061", "6063", "5052", "aluminum", "aluminium"]) {
        ("Aluminum 6061", 14.0, 2.70, 1.0)
    } else if has(&["4140", "4130", "chromoly", "42crmo4"]) {
        ("Alloy Steel", 12.0, 7.85, 2.0)
    } else if has(&["steel", "1018"]) {
        ("Mild Steel", 10.0, 7.85, 1.6)
    } else {
        ("Machining Billet", 16.0, 2.70, 1.2)
    }
}

fn estimate_machined_part(part: &MachinedPart, batch_units: usize) -> (CustomFabPartEstimate, f64) {
    match part.process {
        FabProcess::SheetMetal | FabProcess::LaserCut => estimate_sheet_or_laser_part(part, batch_units),
        FabProcess::CncMill | FabProcess::CncTurn => estimate_cnc_part(part, batch_units),
    }
}

fn estimate_sheet_or_laser_part(part: &MachinedPart, batch_units: usize) -> (CustomFabPartEstimate, f64) {
    let q_total = part.quantity.max(1);
    let q_single = qty_per_unit(q_total, batch_units);
    let (mat_class, rate_kg, fallback_rho) = sheet_material_rates(&part.material, part.material_class.as_deref());

    let env_sorted = positive_dims(part.envelope_mm);
    let raw_sorted = positive_dims(part.raw_stock_mm);
    let thickness_mm = part
        .quote_sheet_thickness_mm()
        .filter(|t| t.is_finite() && *t > 0.0)
        .or_else(|| (raw_sorted[0] > 0.0).then_some(raw_sorted[0]))
        .or_else(|| (env_sorted[0] > 0.0).then_some(env_sorted[0]))
        .unwrap_or(1.6);

    let (blank_x, blank_y) = match part.flat_blank_mm {
        Some([fx, fy]) if fx.is_finite() && fx > 0.0 && fy.is_finite() && fy > 0.0 => (fx + 5.0, fy + 5.0),
        _ if raw_sorted[1] > 0.0 && raw_sorted[2] > 0.0 => (raw_sorted[1], raw_sorted[2]),
        _ => (env_sorted[1].max(10.0), env_sorted[2].max(10.0)),
    };

    let area_cm2 = (blank_x * blank_y) / 100.0;
    let perim_m = 2.0 * (blank_x + blank_y) / 1000.0;
    let raw_g = part.raw_stock_mass_g.filter(|g| g.is_finite() && *g > 0.0).unwrap_or_else(|| round1(area_cm2 * (thickness_mm / 10.0) * fallback_rho));

    let bends = part.bend_count.unwrap_or(0);
    let mat_per_part = (raw_g / 1000.0) * SHEET_NEST_SCRAP_FACTOR * rate_kg;
    let thick_factor = (thickness_mm / 1.6).max(0.75);
    let cut_per_part = 1.50 + perim_m * 1.8 * thick_factor * 1.20;
    let brake_per_part = bends as f64 * 2.50;
    let proc_per_part = cut_per_part + brake_per_part;

    let laser_setup = 10.00;
    let brake_setup = if bends > 0 { 12.00 } else { 0.00 };
    let setup_total = round_money(laser_setup + brake_setup);

    let mat_total = round_money(mat_per_part * q_total as f64);
    let proc_total = round_money(proc_per_part * q_total as f64);
    let total_cost = round_money(mat_total + setup_total + proc_total);

    let single_total = round_money(round_money(mat_per_part * q_single as f64) + setup_total + round_money(proc_per_part * q_single as f64));
    let unit_at_1 = round_money(single_total / q_single as f64);
    let unit_at_batch = round_money(total_cost / q_total as f64);

    let process_kind = match part.process {
        FabProcess::SheetMetal => "sheet_metal",
        _ => "laser_cut",
    };
    let process_label = if bends > 0 { format!("{} ({} bend{})", part.process_label(), bends, if bends == 1 { "" } else { "s" }) } else { part.process_label() };
    let lead_days = if bends > 0 { 5 } else { 4 };

    let basis = format!(
        "offline planning estimate (not a live OSH Cut / SendCutSend quote): {:.1}×{:.1}×{:.2} mm blank ({raw_g:.1} g × {:.2} nest × ${rate_kg:.0}/kg {mat_class}), {:.2} m cut path, {bends} bend(s), ${setup_total:.2} setup amortized over qty {q_total}",
        blank_x, blank_y, thickness_mm, SHEET_NEST_SCRAP_FACTOR, perim_m
    );

    (
        CustomFabPartEstimate {
            estimated: true,
            id: part.id.clone(),
            name: part.name.clone(),
            process_kind: process_kind.to_owned(),
            process_label,
            material: part.material.clone(),
            qty_per_unit: q_single,
            quantity: q_total,
            envelope_mm: part.envelope_mm,
            unit_mass_g: part.unit_mass_g.filter(|g| g.is_finite() && *g >= 0.0).map(round_money),
            total_mass_g: part.total_mass_g.filter(|g| g.is_finite() && *g >= 0.0).map(round_money),
            raw_stock_mass_g: Some(round1(raw_g)),
            bend_count: part.bend_count,
            material_cost_usd: mat_total,
            setup_cost_usd: setup_total,
            process_cost_usd: proc_total,
            unit_cost_at_1_usd: unit_at_1,
            unit_cost_at_batch_usd: unit_at_batch,
            total_cost_usd: total_cost,
            est_lead_time_days: lead_days,
            basis,
        },
        single_total,
    )
}

fn estimate_cnc_part(part: &MachinedPart, batch_units: usize) -> (CustomFabPartEstimate, f64) {
    let q_total = part.quantity.max(1);
    let q_single = qty_per_unit(q_total, batch_units);
    let (mat_class, rate_kg, fallback_rho, k_mat) = cnc_material_rates(part);
    let is_turn = part.process == FabProcess::CncTurn;

    let env = part.envelope_mm.map(|v| if v.is_finite() && v > 0.0 { v } else { 0.0 });
    let raw = part.raw_stock_mm.map(|v| if v.is_finite() && v > 0.0 { v } else { 0.0 });
    let raw_cm3 = if raw.iter().all(|&d| d > 0.0) {
        if is_turn { std::f64::consts::FRAC_PI_4 * raw[0] * raw[1] * raw[2] / 1000.0 } else { raw[0] * raw[1] * raw[2] / 1000.0 }
    } else if env.iter().all(|&d| d > 0.0) {
        (env[0] + 6.0) * (env[1] + 6.0) * (env[2] + 6.0) / 1000.0
    } else {
        10.0
    };

    let raw_g = part.raw_stock_mass_g.filter(|g| g.is_finite() && *g > 0.0).unwrap_or_else(|| round1(raw_cm3 * fallback_rho));
    let (removed_cm3, vol_note) = match part.solid_volume_cm3.filter(|v| v.is_finite() && *v > 0.0) {
        Some(solid) => ((raw_cm3 - solid).max(0.0), format!("{:.1} cm³ removed from {:.1} cm³ billet", (raw_cm3 - solid).max(0.0), raw_cm3)),
        None => (raw_cm3 * 0.45, format!("est. {:.1} cm³ removed (volume skipped)", raw_cm3 * 0.45)),
    };

    let max_env = env.into_iter().fold(0.0_f64, f64::max);
    let removal_ratio = if raw_cm3 > 0.0 { removed_cm3 / raw_cm3 } else { 0.0 };
    let setup_usd = if is_turn {
        35.00
    } else if max_env > 120.0 || (removal_ratio > 0.55 && raw_cm3 >= 80.0) {
        75.00
    } else {
        55.00
    };

    let mrr_cm3_min = 12.0 / k_mat;
    let surface_cm2 = 2.0 * (env[0] * env[1] + env[1] * env[2] + env[0] * env[2]) / 100.0;
    // Scale base load/tool-change/finish overhead smoothly with part envelope so sub-gram
    // bar-fed spacers/bushings aren't charged a flat 5-8 min full-size cycle floor.
    let base_min = if is_turn { 1.2 + (max_env / 25.0).min(3.8) } else { 3.0 + (max_env / 20.0).min(5.0) };
    let finish_min = (base_min + surface_cm2 / 120.0) * k_mat;
    let cycle_min = (removed_cm3 / mrr_cm3_min) + finish_min;

    let mat_per_part = (raw_g / 1000.0) * rate_kg;
    let proc_per_part = (cycle_min / 60.0) * CNC_SHOP_RATE_USD_HR;

    let mat_total = round_money(mat_per_part * q_total as f64);
    let proc_total = round_money(proc_per_part * q_total as f64);
    let setup_total = round_money(setup_usd);
    let total_cost = round_money(mat_total + setup_total + proc_total);

    let single_total = round_money(round_money(mat_per_part * q_single as f64) + setup_total + round_money(proc_per_part * q_single as f64));
    let unit_at_1 = round_money(single_total / q_single as f64);
    let unit_at_batch = round_money(total_cost / q_total as f64);

    let process_kind = if is_turn { "cnc_turn" } else { "cnc_mill" };
    let basis = format!(
        "offline planning estimate (not a firm CNC quote): {raw_g:.1} g billet × ${rate_kg:.0}/kg ({mat_class}), {vol_note}, {:.1} min cycle @ ${CNC_SHOP_RATE_USD_HR:.0}/hr + ${setup_total:.2} setup amortized over qty {q_total}",
        cycle_min
    );

    (
        CustomFabPartEstimate {
            estimated: true,
            id: part.id.clone(),
            name: part.name.clone(),
            process_kind: process_kind.to_owned(),
            process_label: part.process_label(),
            material: part.material.clone(),
            qty_per_unit: q_single,
            quantity: q_total,
            envelope_mm: part.envelope_mm,
            unit_mass_g: part.unit_mass_g.filter(|g| g.is_finite() && *g >= 0.0).map(round_money),
            total_mass_g: part.total_mass_g.filter(|g| g.is_finite() && *g >= 0.0).map(round_money),
            raw_stock_mass_g: Some(round1(raw_g)),
            bend_count: None,
            material_cost_usd: mat_total,
            setup_cost_usd: setup_total,
            process_cost_usd: proc_total,
            unit_cost_at_1_usd: unit_at_1,
            unit_cost_at_batch_usd: unit_at_batch,
            total_cost_usd: total_cost,
            est_lead_time_days: 7,
            basis,
        },
        single_total,
    )
}

fn estimate_pcb_part(board: &PcbFabItem, batch_units: usize) -> (CustomFabPartEstimate, f64) {
    let q_total = board.quantity.max(1);
    let q_single = qty_per_unit(q_total, batch_units);
    let layers = board.layers.max(2);
    let w = board.width_mm.max(10.0);
    let h = board.height_mm.max(10.0);
    let t = if board.thickness_mm > 0.0 { board.thickness_mm } else { 1.6 };
    let area_m2 = (w * h) / 1_000_000.0;

    let (setup_usd, rate_m2, min_board) = match layers {
        ..=2 => (5.00, 55.0, 0.40),
        3..=4 => (20.00, 110.0, 1.20),
        _ => (60.00, 220.0, 3.50),
    };
    let per_board = (area_m2 * rate_m2).max(min_board);
    let lot_total = q_total.max(5);
    let lot_single = q_single.max(5);

    let setup_total = round_money(setup_usd);
    let mat_total = round_money(per_board * lot_total as f64);
    let proc_total = 0.0;
    let total_cost = round_money(setup_total + mat_total);
    let single_total = round_money(setup_total + round_money(per_board * lot_single as f64));
    let unit_at_1 = round_money(single_total / q_single as f64);
    let unit_at_batch = round_money(total_cost / q_total as f64);

    let basis = format!(
        "offline bare-PCB planning estimate (not a live {} quote; 5-board MOQ): {w:.1}×{h:.1}×{t:.1} mm, {layers}-layer FR4, lot {lot_total} × ${per_board:.2}/board + ${setup_total:.2} engineering setup; bare board: its components are separate lines to buy, not in this price",
        if board.suggested_fab.is_empty() { "PCB fab" } else { &board.suggested_fab }
    );

    (
        CustomFabPartEstimate {
            estimated: true,
            id: format!("pcb:{}", board.name),
            name: board.name.clone(),
            process_kind: "pcb_fab".to_owned(),
            process_label: format!("PCB Fabrication ({layers}-layer)"),
            material: format!("FR4 {layers}L ({t:.1} mm)"),
            qty_per_unit: q_single,
            quantity: q_total,
            envelope_mm: [w, h, t],
            unit_mass_g: None,
            total_mass_g: None,
            raw_stock_mass_g: None,
            bend_count: None,
            material_cost_usd: mat_total,
            setup_cost_usd: setup_total,
            process_cost_usd: proc_total,
            unit_cost_at_1_usd: unit_at_1,
            unit_cost_at_batch_usd: unit_at_batch,
            total_cost_usd: total_cost,
            est_lead_time_days: 7,
            basis,
        },
        single_total,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BomSummary, BuyCategory, BuyItem, ObservedPrice, PriceBasis, VendorGroup, scale_bom_report};

    fn sample_hybrid_bom() -> BomReport {
        let mut r = BomReport {
            schema_version: "1.0.0".to_owned(),
            assembly_name: "hybrid-demo".to_owned(),
            source_file: "hybrid.ink".to_owned(),
            batch_units: 1,
            buy_by_vendor: vec![VendorGroup {
                vendor: "McMaster-Carr".to_owned(),
                matched_vendor: true,
                line_count: 1,
                total_quantity: 4,
                priced_subtotal_usd: Some(0.40),
                order_subtotal_usd: Some(12.30),
                non_usd_subtotals: Default::default(),
                priced_lines: 1,
                unpriced_lines: 0,
                items: vec![BuyItem {
                    id: "mc:m4".to_owned(),
                    name: "M4x12 SHCS".to_owned(),
                    category: BuyCategory::Fastener,
                    vendor: "McMaster-Carr".to_owned(),
                    has_vendor: true,
                    sku: Some("91290A148".to_owned()),
                    quantity: 4,
                    pack_qty: Some(100),
                    packs_to_order: Some(1),
                    price: Some(ObservedPrice {
                        currency: "USD".to_owned(),
                        basis: PriceBasis::Pack,
                        unit_price: Some(0.123),
                        pack_price: Some(12.30),
                        pack_qty: Some(100),
                        observed_at: None,
                        note: None,
                    }),
                    extended_cost: Some(0.49),
                    order_cost: Some(12.30),
                    ..Default::default()
                }],
            }],
            print_3d: vec![
                PrintPart {
                    technology: Some("fdm".to_owned()),
                    id: "custom:housing".to_owned(),
                    name: "lower-housing".to_owned(),
                    quantity: 1,
                    material: "petg".to_owned(),
                    envelope_mm: [148.0, 96.0, 66.0],
                    solid_volume_cm3: Some(194.94),
                    est_filament_mass_g: Some(94.1),
                    total_filament_mass_g: Some(94.1),
                    est_print_time_min: Some(149.9),
                    total_print_time_min: Some(149.9),
                    ..Default::default()
                },
                PrintPart {
                    technology: Some("fdm".to_owned()),
                    id: "custom:clip".to_owned(),
                    name: "cf-clip".to_owned(),
                    quantity: 2,
                    material: "pa-cf".to_owned(),
                    envelope_mm: [40.0, 20.0, 10.0],
                    solid_volume_cm3: Some(4.0),
                    est_filament_mass_g: Some(5.0),
                    total_filament_mass_g: Some(10.0),
                    est_print_time_min: Some(14.0),
                    total_print_time_min: Some(28.0),
                    ..Default::default()
                },
            ],
            cnc_laser: vec![
                MachinedPart {
                    id: "custom:chassis".to_owned(),
                    name: "chassis".to_owned(),
                    process: FabProcess::SheetMetal,
                    quantity: 1,
                    material: "aluminum-5052".to_owned(),
                    envelope_mm: [159.8, 130.0, 68.3],
                    raw_stock_mm: [164.8, 293.9, 1.6],
                    stock_form: "formed sheet (4 bends)".to_owned(),
                    solid_volume_cm3: Some(70.75),
                    unit_mass_g: Some(189.61),
                    total_mass_g: Some(189.61),
                    raw_stock_mass_g: Some(207.7),
                    sheet_thickness_mm: Some(1.6),
                    flat_blank_mm: Some([159.8, 288.9]),
                    bend_count: Some(4),
                    ..Default::default()
                },
                MachinedPart {
                    id: "custom:pillow-block".to_owned(),
                    name: "pillow-block".to_owned(),
                    process: FabProcess::CncMill,
                    quantity: 1,
                    material: "aluminum-6061".to_owned(),
                    envelope_mm: [104.0, 46.0, 60.0],
                    raw_stock_mm: [110.0, 52.0, 66.0],
                    stock_form: "billet".to_owned(),
                    solid_volume_cm3: Some(132.47),
                    unit_mass_g: Some(357.67),
                    total_mass_g: Some(357.67),
                    raw_stock_mass_g: Some(1019.3),
                    ..Default::default()
                },
            ],
            pcb_fab: vec![PcbFabItem {
                name: "controller".to_owned(),
                quantity: 1,
                width_mm: 60.0,
                height_mm: 40.0,
                thickness_mm: 1.6,
                layers: 4,
                component_count: 24,
                unique_components: 14,
                suggested_fab: "JLCPCB".to_owned(),
                ..Default::default()
            }],
            summary: BomSummary { known_cots_order_cost_usd: 12.30, ..Default::default() },
            ..Default::default()
        };
        r.summary.custom_fab_estimate = estimate_custom_fab_for_bom(&r);
        r
    }

    #[test]
    fn custom_fab_estimates_all_processes_separates_cots_and_amortizes_at_n10() {
        let r1 = sample_hybrid_bom();
        let e1 = r1.summary.custom_fab_estimate.as_ref().expect("N=1 estimate");
        assert!(e1.estimated);
        assert_eq!(e1.currency, "USD");
        assert_eq!(e1.batch_units, 1);
        assert_eq!(e1.cots_total_usd, 12.30);
        assert_eq!(r1.summary.known_cots_order_cost_usd, 12.30);
        assert_eq!(e1.estimated_part_count, 5);
        assert!(e1.print_3d_usd > 10.0 && e1.sheet_metal_usd > 30.0 && e1.cnc_machined_usd > 80.0 && e1.pcb_fab_usd >= 26.0, "{e1:#?}");
        assert_eq!(round_money(e1.print_3d_usd + e1.sheet_metal_usd + e1.cnc_machined_usd + e1.pcb_fab_usd), e1.estimated_custom_fab_usd);
        assert_eq!(round_money(e1.cots_total_usd + e1.estimated_custom_fab_usd), e1.estimated_total_build_usd);
        assert_eq!(e1.critical_path_lead_time_days, 7);
        assert!(e1.disclaimer.contains("estimated: true") && e1.disclaimer.contains("OSH Cut"));
        assert!(e1.total_custom_mass_g.is_some_and(|g| (g - (94.1 + 10.0 + 189.61 + 357.67)).abs() < 0.2));

        // Scale 1 -> 10 units: COTS pack stays $12.30 (1 x 100-pack), custom fab amortizes setup & PCB MOQ.
        let r10 = scale_bom_report(&r1, 10).expect("scale to 10");
        assert_eq!(r10.summary.known_cots_order_cost_usd, 12.30, "COTS must never mix in custom fab estimates");
        let e10 = r10.summary.custom_fab_estimate.as_ref().expect("N=10 estimate");
        assert!(e10.estimated);
        assert_eq!(e10.batch_units, 10);
        assert_eq!(e10.cots_total_usd, 12.30);
        assert!(e10.batch_amortization_savings_usd > 500.0, "expected substantial setup amortization at N=10: {e10:#?}");
        assert!(e10.per_assembly_custom_fab_usd < e1.estimated_custom_fab_usd);
        for p in &e10.parts {
            assert!(p.estimated);
            assert!(p.unit_cost_at_batch_usd <= p.unit_cost_at_1_usd, "unit cost must not increase at N=10: {p:#?}");
            assert_eq!(round_money(p.material_cost_usd + p.setup_cost_usd + p.process_cost_usd), p.total_cost_usd);
        }
    }

    #[test]
    fn sheet_metal_bends_increase_cost_and_skip_volume_keeps_mass_none() {
        let mut flat = MachinedPart {
            id: "custom:plate".to_owned(),
            name: "plate".to_owned(),
            process: FabProcess::SheetMetal,
            quantity: 1,
            material: "aluminum-5052".to_owned(),
            envelope_mm: [200.0, 150.0, 1.6],
            raw_stock_mm: [205.0, 155.0, 1.6],
            sheet_thickness_mm: Some(1.6),
            bend_count: Some(0),
            ..Default::default()
        };
        let e_flat = estimate_custom_fab_parts(&[], std::slice::from_ref(&flat), &[], 1, 0.0).unwrap();
        flat.bend_count = Some(4);
        let e_bent = estimate_custom_fab_parts(&[], &[flat], &[], 1, 0.0).unwrap();
        assert!(e_bent.sheet_metal_usd > e_flat.sheet_metal_usd + 20.0, "4 bends should add brake setup + bend cycle");

        let skipped_print =
            PrintPart { id: "custom:cover".to_owned(), name: "cover".to_owned(), quantity: 1, material: "pla".to_owned(), envelope_mm: [80.0, 60.0, 20.0], ..Default::default() };
        let e_skip = estimate_custom_fab_parts(&[skipped_print], &[], &[], 1, 0.0).unwrap();
        assert!(e_skip.parts[0].unit_mass_g.is_none(), "skipped volume must not fabricate a measured mass");
        assert!(e_skip.total_custom_mass_g.is_none());
        assert!(e_skip.parts[0].basis.contains("envelope fallback"));
    }

    #[test]
    fn no_custom_parts_returns_none() {
        assert!(estimate_custom_fab_parts(&[], &[], &[], 1, 50.0).is_none());
    }

    #[test]
    fn small_turned_spacers_and_tiny_milled_clips_avoid_full_size_floor_overcharge() {
        let spacer = MachinedPart {
            id: "custom:spacer-5".to_owned(),
            name: "spacer-5".to_owned(),
            process: FabProcess::CncTurn,
            quantity: 160,
            material: "steel".to_owned(),
            envelope_mm: [5.9, 5.9, 1.75],
            raw_stock_mm: [7.9, 7.9, 6.75],
            solid_volume_cm3: Some(0.011),
            unit_mass_g: Some(0.09),
            total_mass_g: Some(14.4),
            raw_stock_mass_g: Some(2.6),
            ..Default::default()
        };
        let clip = MachinedPart {
            id: "custom:belt-clamp-cap".to_owned(),
            name: "belt-clamp-cap".to_owned(),
            process: FabProcess::CncMill,
            quantity: 10,
            material: "aluminum-6061".to_owned(),
            envelope_mm: [24.0, 8.0, 4.0],
            raw_stock_mm: [30.0, 14.0, 10.0],
            solid_volume_cm3: Some(0.69),
            unit_mass_g: Some(1.86),
            total_mass_g: Some(18.6),
            raw_stock_mass_g: Some(11.3),
            ..Default::default()
        };
        let est = estimate_custom_fab_parts(&[], &[spacer, clip], &[], 10, 0.0).unwrap();
        let sp = &est.parts[0];
        let cl = &est.parts[1];
        assert!(sp.unit_cost_at_batch_usd < 4.0, "tiny bar-fed steel spacer should not be $10+/ea at qty 160: {sp:#?}");
        assert_eq!(cl.setup_cost_usd, 55.0, "tiny milled clip should stay in standard $55 setup tier, not $75 large-billet tier: {cl:#?}");
        assert_eq!(round_money(sp.material_cost_usd + sp.setup_cost_usd + sp.process_cost_usd), sp.total_cost_usd);
        assert_eq!(round_money(cl.material_cost_usd + cl.setup_cost_usd + cl.process_cost_usd), cl.total_cost_usd);
    }

    #[test]
    fn cnc_rate_needs_the_reported_stock_class() {
        let mut part = MachinedPart { material: "polypropylene".into(), material_class: Some("plastic".into()), ..Default::default() };
        assert_eq!(cnc_material_rates(&part), ("Engineering Plastic", 22.0, 1.35, 0.6));
        assert_eq!(sheet_material_rates(&part.material, part.material_class.as_deref()).0, "Engineering Plastic/Composite");
        part.material_class = Some("composite".into());
        part.material = "carbon fibre".into();
        assert_eq!(cnc_material_rates(&part), ("No specific billet rate (generic estimate)", 16.0, 2.70, 1.2));
        part.material_class = Some("elastomer".into());
        part.material = "silicone".into();
        assert_eq!(cnc_material_rates(&part).0, "No specific billet rate (generic estimate)");
        part.material_class = None;
        part.material = "steel".into();
        assert!(cnc_material_rates(&part).0.contains("Unknown stock"));
    }

    #[test]
    fn carbon_steel_sheet_uses_steel_rates_not_carbon_fiber() {
        let (cs_name, cs_rate, cs_rho) = sheet_material_rates("1018 carbon steel", Some("metal"));
        assert_eq!((cs_name, cs_rate, cs_rho), ("Steel Sheet", 6.0, 7.85));
        let (cf_name, cf_rate, cf_rho) = sheet_material_rates("carbon-fiber plate", Some("composite"));
        assert_eq!((cf_name, cf_rate, cf_rho), ("Carbon Fiber Sheet", 85.0, 1.55));
    }

    #[test]
    fn polycarbonate_is_plastic_not_carbon_fiber_and_carbon_fiber_spellings_still_match() {
        assert_eq!(sheet_material_rates("polycarbonate", Some("plastic")).0, "Engineering Plastic/Composite");
        assert_eq!(sheet_material_rates("Lexan polycarbonate 1/8in", Some("plastic")).0, "Engineering Plastic/Composite");
        assert_eq!(fdm_material_rates("Polycarbonate").0, "Nylon / Engineering");
        for cf in ["carbon-fiber reinforced", "Carbon Fibre plate", "CFRP", "3K twill carbon"] {
            assert_eq!(sheet_material_rates(cf, Some("composite")).0, "Carbon Fiber Sheet", "{cf}");
        }
        assert_eq!(sheet_material_rates("1018 carbon steel", Some("metal")).0, "Steel Sheet");
        assert_eq!(fdm_material_rates("carbon-fiber PETG").0, "PA-CF / CF-Polymer");
        assert_eq!(fdm_material_rates("PA6-CF").0, "PA-CF / CF-Polymer");
    }
}
