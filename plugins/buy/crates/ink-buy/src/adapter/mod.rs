//! Local order preparation and the directory of supported live services.

mod auth;
mod batch;
pub mod handoff;
mod registry;
pub use crate::suppliers::Availability;
pub use auth::{AuthStatus, VendorAuth};
pub use batch::{merge_part_handoffs, tag_part};
pub use registry::{VENDORS_SCHEMA_VERSION, VendorRegistry, VendorsCatalog, VendorsSummary, metal_designation};

use std::path::PathBuf;

use serde::Serialize;

use crate::bom::VendorGroup;
use crate::schema::{ProcurementHandoff, Rung};
use crate::suppliers::Suppliers;

pub fn ascii_words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty())
}

pub fn aluminum(text: &str) -> bool {
    ascii_words(text).any(|w| {
        w.eq_ignore_ascii_case("aluminum")
            || w.eq_ignore_ascii_case("aluminium")
            || (w.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("al")) && (w.len() == 2 || w[2..].starts_with(|c: char| c.is_ascii_digit())))
    })
}

/// Aluminum tempers are part of the stock designation. Split a compact
/// designation such as AL5052H32 the same way as 5052-H32 and 5052 H32.
fn temper_code(word: &str) -> bool {
    word.eq_ignore_ascii_case("o")
        || (matches!(word.as_bytes().first(), Some(b'h' | b'H' | b't' | b'T')) && (2..=5).contains(&word.len()) && word[1..].bytes().all(|c| c.is_ascii_digit()))
}

pub fn designation_words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '.').filter(|w| !w.is_empty()).flat_map(|word| {
        let word = word.trim_end_matches('.');
        let bare = word.trim_start_matches(|c: char| c.is_ascii_alphabetic());
        let (grade, rest) = bare.split_at(bare.bytes().take_while(u8::is_ascii_digit).count());
        let compact = grade.len() == 4 && (temper_code(rest) || rest.is_empty() && aluminum(word));
        let tokens = if compact { [Some(grade), (!rest.is_empty()).then_some(rest)] } else { [Some(word), None] };
        tokens.into_iter().flatten()
    })
}

/// A note can also mention tools or fasteners. Only read a temper
/// next to the requested alloy or explicitly marked as a temper.
pub fn apply_aluminum_note(material: &mut String, note: &str) {
    let bare_alloy = {
        let mut words = designation_words(material);
        words.next().is_some_and(alloy_number) && words.all(temper_code)
    };
    if !aluminum(material) && !bare_alloy {
        return;
    }
    // A year or a dimension on its own in prose is not an alloy callout.
    if !sheet_grades(material).any(alloy_number) {
        let mut words = designation_words(note).peekable();
        while let Some(word) = words.next() {
            if alloy_number(word) && (words.peek().is_some_and(|w| temper_code(w)) || note.trim() == word) {
                material.push(' ');
                material.push_str(word);
                break;
            }
        }
    }
    let mut follows_grade = temper_code(note.trim());
    for word in designation_words(note) {
        if follows_grade && temper_code(word) && !sheet_tempers(material).any(|t| t.eq_ignore_ascii_case(word)) {
            material.push(' ');
            material.push_str(word);
        }
        follows_grade = word.eq_ignore_ascii_case("temper") || sheet_grades(material).any(|g| g.eq_ignore_ascii_case(word));
    }
}

pub fn sheet_tempers(text: &str) -> impl Iterator<Item = &str> {
    designation_words(text).filter(|word| temper_code(word))
}

/// The aluminum alloys that are strengthened by their temper, by number: without it, the strength is not said.
pub fn wrought_aluminum(word: &str) -> bool {
    const ALLOYS: [&str; 24] = [
        "1050", "1060", "1100", "2011", "2014", "2017", "2024", "2219", "3003", "3004", "5005", "5052", "5083", "5086", "5754", "6005", "6060", "6061", "6063", "6082", "6101",
        "7050", "7075", "7175",
    ];
    ALLOYS.contains(&word)
}

/// How a temper that is stretched flat after its heat treatment ends: T651 is T6, of the same strength.
const STRETCHED: [&str; 3] = ["51", "510", "511"];

/// The tempers there are. `T6555` is written as one, and is none.
pub fn known_temper(word: &str) -> bool {
    const STRAINED: [&str; 20] =
        ["h12", "h14", "h16", "h18", "h19", "h22", "h24", "h26", "h28", "h32", "h34", "h36", "h38", "h111", "h112", "h114", "h116", "h131", "h321", "h323"];
    const TREATED: [&str; 19] = ["t1", "t2", "t3", "t4", "t5", "t6", "t7", "t8", "t9", "t10", "t42", "t61", "t62", "t64", "t66", "t73", "t74", "t76", "t77"];
    let word = word.to_ascii_lowercase();
    word == "o"
        || word == "f"
        || STRAINED.contains(&&*word)
        || TREATED.contains(&&*word)
        || STRETCHED.iter().any(|end| word.strip_suffix(end).is_some_and(|t| TREATED.contains(&t)))
}

/// T651 is a T6 stretched flat, of the same strength. T62 is another temper.
pub fn one_temper(a: &str, b: &str) -> bool {
    let (a, b) = (a.to_ascii_uppercase(), b.to_ascii_uppercase());
    let stretched = |long: &str, short: &str| long.strip_prefix(short).is_some_and(|rest| rest.is_empty() || STRETCHED.contains(&rest));
    stretched(&a, &b) || stretched(&b, &a)
}

fn alloy_number(word: &str) -> bool {
    word.len() == 4 && word.bytes().all(|b| b.is_ascii_digit())
}

/// An aluminum alloy that a text names by its number, with no temper.
pub fn alloy_without_temper(text: &str) -> Option<&str> {
    let alloy = designation_words(text).find(|w| alloy_number(w))?;
    (sheet_tempers(text).next().is_none() && (aluminum(text) || wrought_aluminum(alloy) || designation_words(text).count() == 1)).then_some(alloy)
}

/// Grade numbers are requirements, not search hints. Keep decimals (e.g. 0.063 in)
/// out of grade matching, and allow common designations such as SS304 and AL5052.
pub fn sheet_grades(text: &str) -> impl Iterator<Item = &str> {
    let mut after_grade = false;
    designation_words(text).filter_map(move |word| {
        let numbered = after_grade && word.bytes().all(|b| b.is_ascii_digit());
        after_grade = word.eq_ignore_ascii_case("grade");
        let tail = word.trim_start_matches(|c: char| c.is_ascii_alphabetic());
        let prefix = &word[..word.len() - tail.len()];
        let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
        if numbered || (!prefix.is_empty() && digits > 0 && digits == tail.len() && matches!(prefix.to_ascii_lowercase().as_str(), "a" | "ar" | "g" | "mic")) {
            Some(word)
        } else if matches!(digits, 3 | 4) && tail[digits..].bytes().all(|b| b.is_ascii_alphabetic()) {
            Some(tail)
        } else {
            None
        }
    })
}

pub fn compatible_sheet(query: &str, stock: &str) -> bool {
    let words = |text: &str, word: &str| ascii_words(text).any(|w| w == word);
    ["stainless", "titanium", "copper", "brass", "mild", "spring"].iter().all(|w| !words(query, w) || words(stock, w))
        && (!aluminum(query) || aluminum(stock))
        && (!words(query, "steel") || words(query, "stainless") || (words(stock, "steel") && !words(stock, "stainless")))
        && (!aluminum(stock) || sheet_tempers(query).all(|t| sheet_tempers(stock).any(|s| s == t)))
        && sheet_grades(query).all(|grade| sheet_grades(stock).any(|g| g == grade))
}

/// Without a supplier tolerance allow the same nominal rounding as Fabworks.
/// Never treat a fixed fraction of an inch as rounding on thin shims.
pub fn nominal_sheet_allowance_in(stock_in: f64) -> f64 {
    (stock_in * 0.03).min(0.005)
}

/// Fabrication processes supported by custom manufacturing adapters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CustomProcessKind {
    SheetMetal,
    LaserCut,
    TubeLaser,
    #[serde(rename = "print_3d_fdm")]
    Print3dFdm,
    #[serde(rename = "print_3d_multi")]
    Print3dMulti,
    #[serde(rename = "print_3d_sla")]
    Print3dSla,
    #[serde(rename = "print_3d_sls")]
    Print3dSls,
    #[serde(rename = "print_3d_mjf")]
    Print3dMjf,
    CncMachining,
    Stamping,
    InjectionMolding,
}

impl CustomProcessKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::SheetMetal => "sheet_metal",
            Self::LaserCut => "laser_cut",
            Self::TubeLaser => "tube_laser",
            Self::Print3dFdm => "print_3d_fdm",
            Self::Print3dSla => "print_3d_sla",
            Self::Print3dSls => "print_3d_sls",
            Self::Print3dMjf => "print_3d_mjf",
            Self::Print3dMulti => "print_3d_multi",
            Self::CncMachining => "cnc_machining",
            Self::Stamping => "stamping",
            Self::InjectionMolding => "injection_molding",
        }
    }

    /// True for additive (3D printing) processes.
    pub fn is_print(&self) -> bool {
        matches!(self, Self::Print3dFdm | Self::Print3dMulti | Self::Print3dSla | Self::Print3dSls | Self::Print3dMjf)
    }
}

impl Serialize for CustomProcessKind {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// Request payload for custom fabrication preflight / quoting adapters (SendCutSend, OSH Cut, Slant 3D).
#[derive(Clone, Debug, Default, Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomFabRequest {
    #[serde(skip)]
    pub line_id: String,
    #[serde(skip)]
    pub part_name: String,
    pub process: Option<CustomProcessKind>,
    pub material: String,
    pub quantity: usize,
    /// Bounding envelope `[x, y, z]` in mm (sorted or axis-aligned).
    pub envelope_mm: [f64; 3],
    /// Only the formed body was measured. Its height is neither the gauge nor a blank dimension.
    #[serde(default)]
    pub formed_envelope: bool,
    /// Explicit sheet thickness in mm (if omitted, inferred from smallest envelope dimension).
    pub thickness_mm: Option<f64>,
    /// Number of bends (0 for flat cut parts).
    pub bend_count: usize,
    /// Smallest hole diameter in mm (if measured).
    pub min_hole_diameter_mm: Option<f64>,
    /// Smallest hole-to-edge distance in mm (if measured).
    pub min_hole_to_edge_mm: Option<f64>,
    /// Smallest web/bridge width in mm (if measured).
    pub min_bridge_mm: Option<f64>,
    /// Requested secondary services (e.g. `bending`, `tapping`, `countersinking`, `anodizing`, `powder`).
    pub services: Vec<String>,
    /// Optional CAD artifact path (`.dxf`, `.step`, `.stp`, `.stl`) to validate/upload.
    #[serde(skip)]
    pub cad_file: Option<PathBuf>,
    /// Filament color for FDM printing, or exact OSH Cut powder name or code.
    pub color: Option<String>,
    /// Measured solid volume in mm³ (from `ink bom`), when known.
    pub solid_volume_mm3: Option<f64>,
    /// How to make its file, where none is made yet.
    #[serde(skip)]
    pub make_file: Option<crate::bom::command::MakeFile>,
}

impl CustomFabRequest {
    pub fn identity(&self) -> &str {
        if self.line_id.is_empty() { &self.part_name } else { &self.line_id }
    }

    /// The measured blank when available, otherwise the body and whether it is formed.
    pub fn measured_envelope(part: &crate::bom::MachinedPart, thickness_mm: Option<f64>) -> ([f64; 3], bool) {
        match (part.flat_blank_mm, thickness_mm) {
            (Some([x, y]), Some(t)) if x.is_finite() && x > 0.0 && y.is_finite() && y > 0.0 => ([x, y, t], false),
            _ => (part.envelope_mm, part.process.is_sheet_or_laser() && !part.is_flat_sheet_part()),
        }
    }

    /// Resolve effective sheet thickness in mm: explicit thickness if set, else smallest positive envelope axis.
    pub fn effective_thickness_mm(&self) -> Option<f64> {
        if let Some(t) = self.thickness_mm.filter(|t| t.is_finite() && *t > 0.0) {
            return Some(t);
        }
        if self.formed_envelope {
            return None;
        }
        self.envelope_mm.into_iter().filter(|v| v.is_finite() && *v > 0.0).min_by(f64::total_cmp)
    }

    /// Resolve flat-pattern `(length_mm, width_mm)` as the two largest envelope dimensions.
    pub fn flat_dimensions_mm(&self) -> Option<(f64, f64)> {
        if self.formed_envelope {
            return None;
        }
        let mut dims: Vec<f64> = self.envelope_mm.into_iter().filter(|v| v.is_finite() && *v > 0.0).collect();
        dims.sort_by(|a, b| b.total_cmp(a));
        match dims.as_slice() {
            [a, b, ..] => Some((*a, *b)),
            _ => None,
        }
    }
}

/// A local plan has no service. Only an approved live action has one.
#[derive(Clone, Default)]
pub struct AdapterContext<'a> {
    pub suppliers: Option<&'a dyn Suppliers>,
    pub live_vendors: Option<Vec<&'static str>>,
    pub export_bundle: bool,
    pub available: Availability,
    pub(crate) list: Option<&'a crate::bom::BomReport>,
}

impl<'a> AdapterContext<'a> {
    pub fn offline() -> Self {
        Self::default()
    }

    pub fn live(suppliers: &'a dyn Suppliers, available: Availability) -> Self {
        Self { suppliers: Some(suppliers), available, ..Self::default() }
    }

    pub fn with_live_vendors(mut self, ids: Vec<&'static str>) -> Self {
        self.live_vendors = Some(ids);
        self
    }

    pub fn is_live(&self) -> bool {
        self.suppliers.is_some()
    }

    pub(crate) fn live_for(&self, id: &str) -> bool {
        self.is_live() && self.available.supports(id) && self.live_vendors.as_ref().is_none_or(|ids| ids.contains(&id))
    }

    pub(crate) fn for_vendor(&self, adapter: Option<&dyn OrderFormat>) -> Self {
        let mut context = self.clone();
        if !adapter.is_some_and(|a| self.live_for(a.id())) {
            context.suppliers = None;
        }
        context
    }

    pub(crate) fn for_plan<'t>(&'t self, list: &'t crate::bom::BomReport) -> AdapterContext<'t> {
        AdapterContext { list: Some(list), ..self.clone() }
    }
}

/// What a vendor sells (drives `ink buy vendors` grouping and agent discovery).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VendorCategory {
    SheetMetal,
    CncMachining,
    Print3d,
    PcbFab,
    ElectronicComponents,
    MechanicalCots,
    GeneralCatalog,
}

/// Structured capability flags for a registered vendor adapter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct VendorCapabilities {
    /// Checks geometry/material against the vendor's manufacturing rules before ordering.
    pub dfm_preflight: bool,
    pub budget_estimate: bool,
    /// Returns a live price for this exact part or SKU.
    pub live_quote: bool,
    /// Looks up live catalog prices and stock for COTS SKUs.
    pub catalog_price: bool,
    /// Builds an unpaid cart / hosted checkout link for a human to approve.
    pub draft_cart: bool,
    /// Emits a bulk order-pad paste buffer + CSV.
    pub bulk_order_pad: bool,
    /// Quotes several custom parts together in one vendor cart/quote (shared material & setup).
    pub batch_quote: bool,
}

impl VendorCapabilities {
    /// Canonical capability tags in fixed order.
    pub fn labels(self) -> Vec<&'static str> {
        [
            (self.dfm_preflight, "dfm-preflight"),
            (self.budget_estimate, "budget-estimate"),
            (self.live_quote, "live-quote"),
            (self.catalog_price, "catalog-price"),
            (self.draft_cart, "draft-cart"),
            (self.bulk_order_pad, "bulk-order-pad"),
            (self.batch_quote, "batch-quote"),
        ]
        .into_iter()
        .filter_map(|(on, label)| on.then_some(label))
        .collect()
    }
}

/// Declarative description of one adapter — serialized as-is by `ink buy vendors --json`.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct VendorDescriptor<A = VendorAuth> {
    pub id: &'static str,
    pub display_name: &'static str,
    pub rung: Rung,
    pub rung_label: &'static str,
    pub categories: &'static [VendorCategory],
    /// Canonical vendor names handled for COTS BOM groups (and `--vendor` lookup).
    pub canonical_vendors: &'static [&'static str],
    /// Custom fabrication processes this adapter can quote.
    pub processes: &'static [CustomProcessKind],
    pub capabilities: VendorCapabilities,
    pub auth: A,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub docs_url: Option<&'static str>,
    pub description: &'static str,
}

impl<A> VendorDescriptor<A> {
    /// Base descriptor with empty lists and no capabilities; adapters fill in the rest.
    pub const fn new(id: &'static str, display_name: &'static str, rung: Rung, description: &'static str, auth: A) -> Self {
        Self {
            id,
            display_name,
            rung,
            rung_label: rung.label(),
            categories: &[],
            canonical_vendors: &[],
            processes: &[],
            capabilities: VendorCapabilities {
                budget_estimate: false,
                dfm_preflight: false,
                live_quote: false,
                catalog_price: false,
                draft_cart: false,
                bulk_order_pad: false,
                batch_quote: false,
            },
            auth,
            endpoint: None,
            docs_url: None,
            description,
        }
    }
}

/// A PCB, COTS group, or custom parts for a vendor to check or quote.
/// A batch gets one combined quote where the vendor supports it.
#[derive(Clone, Copy, Debug)]
pub enum QuoteRequest<'a> {
    Pcb(&'a crate::bom::PcbFabItem),
    Cots(&'a VendorGroup),
    Custom(&'a CustomFabRequest),
    CustomBatch(&'a [CustomFabRequest]),
}

impl<'a> QuoteRequest<'a> {
    pub fn cots(group: &'a VendorGroup) -> Self {
        Self::Cots(group)
    }

    pub fn custom(req: &'a CustomFabRequest) -> Self {
        Self::Custom(req)
    }

    pub fn custom_batch(reqs: &'a [CustomFabRequest]) -> Self {
        Self::CustomBatch(reqs)
    }

    /// Standard error for an adapter that does not handle this kind of request.
    pub fn unsupported(&self, adapter_id: &str) -> String {
        match self {
            Self::Cots(_) => format!("adapter '{adapter_id}' does not handle COTS vendor groups"),
            Self::Pcb(_) | Self::Custom(_) | Self::CustomBatch(_) => format!("adapter '{adapter_id}' does not handle custom fabrication requests"),
        }
    }
}

/// The handoff from a preflight or quote and the credential state it was produced under.
#[derive(Clone, Debug, PartialEq, Serialize, serde::Deserialize)]
pub struct QuoteResponse {
    pub handoff: ProcurementHandoff,
    pub auth_status: AuthStatus,
}

impl QuoteResponse {
    /// Response from an adapter that needs no credentials.
    pub fn keyless(handoff: ProcurementHandoff) -> Self {
        Self { handoff, auth_status: AuthStatus::NotRequired }
    }
}

/// Local order formats and the signed-in supplier client share this interface.
///
/// Implement [`descriptor`](Self::descriptor) and [`quote`](Self::quote); everything else derives
/// from them. Adapters NEVER place orders or submit payment.
pub trait OrderFormat: Send + Sync {
    /// Static, declarative metadata (id, rung, categories, capabilities, auth, endpoints).
    fn descriptor(&self) -> VendorDescriptor;

    /// Produce a priced (or quote-required) handoff for a COTS group or custom part.
    fn quote(&self, req: &QuoteRequest<'_>, ctx: &AdapterContext<'_>) -> Result<QuoteResponse, String>;

    /// Run vendor DFM/spec checks. Defaults to [`quote`](Self::quote), whose handoff carries the
    /// preflight report; adapters with a cheaper check-only path override this.
    fn preflight(&self, req: &QuoteRequest<'_>, ctx: &AdapterContext<'_>) -> Result<QuoteResponse, String> {
        self.quote(req, ctx)
    }

    /// Whether the vendor makes custom parts in `material` by `process`. Defaults to yes (the
    /// quote itself refuses); vendors with a fixed material list say no up front, so automatic
    /// routing never sends a part to a shop that cannot make it.
    fn offers_material(&self, _process: CustomProcessKind, _material: &str) -> bool {
        true
    }

    /// Can batch Ink's flat DXFs and verified folded STEPs in the same draft cart.
    fn accepts_sheet_cart(&self) -> bool {
        false
    }

    fn id(&self) -> &'static str {
        self.descriptor().id
    }
    fn display_name(&self) -> &'static str {
        self.descriptor().display_name
    }
    fn rung(&self) -> Rung {
        self.descriptor().rung
    }
    fn canonical_vendors(&self) -> &'static [&'static str] {
        self.descriptor().canonical_vendors
    }
    fn custom_processes(&self) -> &'static [CustomProcessKind] {
        self.descriptor().processes
    }
    fn capabilities(&self) -> VendorCapabilities {
        self.descriptor().capabilities
    }
    fn auth(&self) -> VendorAuth {
        self.descriptor().auth
    }
    fn endpoint(&self) -> Option<&'static str> {
        self.descriptor().endpoint
    }
    fn docs_url(&self) -> Option<&'static str> {
        self.descriptor().docs_url
    }
    fn description(&self) -> &'static str {
        self.descriptor().description
    }

    /// [`quote`](Self::quote) for a consolidated COTS [`VendorGroup`], keeping only the handoff.
    fn handoff_cots(&self, group: &VendorGroup, ctx: &AdapterContext<'_>) -> Result<ProcurementHandoff, String> {
        self.quote(&QuoteRequest::Cots(group), ctx).map(|r| r.handoff)
    }

    /// [`quote`](Self::quote) for a custom fabrication request, keeping only the handoff.
    fn handoff_custom(&self, req: &CustomFabRequest, ctx: &AdapterContext<'_>) -> Result<ProcurementHandoff, String> {
        self.quote(&QuoteRequest::Custom(req), ctx).map(|r| r.handoff)
    }

    /// [`quote`](Self::quote) for several custom parts at once, keeping only the handoff.
    fn handoff_custom_batch(&self, reqs: &[CustomFabRequest], ctx: &AdapterContext<'_>) -> Result<ProcurementHandoff, String> {
        self.quote(&QuoteRequest::CustomBatch(reqs), ctx).map(|r| r.handoff)
    }
}

/// The one color CF PETG comes in: Slant 3D lists carbon-fibre PETG as PETG in this color.
pub const CF_COLOR: &str = "cf black";

/// Slant 3D's material (and implied color) for a requested material, matched on whole words so
/// `ABS plastic` is not PLA; `None` when Slant 3D does not print it (only PETG comes with carbon
/// fibre, nothing glass-filled). `PET-G` is PETG.
pub fn fdm_material(raw: &str) -> Option<(&'static str, Option<&'static str>)> {
    let lower = raw.trim().to_ascii_lowercase();
    let words: Vec<&str> = crate::adapter::ascii_words(&lower).collect();
    let has = |w: &str| words.contains(&w);
    let carbon = has("cf") || has("carbon");
    if has("gf") || has("glass") || has("unspecified") || words.is_empty() {
        None
    } else if has("petg") || words.concat() == "petg" {
        Some(("PETG", carbon.then_some(CF_COLOR)))
    } else if carbon {
        None
    } else if has("opm") {
        Some(("OPM", None))
    } else if has("pla") {
        Some(("PLA", None))
    } else {
        None
    }
}
