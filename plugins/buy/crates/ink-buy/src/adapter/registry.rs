//! Capability router and structured catalog for registered vendor adapters.

use serde::Serialize;

use super::{Availability, CustomProcessKind, OrderFormat, VendorDescriptor};
use crate::parts_ui::{canonical_vendor, slug};
use crate::schema::Rung;

/// Schema version for `ink buy vendors --json`.
pub const VENDORS_SCHEMA_VERSION: &str = "3.0.0";

/// Roll-up counts for `ink buy vendors`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct VendorsSummary {
    pub total: usize,
    pub rung_4: usize,
    pub rung_3: usize,
    pub rung_2: usize,
    pub rung_1: usize,
    pub auth_required: usize,
}

/// Authoritative structured catalog returned by `VendorRegistry::vendors_catalog`.
#[derive(Clone, Debug, Serialize)]
pub struct VendorsCatalog {
    pub schema_version: &'static str,
    pub summary: VendorsSummary,
    pub vendors: Vec<VendorDescriptor>,
}

/// Capability router that maps every vendor to its highest-rung adapter (falling back to Rung 1).
pub struct VendorRegistry {
    adapters: Vec<Box<dyn OrderFormat>>,
    fallback: Box<dyn OrderFormat>,
    pub(crate) region: Option<&'static str>,
    preferred: Option<&'static str>,
}

/// First adapter with the highest rung (registration order breaks ties, so established
/// adapters registered first keep priority).
fn highest_rung<'a>(it: impl Iterator<Item = &'a dyn OrderFormat>) -> Option<&'a dyn OrderFormat> {
    it.fold(None, |best: Option<&dyn OrderFormat>, a| match best {
        Some(b) if b.rung() >= a.rung() => Some(b),
        _ => Some(a),
    })
}

/// Direct quotes have no BOM. Accept explicit shop stock designations only.
/// Do not infer metal from a grade buried in an arbitrary product name.
pub fn metal_designation(material: &str) -> bool {
    let lower = material.trim().to_ascii_lowercase();
    if let Some((grade, gauge)) = lower.strip_prefix("alu").or_else(|| lower.strip_prefix("al")).and_then(|s| s.split_once('-'))
        && matches!(grade, "5052" | "6061" | "7075")
        && gauge.len() == 3
        && gauge.bytes().all(|b| b.is_ascii_digit())
    {
        return true;
    }
    let mut identified = false;
    for word in super::ascii_words(&lower) {
        match word {
            "aluminum" | "aluminium" | "steel" | "stainless" | "brass" | "copper" | "titanium" | "5052" | "6061" | "7075" | "304" | "316" | "1018" | "a36" | "ss304" | "ss316"
            | "al5052" | "al6061" => identified = true,
            "mild" | "carbon" | "sheet" | "plate" => {}
            _ if super::temper_code(word) => {}
            _ if ["al5052", "al6061", "al7075", "5052", "6061", "7075"].iter().any(|grade| word.strip_prefix(grade).is_some_and(super::temper_code)) => identified = true,
            _ => return false,
        }
    }
    identified
}

impl VendorRegistry {
    pub fn new(fallback: Box<dyn OrderFormat>) -> Self {
        Self { adapters: Vec::new(), fallback, region: None, preferred: None }
    }

    pub fn apply_sourcing_region(&mut self, body: &str) {
        let value = body.lines().rev().find_map(|line| line.trim().strip_prefix("- Sourcing region: "));
        self.region = ["United States", "Europe", "Asia / China", "Any"].into_iter().find(|r| Some(*r) == value.map(str::trim));
    }

    pub fn register(&mut self, adapter: Box<dyn OrderFormat>) {
        self.adapters.push(adapter);
    }

    /// The Rung 1 catalog fallback adapter.
    pub fn fallback(&self) -> &dyn OrderFormat {
        self.fallback.as_ref()
    }

    /// Select the highest-rung adapter matching a COTS vendor name, or fall back to Rung 1.
    pub fn resolve_cots(&self, vendor_name: &str) -> &dyn OrderFormat {
        let canonical = canonical_vendor(vendor_name);
        highest_rung(self.adapters.iter().map(Box::as_ref).filter(|a| a.canonical_vendors().iter().any(|v| v.eq_ignore_ascii_case(&canonical)))).unwrap_or(self.fallback.as_ref())
    }

    /// Resolve an adapter explicitly by id or vendor name (e.g. `sendcutsend`, `wcp`, `ssgmfg`),
    /// whether or not its credentials are configured.
    pub fn find_by_name(&self, query: &str) -> Option<&dyn OrderFormat> {
        let canonical = canonical_vendor(query);
        let q_norm = slug(query);
        highest_rung(self.adapters.iter().map(Box::as_ref).filter(|a| {
            let d = a.descriptor();
            d.id.eq_ignore_ascii_case(query)
                || d.display_name.eq_ignore_ascii_case(&canonical)
                || d.canonical_vendors.iter().any(|v| v.eq_ignore_ascii_case(&canonical))
                || d.id.replace('_', "").eq_ignore_ascii_case(&q_norm)
        }))
    }

    /// Prefer this shop for the processes it handles. Never silently switch shops if
    /// credentials are missing or its cart fails.
    pub fn prefer_custom_vendor(&mut self, name: &str) -> Result<(), String> {
        let adapter = self.find_by_name(name).ok_or_else(|| format!("unknown vendor {name:?}"))?;
        if adapter.custom_processes().is_empty() && adapter.id() != "jlcpcb" {
            return Err(format!("{name:?} does not handle custom fabrication"));
        }
        // Craftcloud can only price a single, independently uploaded model. A plan
        // must never pass off one model ID as several different parts.
        if adapter.id() == "craftcloud_api" {
            return Err("Craftcloud requires manual upload. Export each model and upload it at https://craftcloud3d.com/upload.".to_owned());
        }
        self.preferred = Some(adapter.id());
        Ok(())
    }

    pub(crate) fn prefers_jlcpcb(&self) -> bool {
        self.preferred == Some("jlcpcb")
    }

    fn preferred_for(&self, process: CustomProcessKind) -> Option<&dyn OrderFormat> {
        self.preferred.and_then(|id| self.find_by_name(id)).filter(|a| a.custom_processes().contains(&process))
    }

    /// The upload shop also handles sheets when a live cart export or quote fails.
    pub(crate) fn sheet_preflight(&self, process: CustomProcessKind) -> Option<&dyn OrderFormat> {
        self.preferred_for(process).or_else(|| {
            highest_rung(self.adapters.iter().map(Box::as_ref).filter(|a| {
                let d = a.descriptor();
                d.processes.contains(&process) && d.capabilities.dfm_preflight && !d.capabilities.live_quote && !d.capabilities.budget_estimate
            }))
        })
    }

    pub fn resolve_custom_for(&self, process: CustomProcessKind, available: &Availability) -> Option<&dyn OrderFormat> {
        self.resolve_custom(process, None, available)
    }

    /// Vendor choice depends on the process, stock and available credentials, never on
    /// whether the caller is about to export CAD or contact the vendor.
    pub fn resolve_custom_for_material(&self, process: CustomProcessKind, material: &str, available: &Availability) -> Option<&dyn OrderFormat> {
        self.resolve_custom_for_stock(process, material, metal_designation(material).then_some("metal"), available)
    }

    /// Saved reports without a stock class have no evidence for a metal cart.
    pub fn resolve_custom_for_stock(&self, process: CustomProcessKind, material: &str, class: Option<&str>, available: &Availability) -> Option<&dyn OrderFormat> {
        if matches!(process, CustomProcessKind::SheetMetal | CustomProcessKind::LaserCut) && class != Some("metal") {
            // SheetMetal also matches stamping shops that cannot handle arbitrary stock.
            return self.preferred_for(process).or_else(|| self.find_by_name("sendcutsend_preflight"));
        }
        self.resolve_custom(process, Some(material), available)
    }

    fn resolve_custom(&self, process: CustomProcessKind, material: Option<&str>, available: &Availability) -> Option<&dyn OrderFormat> {
        self.preferred_for(process).or_else(|| {
            highest_rung(self.adapters.iter().map(Box::as_ref).filter(|a| {
                let d = a.descriptor();
                d.id != "craftcloud_api" && d.processes.contains(&process) && available.enables(d.id) && material.is_none_or(|m| a.offers_material(process, m))
            }))
        })
    }

    /// Every registered adapter's descriptor plus the fallback (highest rung first, then by name).
    pub fn descriptors(&self) -> Vec<VendorDescriptor> {
        let mut rows: Vec<VendorDescriptor> = self.adapters.iter().chain(std::iter::once(&self.fallback)).map(|a| a.descriptor()).collect();
        rows.sort_by(|a, b| b.rung.cmp(&a.rung).then_with(|| a.display_name.to_ascii_lowercase().cmp(&b.display_name.to_ascii_lowercase())).then_with(|| a.id.cmp(b.id)));
        rows
    }

    /// The authoritative structured vendor catalog with rung/auth roll-up counts.
    pub fn vendors_catalog(&self) -> VendorsCatalog {
        let vendors = self.descriptors();
        let count = |r: Rung| vendors.iter().filter(|v| v.rung == r).count();
        let summary = VendorsSummary {
            total: vendors.len(),
            rung_4: count(Rung::Rung4),
            rung_3: count(Rung::Rung3),
            rung_2: count(Rung::Rung2),
            rung_1: count(Rung::Rung1),
            auth_required: vendors.iter().filter(|v| v.auth.required).count(),
        };
        VendorsCatalog { schema_version: VENDORS_SCHEMA_VERSION, summary, vendors }
    }
}
