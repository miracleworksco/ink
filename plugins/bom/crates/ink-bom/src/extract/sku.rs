//! SKU-backed custom bodies: cut-to-length stock and bodies that name a catalog SKU, MPN, or
//! supplier, and same-prefix sibling records that list the length a part is drawn at.

use super::attrs::{Weight, attr_data, attr_text};
use super::index::{self, CatalogIndex};
use super::placed::attr_bool;
use super::{Extractor, Piece, Purchase, display_name, identity, piece};
use crate::catalog::{self, CatalogRecord};
use ink::lang::{Body, Item, Value};
use std::path::Path;
use std::rc::Rc;

/// The names that one product goes by, all from one place: a number is worth something only with the maker or shop it is of.
#[derive(Default)]
struct Named {
    sku: Option<String>,
    mpn: Option<String>,
    part_number: Option<String>,
    supplier: Option<String>,
    manufacturer: Option<String>,
    url: Option<String>,
}

impl Named {
    /// A placeholder still signals buying intent, but cannot identify a product.
    fn by(text: impl Fn(&str) -> Option<String>) -> Self {
        let one = |k: &str| text(k).filter(|s| !crate::types::missing_identifier(s));
        Named {
            sku: one("sku"),
            mpn: one("mpn"),
            part_number: one("part-number"),
            supplier: one("supplier").or_else(|| one("vendor")),
            manufacturer: one("manufacturer"),
            url: one("url").or_else(|| one("purchase-url")),
        }
    }

    fn number(&self) -> Option<&String> {
        self.sku.as_ref().or(self.mpn.as_ref())
    }
}

/// A manufacturer can distinguish two products that share a number. When the
/// request names both a SKU and an MPN, the choice must explain both numbers.
fn direct_product(mut products: Vec<index::Match>, maker: Option<&str>, sku: Option<&str>, mpn: Option<&str>) -> Result<Option<index::Match>, String> {
    if products.is_empty() {
        return Ok(None);
    }
    let mut matching = products.iter().enumerate().filter(|(_, (r, stem, _))| {
        maker.is_none_or(|m| r.made_by(m) || r.manufacturer.as_deref().is_some_and(|aliases| aliases.split(" / ").any(|a| a.trim().eq_ignore_ascii_case(m.trim()))))
            && sku.is_none_or(|s| stem.eq_ignore_ascii_case(s.trim()) || r.offers.iter().any(|o| o.sku.as_ref().is_some_and(|n| n.eq_ignore_ascii_case(s.trim()))))
            // A maker and one name may identify a catalog model (e.g. ties
            // HellermannTyton T18R). With a separate SKU the MPN must agree.
            && mpn.is_none_or(|s| {
                r.mpn.as_ref().is_some_and(|n| n.eq_ignore_ascii_case(s.trim()))
                    || (sku.is_none() && maker.is_some() && stem.eq_ignore_ascii_case(s.trim()))
            })
    });
    if let Some((k, _)) = matching.next()
        && matching.next().is_none()
    {
        return Ok(Some(products.swap_remove(k)));
    }
    let request =
        [("manufacturer", maker), ("SKU", sku), ("MPN", mpn)].into_iter().filter_map(|(label, value)| value.map(|v| format!("{label} {v}"))).collect::<Vec<_>>().join(", ");
    let mut choices: Vec<_> = products
        .iter()
        .filter_map(|(r, _, _)| {
            let path = Path::new(r.path.as_deref()?).with_extension("ink");
            let path = path.to_string_lossy().replace('\\', "/");
            let rel = path.rsplit_once("/parts/").map_or(path.as_str(), |(_, rel)| rel);
            Some(format!("parts/{rel} ({})", r.manufacturer.as_deref().unwrap_or("unknown maker")))
        })
        .collect();
    choices.sort_unstable();
    Err(format!("Cannot identify one product for {request}. Catalog choices include {}. Confirm the manufacturer and number or import the intended part.", choices.join(", ")))
}

impl Extractor<'_> {
    /// The catalog index, built on first use.
    fn catalog_index(&mut self) -> &CatalogIndex {
        self.catalog_index.get_or_insert_with(|| CatalogIndex::build(&self.dirs))
    }

    pub(super) fn sibling_length_offers(&mut self, record: &CatalogRecord, params: &[catalog::SizeParam]) -> Option<CatalogRecord> {
        if record.stock_length_mm.is_some() {
            return None;
        }
        let len = params.iter().find(|p| p.name == "length" && p.default.is_some_and(|d| (d - p.value).abs() > 1e-3))?;
        if params.iter().any(|p| p.name != "length" && p.default.is_some_and(|d| (d - p.value).abs() > 1e-3)) {
            return None;
        }
        if record.offers.iter().any(|o| o.sku.is_some() && o.length_mm.is_some_and(|m| (m - len.value).abs() <= 0.05)) {
            return None;
        }
        let nominal = len.default.or(record.nominal_length_mm)?;
        let stem = Path::new(record.path.as_deref()?).file_stem()?.to_str()?.to_ascii_lowercase();
        let x = stem.rfind('x')?;
        let stem_len: f64 = stem[x + 1..].parse().ok()?;
        if (stem_len - nominal).abs() > 0.05 {
            return None;
        }
        let prefix = &stem[..=x];
        let idx = self.catalog_index();
        let mut exact: Option<(f64, String)> = None;
        let mut longer: Vec<(f64, String)> = Vec::new();
        for key in idx.keys() {
            let Some(tail) = key.strip_prefix(prefix) else { continue };
            if !tail.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
                continue;
            }
            if !idx.json_files.contains_key(key) && idx.family_member(key).is_none() {
                continue;
            }
            let Ok(m) = tail.parse::<f64>() else { continue };
            if (m - len.value).abs() <= 0.05 {
                exact = Some((m, key.clone()));
            } else if m > len.value + 0.05 {
                longer.push((m, key.clone()));
            }
        }
        longer.sort_by(|a, b| a.0.total_cmp(&b.0));
        let candidates = exact.into_iter().chain(longer);
        for (m, key) in candidates {
            let Some((sib, _, _)) = self.lookup_catalog_sku(&key) else { continue };
            let mut offers: Vec<_> = sib.offers.into_iter().filter(|o| o.sku.is_some()).collect();
            if offers.is_empty() {
                continue;
            }
            for o in &mut offers {
                o.length_mm = o.length_mm.or(Some(m));
            }
            let mut out = record.clone();
            if (m - len.value).abs() <= 0.05 {
                out.path = sib.path;
            }
            out.offers.extend(offers);
            return Some(out);
        }
        None
    }

    /// Look up a SKU or file stem in individual records or `families.json` across `self.dirs`.
    /// Returns `(record, matched_stem, raw_json)`.
    pub(super) fn lookup_catalog_sku(&mut self, candidate: &str) -> Option<(CatalogRecord, String, serde_json::Value)> {
        let key = candidate.trim().to_ascii_lowercase();
        if key.is_empty() {
            return None;
        }
        let idx = self.catalog_index();
        let path = if let Some(paths) = idx.json_files.get(&key) {
            paths.first()?.1.clone()
        } else {
            let (_, dir, name) = idx.family_member(&key)?;
            dir.join(format!("{name}.ink"))
        };
        index::read(&path).ok().flatten()
    }

    /// The ready-made cable or lead that the catalog has as `maker`'s `number`, by the name of its file, which may have the maker
    /// before the number. One it has only as another maker's is held: which of them it is says whether to buy it or to cut it.
    pub(super) fn ready_made(&mut self, maker: &str, number: &str) -> Option<CatalogRecord> {
        let (maker, number) = (maker.trim(), number.trim());
        let mut names = Vec::new();
        extract_sku_candidates(number, true, &mut names);
        names.push(format!("{maker}-{number}"));
        let mut found: Vec<CatalogRecord> = names.iter().filter_map(|n| self.lookup_catalog_sku(n)).map(|r| r.0).filter(|r| r.cable_assembly).collect();
        if found.is_empty() {
            return None;
        }
        if let Some(k) = found.iter().position(|r| crate::types::missing_identifier(maker) || r.made_by(maker)) {
            return Some(CatalogRecord { cots: true, ..found.swap_remove(k) });
        }
        let own = found[0].manufacturer.as_deref().unwrap_or("a maker it does not name");
        let why = format!(
            "The design says {maker} makes {number}. The catalog has that number as a finished cable of {own}. Name the maker as the catalog does, or give the number of wire to cut."
        );
        Some(CatalogRecord {
            name: Some(format!("{maker} {number}")),
            manufacturer: Some(maker.to_owned()),
            mpn: Some(number.to_owned()),
            cable_assembly: true,
            cots: true,
            notes: vec![why.clone()],
            purchase_hold: Some(why),
            ..CatalogRecord::default()
        })
    }

    /// Belt sold by the length, of the pitch and width of the drive's open one.
    fn open_belt(&self, attrs: &[(String, Value)]) -> Option<String> {
        let drive = attr_data(attrs, "drive").filter(|d| d["member"] == "timing-belt" && d["closed"] == false)?;
        belt_by_the_length(&self.parts_table("pulley/open-belt.json")?, drive)
    }

    /// Layer 5: Custom-swept / cut-length stock bodies declaring a catalog SKU (`attr sku`, `attr mpn`,
    /// `attr stock`, `attr part-number`) or explicit buy/cut-stock/shop-prep intent (`attr process "buy"` /
    /// `"cut-stock"` / `"shop-prep"`, `attr buy true`, `attr supplier ...`).
    ///
    /// When `cut_stock_override` is true (body also carries an explicit fab process such as `"cnc"`),
    /// only reclassify when `attr stock` explicitly names a buyable COTS stock SKU AND describes
    /// simple cut-to-length / in-house shop prep (e.g. `TTB-0069 1/2 in rounded hex, cut 31.5 mm, ends tapped #10-32`).
    pub(super) fn resolve_stock_sku(&mut self, it: &Item, body: &Body, def: &str, cut_stock_override: bool) -> Option<Piece<Purchase>> {
        let attrs: Vec<(String, Value)> = it.attrs.iter().cloned().chain(body.attrs.iter().cloned()).collect();
        let text = |k: &str| attr_text(&attrs, k);
        let stock = text("stock");
        let stock_is_shop_prep = stock.as_deref().is_some_and(crate::fab::is_cut_stock_shop_prep_note);
        if cut_stock_override && !stock_is_shop_prep {
            return None;
        }

        let mut stock_candidates: Vec<String> = Vec::new();
        if let Some(st) = stock.as_deref() {
            extract_sku_candidates(st, false, &mut stock_candidates);
        }
        let stock_vendor_sku = stock_candidates.iter().find(|c| catalog::vendor_from_sku_prefix(c).is_some()).cloned();
        // What is bought is the body, or the stock it is made from: it is named by what the one says or by the other, never by both.
        let own = Named::by(text);
        let direct = !cut_stock_override && [own.sku.as_deref(), own.mpn.as_deref()].into_iter().flatten().any(|s| !s.trim().contains(char::is_whitespace));
        let bought = if cut_stock_override || own.number().is_none() && stock_vendor_sku.is_some() { Named { sku: stock_vendor_sku.clone(), ..Named::default() } } else { own };
        let Named { sku, mpn, part_number, supplier, manufacturer, url } = bought;
        let mut candidates: Vec<String> = Vec::new();
        if !cut_stock_override {
            if let Some(s) = sku.as_deref() {
                extract_sku_candidates(s, true, &mut candidates);
            }
            if let Some(m) = mpn.as_deref() {
                extract_sku_candidates(m, true, &mut candidates);
            }
        }
        let direct_count = if direct { candidates.len() } else { 0 };
        for c in &stock_candidates {
            if !candidates.iter().any(|e| e.eq_ignore_ascii_case(c)) {
                candidates.push(c.clone());
            }
        }
        // Stock prose is a lookup hint only. An unmatched token such as
        // GT2-6mm cannot stand in for an explicit part number.
        let mut part_candidates = Vec::new();
        if !cut_stock_override && let Some(pn) = part_number.as_deref() {
            extract_sku_candidates(pn, false, &mut part_candidates);
        }

        let weight = self.weight(it, Some(body));
        let body_mass = if let Weight::Mass(g) = weight { Some(g) } else { None };
        // A drive's member ((drive ...): a chain, a cable) states the mass of the piece it is, not of the stock it is cut from.
        let cut_piece = attrs.iter().any(|(k, _)| k == "drive");
        let solved_drive = attr_data(&attrs, "drive");
        // Check both explicit identifiers before accepting either. A body's maker
        // says nothing about who supplied its stock.
        let mut select = || {
            let mut products = Vec::new();
            for cand in &candidates[..direct_count] {
                products.extend(self.catalog_index().alternatives(&cand.to_ascii_lowercase())?);
            }
            direct_product(products, manufacturer.as_deref(), sku.as_deref(), mpn.as_deref())
        };
        let mut selected = match select() {
            Ok(product) => product,
            Err(reason) => {
                let name = text("name").or_else(|| text("description")).unwrap_or_else(|| display_name(def));
                let family = format!("held:{reason}");
                let rec = CatalogRecord { name: Some(name), mass_g: body_mass, cots: true, notes: vec![reason.clone()], purchase_hold: Some(reason), ..Default::default() };
                return Some(piece(family, def.to_owned(), true, Rc::new(rec), super::products::MPN_CONFLICT));
            }
        };
        // 5A: Match against real catalog records by SKU / MPN / stock / part-number token.
        for cand in candidates.iter().chain(&part_candidates) {
            if let Some((mut rec, stem, raw)) = selected.take().or_else(|| self.lookup_catalog_sku(cand)) {
                // A drive's member is the record only if the record is the belt or chain the drive closes on.
                let mismatch = solved_drive.as_ref().and_then(|d| drive_member_mismatch(d, &raw, &stem)).or_else(|| {
                    let shape = super::core(self.doc, body.shape);
                    let drawn = self.doc.closed_belt(shape, self.ctx);
                    if matches!(rec.family.as_deref(), Some("htd5-belt" | "htd5-pulley")) {
                        if text("material").is_some_and(|m| !identity::same_material(&raw, &m)) || !self.confirms_source(it, body, &rec, false) {
                            return Some(format!("The design's seller, number or material disagrees with {stem}."));
                        }
                        if drawn.is_none() && self.doc.contains_closed_belt(shape) {
                            return Some(format!("The edited loop cannot confirm the shape of {stem}."));
                        }
                    }
                    self.check_loop(body, &raw, drawn?).err()
                });
                if let Some(reason) = mismatch {
                    let drive = drive_info(&attrs);
                    let name = text("name").or_else(|| text("description")).or_else(|| drive.as_ref().and_then(|d| d.name.clone())).unwrap_or_else(|| display_name(def));
                    let rec = CatalogRecord {
                        name: Some(name),
                        lookup_name: drive.as_ref().and_then(|d| d.lookup_name.clone()),
                        family: drive.as_ref().and_then(|d| d.family.clone()),
                        mass_g: body_mass,
                        cots: true,
                        notes: vec![reason.clone()],
                        purchase_hold: Some(reason),
                        ..CatalogRecord::default()
                    };
                    let family = format!("held:{}", rec.ident().to_ascii_lowercase());
                    return Some(piece(family, def.to_owned(), true, Rc::new(rec), "attr_sku"));
                }
                let has_mass_params = raw.get("mass-params").is_some();
                // (Our file's name is a number to look it up by, never that of the maker a record names.)
                if rec.mpn.is_none() && rec.manufacturer.is_none() && raw.get("vendor-designation").is_none() {
                    rec.mpn = Some(stem.clone());
                }
                if let Some(m) = body_mass.filter(|_| !(cut_piece && rec.stock_length_mm.is_some())) {
                    rec.mass_g = Some(m);
                } else if has_mass_params || self.doc.density_by_mass(&it.attrs).is_some() {
                    // Parameterized cut-length catalog records store demo-length mass (e.g. 200 mm),
                    // which does not represent a custom-swept length unless the body states its own mass.
                    rec.mass_g = None;
                }
                if rec.offers.is_empty() && (supplier.is_some() || url.is_some()) {
                    let vendor = supplier.as_deref().map(catalog::canonical_vendor).unwrap_or_else(|| catalog::UNMATCHED_VENDOR.to_owned());
                    let offer_sku = sku.clone().or_else(|| rec.mpn.clone()).or_else(|| Some(stem.clone()));
                    let offer_url = url.clone().or_else(|| offer_sku.as_deref().and_then(|s| catalog::canonical_product_url(&vendor, s)));
                    rec.offers.push(catalog::Offer { vendor, sku: offer_sku, url: offer_url, ..catalog::Offer::default() });
                }
                rec.cots = true;
                let source = if cut_stock_override || stock_is_shop_prep { "attr_cut_stock" } else { "attr_sku" };
                return Some(piece(format!("sku:{}", stem.to_ascii_lowercase()), def.to_owned(), true, Rc::new(rec), source));
            }
        }

        // 5B: Explicit buy / cut-stock tag, solved `(drive ...)` member (timing belt, cable/tendon),
        // or known-vendor COTS stock SKU in `attr stock` without a catalog JSON record.
        let drive = drive_info(&attrs);
        let process_is_buy =
            text("process").is_some_and(|t| crate::fab::is_explicit_buy_process(&t)) || text("fabrication").is_some_and(|t| crate::fab::is_explicit_buy_process(&t));
        let explicit_buy = if cut_stock_override {
            stock_vendor_sku.is_some()
        } else {
            process_is_buy
                || attr_bool(self.doc, &attrs, "buy") == Some(true)
                || attr_bool(self.doc, &attrs, "cots") == Some(true)
                || attrs.iter().any(|(k, _)| matches!(k.as_str(), "sku" | "supplier" | "vendor"))
                || stock_vendor_sku.is_some()
                || drive.as_ref().is_some_and(|d| d.auto_buy)
        };
        if !explicit_buy {
            return None;
        }
        let primary_sku = sku.or_else(|| mpn.clone()).or_else(|| part_candidates.into_iter().next());
        let inferred_vendor = supplier.as_deref().map(catalog::canonical_vendor).or_else(|| primary_sku.as_deref().and_then(catalog::vendor_from_sku_prefix).map(str::to_owned));
        let offers = if primary_sku.is_some() || url.is_some() {
            let vendor = inferred_vendor.unwrap_or_else(|| catalog::UNMATCHED_VENDOR.to_owned());
            let offer_url = url.or_else(|| primary_sku.as_deref().and_then(|s| catalog::canonical_product_url(&vendor, s)));
            vec![catalog::Offer { vendor, sku: primary_sku.clone(), url: offer_url, ..catalog::Offer::default() }]
        } else {
            Vec::new()
        };
        let stock_base_name = stock_vendor_sku.as_ref().and(stock.as_deref()).map(stock_product_title).filter(|s| !s.is_empty());
        let name = text("name").or_else(|| text("description")).or(stock_base_name).or_else(|| drive.as_ref().and_then(|d| d.name.clone())).unwrap_or_else(|| display_name(def));
        let lookup_name = drive.as_ref().and_then(|d| d.lookup_name.clone());
        let mut notes = drive.as_ref().map(|d| d.notes.clone()).unwrap_or_default();
        if text("harness").is_some() && primary_sku.is_none() {
            notes.push(crate::types::NO_MAKER.to_owned());
        }
        let or_equal = primary_sku.is_none().then(|| self.open_belt(&attrs)).flatten();
        let rec = CatalogRecord {
            name: Some(name),
            lookup_name,
            or_equal,
            manufacturer,
            mpn,
            family: drive.as_ref().and_then(|d| d.family.clone()),
            standard: None,
            material: text("material").or_else(|| text("material-note")),
            mass_g: body_mass,
            cots: true,
            offers,
            notes,
            shop_prep: drive.as_ref().and_then(|d| d.shop_prep.clone()),
            ..CatalogRecord::default()
        };
        let family = format!("buy:{:?}", rec.key()).to_ascii_lowercase();
        let source = if cut_stock_override || stock_vendor_sku.is_some() || stock_is_shop_prep { "attr_cut_stock" } else { "attr_buy" };
        Some(piece(family, def.to_owned(), true, Rc::new(rec), source))
    }
}

/// Why the catalog record `sku` is not the member a solved drive closes on: a belt of another pitch,
/// width, tooth count or pitch length, or chain of another pitch. `None` when every size the record
/// states agrees with the drive. A record that states no size of the kind is not checked.
pub(super) fn drive_member_mismatch(drive: &serde_json::Value, raw: &serde_json::Value, sku: &str) -> Option<String> {
    let positive = |v: &serde_json::Value| v.as_f64().filter(|x| x.is_finite() && *x > 0.0);
    let solved = |k: &str| drive.get(k).and_then(positive);
    let stated = |k: &str| ["geometry", "dimensions"].iter().find_map(|g| raw.get(*g)?.get(k).and_then(positive));
    let differ = |a: f64, b: f64, tol: f64| (a - b).abs() > tol;
    let mut wrong = Vec::new();
    let (what, fix) = match drive.get("member").and_then(serde_json::Value::as_str)? {
        "timing-belt" => {
            if let (Some(r), Some(d)) = (stated("pitch"), solved("pitch"))
                && differ(r, d, 1e-6)
            {
                wrong.push(format!("{} mm pitch, the drive's {} mm", fmt_dim(r), fmt_dim(d)));
            }
            if let (Some(r), Some(d)) = (stated("width"), solved("width"))
                && differ(r, d, 1e-6)
            {
                wrong.push(format!("{} mm wide, the drive's {} mm", fmt_dim(r), fmt_dim(d)));
            }
            let closed = drive.get("closed").and_then(serde_json::Value::as_bool).unwrap_or(true);
            let loop_mm = solved("nominal_length").or_else(|| solved("length"));
            match (stated("teeth"), solved("teeth").filter(|_| closed)) {
                (Some(r), Some(d)) if r.round() != d.round() => wrong.push(format!("{} teeth, the drive's {}", r.round(), d.round())),
                (Some(_), Some(_)) => {}
                _ => {
                    let record_loop = stated("pitch-length").or_else(|| stated("teeth").zip(stated("pitch")).map(|(t, p)| t * p));
                    match (record_loop, loop_mm) {
                        // An open belt is cut from the record: it has to be long enough.
                        (Some(r), Some(d)) if !closed && r + 1e-6 < d => wrong.push(format!("{} mm long, the drive's cut {} mm", fmt_dim(r), fmt_dim((d * 10.0).round() / 10.0))),
                        (Some(r), Some(d)) if closed && differ(r, d, 0.5) => {
                            wrong.push(format!("{} mm pitch length, the drive's {} mm", fmt_dim(r), fmt_dim((d * 10.0).round() / 10.0)))
                        }
                        _ => {}
                    }
                }
            }
            ("belt", "Give it the SKU of the belt it closes on, or no SKU")
        }
        "chain" => {
            let record_pitch = stated("pitch").filter(|_| raw.get("family").and_then(serde_json::Value::as_str).is_some_and(|f| f.contains("chain")));
            if let (Some(r), Some(d)) = (record_pitch, solved("pitch"))
                && differ(r, d, 1e-6)
            {
                let standard = drive.get("standard").and_then(serde_json::Value::as_str).map(|s| format!(" ({s})")).unwrap_or_default();
                wrong.push(format!("{} mm pitch, the drive's {} mm{standard}", fmt_dim(r), fmt_dim(d)));
            }
            ("chain", "Give it the SKU of chain of its standard, or no SKU")
        }
        _ => return None,
    };
    (!wrong.is_empty()).then(|| format!("wrong_drive_member: {sku} is not the {what} this drive closes on: {}. {fix}.", wrong.join("; ")))
}

/// Procurement metadata derived from a solved `(drive ...)` body's `(attr drive ...)` record.
struct DriveInfo {
    family: Option<String>,
    name: Option<String>,
    /// Clean, searchable product query without per-instance cut lengths.
    lookup_name: Option<String>,
    shop_prep: Option<String>,
    notes: Vec<String>,
    /// Whether the drive member classifies as a bought component even without `(attr process "buy")`.
    auto_buy: bool,
}

fn fmt_dim(x: f64) -> String {
    if (x - x.round()).abs() < 1e-6 { format!("{}", x.round() as i64) } else { format!("{x}") }
}

/// The belt of `table` as wide as the drive's, and of its pitch.
fn belt_by_the_length(table: &serde_json::Value, drive: &serde_json::Value) -> Option<String> {
    let same = |b: &&serde_json::Value| ["pitch", "width"].iter().all(|k| b[k].as_f64().zip(drive[k].as_f64()).is_some_and(|(a, b)| (a - b).abs() < 1e-6));
    let belt = table["belts"].as_array()?.iter().find(same)?;
    Some(catalog::or_equal(belt["manufacturer"].as_str()?, belt["mpn"].as_str()?))
}

fn drive_info(attrs: &[(String, Value)]) -> Option<DriveInfo> {
    let drive = attr_data(attrs, "drive")?;
    let member = drive.get("member")?.as_str()?;
    let has_cut_attr = attrs.iter().any(|(k, _)| matches!(k.as_str(), "cut-length-mm" | "cut-length"));
    match member {
        "cable" => {
            let rope = drive.get("rope").and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty()).unwrap_or("wire rope");
            let diameter = drive.get("diameter").and_then(serde_json::Value::as_f64).filter(|d| d.is_finite() && *d > 0.0);
            let lookup = match diameter {
                Some(d) => format!("{rope} {} mm", fmt_dim(d)),
                None => rope.to_owned(),
            };
            Some(DriveInfo { family: None, name: None, lookup_name: Some(lookup), shop_prep: None, notes: Vec::new(), auto_buy: false })
        }
        "timing-belt" => {
            let pitch = drive.get("pitch").and_then(serde_json::Value::as_f64).filter(|x| x.is_finite() && *x > 0.0);
            let width = drive.get("width").and_then(serde_json::Value::as_f64).filter(|x| x.is_finite() && *x > 0.0);
            let closed = drive.get("closed").and_then(serde_json::Value::as_bool).unwrap_or(true);
            let teeth = drive.get("teeth").and_then(serde_json::Value::as_f64).filter(|x| x.is_finite() && *x > 0.0).map(|x| x.round() as u64);
            let nominal = drive.get("nominal_length").or_else(|| drive.get("length")).and_then(serde_json::Value::as_f64).filter(|x| x.is_finite() && *x > 0.0);
            let mut spec_parts = Vec::new();
            if let Some(p) = pitch {
                spec_parts.push(format!("{} mm pitch", fmt_dim(p)));
            }
            if let Some(w) = width {
                spec_parts.push(format!("{} mm wide", fmt_dim(w)));
            }
            let spec_csv = spec_parts.join(", ");
            let spec_space = spec_parts.join(" ");
            let (name, lookup, shop_prep, notes) = if closed {
                let size_label = match (teeth, nominal) {
                    (Some(t), Some(len)) => format!("{t}T ({} mm loop)", fmt_dim((len * 10.0).round() / 10.0)),
                    (Some(t), None) => format!("{t}T loop"),
                    (None, Some(len)) => format!("{} mm loop", fmt_dim((len * 10.0).round() / 10.0)),
                    (None, None) => "closed loop".to_owned(),
                };
                let name = if spec_csv.is_empty() { format!("Timing belt, {size_label}") } else { format!("Timing belt, {spec_csv}, {size_label}") };
                let lookup_size = match (teeth, nominal) {
                    (Some(t), _) => format!("{t}T "),
                    (None, Some(len)) => format!("{} mm ", fmt_dim((len * 10.0).round() / 10.0)),
                    (None, None) => String::new(),
                };
                let lookup = if spec_space.is_empty() { format!("{lookup_size}timing belt") } else { format!("{spec_space} {lookup_size}timing belt") };
                (name, lookup, None, Vec::new())
            } else {
                let cut = nominal.map(|x| (x * 1e3).round() / 1e3);
                let tail = match cut {
                    Some(c) => format!("open (cut {c:.1} mm)"),
                    None => "open".to_owned(),
                };
                let name = if spec_csv.is_empty() { format!("Timing belt, {tail}") } else { format!("Timing belt, {spec_csv}, {tail}") };
                let lookup = if spec_space.is_empty() { "open timing belt".to_owned() } else { format!("{spec_space} open timing belt") };
                let (shop_prep, notes) = match cut {
                    Some(c) if !has_cut_attr => (Some(format!("cut to {c} mm")), vec![format!("length {c} mm")]),
                    _ => (None, Vec::new()),
                };
                (name, lookup, shop_prep, notes)
            };
            Some(DriveInfo { family: Some("timing-belt".to_owned()), name: Some(name), lookup_name: Some(lookup), shop_prep, notes, auto_buy: true })
        }
        _ => None,
    }
}

/// Extract SKU / catalog-stem candidate tokens from a string attribute.
///
/// When `allow_short_whole` is true (e.g. explicit `attr sku` or `attr mpn`), a single non-whitespace
/// value is tried directly even if short/all-digits (e.g. `"608"`). Otherwise (e.g. prose
/// `attr part-number`), only SKU-shaped tokens (>= 4 chars, containing both an ASCII letter and an
/// ASCII digit, using only `[A-Za-z0-9-_./]`) are extracted.
fn extract_sku_candidates(raw: &str, allow_short_whole: bool, out: &mut Vec<String>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return;
    }
    let mut push = |s: &str| {
        if !out.iter().any(|e| e.eq_ignore_ascii_case(s)) {
            out.push(s.to_owned());
        }
    };
    if allow_short_whole && !trimmed.chars().any(char::is_whitespace) {
        push(trimmed);
    }
    for word in trimmed.split_whitespace() {
        let tok = word.trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | ':' | '"' | '\''));
        if tok.len() >= 4
            && tok.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
            && tok.chars().any(|c| c.is_ascii_alphabetic())
            && tok.chars().any(|c| c.is_ascii_digit())
            && !is_material_code(tok)
        {
            push(tok);
        }
    }
}

/// Alloy, temper, and grade designations (`6061-T6`, `5052-H32`, `17-4PH`, `C932`, `12L14`,
/// `Ti-6Al-4V`, `SAE-841`), which name a material in stock prose, never a vendor SKU.
fn is_material_code(tok: &str) -> bool {
    let t = tok.to_ascii_uppercase();
    let digits = |s: &str, lo: usize, hi: usize| (lo..=hi).contains(&s.len()) && s.chars().all(|c| c.is_ascii_digit());
    // Aluminium alloy with temper: 6061-T6, 6061-T6511, 5052-H32, 7075-T651, 6063-T5, 3003-O.
    if let Some((alloy, temper)) = t.split_once('-')
        && digits(alloy, 4, 4)
        && let Some(rest) = temper.strip_prefix(['T', 'H', 'O'])
        && (rest.is_empty() || digits(rest, 1, 4))
    {
        return true;
    }
    // Precipitation-hardening stainless: 17-4PH, 15-5PH, 13-8PH (with or without the dash).
    if let Some(base) = t.strip_suffix("PH")
        && base.chars().all(|c| c.is_ascii_digit() || c == '-')
        && base.chars().filter(char::is_ascii_digit).count() >= 2
    {
        return true;
    }
    // UNS copper (C932, C93200, C36000) and stainless (S30400) numbers.
    if let Some(n) = t.strip_prefix('C')
        && digits(n, 3, 5)
    {
        return true;
    }
    if let Some(n) = t.strip_prefix('S')
        && digits(n, 5, 5)
    {
        return true;
    }
    // Free-machining leaded steel (12L14, 11L17), sintered bronze (SAE-841), titanium grades.
    let b = t.as_bytes();
    (b.len() == 5 && digits(&t[..2], 2, 2) && b[2] == b'L' && digits(&t[3..], 2, 2))
        || t.strip_prefix("SAE").map(|n| n.trim_start_matches('-')).is_some_and(|n| digits(n, 2, 4))
        || matches!(t.as_str(), "TI-6AL-4V" | "TI6AL4V" | "42CRMO4" | "X5CRNI18-10" | "X2CRNIMO17-12-2")
}

fn stock_product_title(stock: &str) -> String {
    stock.split(',').next().unwrap_or(stock).trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alloy_tempers_are_never_sku_candidates() {
        let mut out = Vec::new();
        extract_sku_candidates("1.5 x 1.5 x 1/8 in 6061-T6 angle, cut and drilled", false, &mut out);
        assert!(out.is_empty(), "{out:?}");
        for code in ["6061-T6", "5052-H32", "7075-T651", "6063-T5", "17-4PH", "15-5ph", "C932", "C93200", "12L14", "SAE-841", "S30400", "Ti-6Al-4V"] {
            assert!(is_material_code(code), "{code}");
        }
        for sku in ["WCP-0764", "TTB-0094", "91595A458", "PTFE-2x4-100", "am-3896", "REV-41-1093", "217-2638", "C-1234X"] {
            assert!(!is_material_code(sku), "{sku}");
        }
        let mut out = Vec::new();
        extract_sku_candidates("WCP-0764 #25 roller chain, broken to length", false, &mut out);
        assert_eq!(out, vec!["WCP-0764".to_owned()]);
    }

    #[test]
    fn a_drive_member_sku_must_be_the_belt_or_chain_the_drive_closes_on() {
        use serde_json::json;
        // TTB-0472 as its family merges it: 92 teeth, 184 mm, 2 mm pitch, 6 mm wide.
        let ttb_0472 = json!({"family": "ttb-gt2-belts", "dimensions": {"pitch": 2, "pitch-length": 184, "width": 6, "teeth": 92}});
        let belt = |teeth: f64, width: f64| json!({"member": "timing-belt", "pitch": 2.0, "width": width, "closed": true, "teeth": teeth, "nominal_length": teeth * 2.0});
        assert_eq!(drive_member_mismatch(&belt(92.0, 6.0), &ttb_0472, "TTB-0472"), None);
        let wrong = drive_member_mismatch(&belt(140.0, 6.0), &ttb_0472, "TTB-0472").unwrap();
        assert_eq!(wrong, "wrong_drive_member: TTB-0472 is not the belt this drive closes on: 92 teeth, the drive's 140. Give it the SKU of the belt it closes on, or no SKU.");
        let both = drive_member_mismatch(&belt(140.0, 9.0), &ttb_0472, "TTB-0472").unwrap();
        assert!(both.contains("6 mm wide, the drive's 9 mm") && both.contains("92 teeth, the drive's 140"), "{both}");
        // An HTD 5M belt on a GT2 drive of its tooth count is still the wrong belt.
        let htd = json!({"geometry": {"teeth": 92, "pitch": 5, "pitch-length": 460, "width": 6}});
        assert!(drive_member_mismatch(&belt(92.0, 6.0), &htd, "HTD").unwrap().contains("5 mm pitch, the drive's 2 mm"));
        // A record of only a pitch length is read against the loop's.
        let by_length = json!({"geometry": {"pitch": 2, "pitch-length": 184}});
        assert_eq!(drive_member_mismatch(&belt(92.0, 6.0), &by_length, "L"), None);
        assert!(drive_member_mismatch(&belt(140.0, 6.0), &by_length, "L").unwrap().contains("184 mm pitch length, the drive's 280 mm"));
        // An open belt is cut from the record, so the record need only be long enough.
        let open = |mm: f64| json!({"member": "timing-belt", "pitch": 2.0, "width": 6.0, "closed": false, "nominal_length": mm});
        assert_eq!(drive_member_mismatch(&open(150.0), &ttb_0472, "TTB-0472"), None);
        assert!(drive_member_mismatch(&open(1644.531), &ttb_0472, "TTB-0472").unwrap().contains("184 mm long, the drive's cut 1644.5 mm"));
        // A record that states no size is not read.
        assert_eq!(drive_member_mismatch(&belt(140.0, 6.0), &json!({"name": "belt"}), "X"), None);

        // WCP-0764 is #25 chain: right on an ANSI 25 drive, wrong on an ANSI 35 one.
        let wcp_0764 = json!({"family": "chain-straight", "geometry": {"pitch": 6.35}});
        let chain = |pitch: f64, standard: &str| json!({"member": "chain", "pitch": pitch, "standard": standard, "links": 60.0});
        assert_eq!(drive_member_mismatch(&chain(6.35, "ANSI 25"), &wcp_0764, "WCP-0764"), None);
        assert_eq!(
            drive_member_mismatch(&chain(9.525, "ANSI 35"), &wcp_0764, "WCP-0764").unwrap(),
            "wrong_drive_member: WCP-0764 is not the chain this drive closes on: 6.35 mm pitch, the drive's 9.525 mm (ANSI 35). Give it the SKU of chain of its standard, or no SKU."
        );
        // A cable is not checked here.
        assert_eq!(drive_member_mismatch(&json!({"member": "cable", "diameter": 0.6}), &wcp_0764, "WCP-0764"), None);
    }

    #[test]
    fn drive_info_produces_clean_lookup_queries_and_open_belt_prep() {
        let drive = |v: serde_json::Value| vec![("drive".to_owned(), Value::Data(ink::lang::Data::new(v)))];
        let cable = drive_info(&drive(serde_json::json!({"member": "cable", "rope": "7x19 wire rope", "diameter": 0.6, "nominal_length": 148.426}))).unwrap();
        assert_eq!(cable.lookup_name.as_deref(), Some("7x19 wire rope 0.6 mm"));
        assert!(!cable.auto_buy);

        let closed = drive_info(&drive(serde_json::json!({"member": "timing-belt", "pitch": 2.0, "width": 6.0, "closed": true, "teeth": 280.0, "nominal_length": 560.0}))).unwrap();
        assert!(closed.auto_buy);
        assert_eq!(closed.family.as_deref(), Some("timing-belt"));
        assert_eq!(closed.name.as_deref(), Some("Timing belt, 2 mm pitch, 6 mm wide, 280T (560 mm loop)"));
        assert_eq!(closed.lookup_name.as_deref(), Some("2 mm pitch 6 mm wide 280T timing belt"));
        assert!(closed.shop_prep.is_none());

        let open = drive_info(&drive(serde_json::json!({"member": "timing-belt", "pitch": 2.0, "width": 6.0, "closed": false, "nominal_length": 1644.531}))).unwrap();
        assert!(open.auto_buy);
        assert_eq!(open.name.as_deref(), Some("Timing belt, 2 mm pitch, 6 mm wide, open (cut 1644.5 mm)"));
        assert_eq!(open.lookup_name.as_deref(), Some("2 mm pitch 6 mm wide open timing belt"));
        assert_eq!(open.shop_prep.as_deref(), Some("cut to 1644.531 mm"));
        assert_eq!(open.notes, vec!["length 1644.531 mm"]);
    }

    #[test]
    fn stock_belt_must_match_both_pitch_and_width() {
        let table = serde_json::json!({"belts": [
            {"manufacturer": "Acme", "mpn": "P5-W6", "pitch": 5, "width": 6},
            {"manufacturer": "Acme", "mpn": "P2-W9", "pitch": 2, "width": 9},
            {"manufacturer": "Acme", "mpn": "P2-W6", "pitch": 2, "width": 6}
        ]});
        let find = |pitch, width| belt_by_the_length(&table, &serde_json::json!({"pitch": pitch, "width": width}));
        assert_eq!(find(2, 6).as_deref(), Some("Acme P2-W6 or equal"));
        assert_eq!(find(2, 15), None);
        assert_eq!(find(3, 6), None);
    }
}
