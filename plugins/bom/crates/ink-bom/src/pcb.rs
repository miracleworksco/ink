use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::types::{AlternateSupplier, BuyCategory, BuyItem, ObservedPrice, PcbFabItem, PriceBasis};

mod circuit;
mod csv;
mod tsx;

use tsx::{Token, jsx_tokens};

#[derive(Clone, Debug, Default)]
pub struct PcbExtraction {
    pub fab_items: Vec<PcbFabItem>,
    pub buy_items: Vec<BuyItem>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Format {
    CircuitJson,
    BomCsv,
    Tsx,
}

impl Format {
    fn of(path: &Path) -> Option<(Self, &str)> {
        let name = path.file_name()?.to_str()?;
        if let Some(stem) = name.strip_suffix(".circuit.json") {
            Some((Self::CircuitJson, stem))
        } else if name == "circuit.json" {
            Some((Self::CircuitJson, ""))
        } else if let Some(stem) = name.strip_suffix("-bom.csv") {
            Some((Self::BomCsv, stem))
        } else if name == "bom.csv" {
            Some((Self::BomCsv, ""))
        } else {
            name.strip_suffix(".tsx").map(|stem| (Self::Tsx, stem.strip_suffix(".board").or_else(|| stem.strip_suffix(".circuit")).unwrap_or(stem)))
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::CircuitJson => "pcb_circuit_json",
            Self::BomCsv => "pcb_bom_csv",
            Self::Tsx => "pcb_tsx",
        }
    }
}

struct Input {
    path: PathBuf,
    board: (PathBuf, String),
    format: Format,
}

impl Input {
    fn new(path: &Path) -> Result<Self, String> {
        let (format, stem) = Format::of(path).ok_or_else(|| format!("unsupported PCB input {}", path.display()))?;
        let directory = board_directory(path);
        let stem =
            if stem.is_empty() { single_board_stem(directory)?.ok_or_else(|| format!("{}: ambiguous input, use board-specific names", path.display()))? } else { stem.to_owned() };
        let board = (directory.canonicalize().unwrap_or_else(|_| directory.to_owned()), stem);
        Ok(Self { path: path.to_owned(), board, format })
    }

    fn priority(&self) -> (Format, bool) {
        (self.format, Format::of(&self.path).is_some_and(|(_, stem)| stem.is_empty()))
    }
}

pub fn extract_pcb_inputs(ink_file: &Path, explicit_pcb_files: &[PathBuf], auto_pcb: bool) -> Result<PcbExtraction, String> {
    extract_pcb_inputs_scaled(ink_file, explicit_pcb_files, auto_pcb, &BTreeMap::new())
}

pub fn extract_pcb_inputs_scaled(ink_file: &Path, explicit_pcb_files: &[PathBuf], auto_pcb: bool, board_multipliers: &BTreeMap<PathBuf, usize>) -> Result<PcbExtraction, String> {
    extract_pcb_inputs_scaled_for_units(ink_file, explicit_pcb_files, auto_pcb, board_multipliers, 1)
}

pub fn extract_pcb_inputs_scaled_for_units(
    ink_file: &Path,
    explicit_pcb_files: &[PathBuf],
    auto_pcb: bool,
    board_multipliers: &BTreeMap<PathBuf, usize>,
    units: usize,
) -> Result<PcbExtraction, String> {
    let units = units.max(1);
    let mut explicit = explicit_pcb_files
        .iter()
        .map(|path| {
            if !path.is_file() {
                return Err(format!("PCB input {} is not a readable file", path.display()));
            }
            Input::new(path)
        })
        .collect::<Result<Vec<_>, _>>()?;
    // The caller appends placed circuit paths to the user's inputs. A fresh,
    // explicitly supplied component CSV still applies to every copy of the board.
    let mut placed = BTreeMap::new();
    for input in &explicit {
        if let Some(&count) = board_multipliers.get(&input.path) {
            placed.insert(input.board.clone(), count);
        }
    }
    explicit.sort_by_key(|input| (board_multipliers.contains_key(&input.path), input.priority()));

    let automatic = if auto_pcb { discover(ink_file)? } else { Vec::new() };
    let mut seen_files = BTreeSet::new();
    let mut seen_boards = BTreeSet::new();
    let mut extraction = PcbExtraction::default();
    for input in explicit.into_iter().chain(automatic) {
        if seen_boards.contains(&input.board) {
            continue;
        }
        let (input, summary) = select_export(input)?;
        let path = fs::canonicalize(&input.path).map_err(|err| format!("{}: {err}", input.path.display()))?;
        if seen_files.contains(&path) {
            continue;
        }
        let mult = board_multipliers.get(&path).or_else(|| placed.get(&input.board)).copied().unwrap_or(1).max(1).saturating_mul(units);
        seen_files.insert(path);
        seen_boards.insert(input.board.clone());
        let content = fs::read_to_string(&input.path).map_err(|err| format!("{}: {err}", input.path.display()))?;
        let (boards, parts) = match input.format {
            Format::CircuitJson => circuit::parse_circuit_json(&content),
            Format::BomCsv => csv::parse_bom_csv(&content).map(|parts| (Vec::new(), parts)),
            Format::Tsx => tsx::parse_tsx(&content),
        }
        .map_err(|err| format!("{}: {err}", input.path.display()))?;
        if boards.len() > 1 {
            return Err(format!("{}: expected a single board per PCB input", input.path.display()));
        }
        // The copper weights the board's contract declares (its thermal budget's), checked by ERC.
        let declared = |key: &str| summary.as_ref().and_then(|s| s["contract"]["spec"]["thermal"][key].as_f64()).filter(|oz| oz.is_finite() && *oz > 0.0);
        let (declared_copper_oz, declared_inner_oz) = (declared("copperWeightOz"), declared("innerCopperWeightOz"));
        if let Some(summary) = summary
            && !summary["board"].is_null()
        {
            let expected = &summary["board"];
            if !matches!(boards.as_slice(), [b] if expected["width"].as_f64() == Some(b.width)
                && expected["height"].as_f64() == Some(b.height)
                && expected["thickness"].as_f64() == Some(b.thickness)
                && expected["numLayers"].as_u64() == Some(b.layers.into()))
            {
                return Err(format!("{}: circuit dimensions or layer count disagree with the build summary", input.path.display()));
            }
        }
        let mut items = group_parts(parts, &input.path, input.format);
        let per_board_components: usize = items.iter().map(|item| item.quantity).sum();
        if mult > 1 {
            for item in &mut items {
                item.quantity *= mult;
                if let Some(pack_qty) = item.pack_qty.filter(|&n| n > 1) {
                    item.packs_to_order = Some(item.quantity.div_ceil(pack_qty).max(1));
                }
                if let Some(price) = &item.price {
                    if let Some(unit) = price.unit_price {
                        item.extended_cost = Some(unit * item.quantity as f64);
                    }
                    item.order_cost = match (price.basis, price.pack_price, item.packs_to_order, price.unit_price) {
                        (PriceBasis::Pack, Some(pack_price), Some(packs), _) => Some(pack_price * packs as f64),
                        (PriceBasis::Each, _, _, Some(unit)) => Some(unit * item.quantity as f64),
                        _ => item.extended_cost,
                    };
                }
            }
        }
        let stem = if input.board.1.is_empty() { input.board.0.file_name().and_then(|name| name.to_str()).unwrap_or("PCB") } else { &input.board.1 };
        let board_name = boards.first().and_then(|board| board.name.as_deref()).unwrap_or(stem);
        for item in &mut items {
            let route = format!("Part of board {board_name}, bought loose here: leave it out if the board's fab supplies and fits it");
            item.notes = Some(item.notes.take().map_or_else(|| route.clone(), |note| format!("{note}; {route}")));
        }
        let board_name = board_name.to_owned();
        extraction.fab_items.extend(boards.into_iter().map(|board| PcbFabItem {
            provisional: input.format == Format::Tsx,
            name: board_name.clone(),
            source_file: input.path.display().to_string(),
            quantity: mult,
            width_mm: board.width,
            height_mm: board.height,
            thickness_mm: board.thickness,
            layers: board.layers,
            component_count: per_board_components,
            unique_components: items.len(),
            suggested_fab: "JLCPCB".to_owned(),
            min_trace_mm: board.min_trace_mm,
            min_space_mm: board.min_space_mm,
            min_drill_mm: board.min_drill_mm,
            copper_oz: declared_copper_oz.or(board.copper_oz),
            inner_copper_oz: declared_inner_oz.or(board.inner_copper_oz).filter(|_| board.layers > 2),
            fab_url: "https://cart.jlcpcb.com/quote".to_owned(),
            image_url: None,
        }));
        extraction.buy_items.extend(items);
    }
    Ok(extraction)
}

fn parent(path: &Path) -> &Path {
    path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."))
}

fn board_directory(path: &Path) -> &Path {
    let directory = parent(path);
    if path.file_name().is_some_and(|name| name == "circuit.json") && directory.ends_with("dist") { parent(directory) } else { directory }
}

fn single_board_stem(directory: &Path) -> Result<Option<String>, String> {
    let stems: BTreeSet<_> = directory
        .read_dir()
        .map_err(|err| format!("{}: {err}", directory.display()))?
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            let (format, stem) = Format::of(&path)?;
            if format == Format::Tsx && !is_tsx_board_file(&path) {
                return None;
            }
            (!stem.is_empty()).then(|| stem.to_owned())
        })
        .collect();
    // None means ambiguous. A standalone generic export has an empty stem.
    Ok((stems.len() <= 1).then(|| stems.into_iter().next().unwrap_or_default()))
}

fn read_json(path: &Path) -> Result<Value, String> {
    let data = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_slice(&data).map_err(|e| format!("{}: {e}", path.display()))
}

// Electronics hashes sorted keys and JSON.stringify numbers, including 1.0 as 1.
// The digest binds the board outline contract, never the firmware or TSX source.
fn outline_hash(spec: &Value) -> Result<String, String> {
    if !spec.is_object() {
        return Err("expected a board contract object".into());
    }
    let bytes = serde_json_canonicalizer::to_vec(spec).map_err(|e| e.to_string())?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

/// A legacy standalone export is still usable, but can never outrank a
/// matching build. A known contract without build evidence is an error.
fn verified_build(path: &Path) -> Result<Option<Value>, String> {
    let dir = parent(path);
    let stem = path.file_name().unwrap().to_string_lossy();
    let stem = stem.strip_suffix(".circuit.json").unwrap_or("circuit");
    let summary = dir.join(format!("{stem}.board-summary.json"));
    let data = if summary.is_file() { read_json(&summary)? } else { Value::Null };
    let stale = || format!("{}: stale or missing board contract hash, rebuild with ink pcb build", path.display());
    let rec = &data["contract"];
    let local = board_directory(path).join("board-contract.json");
    let recorded = rec["file"].as_str().map(Path::new);
    if rec["verdict"] == "fail" {
        return Err(format!("{}: board contract check failed, fix the board and rebuild", path.display()));
    }
    if data["ok"] == false || data["drc"]["ok"] == false {
        return Err(format!("{}: board build failed, check the design rules and rebuild", path.display()));
    }
    // Relocate a default that was beside the exported board. Custom
    // contracts keep their recorded path or embedded copy.
    let exported = data["files"]["circuitJson"].as_str().map(Path::new);
    let adjacent = exported.is_some_and(|p| Some(parent(p).join("board-contract.json").as_path()) == recorded);
    let spec = if adjacent && local.is_file() {
        read_json(&local)?
    } else if let Some(file) = recorded.filter(|p| p.is_file()) {
        read_json(file)?
    } else if rec["spec"].is_null() && local.is_file() {
        read_json(&local)?
    } else {
        rec["spec"].clone()
    };
    let ink = dir.join(format!("{stem}.ink"));
    let generated = if ink.is_file() { fs::read_to_string(&ink).map_err(|e| format!("{}: {e}", ink.display()))? } else { String::new() };
    let mark = generated.lines().next().is_some_and(|l| l.contains("generated by ink-electronics"));
    let declared = generated.lines().find_map(|l| l.strip_prefix(r#"(def contract-hash ""#)?.strip_suffix(r#"")"#));
    if spec.is_null() && !local.exists() && rec.is_null() && data["contractHash"].is_null() && (!mark || declared == Some("none")) {
        return Ok(None);
    }
    let hash = outline_hash(&spec).map_err(|_| stale())?;
    if data["contractHash"].as_str() != Some(&hash)
        || (!rec["hash"].is_null() && rec["hash"] != hash)
        || (!rec["spec"].is_null() && outline_hash(&rec["spec"])? != hash)
        || (mark && declared != Some(&hash))
    {
        return Err(stale());
    }
    Ok(Some(data))
}

fn select_export(input: Input) -> Result<(Input, Option<Value>), String> {
    if input.format == Format::CircuitJson {
        let summary = verified_build(&input.path)?;
        return Ok((input, summary));
    }
    if input.format == Format::BomCsv {
        return Ok((input, None));
    }
    let (directory, stem) = &input.board;
    let named = directory.join(format!("{stem}.circuit.json"));
    let mut legacy = None;
    for path in [named, directory.join("circuit.json"), directory.join("dist/circuit.json")] {
        if !path.is_file() || (path.ends_with("circuit.json") && single_board_stem(directory)?.as_ref() != Some(stem)) {
            continue;
        }
        if let Some(summary) = verified_build(&path)? {
            return Ok((Input::new(&path)?, Some(summary)));
        }
        legacy.get_or_insert(path);
    }
    let csv = directory.join(format!("{stem}-bom.csv"));
    if let Some(export) = legacy.or_else(|| csv.is_file().then_some(csv)) {
        return Ok((Input::new(&export)?, None));
    }
    Ok((input, None))
}

fn discover(ink_file: &Path) -> Result<Vec<Input>, String> {
    let directory = parent(ink_file);
    let sibling = parent(directory).join("pcb");
    let mut inputs = Vec::new();
    for (location, allow_tsx) in [(directory, false), (sibling.as_path(), true)] {
        if !location.is_dir() {
            continue;
        }
        for entry in location.read_dir().map_err(|err| format!("{}: {err}", location.display()))? {
            let path = entry.map_err(|err| format!("{}: {err}", location.display()))?.path();
            if let Some((format, stem)) = Format::of(&path)
                && path.is_file()
                && (!stem.is_empty() || single_board_stem(location)?.is_some())
            {
                if format == Format::Tsx && (!allow_tsx || !is_tsx_board_file(&path)) {
                    continue;
                }
                inputs.push(Input::new(&path)?);
            }
        }
        let dist = location.join("dist/circuit.json");
        if allow_tsx && dist.is_file() && single_board_stem(location)?.is_some() {
            inputs.push(Input::new(&dist)?);
        }
    }
    inputs.sort_by(|a, b| (a.priority(), &a.path).cmp(&(b.priority(), &b.path)));
    Ok(inputs)
}

fn is_tsx_board_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if name.ends_with(".gen.tsx") || name.ends_with(".d.tsx") || name.ends_with(".test.tsx") {
        return false;
    }
    fs::read_to_string(path).is_ok_and(|src| {
        jsx_tokens(&src)
            .is_ok_and(|tokens| tokens.windows(3).any(|w| matches!(w, [Token::Punct('<'), Token::Word("board"), Token::Word(_) | Token::Punct('>') | Token::Punct('/')])))
    })
}

struct Board {
    name: Option<String>,
    width: f64,
    height: f64,
    thickness: f64,
    layers: u32,
    min_trace_mm: Option<f64>,
    min_space_mm: Option<f64>,
    min_drill_mm: Option<f64>,
    copper_oz: Option<f64>,
    inner_copper_oz: Option<f64>,
}

impl Board {
    fn new(name: Option<String>, width: Option<&str>, height: Option<&str>, thickness: Option<&str>, layers: Option<&str>) -> Result<Self, String> {
        let dimension = |value: Option<&str>, field| {
            value.and_then(length_mm).filter(|number| number.is_finite() && *number > 0.0).ok_or_else(|| format!("PCB board requires a valid {field}"))
        };
        Ok(Self {
            name,
            min_trace_mm: None,
            min_space_mm: None,
            min_drill_mm: None,
            copper_oz: None,
            inner_copper_oz: None,
            width: dimension(width, "width")?,
            height: dimension(height, "height")?,
            // tscircuit's defaults, also used by the electronics bridge.
            thickness: dimension(thickness.or(Some("1.6")), "thickness")?,
            layers: layers.unwrap_or("2").parse().ok().filter(|layers| *layers > 0).ok_or("PCB board requires a positive layer count")?,
        })
    }
}

fn length_mm(value: &str) -> Option<f64> {
    let value = value.trim();
    for (unit, scale) in [("mm", 1.0), ("cm", 10.0), ("mil", 0.0254), ("in", 25.4), ("µm", 0.001), ("um", 0.001), ("m", 1_000.0)] {
        if let Some(number) = value.strip_suffix(unit) {
            return number.trim().parse::<f64>().ok().map(|value| value * scale);
        }
    }
    value.parse().ok()
}

#[derive(Default)]
struct Part {
    kind: String,
    description: Option<String>,
    manufacturer: Option<String>,
    mpn: Option<String>,
    footprint: Option<String>,
    designators: Vec<String>,
    anonymous_quantity: usize,
    suppliers: Vec<AlternateSupplier>,
    price: Option<ObservedPrice>,
    conflicting_prices: bool,
}

impl Part {
    fn add_supplier(&mut self, vendor: &str, sku: &str) {
        let sku = sku.trim();
        if sku.is_empty() || sku == "-" || sku.eq_ignore_ascii_case("n/a") {
            return;
        }
        let vendor = match vendor.to_ascii_lowercase().as_str() {
            "lcsc" | "jlcpcb" if sku.strip_prefix(['C', 'c']).is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())) => "LCSC",
            "digikey" | "digi-key" => "DigiKey",
            "mouser" => "Mouser",
            _ => return,
        };
        let sku = if vendor == "LCSC" { sku.to_ascii_uppercase() } else { sku.to_owned() };
        if self.suppliers.iter().any(|supplier| supplier.vendor == vendor && supplier.sku.as_deref() == Some(&sku)) {
            return;
        }
        self.suppliers.push(AlternateSupplier {
            vendor: vendor.to_owned(),
            url: (vendor == "LCSC").then(|| format!("https://www.lcsc.com/product-detail/{sku}.html")),
            sku: Some(sku),
            price: None,
            // The design names this distributor SKU for this exact part.
            interchangeable: true,
            ..Default::default()
        });
    }

    /// A test point or fiducial that is only the board's own copper, a pad or a plated hole: nothing to buy or place.
    /// One that names a part (an MPN, a supplier's number, a price, a maker), or whose footprint is of something else
    /// (a turret, a loop, a header's pin), stays a part.
    fn is_bare_copper(&self) -> bool {
        let squashed = |s: &str| s.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
        let says = |s: &str| ["testpoint", "testpad", "fiducial"].iter().any(|w| squashed(s).contains(w));
        let numbered = |d: &String| ["TP", "FID"].iter().any(|p| d.strip_prefix(p).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())));
        if self.mpn.is_some() || self.manufacturer.is_some() || self.price.is_some() || !self.suppliers.is_empty() {
            return false;
        }
        let described = self.description.as_deref();
        let footprint = self.footprint.as_deref();
        let marked = [Some(self.kind.as_str()), described, footprint].into_iter().flatten().any(says) || !self.designators.is_empty() && self.designators.iter().all(numbered);
        let copper = match footprint.map(squashed) {
            Some(f) => ["pad", "platedhole", "fiducial"].iter().any(|w| f.contains(w)),
            None => described.is_none_or(says),
        };
        marked && copper
    }

    fn name(&self) -> String {
        match (&self.description, self.kind.as_str(), &self.mpn) {
            (Some(value), "", _) => value.clone(),
            (Some(value), kind, _) => format!("{value} {kind}"),
            (None, _, Some(mpn)) => mpn.clone(),
            (None, "", _) => self.designators.first().cloned().unwrap_or_else(|| "PCB component".to_string()),
            (None, kind, _) => kind.to_owned(),
        }
    }
}

fn group_parts(parts: Vec<Part>, path: &Path, format: Format) -> Vec<BuyItem> {
    let mut groups: BTreeMap<_, Part> = BTreeMap::new();
    for (index, mut part) in parts.into_iter().filter(|part| !part.is_bare_copper()).enumerate() {
        part.suppliers.sort_by_key(|supplier| match supplier.vendor.as_str() {
            "LCSC" => 0,
            "DigiKey" => 1,
            _ => 2,
        });
        let identity = if let Some(supplier) = part.suppliers.first() {
            vec![supplier.vendor.clone(), supplier.sku.clone().unwrap_or_default()]
        } else if let Some(mpn) = &part.mpn {
            vec!["MPN".into(), part.manufacturer.clone().unwrap_or_default(), mpn.clone()]
        } else if part.description.is_some() || matches!(part.kind.as_str(), "pushbutton" | "switch" | "pinheader") && part.footprint.is_some() {
            vec![part.kind.clone(), part.description.clone().unwrap_or_default(), part.footprint.clone().unwrap_or_default()]
        } else {
            vec!["component".into(), index.to_string()]
        };
        groups
            .entry(identity)
            .and_modify(|group| {
                group.designators.append(&mut part.designators);
                group.anonymous_quantity += part.anonymous_quantity;
                group.description = group.description.take().or_else(|| part.description.take());
                group.footprint = group.footprint.take().or_else(|| part.footprint.take());
                group.mpn = group.mpn.take().or_else(|| part.mpn.take());
                group.manufacturer = group.manufacturer.take().or_else(|| part.manufacturer.take());
                match (&group.price, part.price.take()) {
                    (None, price) => group.price = price,
                    (Some(first), Some(other)) if first.currency != other.currency || first.unit_price != other.unit_price => group.conflicting_prices = true,
                    _ => {}
                }
                for supplier in part.suppliers.drain(..) {
                    if !group.suppliers.contains(&supplier) {
                        group.suppliers.push(supplier);
                    }
                }
            })
            .or_insert(part);
    }
    groups
        .into_values()
        .enumerate()
        .map(|(index, mut part)| {
            part.designators.sort();
            if format == Format::BomCsv {
                part.designators.dedup();
            }
            let name = part.name();
            let quantity = part.designators.len() + part.anonymous_quantity;
            let (vendor, sku, purchase_url) = if part.suppliers.is_empty() {
                ("Unmatched Vendor".to_owned(), None, None)
            } else {
                let supplier = part.suppliers.remove(0);
                (supplier.vendor, supplier.sku, supplier.url)
            };
            let query = sku
                .as_deref()
                .or(part.mpn.as_deref())
                .map(str::to_owned)
                .unwrap_or_else(|| [Some(name.as_str()), part.footprint.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" "));
            let lookup_url = purchase_url.is_none().then(|| {
                let url = if vendor == "Mouser" { "https://www.mouser.com/c/?q=" } else { "https://www.digikey.com/en/products/result?keywords=" };
                format!("{url}{}", url_query(&query))
            });
            let price = if part.conflicting_prices { None } else { part.price };
            let cost = price.as_ref().and_then(|price| price.unit_price).map(|price| price * quantity as f64).filter(|cost| cost.is_finite());
            BuyItem {
                catalog_path: None,
                trust: None,
                catalog_match: None,
                id: format!("{}#{}", path.display(), index + 1),
                name,
                category: BuyCategory::Electronics,
                family: (!part.kind.is_empty()).then_some(part.kind),
                manufacturer: part.manufacturer,
                mpn: part.mpn,
                has_vendor: sku.is_some(),
                or_equal: None,
                vendor,
                sku,
                quantity,
                packs_to_order: None,
                min_order_qty: None,
                pack_qty: None,
                price,
                price_tiers: Vec::new(),
                tier_metadata: None,
                offer_index: 0,
                extended_cost: cost,
                order_cost: cost,
                purchase_url,
                lookup_url,
                footprint: part.footprint,
                designators: part.designators,
                unit_mass_g: None,
                mass_estimate: None,
                total_mass_g: None,
                instance_paths: Vec::new(),
                alternate_suppliers: part.suppliers,
                source: format.label().to_owned(),
                source_ref_in_definition: false,
                notes: part.conflicting_prices.then(|| "PCB source reports conflicting unit prices".to_owned()),
                design_notes: Vec::new(),
                shop_prep: None,
                cuts_mm: Vec::new(),
                purchase_hold: None,
                discontinued: None,
                ended_numbers: Vec::new(),
                stock_requirement: None,
                on_bench: None,
                image_url: None,
                status: (format == Format::Tsx).then(|| "provisional".to_owned()),
            }
        })
        .collect()
}

fn url_query(text: &str) -> String {
    use std::fmt::Write as _;
    let mut encoded = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

fn nonempty(value: &str) -> Option<&str> {
    let value = value.trim();
    (!value.is_empty()).then_some(value)
}

fn observed_price(amount: &str, currency: Option<&str>, observed_at: Option<String>) -> Option<ObservedPrice> {
    let (amount, currency) = match amount.trim().strip_prefix('$') {
        Some(amount) => (amount.trim(), currency.or(Some("USD"))),
        None => (amount.trim(), currency),
    };
    let price: f64 = amount.parse().ok()?;
    (price.is_finite() && price >= 0.0).then(|| ObservedPrice {
        currency: currency.unwrap_or_default().to_ascii_uppercase(),
        basis: PriceBasis::Each,
        unit_price: Some(price),
        pack_price: None,
        pack_qty: None,
        observed_at,
        note: currency.is_none().then(|| "Currency unspecified by PCB source".to_owned()),
    })
}

fn named_values<const N: usize>(values: [Option<String>; N]) -> Option<String> {
    let values = values.into_iter().flatten().collect::<Vec<_>>();
    (!values.is_empty()).then(|| values.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_contract_and_failed_checks_follow_the_electronics_summary() {
        let dir = std::env::temp_dir().join(format!("ink-bom-custom-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let json = dir.join("controller.circuit.json");
        let custom = dir.join("custom.json");
        let summary = dir.join("controller.board-summary.json");
        let spec = serde_json::json!({"width": 90, "height": 60});
        let hash = outline_hash(&spec).unwrap();
        fs::write(dir.join("board-contract.json"), "{}").unwrap();
        fs::write(&custom, spec.to_string()).unwrap();
        let mut data = serde_json::json!({"contractHash":hash, "contract":{"hash":hash, "spec":spec, "file":custom}});
        fs::write(&summary, data.to_string()).unwrap();
        assert_eq!(verified_build(&json).unwrap(), Some(data.clone()));
        fs::write(&custom, "{}").unwrap();
        assert!(verified_build(&json).unwrap_err().contains("board contract hash"));
        fs::remove_file(custom).unwrap();
        assert_eq!(verified_build(&json).unwrap(), Some(data.clone()));
        data["drc"] = serde_json::json!({"ok":false});
        fs::write(&summary, data.to_string()).unwrap();
        assert!(verified_build(&json).unwrap_err().contains("design rules"));
        data["contract"]["verdict"] = "fail".into();
        fs::write(&summary, data.to_string()).unwrap();
        assert!(verified_build(&json).unwrap_err().contains("board contract check failed"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_contracts_copper_weight_reaches_the_board_row() {
        let dir = std::env::temp_dir().join(format!("ink-bom-copper-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let json = dir.join("hot.circuit.json");
        fs::write(&json, r#"[{"type":"pcb_board","width":32,"height":18,"min_trace_width":0.1}]"#).unwrap();
        let row = |thermal: serde_json::Value| {
            let spec = serde_json::json!({"width": 32, "height": 18, "thermal": thermal});
            fs::write(dir.join("board-contract.json"), spec.to_string()).unwrap();
            let hash = outline_hash(&spec).unwrap();
            let summary =
                serde_json::json!({"ok": true, "contractHash": hash, "contract": {"verdict": "pass", "hash": hash, "spec": spec, "file": dir.join("board-contract.json")}});
            fs::write(dir.join("hot.board-summary.json"), summary.to_string()).unwrap();
            extract_pcb_inputs(&dir.join("box.ink"), std::slice::from_ref(&json), false).unwrap().fab_items.remove(0)
        };
        assert_eq!(row(serde_json::json!({"copperWeightOz": 2, "netCurrentsA": {"V24": 1.25}})).copper_oz, Some(2.0));
        assert_eq!(row(serde_json::json!({"netCurrentsA": {"V24": 1.25}})).copper_oz, None);
        fs::write(&json, r#"[{"type":"pcb_board","width":32,"height":18,"copper_weight_oz":1,"copper_oz":3}]"#).unwrap();
        assert_eq!(row(serde_json::json!({"copperWeightOz": 2})).copper_oz, Some(2.0));
        assert_eq!(row(serde_json::json!({})).copper_oz, Some(1.0));
        assert_eq!(row(serde_json::json!({"innerCopperWeightOz": 1})).inner_copper_oz, None, "two layers have no inner copper");

        // Inner copper, on a board that has inner layers: the contract's, else the board's own, else unsaid.
        let inner = |board: &str, thermal: serde_json::Value| {
            fs::write(&json, format!(r#"[{{"type":"pcb_board","width":32,"height":18,"num_layers":4{board}}}]"#)).unwrap();
            let row = row(thermal);
            (row.copper_oz, row.inner_copper_oz)
        };
        let own = r#","copper_weight_oz":1,"inner_copper_weight_oz":0.5"#;
        assert_eq!(inner(own, serde_json::json!({"innerCopperWeightOz": 2})), (Some(1.0), Some(2.0)));
        assert_eq!(inner(own, serde_json::json!({})), (Some(1.0), Some(0.5)));
        assert_eq!(inner("", serde_json::json!({"copperWeightOz": 2})), (Some(2.0), None));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ambiguous_leftover_exports_are_skipped_in_discovery() {
        let dir = std::env::temp_dir().join(format!("ink-bom-ambiguous-{}", std::process::id()));
        let pcb = dir.join("pcb");
        fs::create_dir_all(pcb.join("dist")).unwrap();
        for name in ["a.tsx", "b.tsx"] {
            fs::write(pcb.join(name), "<board width={12} height={8}/>").unwrap();
        }
        for name in ["circuit.json", "bom.csv", "dist/circuit.json"] {
            fs::write(pcb.join(name), "stray").unwrap();
            assert!(Input::new(&pcb.join(name)).is_err());
        }
        let result = extract_pcb_inputs(&dir.join("cad/main.ink"), &[], true).unwrap();
        assert_eq!(result.fab_items.len(), 2);
        assert!(result.fab_items.iter().all(|b| b.provisional));
        fs::remove_dir_all(dir).unwrap();
    }

    /// The voron-trident plan listed a board's parts to buy and offered them to its fab, and never said which.
    #[test]
    fn a_boards_components_say_they_are_bought_loose_and_are_counted_once() {
        let dir = std::env::temp_dir().join(format!("ink-bom-route-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let json = dir.join("toolhead.circuit.json");
        fs::write(
            &json,
            r#"[{"type":"pcb_board","width":20,"height":14},
                {"type":"source_component","name":"R1","ftype":"simple_resistor","resistance":"10k","supplier_part_numbers":{"jlcpcb":["C25744"]}},
                {"type":"source_component","name":"R2","ftype":"simple_resistor","resistance":"10k","supplier_part_numbers":{"jlcpcb":["C25744"]}},
                {"type":"source_component","name":"Y1","ftype":"simple_chip","manufacturer_part_number":"ABM8-8.000MHZ-B2-T"}]"#,
        )
        .unwrap();
        let pcb = extract_pcb_inputs(&dir.join("printer.ink"), std::slice::from_ref(&json), false).unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(pcb.buy_items.iter().map(|i| (i.vendor.as_str(), i.quantity)).collect::<Vec<_>>(), [("LCSC", 2), ("Unmatched Vendor", 1)]);
        let route = "Part of board toolhead, bought loose here: leave it out if the board's fab supplies and fits it";
        assert!(pcb.buy_items.iter().all(|i| i.notes.as_deref() == Some(route)), "{:?}", pcb.buy_items);

        let mut report = crate::types::BomReport { pcb_fab: pcb.fab_items, buy_by_vendor: crate::extract::vendor_groups(pcb.buy_items), ..Default::default() };
        let bare = crate::types::custom_fab::estimate_custom_fab_for_bom(&report).unwrap();
        assert!(bare.parts[0].basis.contains("components are separate lines to buy, not in this price"), "{}", bare.parts[0].basis);
        let packet = crate::types::BuildPacket::from_bom(&report);
        assert!(packet.vendors.iter().flat_map(|v| &v.items).all(|line| line.notes.iter().any(|n| n == route)));
        assert!(packet.fab_schedule[0].stock_spec.contains("3 components (2 unique), bought separately"));
        assert!(crate::render_markdown(&report).contains("If the fab supplies and fits them, leave those lines out"));
        assert!(crate::render_csv(&report).contains("bought separately"));

        // A board with no parts of its own has nothing to choose.
        report.pcb_fab[0].component_count = 0;
        report.buy_by_vendor.clear();
        assert!(!crate::render_markdown(&report).contains("leave those lines out"));
    }

    /// Bare pads and holes are the board's copper; four were lines to buy (smart collar dogfood).
    #[test]
    fn bare_copper_test_points_and_fiducials_are_no_parts() {
        let left = |parts: Vec<Part>, format| {
            let mut kept: Vec<String> = group_parts(parts, Path::new("board"), format).into_iter().flat_map(|i| i.designators).collect();
            kept.sort();
            kept
        };
        let (_, parts) = circuit::parse_circuit_json(
            r#"[{"type":"pcb_board","width":20,"height":14},
                {"type":"source_component","source_component_id":"a","name":"TP1","ftype":"simple_test_point","footprint_variant":"pad","supplier_part_numbers":{}},
                {"type":"pcb_component","source_component_id":"a","pcb_component_id":"pa"},
                {"type":"cad_component","pcb_component_id":"pa","footprinter_string":"smtpad_circle_d1.3"},
                {"type":"source_component","source_component_id":"b","name":"GND_PROBE","ftype":"simple_test_point"},
                {"type":"pcb_component","source_component_id":"b","pcb_component_id":"pb"},
                {"type":"cad_component","pcb_component_id":"pb","footprinter_string":"platedhole_d0.5"},
                {"type":"source_component","name":"FID1","ftype":"simple_fiducial"},
                {"type":"source_component","name":"TP2","ftype":"simple_test_point","manufacturer_part_number":"5019"},
                {"type":"source_component","name":"TP3","ftype":"simple_test_point","supplier_part_numbers":{"jlcpcb":["C238130"]}},
                {"type":"source_component","name":"TP4","ftype":"simple_test_point","footprint":"pinrow1"},
                {"type":"source_component","name":"TP5","ftype":"simple_chip","footprint":"soic8"},
                {"type":"source_component","name":"U1","ftype":"simple_chip"}]"#,
        )
        .unwrap();
        assert_eq!(left(parts, Format::CircuitJson), ["TP2", "TP3", "TP4", "TP5", "U1"]);
        let csv = csv::parse_bom_csv(concat!(
            "Comment,Designator,Footprint,LCSC Part #\n",
            "3V3,\"TP1,TP2\",TestPoint_Pad_D1.0mm,\n",
            "TestPoint,TP3,,\n",
            "Fiducial,FID1,Fiducial_1mm_Mask2mm,\n",
            "GND,TP4,TestPoint_Keystone_5015_Micro-Minature,\n",
            "GND,TP5,TestPoint_Pad_D1.0mm,C238130\n",
            "Keystone 5001,TP6,,\n",
            "Thermal pad,H1,Pad_10x10,\n",
        ));
        assert_eq!(left(csv.unwrap(), Format::BomCsv), ["H1", "TP4", "TP5", "TP6"]);
        let tsx = r#"<board width={12} height={8}><testpoint name="TP1" footprintVariant="pad" /><testpoint name="TP2" />
            <testpoint name="TP3" manufacturerPartNumber="5019" /></board>"#;
        assert_eq!(left(tsx::parse_tsx(tsx).unwrap().1, Format::Tsx), ["TP3"]);
    }

    #[test]
    fn auto_discovery_prefers_built_pcb_and_deduplicates_explicit_input() {
        let root = std::env::temp_dir().join(format!("ink-bom-pcb-test-{}", std::process::id()));
        let pcb = root.join("pcb");
        let ink = root.join("cad/window_shades.ink");
        let tsx = pcb.join("controller.tsx");
        let json = pcb.join("dist/circuit.json");
        fs::create_dir_all(parent(&json)).unwrap();
        fs::create_dir_all(parent(&ink)).unwrap();
        fs::write(&tsx, "<board width={12} height={8}><resistor name=\"R1\" resistance=\"10k\" /></board>").unwrap();
        fs::write(&json, r#"[{"type":"pcb_board","width":13,"height":9},{"type":"source_component","name":"R1","ftype":"simple_resistor","resistance":"10k"}]"#).unwrap();
        fs::write(pcb.join("controller-bom.csv"), "Comment,Designator,Footprint,LCSC Part #\n10k,R1,0603,C25804\n").unwrap();
        let output = extract_pcb_inputs(&ink, &[tsx, json], true);
        fs::remove_dir_all(&root).unwrap();

        let output = output.unwrap();
        assert_eq!(output.buy_items.len(), 1);
        assert_eq!(output.fab_items.len(), 1);
        assert_eq!(output.fab_items[0].name, "controller");
        assert_eq!(output.fab_items[0].width_mm, 13.0);
        assert_eq!(output.fab_items[0].component_count, 1);
        assert_eq!(output.buy_items[0].source, "pcb_circuit_json");
    }
}
