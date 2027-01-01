//! Where a record is bought when its `suppliers[]` say little: storefronts inferred from SKU
//! prefixes, URLs, and names, and the search page that finds the part when no product page is known.

use super::offer::{RecordPricing, parse_offer, text};
use super::{CatalogRecord, Offer, UNMATCHED_VENDOR, canonical_vendor};
use crate::types::BuyCategory;
use serde_json::{Map, Value};

/// Deterministic canonical product page URL for storefronts whose SKU directly addresses one
/// exact product page without opaque category/listing IDs. Never fabricates a SKU or guesses a slug.
pub(crate) fn canonical_product_url(vendor: &str, sku: &str) -> Option<String> {
    let trimmed = sku.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    match vendor {
        "McMaster-Carr" if trimmed.chars().all(|c| c.is_ascii_alphanumeric()) && trimmed.chars().any(|c| c.is_ascii_digit()) => {
            Some(format!("https://www.mcmaster.com/{trimmed}/"))
        }
        "Adafruit" if trimmed.len() >= 2 && trimmed.chars().all(|c| c.is_ascii_digit()) => Some(format!("https://www.adafruit.com/product/{trimmed}")),
        _ => None,
    }
}

/// Infer canonical storefront vendor from well-known SKU/MPN prefixes.
pub(crate) fn vendor_from_sku_prefix(sku: &str) -> Option<&'static str> {
    const PREFIXES: &[(&str, &str)] =
        &[("wcp-", "WestCoast Products"), ("rev-", "REV Robotics"), ("am-", "AndyMark"), ("ttb-", "The Thrifty Bot"), ("217-", "VEX Robotics"), ("mc-", "McMaster-Carr")];
    let l = sku.trim().to_ascii_lowercase();
    PREFIXES.iter().find(|(prefix, _)| l.starts_with(prefix)).map(|(_, vendor)| *vendor)
}

impl CatalogRecord {
    /// Deterministic search link when the record gives no direct product page (never a guessed SKU).
    pub fn lookup_url(&self) -> Option<String> {
        let offer = self.best_offer();
        if let Some(o) = offer
            && let Some(sku) = &o.sku
            && let Some(url) = storefront_search(&o.vendor, &encode(sku), false)
        {
            return Some(url);
        }
        let electronic = matches!(self.category(), BuyCategory::Electronics | BuyCategory::Sensor);
        if let Some(mpn) = &self.mpn {
            // A bare numeric/hyphen catalog number (Keystone `24383`, WAGO `221-500`, Qualtek `08132`)
            // matches thousands of unrelated parts; the maker's name makes the search find this one.
            let q = match &self.manufacturer {
                Some(m) if !mpn.chars().any(|c| c.is_ascii_alphabetic()) => encode(&format!("{m} {mpn}")),
                _ => encode(mpn),
            };
            return Some(if electronic { format!("https://www.digikey.com/en/products/result?keywords={q}") } else { format!("https://octopart.com/search?q={q}") });
        }
        if let Some(o) = offer
            && let Some(sku) = &o.sku
        {
            let query = if o.vendor == UNMATCHED_VENDOR { sku.clone() } else { format!("{} {sku}", o.vendor) };
            return Some(format!("https://octopart.com/search?q={}", encode(&query)));
        }
        let name = self.lookup_name.as_deref().or(self.name.as_deref())?;
        let q = encode(name);
        if let Some(url) = offer.and_then(|o| storefront_search(&o.vendor, &q, true)) {
            return Some(url);
        }
        Some(if electronic { format!("https://www.digikey.com/en/products/result?keywords={q}") } else { format!("https://www.mcmaster.com/products/?s={q}") })
    }
}

/// A storefront's own search page for `q`, a SKU or (`by_name`) a part name. Distributors and
/// catalogs are searched by SKU only; a name search there falls back to the generic search pages.
fn storefront_search(vendor: &str, q: &str, by_name: bool) -> Option<String> {
    Some(match vendor {
        "McMaster-Carr" if !by_name => format!("https://www.mcmaster.com/{q}/"),
        "McMaster-Carr" => format!("https://www.mcmaster.com/products/?s={q}"),
        "DigiKey" if !by_name => format!("https://www.digikey.com/en/products/result?keywords={q}"),
        "Mouser" if !by_name => format!("https://www.mouser.com/c/?q={q}"),
        "LCSC" if !by_name => format!("https://www.lcsc.com/search?q={q}"),
        "MISUMI" if !by_name => format!("https://us.misumi-ec.com/vona2/result/?Keyword={q}"),
        "OpenBuilds" if !by_name => format!("https://openbuildspartstore.com/search.php?search_query={q}"),
        "80/20" if !by_name => format!("https://8020.net/catalogsearch/result/?q={q}"),
        "CTR Electronics" if by_name => format!("https://store.ctr-electronics.com/search?q={q}"),
        "WestCoast Products" => format!("https://wcproducts.com/search?q={q}"),
        "REV Robotics" => format!("https://www.revrobotics.com/search.php?search_query={q}"),
        "AndyMark" => format!("https://www.andymark.com/search?q={q}"),
        "Adafruit" => format!("https://www.adafruit.com/search?q={q}"),
        "Seeed Studio" => format!("https://www.seeedstudio.com/catalogsearch/result/?q={q}"),
        "VEX Robotics" => format!("https://www.vexrobotics.com/catalogsearch/result/?q={q}"),
        _ => return None,
    })
}

/// Storefronts recognized from a URL (any of its host fragments), with the words a part's own name
/// or MPN must carry for that URL to name the part's storefront rather than, say, a datasheet host.
const STOREFRONT_URLS: &[(&str, &[&str], &[&str])] = &[
    ("WestCoast Products", &["wcproducts.com", "wcproducts.info"], &["westcoast", "wcp-"]),
    ("REV Robotics", &["revrobotics.com"], &["rev robotics", "rev-"]),
    ("AndyMark", &["andymark.com"], &["andymark", "am-"]),
    ("VEX Robotics", &["vexrobotics.com", "vexpro"], &["vex", "217-"]),
    ("Seeed Studio", &["seeedstudio.com"], &["seeed"]),
    ("Adafruit", &["adafruit.com"], &["adafruit"]),
    ("MISUMI", &["misumi-ec", "misumiusa"], &["misumi"]),
    ("OpenBuilds", &["openbuildspartstore.com"], &["openbuilds"]),
    ("80/20", &["8020.net"], &["80/20"]),
    ("SparkFun", &["sparkfun.com"], &["sparkfun"]),
    ("Pololu", &["pololu.com"], &["pololu"]),
    ("goBILDA", &["gobilda.com"], &["gobilda"]),
    ("ServoCity", &["servocity.com"], &["servocity"]),
    ("Thorlabs", &["thorlabs.com"], &["thorlabs"]),
    ("McMaster-Carr", &["mcmaster.com"], &["mcmaster"]),
    ("CTR Electronics", &["ctr-electronics.com"], &["ctr electronics", "ctre"]),
    ("Limelight", &["limelightvision"], &["limelight"]),
];

/// Manufacturers that operate direct-to-consumer online storefronts where their own MPN is their
/// storefront catalog SKU. Component OEMs sold via distributors (Same Sky, Molex, HIWIN, Omron,
/// Dialight, NSK, LDO Motors, KHK, etc.) and makers whose store SKUs differ from their MPNs
/// (CubeMars, T-Motor) are excluded so they only match when an explicit `suppliers[]` entry exists.
fn is_direct_storefront(canonical: &str) -> bool {
    matches!(
        canonical,
        "WestCoast Products"
            | "REV Robotics"
            | "AndyMark"
            | "VEX Robotics"
            | "MISUMI"
            | "OpenBuilds"
            | "80/20"
            | "Adafruit"
            | "Seeed Studio"
            | "SparkFun"
            | "Pololu"
            | "goBILDA"
            | "ServoCity"
            | "Thorlabs"
            | "CTR Electronics"
            | "Swerve Drive Specialties"
            | "The Thrifty Bot"
            | "ROBOTIS"
            | "Motedis"
            | "KB3D"
            | "igus"
            | "SDP/SI"
            | "Limelight"
            | "McMaster-Carr"
            | "DFRobot"
    )
}

/// True when `s` is a plausible single storefront SKU (no prose/spaces/parentheses/compound `+`,
/// and contains at least one digit so subassembly family names like `WCP-Swerve-X` are excluded).
fn is_valid_storefront_sku(s: &str) -> bool {
    let t = s.trim();
    !t.is_empty() && !t.chars().any(|c| c.is_whitespace() || matches!(c, '(' | ')' | '+' | ',' | ';')) && t.chars().any(|c| c.is_ascii_digit())
}

/// Extract a direct storefront vendor (and real SKU when explicitly recorded) from a catalog record
/// that omits `suppliers[]`. Never fabricates SKUs or prices, and never misattributes generic or
/// cross-referenced parts from unrelated `sources[]` entries.
pub(super) fn direct_storefront_offer(
    o: &Map<String, Value>,
    manufacturer: Option<&str>,
    mpn: Option<&str>,
    name: Option<&str>,
    path: Option<&str>,
    record_ctx: &RecordPricing<'_>,
) -> Option<Offer> {
    let name_l = name.unwrap_or("").to_ascii_lowercase();
    let mpn_l = mpn.unwrap_or("").to_ascii_lowercase();
    let stem = path.and_then(|p| std::path::Path::new(p).file_stem().and_then(|s| s.to_str())).unwrap_or("");
    let stem_l = stem.to_ascii_lowercase();

    // Generic placeholder/reference models are never tied to a single retail storefront.
    if name_l.contains("generic") || mpn_l.contains("generic") || stem_l.contains("generic") {
        return None;
    }

    let listing_sku = record_ctx.listing.and_then(|l| text(l, "ordering-sku").or_else(|| text(l, "listed-sku"))).filter(|s| is_valid_storefront_sku(s));
    let listing_url = record_ctx.listing.and_then(|l| text(l, "url"));
    let elec_url = o.get("electrical").and_then(Value::as_object).and_then(|e| text(e, "source-url"));
    let sources: Vec<&str> = o.get("sources").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();

    let vendor_from_url = |s: &str| -> Option<&'static str> {
        let l = s.to_ascii_lowercase();
        STOREFRONT_URLS.iter().find(|(_, hosts, _)| hosts.iter().any(|h| l.contains(h))).map(|(v, _, _)| *v)
    };

    // Only accept a storefront vendor inferred from a URL or `sources[]` when the part's own
    // name or MPN agrees with that vendor (prevents generic parts whose datasheet happens to be
    // hosted on SparkFun/Adafruit/Seeed from being misattributed).
    let hay = format!("{name_l} {mpn_l}");
    let name_agrees_with_vendor = |v: &str| STOREFRONT_URLS.iter().any(|(name, _, words)| *name == v && words.iter().any(|w| hay.contains(w)));

    // A source entry `PREFIX/rest` belongs to this record when `PREFIX` matches this record's own
    // stem or MPN (rejecting cross-part reference entries like `CTRE-MINION/source-3` on a REV motor).
    let own_source_vendor = |s: &str| -> Option<&'static str> {
        if let Some((prefix, _)) = s.split_once('/') {
            let p_l = prefix.to_ascii_lowercase();
            let matches_self = (!stem_l.is_empty() && p_l == stem_l) || (!mpn_l.is_empty() && p_l == mpn_l);
            if !matches_self {
                return None;
            }
        }
        vendor_from_url(s).filter(|v| name_agrees_with_vendor(v))
    };

    // 1. Explicit WCP distributor SKU stated as the part's own catalog suffix (e.g. `..., WCP-1522`
    // or `(WCP-1538)`) and corroborated in `sources[]`, excluding multi-part assemblies (`plus`/`tube with`).
    let is_compound = name_l.contains("tube with") || mpn_l.contains("plus") || mpn_l.contains('+');
    if !is_compound
        && let Some(sku) = extract_trailing_wcp_sku(name).filter(|sku| {
            let low = sku.to_ascii_lowercase();
            sources.iter().any(|s| s.to_ascii_lowercase().contains(&low))
        })
    {
        let mut synthetic = Map::new();
        synthetic.insert("supplier".into(), Value::String("WestCoast Products".into()));
        synthetic.insert("number".into(), Value::String(sku));
        return Some(parse_offer(&synthetic, record_ctx));
    }

    // 2. Direct-sale storefront from `manufacturer` (canonicalized).
    let mfr_canonical = manufacturer.map(canonical_vendor);
    let mut vendor: Option<String> = mfr_canonical.clone().filter(|v| is_direct_storefront(v));
    let mut inferred_sku: Option<String> = None;
    let vendor_from_mfr = vendor.is_some();

    // 3. Explicit MPN storefront prefix (checked BEFORE `sources[]` so comparison references never override!).
    if vendor.is_none()
        && let Some(m) = mpn
        && is_valid_storefront_sku(m)
    {
        if let Some(v) = vendor_from_sku_prefix(m).filter(|v| matches!(*v, "REV Robotics" | "WestCoast Products" | "AndyMark")) {
            vendor = Some(v.into());
            inferred_sku = Some(m.to_owned());
        } else if mpn_l.starts_with("limelight") && name_l.contains("limelight") {
            vendor = Some("Limelight".into());
            inferred_sku = Some(m.to_owned());
        } else if mpn_l.starts_with("ctre-") && name_l.contains("ctr electronics") {
            vendor = Some("CTR Electronics".into());
            inferred_sku = Some(m.to_owned());
        } else if mpn_l.starts_with("adafruit-") && name_l.contains("adafruit") {
            vendor = Some("Adafruit".into());
        }
    }

    // 4. Listing URL / direct URL / own-part `sources[]` provenance agreeing with name/MPN.
    if vendor.is_none() {
        vendor = listing_url
            .as_deref()
            .and_then(vendor_from_url)
            .filter(|v| name_agrees_with_vendor(v))
            .or_else(|| record_ctx.url.and_then(vendor_from_url).filter(|v| name_agrees_with_vendor(v)))
            .or_else(|| elec_url.as_deref().and_then(vendor_from_url).filter(|v| name_agrees_with_vendor(v)))
            .or_else(|| sources.iter().find_map(|s| own_source_vendor(s)))
            .map(str::to_owned);
    }

    // 5. Unambiguous storefront catalog prefixes in `name` backed by `sources[]` (e.g. `217-2699 VEXpro ...`, `CTR Electronics ...`, `AndyMark ...`).
    if vendor.is_none() && !sources.is_empty() {
        if name_l.contains("vexpro")
            && let Some(sku) = extract_vex_sku(name)
        {
            vendor = Some("VEX Robotics".into());
            inferred_sku = Some(sku);
        } else if name_l.starts_with("ctr electronics ") {
            vendor = Some("CTR Electronics".into());
        } else if name_l.starts_with("andymark ") {
            vendor = Some("AndyMark".into());
            // Use the file stem if it is an `am-####` SKU (never another manufacturer's MPN like Werma 206.300.00!).
            if stem_l.starts_with("am-") && is_valid_storefront_sku(stem) {
                inferred_sku = Some(stem.to_owned());
            }
        }
    }

    let vendor = vendor?;

    // Extract real storefront SKU & direct URL where unambiguously valid.
    // Never promote a different manufacturer's MPN as a distributor's SKU (e.g. Werma MPN on AndyMark RSL),
    // and never promote compound/prose/digitless MPNs (`"3056 + 3081"`, `"WCP-1703 (Right)"`, `"WCP-Swerve-X"`).
    let mpn_belongs_to_vendor = vendor_from_mfr || mfr_canonical.is_none() || mfr_canonical.as_deref() == Some(vendor.as_str());
    let mut sku = listing_sku.or(inferred_sku).or_else(|| mpn.filter(|m| mpn_belongs_to_vendor && is_valid_storefront_sku(m)).map(str::to_owned));
    let mut direct_url = listing_url;
    if vendor == "Adafruit" {
        if let Some(pid) = extract_adafruit_product_id(mpn, name) {
            sku = Some(pid.clone());
            if direct_url.is_none() {
                direct_url = Some(format!("https://www.adafruit.com/product/{pid}"));
            }
        } else if sku.as_deref().is_some_and(|s| s.to_ascii_uppercase().starts_with("ADAFRUIT-")) {
            // Do not emit an internal catalog slug like `ADAFRUIT-FOO` as a numeric Adafruit product SKU.
            sku = None;
        }
    }

    let mut synthetic = Map::new();
    synthetic.insert("supplier".into(), Value::String(vendor));
    if let Some(s) = sku {
        synthetic.insert("number".into(), Value::String(s));
    }
    if let Some(u) = direct_url {
        synthetic.insert("url".into(), Value::String(u));
    }
    Some(parse_offer(&synthetic, record_ctx))
}

/// Extract an explicit trailing or parenthesized `WCP-####` catalog SKU from `name`
/// (e.g. `"CTR Electronics CANivore (USB to CAN FD), WCP-1522"` or `"Vivid-Hosting VH-109 (WCP-1538)"`).
fn extract_trailing_wcp_sku(text: Option<&str>) -> Option<String> {
    let s = text?.trim();
    let start = s.rfind("WCP-")?;
    if start > 0 {
        let prev = s.as_bytes()[start - 1];
        if !matches!(prev, b' ' | b'(' | b',') {
            return None;
        }
    }
    let rest = &s[start + 4..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.len() < 3 {
        return None;
    }
    let tail = &rest[digits.len()..];
    // Must end cleanly (end of string, `)`, or `, ...`) — never truncate `WCP-1522-PK10` or mid-sentence prose.
    if !(tail.is_empty() || tail == ")" || tail.starts_with("),") || tail.starts_with(',')) {
        return None;
    }
    Some(format!("WCP-{digits}"))
}

/// Extract a VEXpro `217-XXXX` catalog number at the start of `name`.
fn extract_vex_sku(text: Option<&str>) -> Option<String> {
    let s = text?.trim();
    let rest = s.strip_prefix("217-")?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let tail = &rest[digits.len()..];
    (digits.len() >= 4 && (tail.is_empty() || tail.starts_with(' '))).then(|| format!("217-{digits}"))
}

/// Extract an Adafruit numeric product ID when encoded in BOTH MPN (`ADAFRUIT-...-6357`)
/// AND name (`Adafruit 6357` with clean word boundary).
fn extract_adafruit_product_id(mpn: Option<&str>, name: Option<&str>) -> Option<String> {
    let m = mpn?;
    let n = name?;
    if !m.to_ascii_uppercase().starts_with("ADAFRUIT-") {
        return None;
    }
    let tail = m.rsplit('-').next()?;
    if tail.len() < 2 || !tail.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let nl = n.to_ascii_lowercase();
    let needle = format!("adafruit {tail}");
    let pos = nl.find(&needle)?;
    let after = pos + needle.len();
    let right_ok = after == nl.len() || !nl.as_bytes()[after].is_ascii_alphanumeric();
    right_ok.then(|| tail.to_owned())
}

/// Percent-encode a URL query value.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}
