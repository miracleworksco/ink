//! CLI and Ink capability plugin binary for `ink buy`.
//!
//! Follows the uniform Ink capability contract (`--flag=value` and `--flag value`, `--json`,
//! `-h`/`--help`, `-V`/`--version`, exit codes `0` pass / `1` domain or network error / `2` usage).

mod args;
mod client;
mod custom;
mod export_names;

use serde::Serialize;
use serde_json::{Map, Value};
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::PathBuf;

use args::{Action, Cli, Parsed, USAGE, parse_args};
use custom::build_custom_requests;
use export_names::{ExportNames, TempExports, source_ink_file};

use client::Client;
use ink_buy::adapter::{AdapterContext, AuthStatus, OrderFormat, QuoteRequest, QuoteResponse, VendorDescriptor, VendorRegistry, VendorsSummary};
use ink_buy::bom::stock::{ShopProfile, load_shop_profile};
use ink_buy::bom::{BuildReportFormat, MachinedPart, PrintPart, export_ink_slice_to_dxf, export_ink_to_step, export_ink_to_stl, load_or_extract_bom, parse_bom_json};
use ink_buy::render::{export_order_files, render_handoff_markdown, render_order_build_packet_html, render_order_build_packet_markdown, render_order_packet_markdown};
use ink_buy::schema::{HandoffAction, PreflightStatus, ProcurementHandoff};
use ink_buy::{default_registry, plan_with_in_house_lines};

pub(crate) enum Fail {
    Usage(String),
    Run(String),
    /// Whoever reads stdout closed it (`ink buy ... | head`): nothing left to say, and no failure.
    Closed,
}

#[derive(Serialize)]
struct JsonEnvelope<T: Serialize> {
    command: &'static str,
    passed: bool,
    action: &'static str,
    #[serde(flatten)]
    payload: T,
    #[serde(skip_serializing_if = "Option::is_none")]
    files: Option<Map<String, Value>>,
}

/// `quote` / `preflight` JSON payload: the uniform handoff plus the credential state it ran under.
#[derive(Serialize)]
struct HandoffPayload<'a> {
    #[serde(flatten)]
    handoff: &'a ProcurementHandoff,
    auth_status: &'a AuthStatus,
}

#[derive(Serialize)]
struct ErrorEnvelope {
    command: &'static str,
    passed: bool,
    error: String,
    exit_code: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<&'static str>,
}

fn run(cli: Cli, out: &mut dyn Write) -> Result<i32, Fail> {
    let mut registry = default_registry();

    if let Some(name) = &cli.vendor
        && matches!(cli.action, Action::Plan | Action::Export)
    {
        registry.prefer_custom_vendor(name).map_err(Fail::Usage)?;
    }
    let use_profile = match cli.action {
        Action::Plan | Action::Export => cli.sku.is_none() || cli.bom_opts.bench_path.is_some(),
        Action::Preflight | Action::Quote => cli.vendor.is_none() && cli.sku.is_none(),
        Action::Vendors => false,
    };
    let profile = if use_profile && !cli.bom_opts.no_bench {
        let profile = load_shop_profile(cli.bom_opts.bench_path.as_deref()).map_err(Fail::Run)?;
        // Only an explicit preference can redirect an upload. Never guess from prose or a list of suppliers.
        registry.apply_sourcing_region(&profile.body);
        if cli.vendor.is_none()
            && let Some(name) = profile.body.lines().rev().find_map(|line| line.trim().strip_prefix("- Fabrication vendor: "))
        {
            registry.prefer_custom_vendor(name.trim()).map_err(Fail::Usage)?;
        }
        Some(profile)
    } else {
        None
    };

    match cli.action {
        Action::Vendors => run_vendors(&cli, &registry, out),
        Action::Plan | Action::Export => run_plan_or_export(&cli, &registry, profile.as_ref(), out),
        Action::Preflight | Action::Quote => run_preflight_or_quote(&cli, &registry, out),
    }
}

fn run_vendors(cli: &Cli, registry: &VendorRegistry, out: &mut dyn Write) -> Result<i32, Fail> {
    let catalog = registry.vendors_catalog();
    if cli.json {
        #[derive(Serialize)]
        struct VendorsPayload<'a> {
            schema_version: &'static str,
            summary: VendorsSummary,
            vendors: &'a [VendorDescriptor],
        }
        emit_json(
            out,
            &JsonEnvelope {
                command: "buy",
                passed: true,
                action: "vendors",
                payload: VendorsPayload { schema_version: catalog.schema_version, summary: catalog.summary, vendors: &catalog.vendors },
                files: None,
            },
        )?;
    } else {
        let rows: Vec<_> = catalog
            .vendors
            .iter()
            .map(|shop| {
                let labels = shop.capabilities.labels();
                let caps = if labels.is_empty() { "catalog links".to_owned() } else { labels.join(", ") };
                (shop.id, shop.display_name, caps, if shop.auth.required { "Ink sign-in" } else { "local" })
            })
            .collect();
        let id_width = rows.iter().map(|r| r.0.len()).max().unwrap_or(0).max(2) + 2;
        let width = rows.iter().map(|r| r.1.len()).max().unwrap_or(0).max(6) + 2;
        for (id, name, caps, access) in std::iter::once(("ID", "VENDOR", "CAPABILITIES".into(), "ACCESS")).chain(rows) {
            say(out, format_args!("{id:<id_width$}{name:<width$}{access:<14}{caps}\n"))?;
        }
        say(out, format_args!("{} shops and order formats. Local plans and files work without signing in. Live requests require an Ink account.\n", catalog.summary.total))?;
    }
    Ok(0)
}

fn run_plan_or_export(cli: &Cli, registry: &VendorRegistry, profile: Option<&ShopProfile>, out: &mut dyn Write) -> Result<i32, Fail> {
    let mut catalog = Vec::new();
    let mut fabrication = Vec::new();
    for name in &cli.live_vendors {
        let adapter = registry.find_by_name(name).ok_or_else(|| Fail::Usage(format!("unknown vendor {name:?}; run `ink buy vendors` to list supported adapters")))?;
        if !adapter.auth().required {
            return Err(Fail::Usage(format!("{name} supports only local file preparation.")));
        }
        if adapter.custom_processes().is_empty() {
            catalog.push(adapter.id());
        } else {
            fabrication.push(adapter.id());
        }
    }
    let client = (cli.live || cli.live_catalog || !cli.live_vendors.is_empty()).then(Client::connect).transpose()?;
    if let Some(client) = &client {
        for id in catalog.iter().chain(&fabrication) {
            if !client.supports(id) {
                return Err(Fail::Run(format!("The selected supplier {id} is unavailable through this Ink service.")));
            }
        }
    }
    let mut bom = if let Some(bom_src) = &cli.bom_input {
        if bom_src.as_os_str() == "-" {
            let mut raw = String::new();
            io::stdin().read_to_string(&mut raw).map_err(|e| Fail::Run(format!("failed to read BOM JSON from stdin: {e}")))?;
            parse_bom_json(&raw).map_err(|e| Fail::Run(format!("invalid BOM JSON on stdin: {e}")))?
        } else {
            if !bom_src.is_file() {
                return Err(Fail::Usage(format!("BOM file does not exist: {}", bom_src.display())));
            }
            let raw = std::fs::read_to_string(bom_src).map_err(|e| Fail::Run(format!("failed to read BOM JSON {}: {e}", bom_src.display())))?;
            let mut report = parse_bom_json(&raw).map_err(|e| Fail::Run(format!("invalid BOM JSON {}: {e}", bom_src.display())))?;
            for board in &mut report.pcb_fab {
                if !board.source_file.is_empty()
                    && !std::path::Path::new(&board.source_file).is_file()
                    && let Some(dir) = bom_src.parent()
                {
                    board.source_file = dir.join(&board.source_file).display().to_string();
                }
            }
            report
        }
    } else {
        let input = cli.input.as_deref().ok_or_else(|| Fail::Usage("missing input path".to_owned()))?;
        if !input.is_file() {
            return Err(Fail::Usage(format!("input file does not exist: {}", input.display())));
        }
        load_or_extract_bom(input, &cli.bom_opts).map_err(Fail::Run)?
    };
    let saved = cli.reads_saved_bom();
    if saved {
        cli.check_saved_bom(&bom).map_err(Fail::Usage)?;
    }
    // A saved BOM keeps its build count unless one is asked for. An explicit count must agree with
    // it or scale a 1-unit BOM, never be read as the default and dropped (`--units 1` on a
    // 101-unit BOM is refused like `--units 103`).
    if saved && (cli.bom_opts.no_bench || cli.bom_opts.bench_path.is_some()) {
        bom = bom.with_shop(profile, cli.units).map_err(Fail::Usage)?;
    } else if let Some(units) = cli.units {
        bom = ink_buy::bom::scale_bom_report(&bom, units).map_err(Fail::Usage)?;
    }
    let context = |all: bool, vendors: Vec<&'static str>| {
        let Some(client) = client.as_ref().filter(|_| all || !vendors.is_empty()) else { return AdapterContext::offline() };
        if all { client.context() } else { client.context().with_live_vendors(vendors) }
    };
    let cots_ctx = context(cli.live || cli.live_catalog, catalog);
    let mut custom_ctx = context(cli.live, fabrication);
    custom_ctx.export_bundle = cli.out_dir.is_some();
    // Workshop exclusions apply before creating exporters or invoking any adapter.
    let local = |process: &str| cli.in_house.iter().any(|p| p == process);
    let mut in_house = Vec::new();
    bom.cnc_laser.retain(|p| {
        use ink_buy::bom::FabProcess::*;
        if local(match p.process {
            CncMill | CncTurn => "cnc",
            LaserCut => "laser-cut",
            SheetMetal => "sheet-metal",
        }) {
            in_house.push(p.id.clone());
            false
        } else {
            true
        }
    });
    bom.print_3d.retain(|p| {
        if p.technology.as_deref().is_some_and(local) {
            in_house.push(p.id.clone());
            false
        } else {
            true
        }
    });
    let needs_cad = (custom_ctx.is_live() || cli.out_dir.is_some()) && (!bom.cnc_laser.is_empty() || !bom.print_3d.is_empty());
    let source_ink = needs_cad.then(|| source_ink_file(cli.input.as_deref(), &bom.source_file)).flatten();
    let mut packet = match &source_ink {
        Some(ink) => {
            // Export commands evaluate default params/time. Verify that exact revision
            // before sending any part, including for a saved report or stdin.
            if cli.input.as_deref() != Some(ink.as_path()) || cli.bom_opts.at_time_s.is_some() || !cli.bom_opts.params.is_empty() {
                let current = load_or_extract_bom(ink, &ink_buy::bom::BomInvokeOptions { target: bom.target.clone(), skip_volume: true, no_bench: true, ..Default::default() })
                    .map_err(Fail::Run)?;
                if bom.source_fingerprint.is_empty() || bom.source_fingerprint != current.source_fingerprint {
                    return Err(Fail::Run(
                        "Stale or unbound BOM: source, imports, target, parameters or time differ from CAD export, which is made from the file as it is saved. Make the list again from \
                         the file as it is now; to order at another parameter value, write that value in the file as its default first."
                            .into(),
                    ));
                }
            }
            let names = cli.out_dir.as_ref().map_or_else(|| ExportNames::new(&bom), |dir| ExportNames::bundle(&bom, dir));
            let slice = |part: &MachinedPart| -> Result<Option<PathBuf>, String> {
                // Without its own body there is nothing to export but the whole assembly.
                let Some(body) = part.body_target_name() else { return Ok(None) };
                let adapter = registry.resolve_custom_for_stock(
                    if part.process == ink_buy::bom::FabProcess::LaserCut {
                        ink_buy::adapter::CustomProcessKind::LaserCut
                    } else {
                        ink_buy::adapter::CustomProcessKind::SheetMetal
                    },
                    &part.material,
                    part.material_class.as_deref(),
                    &custom_ctx.available,
                );
                if part.sheet_cart_format() != Some("dxf") || adapter.is_some_and(|a| a.id() == "fabworks_mcp") {
                    let out = names.machined(part, "step")?;
                    return export_ink_to_step(ink, Some(body), &out).map(|()| Some(out)).map_err(|e| names.scrub(e));
                }
                let out = names.machined(part, "dxf")?;
                export_ink_slice_to_dxf(ink, Some(body), part.dxf_axis(), &out).map(|()| Some(out)).map_err(|e| names.scrub(e))
            };
            let mesh = |part: &PrintPart| -> Result<Option<PathBuf>, String> {
                let Some(body) = part.body_target_name() else { return Ok(None) };
                let out = names.printed(part, "stl")?;
                export_ink_to_stl(ink, Some(body), &out).map(|()| Some(out)).map_err(|e| names.scrub(e))
            };
            plan_with_in_house_lines(&bom, registry, &cots_ctx, &custom_ctx, Some(&slice), Some(&mesh), in_house)
        }
        None => plan_with_in_house_lines(&bom, registry, &cots_ctx, &custom_ctx, None, None, in_house),
    };
    let live_complete = client.as_ref().map(Client::plan_complete).transpose()?.unwrap_or(true);
    if cli.out_dir.is_none() {
        for h in &mut packet.custom_fabrication {
            if let HandoffAction::UploadBundle { files, .. } = &mut h.handoff {
                files.retain(|f| !f.exists || std::path::Path::new(&f.path).is_file());
            }
        }
    }
    let files = if cli.action == Action::Export {
        let mut files = export_order_files(&mut packet, cli.out_dir.as_deref(), cli.vendor_csv_dir.as_deref()).map_err(Fail::Run)?;
        if let (Some(out_dir), Some(rf)) = (&cli.out_dir, cli.report) {
            let content = match rf {
                BuildReportFormat::Markdown => render_order_build_packet_markdown(&packet, &bom),
                BuildReportFormat::Html => render_order_build_packet_html(&packet, &bom),
            };
            let report_path = out_dir.join(format!("build-packet.{}", rf.ext()));
            std::fs::write(&report_path, content).map_err(|e| Fail::Run(format!("failed to write {}: {e}", report_path.display())))?;
            files.insert(rf.file_key().to_owned(), Value::String(report_path.display().to_string()));
        }
        Some(files)
    } else {
        None
    };
    let passed = live_complete && packet.summary.preflight_failures == 0;
    if cli.json {
        emit_json(out, &JsonEnvelope { command: "buy", passed, action: cli.action.as_str(), payload: &packet, files })?;
    } else if let Some(rf) = cli.report
        && cli.out_dir.is_none()
    {
        let content = match rf {
            BuildReportFormat::Markdown => render_order_build_packet_markdown(&packet, &bom),
            BuildReportFormat::Html => render_order_build_packet_html(&packet, &bom),
        };
        say(out, format_args!("{content}"))?;
    } else {
        say(out, format_args!("{}", render_order_packet_markdown(&packet)))?;
        if let Some(fmap) = &files {
            let dest = cli.out_dir.as_ref().or(cli.vendor_csv_dir.as_ref()).unwrap();
            say(out, format_args!("\nWrote {} file(s) to {}\n", fmap.len(), dest.display()))?;
        }
        // The banner tops a long packet; repeat it last, where a terminal reader's eye lands.
        if let Some(headline) = packet.summary.incomplete_headline() {
            say(out, format_args!("\n{headline}.\n"))?;
        }
    }
    Ok(if passed { 0 } else { 1 })
}

fn run_preflight_or_quote(cli: &Cli, registry: &VendorRegistry, out: &mut dyn Write) -> Result<i32, Fail> {
    let adapter = cli
        .vendor
        .as_deref()
        .map(|name| registry.find_by_name(name).ok_or_else(|| Fail::Usage(format!("unknown vendor {name:?}; run `ink buy vendors` to list supported adapters"))))
        .transpose()?;
    if cli.live && adapter.is_some_and(|a| !a.auth().required) {
        return Err(Fail::Usage("This shop supports manual preparation only. Omit --live.".into()));
    }
    let client = cli.live.then(Client::connect).transpose()?;
    let ctx = client.as_ref().map_or_else(AdapterContext::offline, Client::context);
    let run = |adapter: &dyn OrderFormat, req: QuoteRequest<'_>, ctx: &AdapterContext<'_>| {
        if cli.action == Action::Preflight { adapter.preflight(&req, ctx) } else { adapter.quote(&req, ctx) }.map_err(Fail::Run)
    };

    let QuoteResponse { handoff, auth_status } = if let Some(sku) = &cli.sku {
        let adapter = adapter.ok_or_else(|| Fail::Usage("`quote --sku` requires `--vendor <NAME>` (e.g. wcp, andymark, mcmaster)".to_owned()))?;
        if !adapter.custom_processes().is_empty() {
            return Err(Fail::Usage(format!("vendor '{}' handles custom fabrication, not COTS --sku lookups", adapter.display_name())));
        }
        let vendor_name = adapter.canonical_vendors().first().copied().unwrap_or_else(|| adapter.display_name()).to_owned();
        let group = ink_buy::bom::VendorGroup {
            vendor: vendor_name.clone(),
            matched_vendor: true,
            line_count: 1,
            total_quantity: cli.qty,
            items: vec![ink_buy::bom::BuyItem {
                id: sku.clone(),
                name: cli.part_name.clone().unwrap_or_else(|| sku.clone()),
                vendor: vendor_name,
                has_vendor: true,
                sku: Some(sku.clone()),
                quantity: cli.qty,
                ..Default::default()
            }],
            ..Default::default()
        };
        run(adapter, QuoteRequest::cots(&group), &ctx)?
    } else {
        if let Some(adapter) = adapter.filter(|a| a.custom_processes().is_empty()) {
            return Err(Fail::Usage(format!("vendor '{}' handles COTS SKUs (pass --sku <SKU>), not custom fabrication preflight", adapter.display_name())));
        }
        let mut temps = TempExports(Vec::new());
        let (adapter, reqs) = build_custom_requests(cli, registry, adapter, &ctx.available, &mut temps)?;
        let offline_sheet = cli.vendor.is_none() && adapter.id() == "sendcutsend_preflight" && reqs.iter().any(|req| !ink_buy::adapter::metal_designation(&req.material));
        let ctx = if offline_sheet { AdapterContext::offline() } else { ctx };
        let req = match reqs.as_slice() {
            [one] => QuoteRequest::custom(one),
            many => QuoteRequest::custom_batch(many),
        };
        let mut response = run(adapter, req, &ctx)?;
        // Temporary model exports disappear on return. Only offer the user's own files for upload.
        if let HandoffAction::UploadBundle { files, instructions, .. } = &mut response.handoff.handoff {
            if offline_sheet {
                *instructions = "Stock not recognized as a metal designation. Offline only. Confirm the material with the shop or specify a vendor explicitly.".into();
            }
            files.retain(|f| !temps.0.contains(&PathBuf::from(&f.path)));
        }
        response
    };

    // A vendor that could not run without credentials did not quote or check anything.
    let passed = handoff.preflight.status != PreflightStatus::Fail && !auth_status.is_auth_required();
    if cli.json {
        let payload = HandoffPayload { handoff: &handoff, auth_status: &auth_status };
        emit_json(out, &JsonEnvelope { command: "buy", passed, action: cli.action.as_str(), payload, files: None })?;
    } else {
        say(out, format_args!("{}", render_handoff_markdown(&handoff)))?;
        if let AuthStatus::AuthRequired { message, .. } = &auth_status {
            say(out, format_args!("\n> **Credentials needed:** {message}\n"))?;
        }
    }
    Ok(if passed { 0 } else { 1 })
}

fn emit_json<T: Serialize>(out: &mut dyn Write, value: &T) -> Result<(), Fail> {
    let encoded = serde_json::to_string_pretty(value).map_err(|e| Fail::Run(e.to_string()))?;
    say(out, format_args!("{encoded}\n"))
}

/// Writes to stdout; a reader that closed it ends the run quietly (`Fail::Closed`), where
/// `print!` would panic.
fn say(out: &mut dyn Write, text: std::fmt::Arguments) -> Result<(), Fail> {
    out.write_fmt(text).and_then(|()| out.flush()).map_err(|e| if e.kind() == io::ErrorKind::BrokenPipe { Fail::Closed } else { Fail::Run(format!("writing stdout: {e}")) })
}

/// Runs `ink-buy ARGS...` (the arguments after the program name) and returns its exit code.
pub fn run_buy(args: &[String]) -> i32 {
    run_buy_os(args.iter().map(OsString::from).collect())
}

/// [`run_buy`] on the process's own arguments, which may not be UTF-8.
pub fn run_buy_os(raw_args: Vec<OsString>) -> i32 {
    run_buy_with_output(raw_args, &mut io::stdout())
}

/// Run the same CLI with a caller-provided standard output stream.
pub fn run_buy_with_output(raw_args: Vec<OsString>, out: &mut dyn Write) -> i32 {
    let wants_json = raw_args.iter().any(|a| a == "--json");

    match parse_args(raw_args) {
        Ok(Parsed::Help) => {
            let _ = say(out, format_args!("{USAGE}"));
            0
        }
        Ok(Parsed::Version) => {
            let _ = say(out, format_args!("ink-buy {}\n", env!("CARGO_PKG_VERSION")));
            0
        }
        Ok(Parsed::Run(cli)) => match run(cli, out) {
            Ok(code) => code,
            Err(Fail::Closed) => 0,
            Err(Fail::Usage(msg)) => {
                report_error(out, &msg, 2, wants_json);
                2
            }
            Err(Fail::Run(msg)) => {
                report_error(out, &msg, 1, wants_json);
                1
            }
        },
        Err(msg) => {
            report_error(out, &msg, 2, wants_json);
            2
        }
    }
}

fn report_error(out: &mut dyn Write, msg: &str, exit_code: u8, as_json: bool) {
    if as_json {
        let env = ErrorEnvelope { command: "buy", passed: false, error: msg.to_owned(), exit_code, code: client::error_code(msg) };
        if let Ok(encoded) = serde_json::to_string(&env) {
            let _ = say(out, format_args!("{encoded}\n"));
            return;
        }
    }
    eprintln!("error: {msg}");
}
