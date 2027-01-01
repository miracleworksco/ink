//! Public routing information and local order instructions. A shop entry describes what
//! the user can request. It has no supplier protocol, address to call or credentials.
use crate::adapter::{
    AdapterContext, AuthStatus, CustomFabRequest, CustomProcessKind as Process, OrderFormat, QuoteRequest, QuoteResponse, VendorAuth, VendorCapabilities,
    VendorCategory as Category, VendorDescriptor, VendorRegistry,
    handoff::{budget_volume, fact, parts_facts, quote_required_parts},
    tag_part,
};
use crate::catalog::CatalogLinks;
use crate::schema::{MeasuredFact, PreflightReport, Rung};

struct Shop {
    descriptor: VendorDescriptor,
    manual_url: &'static str,
}

pub(crate) fn register(registry: &mut VendorRegistry) {
    use Category::*;
    use Process::{CncMachining as Mill, InjectionMolding, LaserCut, Print3dFdm, Print3dMjf, Print3dMulti, Print3dSla, Print3dSls, SheetMetal as Sheet, Stamping, TubeLaser};
    use Rung::*;
    let mut add = |id, names: &'static [&'static str], rung, categories, processes, capabilities, manual_url, description| {
        let descriptor = VendorDescriptor {
            canonical_vendors: names,
            categories,
            processes,
            capabilities,
            ..VendorDescriptor::new(id, names[0], rung, description, if id == "craftcloud_api" { VendorAuth::keyless("Manual upload only.") } else { VendorAuth::INK })
        };
        registry.register(Box::new(Shop { descriptor, manual_url }));
    };
    // Registration order breaks ties for automatic fabrication routing.
    let sheets = VendorCapabilities { dfm_preflight: true, live_quote: true, draft_cart: true, batch_quote: true, ..Default::default() };
    add(
        "oshcut_mcp",
        &["OSH Cut"],
        Rung4,
        &[SheetMetal],
        &[Sheet, LaserCut],
        sheets,
        "https://app.oshcut.com",
        "Check sheets and request a draft cart for flat DXFs and bent STEP files.",
    );
    add(
        "slant3d_mcp",
        &["Slant 3D"],
        Rung4,
        &[Print3d],
        &[Print3dFdm],
        VendorCapabilities { dfm_preflight: true, live_quote: true, ..Default::default() },
        "https://www.slant3d.com/quoter",
        "Check and quote an FDM print from an STL.",
    );
    add(
        "ssgmfg_mcp",
        &["SSG MFG"],
        Rung4,
        &[CncMachining, SheetMetal],
        &[Mill, Sheet, Stamping, InjectionMolding],
        VendorCapabilities { dfm_preflight: true, budget_estimate: true, ..Default::default() },
        "https://ssgmfg.com/build",
        "Estimate fabrication from dimensions and material. No file required.",
    );
    add("fabworks_mcp", &["Fabworks"], Rung4, &[SheetMetal], &[Sheet, LaserCut, TubeLaser], sheets, "https://www.fabworks.com", "Check and quote STEP files.");
    add(
        "craftcloud_api",
        &["Craftcloud"],
        Rung4,
        &[Print3d, CncMachining, SheetMetal],
        &[Print3dFdm, Print3dMulti, Print3dSla, Print3dSls, Print3dMjf, Mill, Sheet],
        VendorCapabilities::default(),
        "https://craftcloud3d.com/upload",
        "Upload files manually. Live quotes need a model linked to your account.",
    );
    for (id, names) in [("digikey_api", &["DigiKey"]), ("mouser_api", &["Mouser"])] {
        add(
            id,
            names,
            Rung4,
            &[ElectronicComponents],
            &[],
            VendorCapabilities { live_quote: true, catalog_price: true, ..Default::default() },
            "",
            "Check stock and quantity pricing by part number.",
        );
    }
    for (id, names) in [("shopify_wcp", &["WestCoast Products"]), ("shopify_andymark", &["AndyMark"])] {
        add(
            id,
            names,
            Rung3,
            &[MechanicalCots],
            &[],
            VendorCapabilities { catalog_price: true, draft_cart: true, ..Default::default() },
            "",
            "Check stock and pricing and prepare a cart link.",
        );
    }
    add(
        "sendcutsend_preflight",
        &["SendCutSend"],
        Rung2,
        &[SheetMetal],
        &[Sheet, LaserCut],
        VendorCapabilities { dfm_preflight: true, ..Default::default() },
        "https://app.sendcutsend.com",
        "Compare geometry and material with current cutting and bending limits. Upload manually.",
    );
}

impl Shop {
    fn prepare(&self, request: &QuoteRequest<'_>, ctx: &AdapterContext<'_>, preflight: bool) -> Result<QuoteResponse, String> {
        let d = self.descriptor;
        if let Some(suppliers) = ctx.suppliers.filter(|_| ctx.live_for(d.id)) {
            // A refused material or an oversized print must never trigger a CAD upload.
            let invalid_print = |p: &CustomFabRequest| !self.offers_material(Process::Print3dFdm, &p.material) || p.envelope_mm.iter().any(|&v| v > 220.0);
            let refused = d.id == "slant3d_mcp"
                && match request {
                    QuoteRequest::Custom(p) => invalid_print(p),
                    QuoteRequest::CustomBatch(ps) => ps.iter().any(invalid_print),
                    _ => false,
                };
            if !refused {
                return crate::suppliers::quote(suppliers, &d, request, preflight);
            }
        }
        let vendor = d.canonical_vendors[0];
        let mut handoff = match request {
            QuoteRequest::Cots(group) if d.capabilities.catalog_price => {
                let mut handoff = CatalogLinks.handoff_cots(group, ctx)?;
                handoff.rung = d.rung;
                handoff.adapter = d.id.to_owned();
                handoff.preflight = PreflightReport::unchecked(Vec::new());
                handoff
            }
            QuoteRequest::Custom(part) => self.manual(&[(*part).clone()])?,
            QuoteRequest::CustomBatch(parts) => self.manual(parts)?,
            _ => return Err(request.unsupported(d.id)),
        };
        // A manual packet doesn't require an account. Where no offline check is available,
        // flag the missing service instead of suggesting that a quote succeeded.
        let auth_status = if !ctx.available.supports(d.id) && matches!(d.id, "fabworks_mcp" | "digikey_api" | "mouser_api") {
            let status = AuthStatus::AuthRequired {
                signup_url: "https://inkbuild.com/account#keys".into(),
                message: if ctx.is_live() {
                    format!("{vendor} is unavailable through this Ink service. Use the manual instructions.")
                } else {
                    format!("Sign in to Ink to request a live {vendor} quote.")
                },
            };
            status.annotate(&mut handoff, d.id);
            status
        } else {
            AuthStatus::NotRequired
        };
        Ok(QuoteResponse { handoff, auth_status })
    }

    fn manual(&self, parts: &[CustomFabRequest]) -> Result<crate::schema::ProcurementHandoff, String> {
        let d = &self.descriptor;
        if parts.is_empty() || d.processes.is_empty() {
            return Err("Expected at least one fabrication part.".into());
        }
        let vendor = d.canonical_vendors[0];
        let mut facts = parts_facts(parts);
        let mut errors = Vec::new();
        let mut steps = Vec::new();
        for part in parts {
            let mut add_fact = |mut f: MeasuredFact| {
                if parts.len() > 1 {
                    f.value = tag_part(&part.part_name, &f.value);
                }
                facts.push(f);
            };
            if let Some(file) = &part.cad_file
                && !file.is_file()
            {
                return Err(format!("CAD file not found: {}", file.display()));
            }
            if d.id == "slant3d_mcp" {
                if !self.offers_material(Process::Print3dFdm, &part.material) {
                    add_fact(fact("requested_material", part.material.trim(), None, "request"));
                    errors.push(format!("Slant 3D does not print {}. Choose PLA, PETG, CF PETG or OPM, or another shop.", part.material));
                }
                if part.envelope_mm.iter().any(|&side| side > 220.0) {
                    errors.push(format!("{} exceeds the 220 mm build volume.", part.part_name));
                }
                if part.cad_file.is_none() {
                    let file = part.make_file.as_ref().map_or_else(|| crate::bom::command::file_named(&part.part_name, "stl"), |m| m.file.clone());
                    let material = crate::bom::command::shell_word(&part.material);
                    steps.push(format!(
                        "Run {}.",
                        crate::bom::markdown::code(&format!("ink buy quote --vendor slant3d --file {file} --material {material} --qty {} --live", part.quantity))
                    ));
                }
            }
            if d.id == "ssgmfg_mcp" {
                let process = part.process.unwrap_or(Process::CncMachining).as_str().replace('_', "-");
                if part.envelope_mm.iter().all(|&side| side.is_finite() && side > 0.0) {
                    add_fact(budget_volume(part));
                    let [x, y, z] = part.envelope_mm;
                    let material = crate::bom::command::shell_word(&part.material);
                    let flag = if process == "cnc-machining" { String::new() } else { format!(" --process {process}") };
                    let line = format!("ink buy quote --vendor ssgmfg{flag} --material {material} --dims {x}x{y}x{z} --qty {} --live", part.quantity);
                    steps.push(format!("Run {}.", crate::bom::markdown::code(&line)));
                }
                add_fact(fact("ssgmfg_process", process, None, "request"));
            }
        }
        let preflight = if errors.is_empty() { PreflightReport::unchecked(facts) } else { PreflightReport::from_checks(facts, Vec::new(), Vec::new(), errors) };
        let note = if d.auth.required {
            format!("No live quote. Review the {vendor} requirements. A live check uses your Ink account and `--live`.")
        } else {
            format!("Upload manually to {vendor} for a quote.")
        };
        Ok(quote_required_parts(d, vendor, parts, preflight, self.manual_url, &note, steps))
    }
}

impl OrderFormat for Shop {
    fn descriptor(&self) -> VendorDescriptor {
        self.descriptor
    }
    fn accepts_sheet_cart(&self) -> bool {
        self.id() == "oshcut_mcp"
    }

    fn offers_material(&self, _: Process, material: &str) -> bool {
        self.id() != "slant3d_mcp" || crate::adapter::fdm_material(material).is_some()
    }

    fn quote(&self, req: &QuoteRequest<'_>, ctx: &AdapterContext<'_>) -> Result<QuoteResponse, String> {
        self.prepare(req, ctx, false)
    }
    fn preflight(&self, req: &QuoteRequest<'_>, ctx: &AdapterContext<'_>) -> Result<QuoteResponse, String> {
        self.prepare(req, ctx, true)
    }
}
