//! Custom-part fabrication classification and estimates.
//!
//! A custom (non-catalog) body is sorted into a 3D print, a machined / cut part, or an honest
//! "unclassified" from what the model states: an explicit `process` / `fabrication` attribute
//! first, then its material, density, and name, then its geometry (envelope and estimated volume).
//! Estimates are only made from measured geometry; every assumption is written next to the number.

mod stock;
#[cfg(test)]
mod tests;
mod words;

use crate::mass::{Measure, round_grams};
use crate::types::print_time::{LAYER_OVERHEAD_S, PrinterClass, min_layer_s};
use crate::types::{FabProcess, MachinedPart, PrintPart, UnclassifiedFix, UnclassifiedPart};
use stock::{Declared, declared_blank, declared_stock, next_standard_thickness, round_section, round_to, sorted};
use words::{COILS, MACHINED_HINTS, MACHINED_MATERIALS, NOT_FABRICATED, PRINT_MATERIALS, PURCHASED, TURNED_NAMES, explicit_route, has_any, head_noun, note_says_bought, tokens};
pub use words::{density_g_cm3, material_density, stated_material};
pub(crate) use words::{is_cut_stock_shop_prep_note, is_explicit_buy_process, is_explicit_fab_process};

/// Fallback print fill factor when surface area is not measured: share of the solid volume a
/// typical FFF print extrudes (2 perimeters, 3 top / bottom layers, 15 % infill, averaged over
/// mid-size parts).
pub const PRINT_FILL_FACTOR: f64 = 0.38;
/// Fallback solid threshold (mm) when surface area is not measured.
pub const PRINT_SOLID_BELOW_MM: f64 = 4.0;
/// Fallback solid threshold (cm³) when surface area is not measured.
pub const PRINT_SOLID_BELOW_CM3: f64 = 5.0;
/// Effective isotropic shell thickness (mm) aligned with `ink-slicer` `PrintIntent::Everyday`
/// (3 walls × 0.42–0.44 mm ≈ 1.3 mm side walls and 0.80 mm top/bottom skins).
pub const PRINT_SHELL_MM: f64 = 1.0;
/// Sparse infill density aligned with `ink-slicer` `PrintIntent::Everyday` (20%).
pub const PRINT_INFILL: f64 = 0.20;
pub const PRINT_LAYER_MM: f64 = 0.2;
/// Machining allowance per face for billet stock (mm).
pub const MILL_ALLOWANCE_MM: f64 = 3.0;
/// XY margin around a laser / waterjet / sheet blank (mm, per axis).
pub const SHEET_MARGIN_MM: f64 = 5.0;
/// Bar stock oversize: diameter (mm) and length (mm).
pub const TURN_OD_ALLOWANCE_MM: f64 = 2.0;
pub const TURN_LENGTH_ALLOWANCE_MM: f64 = 5.0;
/// Thin flat sheet: thickness at most this (mm) ...
pub const SHEET_MAX_THICKNESS_MM: f64 = 6.5;
/// ... and the middle dimension at least this many times the thickness.
pub const SHEET_MIN_ASPECT: f64 = 4.0;

/// A declared stock size may be this much (mm) under the measured part: a nominal note
/// (`1/8 in` for a part modeled 3.2 mm thick).
pub const STOCK_FIT_MM: f64 = 0.05;

/// What the model says about one custom part.
#[derive(Clone, Debug, Default)]
pub struct CustomPart<'a> {
    pub name: &'a str,
    /// The `.ink` file the body is written in.
    pub body_file: &'a str,
    pub material: Option<&'a str>,
    pub material_note: Option<&'a str>,
    pub cut_length_mm: Option<f64>,
    pub process: Option<&'a str>,
    pub fabrication: Option<&'a str>,
    /// `attr grain` (e.g. `"turned"`, `"brushed"`), a finish that hints at the process.
    pub grain: Option<&'a str>,
    /// Stated density in g/cm³ (`attr density`).
    pub density_g_cm3: Option<f64>,
    /// What `ink mass` weighs it as.
    pub(crate) mass: Option<Measure>,
    /// `ink mass` refused this part, so no material-name fallback stands in for its weight.
    pub unweighed: bool,
    /// `attr stock`: the stock the part is made from, in prose (names the material when nothing
    /// else does, and sizes the raw stock when it gives a sheet thickness, bar section, or billet).
    pub stock: Option<&'a str>,
    /// `attr thickness` in mm (or exact gauge from a native `(sheet-folded S)` definition).
    pub thickness_mm: Option<f64>,
    /// Flat-pattern blank `[width, height]` in mm before stock margin, when derived from `(sheet-folded S)`.
    pub sheet_flat_blank_mm: Option<[f64; 2]>,
    /// Number of bends derived from `(sheet-folded S)`.
    pub sheet_bends: Option<usize>,
    /// Turn and inside radius of each bend.
    pub bends: Vec<[f64; 2]>,
    /// What the design writes on it beside what is read here.
    pub design_notes: Vec<String>,
    /// The model calls sheet-folded, but its evaluated sheet metadata is unavailable.
    pub unresolved_fold: bool,
    /// Local bounding envelope `[x, y, z]` in mm.
    pub envelope_mm: [f64; 3],
    /// Declared bed pose and vertical extent of the envelope, or why the plan could not be read.
    pub(crate) print_height: Option<Result<(ink::lang::print_plan::Orientation, f64), String>>,
    /// Estimated solid volume in cm³ when integrated.
    pub solid_volume_cm3: Option<f64>,
    /// Measured surface area in mm² when integrated (FDM print bodies only).
    pub surface_area_mm2: Option<f64>,
    /// True when a thin flat plate has blind pockets, counterbores, or stepped thickness that cannot
    /// be cut purely in 2D by laser/waterjet.
    pub has_blind_features: bool,
    /// The model says the body carries current round a coil (`attr magnetic (current-coil ...)`).
    pub coil: bool,
    /// It draws a routed cable, and no definition says how long.
    pub routed: bool,
    /// The body's file also defines a bare board (`process "pcb"`): its other bodies are board-level
    /// hardware (connectors, ICs, keep-outs) that its circuit accounts for.
    pub board_file: bool,
}

/// Why a custom part stayed unclassified, which decides how to fix it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gap {
    /// A catalog part file with no catalog record.
    CatalogFileWithoutRecord,
    /// A `process` / `fabrication` attribute that names no print, machining, or cutting process.
    NotAFabProcess,
    /// Wire, cable, or rope stock.
    WireStock,
    /// A cut with no stated source or process.
    UnsourcedCut,
    /// Its name or note says it is bought.
    Bought,
    /// A material that is no print or machining stock.
    MaterialNotStock,
    /// No material, process, or catalog record at all.
    NoMetadata,
}

fn fix(route: &str, add: Vec<String>, effect: &str) -> UnclassifiedFix {
    UnclassifiedFix { route: route.to_owned(), add, effect: effect.to_owned() }
}

/// The attributes that turn a body into a bought line.
fn buy(effect: &str) -> UnclassifiedFix {
    fix(
        "buy",
        vec![
            r#"(attr supplier "<vendor>")"#.to_owned(),
            r#"(attr sku "<vendor part number>")"#.to_owned(),
            r#"(attr mpn "<manufacturer part number>")"#.to_owned(),
            r#"(attr manufacturer "<maker>")"#.to_owned(),
        ],
        effect,
    )
}

const BUY_EFFECT: &str = "Listed under buy_by_vendor with a purchase link; with an MPN, `ink buy --live` prices it at DigiKey / Mouser by exact part number.";
/// The processes `ink buy` routes.
const PROCESS_ATTR: &str = r#"(attr process "<fdm | cnc-mill | cnc-turn | laser-cut | sheet-metal>")"#;

/// How to settle a machined line whose process the model does not name: say how it is made, or
/// that it is bought.
fn assumed_process_fixes() -> Vec<UnclassifiedFix> {
    vec![
        fix("make", vec![r#"(attr process "<cnc-mill | cnc-turn | laser-cut | sheet-metal>")"#.to_owned()], "Name the process to confirm how to estimate the stock."),
        buy(BUY_EFFECT),
    ]
}

/// `(attr process "solder")`, the exact word.
pub(crate) fn is_solder(how: &str) -> bool {
    how.trim().eq_ignore_ascii_case("solder")
}

/// Solder is made, not bought: said first of a part that is named just so. A ball joint or a solder cup is none.
fn with_solder(name: &str, mut fixes: Vec<UnclassifiedFix>) -> Vec<UnclassifiedFix> {
    let name = name.to_ascii_lowercase();
    let words: Vec<_> = name.split(|c: char| !c.is_ascii_alphabetic()).filter(|w| !w.is_empty()).collect();
    if matches!(&words[..], ["solder"] | ["solder", "joint" | "joints"]) {
        fixes.insert(
            0,
            fix("solder", vec![r#"(attr process "solder")"#.to_owned()], "A solder joint: you make it as you fit the wires. It is counted, and nothing is bought for it."),
        );
    }
    fixes
}

/// Concrete fixes for a part left unclassified for `gap`, most likely first. `body_file` is the
/// `.ink` file the body is written in.
pub fn unclassified_fixes(gap: Gap, body_file: &str, board_file: bool, has_material: bool) -> Vec<UnclassifiedFix> {
    let make = || {
        // Only the processes `ink buy` routes; what it quotes live is spelled out in the effect.
        let mut add = vec![PROCESS_ATTR.to_owned()];
        if !has_material {
            add.push(r#"(attr material "<e.g. petg, pla, aluminum-6061, steel>")"#.to_owned());
        }
        fix(
            "make",
            add,
            "Classified under print_3d or cnc_laser with mass and stock estimates. `ink buy --live` then quotes it when a usable CAD export is available (otherwise returning a manual handoff): FDM at Slant 3D (PLA, PETG, CF PETG, and OPM as named; any other FDM material gets a manual handoff, never a substitute material), flat metal sheet at OSH Cut, CNC as an SSG MFG budgetary estimate; non-metal sheet gets a SendCutSend upload packet to quote by hand.",
        )
    };
    let mut fixes = Vec::new();
    if board_file && gap != Gap::CatalogFileWithoutRecord {
        let circuit = std::path::Path::new(body_file).with_extension("circuit.json");
        fixes.push(fix(
            "pcb_fab",
            vec![circuit.to_string_lossy().into_owned()],
            "Place the board's circuit export (tscircuit `.circuit.json`) beside its `.ink` file: every body in that file without its own fabrication process then links to it, the bare board lists under pcb_fab and its components under buy_by_vendor, and none stays unclassified (explicitly fabricated bodies there keep their own route).",
        ));
    }
    match gap {
        Gap::CatalogFileWithoutRecord => fixes
            .push(buy("Listed under buy_by_vendor with a purchase link; better still, add a record for this part file to the catalog so every design that uses it can be bought.")),
        Gap::NotAFabProcess if !board_file => fixes.extend([make(), buy(BUY_EFFECT)]),
        Gap::NotAFabProcess | Gap::WireStock | Gap::UnsourcedCut | Gap::Bought => fixes.push(buy(BUY_EFFECT)),
        Gap::MaterialNotStock => fixes.extend([make(), buy(BUY_EFFECT)]),
        // Board hardware is bought (or populated on the board), never made.
        Gap::NoMetadata if board_file => fixes.push(buy(BUY_EFFECT)),
        Gap::NoMetadata => fixes.extend([buy(BUY_EFFECT), make()]),
    }
    if board_file && gap != Gap::CatalogFileWithoutRecord {
        fixes.push(fix(
            "exclude",
            vec!["(attr bom false)".to_owned()],
            "Leaves the BOM: only for keep-out solids or parts bought as part of another line (e.g. populated on the board).",
        ));
    }
    fixes
}

/// Classified custom part.
#[derive(Clone, Debug)]
pub enum Fab {
    Print(PrintPart),
    Machined(MachinedPart),
    Unclassified(UnclassifiedPart),
}

impl CustomPart<'_> {
    /// The material the model names: `attr material`, else the one its note or stock prose names.
    fn named_material(&self) -> Option<String> {
        self.material.map(str::to_owned).or_else(|| stated_material(self.material_note, self.stock))
    }

    fn density(&self) -> Option<(f64, String)> {
        self.density_g_cm3.map(|d| (d, "stated density".to_owned())).or_else(|| [self.material, self.material_note, self.stock].into_iter().flatten().find_map(material_density))
    }

    fn folded(&self) -> bool {
        self.unresolved_fold || self.sheet_bends.is_some() || self.sheet_flat_blank_mm.is_some()
    }

    /// `attr material` and `material-note` as one text.
    fn material_text(&self) -> String {
        format!("{} {}", self.material.unwrap_or(""), self.material_note.unwrap_or(""))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Route {
    Print,
    Machine(Option<FabProcess>),
    Unclassified(Gap),
    Conflicting,
}

impl Route {
    fn needs_depth(self, p: &CustomPart) -> bool {
        self == Self::Machine(None) && p.process.or(p.fabrication).is_none() && !p.folded()
    }
}

/// Only these routes need more than an envelope and volume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Measurement {
    FdmSurface,
    BlindFeatures,
}

pub(crate) fn measurement(p: &CustomPart) -> Option<Measurement> {
    match route(p, p.density().as_ref()).0 {
        Route::Print if print_technology(p.process, p.fabrication).as_deref().is_none_or(|t| t == "fdm") => Some(Measurement::FdmSurface),
        r if r.needs_depth(p) => Some(Measurement::BlindFeatures),
        _ => None,
    }
}

/// Classify one custom part and estimate what making `quantity` of it takes.
pub fn classify(p: &CustomPart, id: String, quantity: usize, instance_paths: Vec<String>) -> Fab {
    let mut part = classify_measured(p, id, quantity, instance_paths, false, None);
    if let Fab::Machined(m) = &mut part {
        round_total(m);
    }
    part
}

// Round only after the full report has summed the original contributions.
pub(crate) fn round_total(part: &mut MachinedPart) {
    part.total_mass_g = part.total_mass_g.map(round_grams);
    if let Some(m) = &mut part.mass_estimate {
        let [lo, hi] = m.total_range_g;
        m.total_range_g = crate::mass::range_grams(ink::interval::I::new(lo, hi));
    }
}

pub(crate) fn classify_measured(p: &CustomPart, id: String, quantity: usize, instance_paths: Vec<String>, depth_unsettled: bool, volume: Option<Measure>) -> Fab {
    let density = p.density();
    let material = p.named_material();
    // Use the unrounded integration for mass. Process selection still sees the same
    // reported volume as before, including for callers supplying their own volume.
    let mass = p.mass.or_else(|| {
        if p.unweighed {
            return None;
        }
        let volume = volume.or_else(|| p.solid_volume_cm3.map(Measure::stated))?;
        Some(volume.scaled(density.as_ref()?.0))
    });
    let total = mass.map(|m| m.scaled(quantity as f64));

    let unclassified = |gap: Gap, reason: String| {
        Fab::Unclassified(UnclassifiedPart {
            id: id.clone(),
            name: p.name.to_owned(),
            quantity,
            material: material.clone(),
            material_note: p.material_note.map(str::to_owned),
            cut_length_mm: p.cut_length_mm,
            envelope_mm: p.envelope_mm,
            solid_volume_cm3: p.solid_volume_cm3,
            unit_mass_g: mass.map(|m| round_grams(m.value)),
            total_mass_g: total.map(|m| round_grams(m.value)),
            mass_estimate: total.and_then(|m| m.estimate(Some(quantity))),
            reason,
            mirror_image_of: None,
            instance_paths: instance_paths.clone(),
            image_url: None,
            status: None,
            fixes: with_solder(p.name, unclassified_fixes(gap, p.body_file, p.board_file, material.is_some())),
        })
    };

    let (route, reason) = route(p, density.as_ref());
    match route {
        Route::Conflicting => {
            let mut both = unclassified(Gap::NotAFabProcess, reason);
            // The reason is what to do: nothing is to be added.
            if let Fab::Unclassified(part) = &mut both {
                part.fixes.clear();
            }
            both
        }
        Route::Unclassified(gap) => unclassified(gap, reason),
        Route::Print => Fab::Print(print_part(p, id, quantity, instance_paths, density, reason)),
        _ if depth_unsettled && route.needs_depth(p) => {
            unclassified(Gap::NotAFabProcess, "blind pockets / stepped depth not ruled out (search stopped); state the fabrication process to estimate stock".into())
        }
        Route::Machine(process) => Fab::Machined(machined_part(p, id, quantity, instance_paths, density, process, reason, mass)),
    }
}

/// Decide from the model alone, both when scheduling geometry and when explaining the result.
fn route(p: &CustomPart, density: Option<&(f64, String)>) -> (Route, String) {
    let unclassified = |gap, why| (Route::Unclassified(gap), why);
    if let (Some(a), Some(b)) = (p.process, p.fabrication)
        && (is_solder(a) != is_solder(b)
            || matches!((explicit_route(a), explicit_route(b)), (Some(Route::Print), Some(Route::Machine(_))) | (Some(Route::Machine(_)), Some(Route::Print))))
    {
        return (Route::Conflicting, format!("it is said to be made in two ways, (attr process {a:?}) and (attr fabrication {b:?}): leave the one that is meant"));
    }
    if let Some(text) = p.process.or(p.fabrication) {
        return match explicit_route(text) {
            Some(r) => (r, format!("explicit process attribute {text:?}")),
            None => {
                let why = ink::lang::fabrication::ProcessKind::parse(text).err().unwrap_or_else(|| format!("The BOM has no route for {text:?}."));
                unclassified(Gap::NotAFabProcess, why)
            }
        };
    }
    if p.cut_length_mm.is_some() {
        // A stated cut can be routed stock. Material words alone cannot tell us how to make it.
        return unclassified(Gap::UnsourcedCut, "cut length specified without a source or fabrication process".into());
    } else if p.routed {
        return unclassified(
            Gap::WireStock,
            "a routed cable drawn where nothing names it, so its length is not known here: give it a name with (def ...), or state (attr cut-length-mm ...)".into(),
        );
    }
    let head = head_noun(p.name);
    let head_in = |words: &[&str]| head.as_deref().filter(|h| words.contains(h));
    if let Some(w) = head_in(NOT_FABRICATED) {
        return unclassified(Gap::WireStock, format!("{w}: assembled from wire / cable / rope stock, not fabricated as a solid part"));
    } else if let Some(w) = head_in(PURCHASED) {
        return unclassified(Gap::Bought, format!("name says {w:?}: a bought component, but no catalog record names it"));
    } else if note_says_bought(p.material_note) {
        return unclassified(Gap::Bought, "material-note marks this as bought stock, not fabricated, with no catalog SKU or buy tag".into());
    }
    let material_toks = tokens(&p.material_text());
    if let Some(m) = has_any(&material_toks, PRINT_MATERIALS) {
        (Route::Print, format!("print material {m:?}"))
    } else if p.coil || head_in(COILS).is_some() {
        // Its solid is the envelope of a wire pack: a blank of its material is not what makes it.
        unclassified(Gap::WireStock, "coil: wound from wire, not cut or machined from its solid".into())
    } else if let Some(m) = has_any(&material_toks, MACHINED_MATERIALS) {
        (Route::Machine(None), format!("machinable material {m:?}"))
    } else if let Some((d, _)) = density.filter(|(d, _)| *d >= 2.0) {
        (Route::Machine(None), format!("metallic density {d:.2} g/cm³"))
    } else if let Some(w) = has_any(&tokens(&format!("{} {}", p.name, p.material_note.unwrap_or(""))), MACHINED_HINTS) {
        (Route::Machine(None), format!("name or note says {w:?}"))
    } else if let Some(material) = p.material {
        unclassified(Gap::MaterialNotStock, format!("material {material:?} names no print or machining stock"))
    } else {
        unclassified(Gap::NoMetadata, "no catalog record and no material/process attribute".into())
    }
}

fn print_technology(process: Option<&str>, fabrication: Option<&str>) -> Option<String> {
    use ink::lang::fabrication::Process;
    let tech = match Process::read(process.or(fabrication)?)? {
        Process::Fdm => "fdm",
        Process::Sla => "sla",
        Process::Sls => "sls",
        Process::Mjf => "mjf",
        _ => return None,
    };
    Some(tech.into())
}

/// One FDM part's estimate, and what it rests on.
struct PrintEstimate {
    grams: f64,
    /// On a Prusa MINI, the printer the BOM quotes.
    minutes: f64,
    fast_minutes: f64,
    fill_pct: f64,
    basis: String,
    layers: f64,
}

fn print_part(p: &CustomPart, id: String, quantity: usize, instance_paths: Vec<String>, density: Option<(f64, String)>, reason: String) -> PrintPart {
    let technology = print_technology(p.process, p.fabrication);
    let (material, material_inferred) = p.named_material().map_or_else(|| ("PLA (unspecified; assumed for the estimate)".to_owned(), true), |m| (m, false));
    let (rho, rho_src) = density.unwrap_or((1.24, "PLA typical 1.24 g/cm³ (material unspecified)".to_owned()));
    let thin = sorted(p.envelope_mm)[0];
    let (pose, z) = match &p.print_height {
        Some(Ok((orientation, height))) => (orientation.label(), *height),
        _ => ("thinnest axis vertical", thin),
    };
    let area_mm2 = p.surface_area_mm2.filter(|a| a.is_finite() && *a > 0.0);
    let volume = p.solid_volume_cm3.filter(|_| !matches!(p.print_height, Some(Err(_))));
    let est = volume.filter(|v| v.is_finite() && *v > 0.0 && technology.as_deref().is_none_or(|t| t == "fdm")).and_then(|v| {
        let (shell_cm3, infill_cm3, fill_pct, basis) = if let Some(a_mm2) = area_mm2 {
            let v_mm3 = v * 1000.0;
            let shell_mm3 = v_mm3.min(a_mm2 * PRINT_SHELL_MM);
            let infill_mm3 = PRINT_INFILL * (v_mm3 - shell_mm3);
            let pct = (shell_mm3 + infill_mm3) / v_mm3 * 100.0;
            let basis = if shell_mm3 >= v_mm3 {
                format!("{PRINT_SHELL_MM:.1} mm shell over {:.1} cm² surface fills 100% of solid", a_mm2 / 100.0)
            } else {
                format!("{PRINT_SHELL_MM:.1} mm shell over {:.1} cm² surface + {:.0}% infill", a_mm2 / 100.0, PRINT_INFILL * 100.0)
            };
            (shell_mm3 / 1000.0, infill_mm3 / 1000.0, pct, basis)
        } else {
            let solid = thin <= PRINT_SOLID_BELOW_MM || v <= PRINT_SOLID_BELOW_CM3;
            let fill = if solid { 1.0 } else { PRINT_FILL_FACTOR };
            let basis = if solid {
                format!("thinner than {PRINT_SOLID_BELOW_MM} mm or under {PRINT_SOLID_BELOW_CM3} cm³: prints solid")
            } else {
                "2 perimeters, 3 top/bottom layers, 15% infill effective average".to_owned()
            };
            // The split is unknown without the surface: all of it is charged as shell.
            (v * fill, 0.0, fill * 100.0, basis)
        };
        let layers = (z / PRINT_LAYER_MM - 1e-9).ceil().max(1.0);
        let minutes = |on: PrinterClass| on.minutes(shell_cm3 * 1000.0, infill_cm3 * 1000.0, layers, &material).map(|m| round_to(m, 1));
        Some(PrintEstimate {
            grams: round_to((shell_cm3 + infill_cm3) * rho, 1),
            minutes: minutes(PrinterClass::PRUSA_MINI)?,
            fast_minutes: minutes(PrinterClass::FAST)?,
            fill_pct,
            basis,
            layers,
        })
    });
    let assumptions = match est {
        Some(PrintEstimate { fill_pct, ref basis, layers, fast_minutes, .. }) => format!(
            "filament = {fill_pct:.0}% of the {:.2} cm³ solid volume ({basis}) at {rho:.2} g/cm³ ({rho_src}); time is for a {}: shell at {} mm³/s, infill at {} mm³/s, {LAYER_OVERHEAD_S} s a layer over {layers} layers of {PRINT_LAYER_MM} mm (at least {} s each to cool), {pose} ({z:.1} mm estimated height), without heating or supports; about {fast_minutes} min on a {}",
            p.solid_volume_cm3.unwrap_or_default(),
            PrinterClass::PRUSA_MINI.name,
            PrinterClass::PRUSA_MINI.shell_flow_mm3_s,
            PrinterClass::PRUSA_MINI.infill_flow_mm3_s,
            min_layer_s(&material),
            PrinterClass::FAST.name,
        ),
        None if technology.as_deref().is_some_and(|t| t != "fdm") => "FDM filament and time estimates do not apply to this process.".into(),
        None => match &p.print_height {
            Some(Err(why)) => format!("{why}. Filament and time not estimated."),
            _ => "no solid volume integrated: filament and time not estimated (envelope only)".to_owned(),
        },
    };
    PrintPart {
        technology,
        id,
        name: p.name.to_owned(),
        quantity,
        material,
        material_inferred,
        // (A print's line has no other place for its material's note.)
        design_notes: p.material_note.map(|n| format!("material-note: {n}")).into_iter().chain(p.design_notes.iter().cloned()).collect(),
        envelope_mm: p.envelope_mm,
        solid_volume_cm3: p.solid_volume_cm3,
        est_filament_mass_g: est.as_ref().map(|e| e.grams),
        total_filament_mass_g: est.as_ref().map(|e| round_to(e.grams * quantity as f64, 1)),
        est_print_time_min: est.as_ref().map(|e| e.minutes),
        total_print_time_min: est.as_ref().map(|e| round_to(e.minutes * quantity as f64, 1)),
        estimation_assumptions: assumptions,
        classification_reason: reason,
        mirror_image_of: None,
        instance_paths,
        image_url: None,
        status: None,
    }
}

fn machined_part(
    p: &CustomPart,
    id: String,
    quantity: usize,
    instance_paths: Vec<String>,
    density: Option<(f64, String)>,
    process: Option<FabProcess>,
    reason: String,
    mass: Option<Measure>,
) -> MachinedPart {
    let e = p.envelope_mm;
    let dims = sorted(e);
    let mat_text = p.material_text().to_ascii_lowercase();
    let named = p.named_material();
    let material_class = named.as_deref().and_then(ink::materials::stock_class);
    let sheet_note = material_class == Some("metal")
        && (mat_text.contains("5052") || ["bent", "sheet", "brake", "formed"].iter().any(|w| mat_text.contains(w) || p.name.to_ascii_lowercase().contains(w)));
    let flat = dims[0] > 0.0 && dims[1] / dims[0] >= SHEET_MIN_ASPECT;
    let thin_flat = flat && dims[0] <= SHEET_MAX_THICKNESS_MM;
    let name_toks = tokens(p.name);
    let turned_name = has_any(&name_toks, TURNED_NAMES);
    let grain_turned = p.grain.is_some_and(|g| g.to_ascii_lowercase().contains("turn"));
    let section = round_section(e);
    // A round section fills about pi/4 of its bounding box (a solid one; hollow or pocketed parts
    // fill less and are not judged by it); a square block fills nearly all of it.
    let fill = p.solid_volume_cm3.map(|v| v * 1000.0 / (e[0] * e[1] * e[2]).max(1e-9));
    let round_by_volume = section.is_some() && fill.is_some_and(|f| (0.55..=0.82).contains(&f));
    let mut why = reason;
    // Generic CNC tags retain their milling estimate. A sheet specification is known even
    // if its flat outline could not be measured.
    let generic_cnc = process.is_none() && p.process.or(p.fabrication).is_some();
    let sheet = p.folded();
    let process_inferred = process.is_none() && (generic_cnc || !sheet);
    let process = process.unwrap_or_else(|| {
        if generic_cnc {
            why.push_str("; milling assumed");
            FabProcess::CncMill
        } else if sheet {
            why.push_str("; native folded sheet-metal part");
            FabProcess::SheetMetal
        } else if thin_flat {
            if p.has_blind_features {
                why.push_str(&format!("; thin plate ({:.1} mm thick) with blind pockets / stepped depth requires milling", dims[0]));
                FabProcess::CncMill
            } else {
                why.push_str(&format!("; thin flat stock ({:.1} mm thick)", dims[0]));
                if sheet_note { FabProcess::SheetMetal } else { FabProcess::LaserCut }
            }
        } else if sheet_note {
            why.push_str("; sheet alloy or bend note");
            FabProcess::SheetMetal
        } else if grain_turned || turned_name.is_some() || round_by_volume {
            let hint = if grain_turned {
                "turned finish".to_owned()
            } else if let Some(n) = &turned_name {
                format!("name says {n:?}")
            } else {
                format!("round section (fills {:.0}% of its box)", fill.unwrap_or_default() * 100.0)
            };
            why.push_str(&format!("; {hint}"));
            FabProcess::CncTurn
        } else {
            why.push_str("; 3D billet part");
            FabProcess::CncMill
        }
    });
    let rho = density.as_ref().map(|d| d.0);
    // Cut to outline from a plate: a waterjet or laser cuts thick plate too; sheet metal stays thin.
    let plate = match process {
        FabProcess::CncMill => true,
        FabProcess::LaserCut | FabProcess::SheetMetal if p.unresolved_fold || p.sheet_bends.is_some_and(|n| n > 0) => false,
        FabProcess::LaserCut => flat,
        FabProcess::SheetMetal => thin_flat,
        FabProcess::CncTurn => false,
    };
    let margin = if process == FabProcess::CncMill { 2.0 * MILL_ALLOWANCE_MM } else { SHEET_MARGIN_MM };
    let raw_declared = declared_stock(p.stock, p.thickness_mm);
    let declared = raw_declared.filter(|d| if matches!(d, Declared::Sheet(_)) { plate } else { process == FabProcess::CncMill });
    let blank = declared.and_then(|d| declared_blank(d, e, margin));
    if let (Some(d), None) = (declared, blank) {
        why.push_str(&format!("; declared stock ({d}) is smaller than the measured part, so stock is sized generically"));
    }
    let formed_gauge_mm = match raw_declared {
        Some(Declared::Sheet(t)) => Some(t),
        _ => p.thickness_mm.filter(|t| t.is_finite() && *t > 0.0).map(|t| round_to(t, 3)),
    };
    let block = |r: [f64; 3]| Some(r[0] * r[1] * r[2] / 1000.0);
    let (raw_stock_mm, stock_form, raw_volume_cm3, sheet_thickness_mm, flat_blank_mm, bend_count) = match process {
        _ if let Some((d, r)) = declared.zip(blank) => {
            let cut = match d {
                Declared::Sheet(_) if process == FabProcess::CncMill => format!(", +{MILL_ALLOWANCE_MM} mm per face in X and Y"),
                Declared::Sheet(_) => format!(", +{SHEET_MARGIN_MM} mm in X and Y"),
                Declared::Bar(_) => format!(", cut to length +{TURN_LENGTH_ALLOWANCE_MM} mm"),
                Declared::Billet(_) => String::new(),
            };
            let gauge = match d {
                Declared::Sheet(t) if matches!(process, FabProcess::SheetMetal | FabProcess::LaserCut) => Some(t),
                _ => None,
            };
            (r, format!("{d} (declared stock){cut}"), block(r), gauge, None, None)
        }
        FabProcess::CncMill => {
            let a = 2.0 * MILL_ALLOWANCE_MM;
            let r = [e[0] + a, e[1] + a, e[2] + a];
            (r, format!("billet / plate stock, +{MILL_ALLOWANCE_MM} mm per face"), block(r), None, None, None)
        }
        FabProcess::LaserCut | FabProcess::SheetMetal if plate => {
            // An explicit cutting process removes material in-plane only. Rounding
            // up a shim would change the finished part. Only inferred processes estimate stock.
            let t = if process_inferred { next_standard_thickness(dims[0]) } else { dims[0] };
            let r = e.map(|d| if (d - dims[0]).abs() < 1e-9 { t } else { d + SHEET_MARGIN_MM });
            (r, format!("{t} mm sheet / plate blank, +{SHEET_MARGIN_MM} mm in X and Y"), block(r), None, None, None)
        }
        FabProcess::LaserCut | FabProcess::SheetMetal => {
            if let (Some([fx, fy]), Some(th)) = (p.sheet_flat_blank_mm, formed_gauge_mm) {
                let r = [fx + SHEET_MARGIN_MM, fy + SHEET_MARGIN_MM, th];
                let bends = match p.sheet_bends.unwrap_or(0) {
                    0 => String::new(),
                    n => format!(" ({n} bend(s))"),
                };
                let form = format!("formed sheet{bends}: {th} mm flat blank ({fx:.1} × {fy:.1} mm + {SHEET_MARGIN_MM} mm margin)");
                (r, form, block(r), Some(round_to(th, 3)), Some([round_to(fx, 3), round_to(fy, 3)]), p.sheet_bends)
            } else {
                // A formed part without a derived flat pattern: keep raw stock mass unknown rather than guessing.
                (e.map(|d| d + SHEET_MARGIN_MM), "formed sheet part: flat pattern not derived; envelope + margin shown".to_owned(), None, formed_gauge_mm, None, p.sheet_bends)
            }
        }
        FabProcess::CncTurn => {
            let (od, len) = section.unwrap_or((dims[1], dims[2]));
            let (d, l) = (od + TURN_OD_ALLOWANCE_MM, len + TURN_LENGTH_ALLOWANCE_MM);
            (
                [d, d, l],
                format!("round bar Ø{d:.1} × {l:.1} mm (OD +{TURN_OD_ALLOWANCE_MM}, length +{TURN_LENGTH_ALLOWANCE_MM})"),
                Some(std::f64::consts::FRAC_PI_4 * d * d * l / 1000.0),
                None,
                None,
                None,
            )
        }
    };
    let (material, material_inferred) = match (named, &density) {
        (Some(m), _) => (m, false),
        (None, Some((d, _))) => (format!("unspecified (density {d:.2} g/cm³)"), true),
        (None, None) => ("unspecified".to_owned(), true),
    };
    let total = mass.map(|m| m.scaled(quantity as f64));
    MachinedPart {
        cutting_axis: None,
        placed_cutting_axis: None,
        id,
        name: p.name.to_owned(),
        process,
        process_inferred,
        quantity,
        material,
        material_class: material_class.map(str::to_owned),
        material_inferred,
        material_note: p.material_note.map(str::to_owned),
        design_notes: p.design_notes.clone(),
        envelope_mm: e,
        raw_stock_mm: raw_stock_mm.map(|d| round_to(d, 3)),
        stock_form,
        solid_volume_cm3: p.solid_volume_cm3,
        unit_mass_g: mass.map(|m| round_grams(m.value)),
        total_mass_g: total.map(|m| m.value),
        mass_estimate: total.and_then(|m| m.before_total_rounding(Some(quantity))),
        raw_stock_mass_g: raw_volume_cm3.zip(rho).map(|(v, r)| round_to(v * r, 1)),
        sheet_thickness_mm,
        flat_blank_mm,
        bend_count,
        bends: p.bends.clone(),
        unresolved_fold: p.unresolved_fold,
        classification_reason: why,
        fixes: if process_inferred { assumed_process_fixes() } else { Vec::new() },
        mirror_image_of: None,
        instance_paths,
        image_url: None,
        status: None,
    }
}
