//! The user's Shop Profile, as `ink bom` reads it: the `ink shop` store
//! plus matching, which marks the COTS lines the profile's on-hand Markdown already covers.

use std::env;
use std::path::Path;

use crate::{BenchMatch, BomBenchSummary, BomReport, BuyCategory, BuyItem};

// Share profile selection with `ink shop` and `ink bom` without linking the kernel.
#[path = "../../../../../kernel/crates/ink-cli/src/cli/shop/store.rs"]
#[allow(dead_code)]
mod shop_store;
pub use shop_store::*;

/// The active profile from the working directory (`explicit` first).
pub fn load_shop_profile(explicit: Option<&Path>) -> Result<ShopProfile, String> {
    load_active_shop_profile(explicit.and_then(Path::to_str), env::current_dir().ok().as_deref())
}

// ---------------------------------------------------------------- BOM matching

/// Headings whose lines say what is on hand (a line under no heading counts too); machines,
/// vendors and make/buy notes are preferences, never possession.
const ON_HAND: &[&str] = &["on-hand", "on hand", "stock", "inventory", "on-hand stock & hardware", "on hand stock & hardware", "on-hand stock", "on hand stock", "in stock"];

/// Each on-hand text line of the body, bullet markers dropped.
fn body_lines(body: &str) -> Vec<String> {
    let mut held = true;
    let mut out = Vec::new();
    for t in body.lines().map(str::trim) {
        if t.starts_with('#') {
            let heading = t.trim_start_matches('#').to_ascii_lowercase();
            held = ON_HAND.contains(&heading.trim());
        } else if held && !t.trim_start_matches(['-', '*', '+']).trim().is_empty() {
            out.push(t.strip_prefix(['-', '*', '+']).filter(|s| s.starts_with(char::is_whitespace)).unwrap_or(t).trim().to_owned());
        }
    }
    // Resolve ties between equally good entries independently of Markdown order.
    out.sort_unstable();
    out
}

/// `needle` in `hay` with no letter or digit either side.
fn has_token(hay: &str, needle: &str) -> bool {
    hay.match_indices(needle).any(|(i, _)| {
        let b = hay.as_bytes();
        (i == 0 || !b[i - 1].is_ascii_alphanumeric()) && b.get(i + needle.len()).is_none_or(|c| !c.is_ascii_alphanumeric())
    })
}

/// Thread sizes a line names: metric `m3`, `m2.5` and imperial `#10-32` (as `10-32`), `1/4-20`.
fn thread_tokens(line: &str) -> Vec<&str> {
    let b = line.as_bytes();
    let digits = |mut j: usize| {
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        j
    };
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        let boundary = i == 0 || !b[i - 1].is_ascii_alphanumeric();
        if boundary && b[i] == b'm' && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
            let mut j = digits(i + 1);
            if b.get(j) == Some(&b'.') && b.get(j + 1).is_some_and(u8::is_ascii_digit) {
                j = digits(j + 1);
            }
            out.push(&line[i..j]);
            i = j;
            continue;
        }
        let start = i + usize::from(b[i] == b'#');
        let mut j = digits(start);
        if boundary && j > start && (b[i] == b'#' || (b.get(j) == Some(&b'/') && digits(j + 1) > j + 1)) {
            if b[i] != b'#' {
                j = digits(j + 1);
            }
            if b.get(j) == Some(&b'-') && digits(j + 1) > j + 1 {
                out.push(&line[start..digits(j + 1)]);
                i = digits(j + 1);
                continue;
            }
        }
        i += 1;
    }
    out
}

/// `thread` in `hay` as a size: `m3` matches `m3x10`, `m3 `, `m3-0.5`, `m3×8`, not `m30`, `pm3`, `m3.5`.
fn has_thread(hay: &str, thread: &str) -> bool {
    let b = hay.as_bytes();
    hay.match_indices(thread).any(|(i, _)| {
        let after = i + thread.len();
        (i == 0 || (!b[i - 1].is_ascii_alphanumeric() && b[i - 1] != b'/'))
            && match b.get(after) {
                None => true,
                Some(b'x') => true,
                Some(b'.') => !b.get(after + 1).is_some_and(u8::is_ascii_digit),
                Some(c) => !c.is_ascii_alphanumeric() || hay[after..].starts_with("mm"),
            }
    })
}

/// A screw's length after its thread: `m3x10`, `m3 x 12`, `m3×0.5×10`, `m3-10`.
fn screw_length_mm(item: &str, thread: &str) -> Option<f64> {
    fn number(s: &str) -> Option<(f64, &str)> {
        let end = s.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(s.len());
        s[..end].parse::<f64>().ok().map(|v| (v, &s[end..]))
    }
    fn sep(s: &str) -> Option<&str> {
        s.trim_start().strip_prefix(['x', '-', '×']).map(str::trim_start)
    }
    item.match_indices(thread).find_map(|(i, _)| {
        let rest = sep(&item[i + thread.len()..])?;
        let (first, after) = number(rest)?;
        match sep(after).and_then(number) {
            Some((len, _)) if after.trim_start().starts_with(['x', '×']) => Some(len),
            _ => Some(first).filter(|v| *v >= 1.0),
        }
    })
}

const KINDS: [(&str, &[&str]); 6] = [
    ("insert", &["insert"]),
    ("standoff", &["standoff", "spacer"]),
    ("nut", &["nut"]),
    ("washer", &["washer"]),
    ("rivet", &["rivet"]),
    ("screw", &["screw", "shcs", "bhcs", "fhcs", "bolt"]),
];
const HEADS: [(&str, &[&str]); 3] = [
    ("socket", &["shcs", "socket head", "socket-head", "din 912", "din912", "iso 4762", "iso4762"]),
    ("button", &["bhcs", "button head", "button-head", "iso 7380", "iso7380"]),
    ("flat", &["fhcs", "flat head", "countersunk", "din 7991", "din7991", "iso 10642", "iso10642"]),
];

fn named<'a>(text: &str, table: &[(&'a str, &[&str])]) -> Vec<&'a str> {
    table.iter().filter(|(_, ws)| ws.iter().any(|w| text.contains(w))).map(|(k, _)| *k).collect()
}

/// A kit line covers a fastener when it names its thread and its kind (or only generic hardware
/// words), any head style it names agrees, and a screw's length is inside any `(a–b mm)` range.
fn kit_covers(line: &str, item: &str) -> bool {
    let Some(thread) = thread_tokens(line).into_iter().find(|t| has_thread(item, t)) else { return false };
    let kind = named(item, &KINDS).first().copied().unwrap_or("screw");
    let kinds = named(line, &KINDS);
    let generic = ["kit", "assortment", "fastener", "hardware"].iter().any(|w| line.contains(w));
    if !(kinds.contains(&kind) || (kinds.is_empty() && generic)) {
        return false;
    }
    if kind != "screw" {
        return true;
    }
    let (want, have) = (named(item, &HEADS), named(line, &HEADS));
    if !want.is_empty() && !have.is_empty() && !want.iter().any(|h| have.contains(h)) {
        return false;
    }
    mm_range(line).is_none_or(|(lo, hi)| screw_length_mm(item, thread).is_some_and(|l| l >= lo - 0.01 && l <= hi + 0.01))
}

fn words(text: &str) -> Vec<String> {
    const STOP: [&str; 14] = ["a", "an", "the", "and", "with", "for", "of", "in", "on", "to", "pc", "pcs", "pack", "set"];
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && !STOP.contains(w) && (w.len() > 1 || w.chars().all(|c| c.is_ascii_digit())))
        .map(str::to_owned)
        .collect()
}

/// Only prose separators delimit part numbers. Keep punctuation such as -, /, . and + in the code.
fn code_separator(c: char) -> bool {
    c.is_whitespace() || ",;:()[]{}\"'`".contains(c)
}

fn has_code(line: &str, code: &str) -> bool {
    line.match_indices(code).any(|(i, _)| line[..i].chars().next_back().is_none_or(code_separator) && line[i + code.len()..].chars().next().is_none_or(code_separator))
}

/// Name matching drops punctuation and single letters. Reject related codes before
/// that lossy comparison, including siblings such as CP32/M and CP32/S.
fn mentions_variant(line: &str, code: &str) -> bool {
    if line.contains(code) {
        return true;
    }
    let Some((stem, _)) = code.split_once(|c: char| !c.is_alphanumeric()) else { return false };
    if stem.is_empty() {
        return false;
    }
    line.split(code_separator).any(|word| {
        let Some(rest) = word.strip_prefix(stem) else { return false };
        // A bare stem must itself qualify as a code (e.g. CP32, but not a thread size like M3).
        rest.starts_with(|c: char| !c.is_alphanumeric()) || (rest.is_empty() && stem.chars().count() >= 4)
    })
}

// Supplier codes change with the order quantity. Only catalog-confirmed drop-ins
// share inventory. A numbered catalog member also identifies the part without a seller.
fn stock_codes(item: &BuyItem) -> impl Iterator<Item = (&'static str, &str)> {
    let member = item.catalog_path.as_deref().and_then(|p| Path::new(p).file_stem()?.to_str()).filter(|s| s.contains(|c: char| c.is_ascii_digit()));
    item.sku
        .as_deref()
        .into_iter()
        .map(|s| ("sku", s))
        .chain(item.alternate_suppliers.iter().filter(|a| a.interchangeable).filter_map(|a| a.sku.as_deref().map(|s| ("sku", s))))
        .chain(item.ended_numbers.iter().map(|s| ("sku", s.as_str())))
        .chain(item.mpn.as_deref().map(|s| ("mpn", s)))
        .chain(member.map(|s| ("catalog", s)))
        .map(|(kind, code)| (kind, code.trim()))
        .filter(|(_, code)| !crate::missing_identifier(code))
}

/// The on-hand line that covers one BOM line: its SKU or MPN, a fastener kit, its quoted name, or
/// every word of a short (2–5 word) name.
#[cfg(test)]
fn match_buy_item_in_shop(item: &BuyItem, shop: &ShopProfile) -> Option<BenchMatch> {
    Stock::new(shop).find(item)
}

fn find_match(item: &BuyItem, id: &str, lines: &[String]) -> Option<BenchMatch> {
    let hit = |text: &str, kind: &str| Some(BenchMatch { remaining: None, bench_id: id.to_owned(), bench_name: text.to_owned(), match_kind: kind.to_owned() });
    let codes: Vec<_> = stock_codes(item).filter(|(_, c)| c.chars().count() >= 4).map(|(kind, c)| (kind, c.to_ascii_lowercase())).collect();
    // An explicitly different SKU rules out even a shared MPN or quoted name.
    let incompatible: Vec<_> = item
        .alternate_suppliers
        .iter()
        .filter(|a| !a.interchangeable)
        .filter_map(|a| a.sku.as_deref())
        .filter(|s| !crate::missing_identifier(s))
        .map(|s| s.trim().to_ascii_lowercase())
        .collect();
    let eligible = lines.iter().filter(|text| !incompatible.iter().any(|code| has_code(&text.to_ascii_lowercase(), code)));
    for (kind, code) in &codes {
        if let Some(text) = eligible.clone().find(|t| has_code(&t.to_ascii_lowercase(), code)) {
            return hit(text, kind);
        }
    }
    let mut candidates = eligible.filter(|text| {
        let line = text.to_ascii_lowercase();
        !codes.iter().any(|(_, code)| mentions_variant(&line, code))
    });
    let blob = item.name.to_lowercase();
    let fastener = item.category == BuyCategory::Fastener || named(&blob, &KINDS).iter().any(|k| k != &"standoff") && !thread_tokens(&blob).is_empty();
    if fastener {
        return candidates.find(|t| kit_covers(&t.to_ascii_lowercase(), &blob)).and_then(|t| hit(t, "fastener_kit"));
    }
    let name = one_line(&item.name).to_lowercase();
    let tokens = words(&name);
    for text in candidates {
        let quoted = text.split(['"', '`']).skip(1).step_by(2).any(|q| one_line(q).to_lowercase() == name);
        let have = words(text);
        let all = (2..=5).contains(&tokens.len()) && tokens.iter().all(|t| have.iter().any(|w| w == t || *w == format!("{t}s") || *w == format!("{t}es")));
        if quoted || all {
            return hit(text, "on_hand");
        }
    }
    None
}

/// `5 x 111-01615` counts that SKU or MPN, as `5x` does, even where the name has a 5 (`101.6×2.5 mm`). Left unread: a catalog member,
/// which may come in several lengths, a code that is itself a size (`5 x 10x2`), a name that may state a pack (`2-Pack`), and
/// anything after the code but words of the name (`ties`): `2 used`, `two used`, `on loan` and `bin A` all wait for a plain count.
fn counts_code(line: &str, name: &str, item: &BuyItem) -> bool {
    const PACK: [&str; 16] = ["pack", "packs", "pk", "pc", "pcs", "piece", "pieces", "qty", "set", "sets", "pair", "pairs", "kit", "kits", "bag", "box"];
    let Some((count, rest)) = line.split_once(char::is_whitespace) else { return false };
    let Some(rest) = rest.trim_start().strip_prefix(['x', '×']).filter(|r| r.starts_with(char::is_whitespace)) else { return false };
    let size = |code: &str| code.trim_start_matches('m').chars().all(|c| c.is_ascii_digit() || ".,/x×".contains(c));
    let named = |word: &str| has_token(name, word) || word.strip_suffix('s').is_some_and(|one| has_token(name, one));
    let only_named = |after: &str| !after.contains(char::is_numeric) && after.split(code_separator).filter(|w| !w.is_empty()).all(named);
    !name.starts_with(count)
        && !PACK.iter().any(|w| has_token(name, w))
        && stock_codes(item)
            .filter(|(kind, _)| *kind != "catalog")
            .map(|(_, code)| code.to_ascii_lowercase())
            .filter(|code| code.chars().count() >= 4 && !size(code))
            .any(|code| rest.trim_start().strip_prefix(code.as_str()).is_some_and(|after| after.chars().next().is_none_or(code_separator) && only_named(after)))
}

/// Only count explicit whole units. Codes (608-2RS), lengths and prose are not counts.
fn units(line: &str, item: &BuyItem) -> Option<usize> {
    let mut words = line.split_whitespace();
    let first = words.next()?;
    let rest = words.next()?;
    if ["mm", "cm", "m", "in", "ft", "kg", "g", "packs", "pack", "boxes", "box", "of"].contains(&rest) {
        return None;
    }
    if let Some(n) = line.split_whitespace().last()?.strip_prefix('×') {
        return n.parse().ok();
    }
    if stock_codes(item).any(|(_, code)| code.eq_ignore_ascii_case(first)) {
        return None;
    }
    // A bare leading number can itself be part of the product name (608 bearing).
    let name = item.name.to_ascii_lowercase();
    if has_token(&name, first) && !counts_code(line, &name, item) {
        return None;
    }
    first.strip_suffix(['×', 'x']).unwrap_or(first).parse().ok()
}

fn usable_count(text: &str, kind: &str, item: &BuyItem) -> Option<usize> {
    let suspect = [
        "loose",
        "partial",
        "incomplete",
        "unusable",
        "damaged",
        "broken",
        "missing",
        "reserved",
        "scrap",
        "not",
        "no",
        "buy",
        "need",
        "order",
        "wanted",
        "out of stock",
        "sold",
        "depleted",
    ]
    .iter()
    .any(|w| has_token(text, w));
    units(text, item).filter(|&n| n > 0 && !suspect && kind != "fastener_kit")
}

/// A plain number, whose commas may only group thousands (`1,234.50`). Any other comma may be a
/// decimal one (`0,49`), so the number is not read.
pub fn plain_number(s: &str) -> Option<f64> {
    if !s.starts_with(|c: char| c.is_ascii_digit() || c == '.') || !s.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | ',')) {
        return None;
    }
    let whole = s.split('.').next()?;
    if s.contains(',') {
        let mut groups = whole.split(',');
        let first = groups.next()?;
        if s[whole.len()..].contains(',') || !(1..=3).contains(&first.len()) || first.starts_with('0') || !groups.all(|g| g.len() == 3) {
            return None;
        }
    }
    s.replace(',', "").parse::<f64>().ok().filter(|x| x.is_finite())
}

/// `1,234` is 1234 to one seller and 1.234 to another. Only a decimal point after it settles which.
pub fn ambiguous_comma(s: &str) -> bool {
    s.contains(',') && !s.contains('.')
}

/// Whole steps to order for lengths of stock sold by the step. Each length is one continuous piece,
/// so none shares a step with another. The lengths are stated, never measured, so any excess takes
/// another step; a billionth of one only absorbs binary dust (`3 * 100.1` mm is three of 100.1 mm).
pub fn length_steps(lengths_mm: &[f64], step_mm: f64) -> usize {
    lengths_mm.iter().map(|&mm| steps(mm, step_mm)).sum()
}

fn steps(mm: f64, step_mm: f64) -> usize {
    (mm / step_mm - 1e-9).ceil().max(1.0) as usize
}

fn is_offcut(text: &str) -> bool {
    has_token(text, "offcut") || has_token(text, "offcuts")
}

/// The remaining length in an on-hand stock entry, e.g. "cut down to 300 mm" or "1/2 m long".
/// `Ok(None)` when it states none, `Err` when a stated one is malformed or may read two ways (`1/0 m`, `0,5 m`):
/// crediting a guess could erase an order.
fn offcut_mm(text: &str) -> Result<Option<f64>, ()> {
    const SLASH: [char; 3] = ['/', '\u{2044}', '\u{2215}'];
    let in_number = |c: char| c.is_numeric() || matches!(c, '.' | ',') || SLASH.contains(&c);
    let mut shortest: Option<f64> = None;
    let mut at = 0;
    while let Some(i) = text[at..].find(in_number).map(|i| at + i) {
        let end = text[i..].find(|c| !in_number(c)).map_or(text.len(), |n| i + n);
        at = end;
        let before = &text[..i];
        // Punctuation around a number is prose. Digits right after a letter are part of a code.
        let number = text[i..end].trim_start_matches(',').trim_end_matches(['.', ',']);
        let in_code = number.len() == end - i && before.ends_with(char::is_alphanumeric);
        if number.is_empty() || (in_code && !number.contains(',') && !number.contains(SLASH)) {
            continue;
        }
        let unit = text[end..].trim_start().split(|c: char| !c.is_ascii_alphabetic()).next().unwrap_or_default();
        let factor = match unit {
            "mm" => 1.0,
            "cm" => 10.0,
            "m" => 1000.0,
            "in" | "inch" | "inches" => 25.4,
            "ft" => 304.8,
            _ => continue,
        };
        // `1 / 2 m`, `1 1/2 m` (the 1 may count pieces), or `HS12,300 mm` (a code, then a length).
        let left = before.trim_end();
        let split = in_code || left.ends_with(SLASH) || (number.contains(SLASH) && left.trim_end_matches('-').ends_with(char::is_numeric));
        let whole = |s: &str| s.parse::<u32>().ok().filter(|n| *n > 0).map(f64::from);
        let value = match number.split_once(SLASH) {
            _ if split => None,
            Some((a, b)) => whole(a).zip(whole(b)).map(|(a, b)| a / b),
            None => plain_number(number).filter(|_| !ambiguous_comma(number)),
        };
        let mm = value.ok_or(())? * factor;
        // Never credit the original length when a note also gives a shorter remainder.
        shortest = Some(shortest.map_or(mm, |s| s.min(mm)));
    }
    Ok(shortest)
}

/// Inputs to stock allocation that cannot be recovered from quantities and display notes.
/// Keep the original order across vendor grouping, even when two lines share one stock entry.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct StockRequirement {
    /// Earlier lists have only the selected supplier's terms, without a recorded allocation order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub loads_mm: Vec<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unknown_length: bool,
    /// Supplier minimums, including those below the full order but above a possible remainder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_qty: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_packs: Option<usize>,
}

impl BomReport {
    /// An explicit shop replaces the saved allocation. Start with gross quantities so a batch
    /// chooses suppliers before crediting the shop's fixed stock, just as direct extraction does.
    /// No path from the report is opened.
    pub fn with_shop(mut self, shop: Option<&ShopProfile>, units: Option<usize>) -> Result<Self, String> {
        let scaled = units.filter(|&n| n != self.effective_batch_units());
        // A question about the old remainder (e.g. two pack sizes) still applies to the whole.
        (self.buy_by_vendor, self.summary.batch_scaling) = crate::holds::hold_open_lines(&self);
        let stock = shop.map(Stock::new);
        let previous = self.bench.take();
        for item in self.buy_by_vendor.iter_mut().flat_map(|g| &mut g.items) {
            if shop.is_some() && item.stock_requirement.is_none() {
                // A floor that binds for one build can disappear at the batch quantity,
                // then matter again when the stock is subtracted.
                let left = item
                    .on_bench
                    .as_ref()
                    .and_then(|m| m.remaining.as_deref())
                    .filter(|r| r.vendor == item.vendor && r.sku == item.sku && r.mpn == item.mpn && r.effective_pack_qty() == item.effective_pack_qty());
                item.stock_requirement = Some(StockRequirement {
                    min_qty: item.min_order_qty.max(left.and_then(|r| r.min_order_qty)),
                    min_packs: crate::minimum_packs(item).max(left.and_then(crate::minimum_packs)),
                    ..Default::default()
                });
            }
            item.on_bench = None;
            if let Some(old) = &previous {
                item.remove_stock_warnings(&old.stock_warnings);
            }
        }
        if let Some(units) = scaled {
            self = crate::scale_bom_report(&self, units)?;
        }
        if let Some(mut stock) = stock {
            let mut lines: Vec<_> = self.buy_by_vendor.iter_mut().flat_map(|g| &mut g.items).collect();
            lines.sort_by(|a, b| a.allocation_key().cmp(&b.allocation_key()));
            for item in lines {
                stock.replace(item, scaled.is_some())?;
                item.hold_discontinued();
            }
            stock.finish(&mut self);
        } else {
            self.buy_by_vendor.iter_mut().flat_map(|g| &mut g.items).for_each(BuyItem::hold_discontinued);
        }
        self.summary.sourcing_readiness = Some(crate::compute_sourcing_readiness_for_bom(&self));
        Ok(self)
    }
}

impl BuyItem {
    fn remove_stock_warnings(&mut self, warnings: &[String]) {
        // Only the warnings this profile added. Design and supplier notes survive the change.
        if let Some(notes) = &mut self.notes {
            for warning in warnings.iter().filter(|w| w.starts_with("Not subtracted: ")) {
                if notes == warning {
                    self.notes = None;
                    return;
                }
                if let Some(rest) = notes.strip_prefix(warning).and_then(|s| s.strip_prefix("; ")) {
                    *notes = rest.to_owned();
                } else {
                    *notes = notes.replace(&format!("; {warning}"), "");
                }
            }
        }
    }

    // Older BOMs predate the explicit order. The extractor visits catalog keys before
    // board components, even when the displayed vendor groups are in descending cost order.
    fn allocation_key(&self) -> (usize, bool, &str, &str, &Option<String>, &Option<String>, &str) {
        let ident = self.sku.as_deref().or(self.mpn.as_deref()).unwrap_or(&self.name);
        (self.stock_requirement.as_ref().and_then(|r| r.order).unwrap_or(usize::MAX), self.source.starts_with("pcb_"), &self.vendor, ident, &self.manufacturer, &self.mpn, &self.id)
    }

    fn stock_length(&self, text: &str) -> Result<Option<f64>, ()> {
        // A code such as CP32/M is not a length. Keep the gap between the count and any fraction.
        let is_code = |w: &str| stock_codes(self).any(|(_, code)| code.eq_ignore_ascii_case(w.trim_matches([',', '(', ')', ':', ';'])));
        let masked = text.split_whitespace().map(|w| if is_code(w) { "_" } else { w }).collect::<Vec<_>>().join(" ");
        let length = offcut_mm(&masked)?;
        if length.is_none() && is_offcut(&masked) {
            return Err(());
        }
        Ok(length)
    }

    fn can_match_lengths(&self, scaled: bool, stock: &Stock) -> bool {
        if let Some(need) = self.stock_requirement.as_ref().filter(|r| r.order.is_some() || !r.loads_mm.is_empty() || r.step_mm.is_some()) {
            if need.unknown_length {
                return true;
            }
            if need.loads_mm.is_empty() {
                return need.step_mm.is_none() && self.cuts_mm.is_empty() && !self.shop_prep.as_deref().is_some_and(crate::is_stock_cut_plan);
            }
            return !scaled
                && need.loads_mm.iter().all(|&mm| mm > 0.)
                && match need.step_mm {
                    Some(step) => {
                        step > 0.
                            && need.loads_mm.len() <= self.quantity
                            && need.loads_mm.iter().try_fold(0usize, |sum, &mm| sum.checked_add(steps(mm, step))).is_some_and(|qty| qty >= self.quantity)
                    }
                    None => need.loads_mm.len() == self.quantity,
                };
        }
        // Older reports record no packed lengths, including for a bar bought whole.
        if self.shop_prep.as_deref().is_some_and(crate::is_stock_cut_plan)
            || !self.cuts_mm.is_empty()
            || self.notes.as_deref().is_some_and(|n| n.contains("cut length") || n.contains("cut piece"))
        {
            return false;
        }
        self.category == BuyCategory::Fastener
            || !stock
                .lines
                .iter()
                .any(|line| find_match(self, &stock.id, std::slice::from_ref(line)).is_some() && !matches!(self.stock_length(&line.to_ascii_lowercase()), Ok(None)))
    }
}

#[derive(Default)]
pub struct Stock {
    id: String,
    lines: Vec<String>,
    left: std::collections::HashMap<String, usize>,
    summary: BomBenchSummary,
}

impl Stock {
    pub fn new(shop: &ShopProfile) -> Self {
        let lines = body_lines(&shop.body);
        let summary = BomBenchSummary {
            profile_path: shop.path.as_ref().map_or_else(|| profile_path(&shop.id), Clone::clone).display().to_string(),
            profile_item_count: lines.len(),
            ..Default::default()
        };
        Self { id: shop.id.clone(), lines, summary, ..Default::default() }
    }

    fn replace(&mut self, item: &mut BuyItem, scaled: bool) -> Result<(), String> {
        // Held only for what the stock before left to order.
        if item.purchase_hold == item.discontinued {
            item.purchase_hold = None;
        }
        if item.purchase_hold.is_some() || self.lines.is_empty() || self.find(item).is_none() {
            return Ok(());
        }
        let retry = |name: &str, why: &str| {
            format!("Cannot apply --bench to {name}. {why} Run ink buy on the .ink file with --bench and the requested --units, or export a new BOM for that count.")
        };
        // Counts alone cannot tell whether an offcut covers the packed length, including
        // the kerf. Scaling a saved list repeats its cuts instead of nesting the new batch.
        if !item.can_match_lengths(scaled, self) {
            return Err(retry(&item.name, "The saved BOM lacks reliable cut lengths for this batch."));
        }
        self.allocate_saved(item);
        // A legacy bill can mention a minimum without recording it as a number.
        // Do not turn supplier prose into a cart quantity.
        if item.on_bench.as_ref().is_some_and(|m| m.remaining.is_some())
            && item.stock_requirement.as_ref().is_some_and(|r| r.order.is_none() && r.min_qty.is_none() && r.min_packs.is_none())
            && item.notes.as_deref().is_some_and(|n| n.split("; ").any(|s| s.starts_with("minimum order ")))
        {
            return Err(retry(&item.name, "The saved BOM does not record the supplier's minimum for a smaller order."));
        }
        Ok(())
    }

    pub fn find(&self, item: &BuyItem) -> Option<BenchMatch> {
        find_match(item, &self.id, &self.lines)
    }

    pub fn warnings(&self) -> &[String] {
        &self.summary.stock_warnings
    }

    /// Allocate each physical entry once. A line sold by the step buys the steps for
    /// the packed lengths that remain. Price the remainder at the original supplier.
    pub fn allocate(&mut self, item: &mut BuyItem, price: impl FnOnce(&BuyItem, usize) -> BuyItem) {
        item.on_bench = None;
        let need = item.stock_requirement.as_ref();
        if need.is_some_and(|n| n.unknown_length) {
            self.refuse_unknown_length(item);
            return;
        }
        if item.purchase_hold.is_some() || self.lines.is_empty() {
            return;
        }
        let step_mm = need.and_then(|n| n.step_mm);
        let mut loads = need.map(|n| n.loads_mm.clone()).unwrap_or_default();
        loads.sort_by(|a, b| b.total_cmp(a));
        let mut skipped = Vec::new();
        let mut warnings = Vec::new();
        let mut held = 0;
        let wanted = if step_mm.is_some() { loads.len() } else { item.quantity };
        while held < wanted {
            let Some(mut hit) = self.find(item) else { break };
            let i = self.lines.iter().position(|l| l == &hit.bench_name).unwrap();
            let text = hit.bench_name.to_ascii_lowercase();
            let Some(n) = usable_count(&text, &hit.match_kind, item) else {
                self.lines.remove(i);
                let warning = format!("Not subtracted: {}. State a usable count and the SKU of a compatible supplier, catalog part number or MPN.", hit.bench_name);
                self.summary.stock_warnings.push(warning.clone());
                warnings.push(warning);
                continue;
            };
            // An explicit offcut is never a whole SKU, even if the list lacks cut data.
            if loads.is_empty() && is_offcut(&text) {
                skipped.push(self.lines.remove(i));
                self.summary.stock_warnings.push(format!("Not subtracted: {}. The required length is unknown.", hit.bench_name));
                continue;
            }
            let length = if loads.is_empty() { Ok(None) } else { item.stock_length(&text) };
            let Ok(length) = length else {
                self.lines.remove(i);
                self.summary.stock_warnings.push(format!("Not subtracted: {}. Its length is unclear: state it as one plain number, such as 500 mm.", hit.bench_name));
                continue;
            };
            // Without a fixed size per SKU, the count says nothing about the length on hand.
            if (step_mm.is_some() || item.is_cuts()) && length.is_none() {
                self.lines.remove(i);
                self.summary.stock_warnings.push(format!("Not subtracted: {}. State the length of the piece on hand.", hit.bench_name));
                continue;
            }
            let mut start = 0;
            if let Some(&required) = loads.last()
                && let Some(mm) = length
            {
                // Use the longest packed bar this offcut can replace. Keep shorter
                // entries available to subsequent lines with smaller cuts.
                start = loads.partition_point(|&need| need > mm + 1e-6);
                if start == loads.len() {
                    skipped.push(self.lines.remove(i));
                    self.summary.stock_warnings.push(format!("Not subtracted: {}. Required {required} mm > offcut {mm} mm.", hit.bench_name));
                    continue;
                }
            }
            let available = self.left.remove(&hit.bench_name).unwrap_or(n);
            let used = available.min(wanted - held - start);
            if !loads.is_empty() {
                loads.drain(start..start + used);
            }
            if available == used {
                self.lines.remove(i);
            } else {
                self.left.insert(hit.bench_name.clone(), available - used);
            }
            if used == 0 {
                continue;
            }
            held += used;
            if let Some(previous) = &item.on_bench {
                hit.bench_name = format!("{}; {}", previous.bench_name, hit.bench_name);
            }
            item.on_bench = Some(hit);
        }
        self.summary.short_offcut |= !skipped.is_empty() && held < wanted;
        self.lines.extend(skipped);
        if held > 0 && held < wanted {
            let qty = step_mm.map_or(wanted - held, |step| length_steps(&loads, step).min(item.quantity));
            let mut net = price(item, qty);
            if item.is_cuts() {
                net.cuts_mm = loads;
            }
            net.id.clone_from(&item.id);
            net.total_mass_g = net.unit_mass_g.map(|m| m * qty as f64);
            item.on_bench.as_mut().unwrap().remaining = Some(Box::new(net));
        }
        // These warnings belong to the gross line. Do not copy them into a partial order.
        for warning in warnings {
            item.notes = Some(item.notes.take().map_or_else(|| warning.clone(), |note| format!("{note}; {warning}")));
        }
    }

    /// Stock on hand never covers a line whose cut length is unknown: say so for the entry that
    /// names it, and keep the entry for the lines it can cover.
    fn refuse_unknown_length(&mut self, item: &mut BuyItem) {
        item.on_bench = None;
        if item.purchase_hold.is_none()
            && let Some(hit) = self.find(item)
        {
            let warning = format!("Not subtracted: {}. The cut length needed is unknown: state it, (attr cut-length-mm N) on the body.", hit.bench_name);
            if !self.summary.stock_warnings.contains(&warning) {
                self.summary.stock_warnings.push(warning);
            }
        }
    }

    /// Price the pieces still needed from the terms recorded on the line.
    pub fn allocate_saved(&mut self, item: &mut BuyItem) {
        self.allocate(item, |line, qty| {
            let mut net = line.clone();
            net.on_bench = None;
            crate::reprice(&mut net, qty);
            net.stock_requirement = None;
            net
        });
    }

    pub fn finish(self, report: &mut BomReport) {
        let mut s = self.summary;
        if s.profile_item_count == 0 {
            report.bench = None;
            return;
        }
        let round = |v: f64| (v * 100.).round() / 100.;
        let mut known = 0.;
        for item in report.buy_by_vendor.iter().flat_map(|g| &g.items) {
            if item.on_bench.is_some() {
                s.matched_lines += 1;
                s.matched_qty += item.stocked_qty();
            }
            if let Some(net) = item.to_order() {
                s.need_to_order_lines += 1;
                s.need_to_order_qty += net.quantity;
                if net.order_hold().is_some() {
                    // Still needed, but what it costs is not settled.
                    s.unpriced_lines += 1;
                } else if let Some(cost) = net.usd_order_cost() {
                    known += cost;
                } else if net.order_cost.is_some() && net.price.is_some() {
                    s.non_usd_lines += 1;
                } else {
                    s.unpriced_lines += 1;
                }
            }
        }
        let missing = s.non_usd_lines + s.unpriced_lines;
        s.saved_order_cost_usd = report.savings_usd();
        s.known_order_subtotal_usd = (missing < s.need_to_order_lines).then(|| round(known));
        s.need_to_order_cost_usd = (missing == 0).then(|| round(known));
        report.bench = Some(s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buy(name: &str, category: BuyCategory, sku: Option<&str>, mpn: Option<&str>) -> BuyItem {
        let mut item: BuyItem = serde_json::from_value(serde_json::json!({
            "id": slug(name).unwrap(), "name": name, "category": category, "vendor": "McMaster-Carr", "has_vendor": true,
            "quantity": 4, "source": "test", "sku": sku, "mpn": mpn,
        }))
        .unwrap();
        item.order_cost = Some(10.0);
        item
    }

    #[test]
    fn stock_for_the_original_seller_still_leaves_the_new_sellers_minimum() {
        // An older list without stock_requirement. At 30 pieces the pack offer wins,
        // and 27 on hand leave three pieces to buy, subject to a two-pack minimum.
        let item = serde_json::from_value(serde_json::json!({
            "name": "Slide", "vendor": "First", "sku": "SLIDE-1", "quantity": 1, "has_vendor": true,
            "price": {"currency": "USD", "basis": "each", "unit_price": 2.1}, "order_cost": 2.1,
            "alternate_suppliers": [{"vendor": "Second", "sku": "SLIDE-2", "interchangeable": true,
                "price": {"currency": "USD", "basis": "pack", "pack_qty": 10, "pack_price": 6.0}, "min_packs": 2}]
        }))
        .unwrap();
        let mut shop = ShopProfile::new("lab");
        shop.body = "27x SLIDE-1".into();
        let bill = BomReport { buy_by_vendor: crate::by_vendor(vec![item]), ..Default::default() }.with_shop(Some(&shop), Some(30)).unwrap();
        let net = bill.buy_by_vendor[0].items[0].to_order().unwrap();
        assert_eq!(net.vendor, "Second");
        assert_eq!((net.quantity, net.order_quantity(), net.order_cost), (3, 2, Some(12.)));
    }

    #[test]
    fn variant_codes_cannot_fall_back_to_a_shared_name() {
        let mut shop = ShopProfile::new("lab");
        for (want, have) in [("CP32", "CP32/M"), ("CP32/M", "CP32"), ("CP32/M", "CP32/S"), ("CP32", "X-CP32"), ("CP32", "CP32.1"), ("ABC-M", "ABC-S")] {
            let item = buy("Cage Plate", BuyCategory::Mechanical, None, Some(want));
            shop.body = format!("1 {have} Cage Plate");
            assert!(match_buy_item_in_shop(&item, &shop).is_none(), "{want} vs {have}");
            shop.body = format!("1 Cage Plate (MPN: {}), new", want.to_ascii_lowercase());
            assert_eq!(match_buy_item_in_shop(&item, &shop).unwrap().match_kind, "mpn");
        }
        let bearing = buy("Ball Bearing", BuyCategory::Mechanical, Some("BEAR-123"), None);
        shop.body = "1 Ball Bearing".into();
        assert_eq!(match_buy_item_in_shop(&bearing, &shop).unwrap().match_kind, "on_hand");
    }

    #[test]
    fn equivalent_stock_entries_have_a_stable_tie_break() {
        let mut shop = ShopProfile::new("lab");
        let item = buy("Cage Plate", BuyCategory::Mechanical, Some("CP32"), None);
        let selected = ["1 CP32, bin A\n1 CP32, bin B", "1 CP32, bin B\n1 CP32, bin A"].map(|body| {
            shop.body = body.into();
            match_buy_item_in_shop(&item, &shop).unwrap().bench_name
        });
        assert_eq!(selected[0], selected[1]);
    }

    #[test]
    fn negative_headings_never_allocate_stock() {
        let mut shop = ShopProfile::new("lab");
        for heading in ["Parts to buy", "Out of stock", "Stock needed", "Inventory wishlist", "Hardware", "Supplies"] {
            shop.body = format!("## Inventory\n## {heading}\n- 5 S350");
            let mut item = buy("slide", BuyCategory::Motion, Some("S350"), None);
            Stock::new(&shop).allocate_saved(&mut item);
            assert_eq!(item.stocked_qty(), 0, "{heading}");
        }
    }
    #[test]
    fn uncertain_stock_does_not_erase_demand() {
        let mut shop = ShopProfile::new("lab");
        for line in ["S350", "1 loose left S350", "5 partial S350 pairs", "2 unusable S350", "20 mm S350", "-1 S350", "12345 bearing"] {
            shop.body = line.into();
            let mut stock = Stock::new(&shop);
            let mut item = buy("slide", BuyCategory::Motion, Some("S350"), Some("12345"));
            stock.allocate_saved(&mut item);
            assert_eq!(item.stocked_qty(), 0, "{line}");
            assert_eq!(stock.summary.stock_warnings.len(), 1, "{line}");
        }
    }

    #[test]
    fn leading_product_codes_are_not_quantities_and_stock_is_consumed_once() {
        let mut shop = ShopProfile::new("lab");
        for code in ["6003", "1590X", "608"] {
            shop.body = format!("{code} bearings");
            let mut item = buy(&shop.body, BuyCategory::Motion, Some(code), None);
            Stock::new(&shop).allocate_saved(&mut item);
            assert_eq!(item.stocked_qty(), 0);
        }
        shop.body = "6× S350".into();
        let mut stock = Stock::new(&shop);
        for n in [4, 2, 0] {
            let mut item = buy("slide", BuyCategory::Motion, Some("S350"), None);
            stock.allocate_saved(&mut item);
            assert_eq!(item.stocked_qty(), n);
        }
    }

    #[test]
    fn an_offcut_length_is_read_whole_or_refused() {
        for (text, mm) in [
            ("1 _ offcut, 1/2 m long", 500.0),
            ("1 _ 1/2 m", 500.0),
            ("1 _ offcut, 10/5 in", 50.8),
            ("1 _ offcut, 1\u{2044}2 m", 500.0),
            ("1 _ offcut, 0.5 m", 500.0),
            ("1 _ offcut, .5 m", 500.0),
            ("1 _ offcut, 1,050.5 mm", 1050.5),
            ("1 _ cut from 1000, now 300 mm.", 300.0),
            ("1 _ originally 914.4 mm, 300mm remaining", 300.0),
        ] {
            assert_eq!(offcut_mm(text), Ok(Some(mm)), "{text}");
        }
        for text in [
            "1/0 m",
            "0/2 m",
            "/2 m",
            "1//2 m",
            "1/2/3 m",
            "1.5/2 m",
            "1 / 2 m",
            "1/ 2 m",
            "1 /2 m",
            "1 1/2 m",
            "1-1/2 m",
            "½ m",
            "1½ m",
            "0,5 m",
            "1,050 mm",
            "1.2.3 m",
            "1/0 m, 300 mm",
            "hs12,300 mm",
            "m3x1/2 in",
        ] {
            assert_eq!(offcut_mm(&format!("1 _ offcut, {text}")), Err(()), "{text}");
        }
        for text in ["3 _", "2 _ 1/4-20 threaded", "1 _ GT2-6 M3x8"] {
            assert_eq!(offcut_mm(text), Ok(None), "{text}");
        }
    }

    #[test]
    fn a_spaced_multiplier_counts_a_part_number_whatever_sizes_the_name_has() {
        let held = |line: &str, name: &str, code: &str| {
            let mut shop = ShopProfile::new("lab");
            shop.body = line.into();
            let mut item = buy(name, BuyCategory::Hardware, None, Some(code));
            item.quantity = 9;
            item.catalog_path = Some("catalog/parts/cable/T18R.ink".into());
            Stock::new(&shop).allocate_saved(&mut item);
            item.stocked_qty()
        };
        let tie = "T18R cable tie, 101.6×2.5 mm, 80 N";
        for line in ["5 x 111-01615", "5 × 111-01615 ties", "- 5 X 111-01615 (cable tie)", "5x 111-01615", "5x 111-01615, bin A"] {
            assert_eq!(held(line, tie, "111-01615"), 5, "{line}");
        }
        for (line, name, code) in [
            ("5 111-01615", tie, "111-01615"),
            ("5 x 111-01615 x 2", tie, "111-01615"),
            ("5 x 111-01615, 2 used", tie, "111-01615"),
            ("5 x 111-01615, damaged", tie, "111-01615"),
            ("5 x 111-01615, two used", tie, "111-01615"),
            ("5 x 111-01615 ties on loan", tie, "111-01615"),
            ("5 x 111-01615, bin A", tie, "111-01615"),
            ("5 x 111-01615 ?", tie, "111-01615"),
            ("5 x 111-01919", tie, "111-01615"),
            ("5 x T18R", tie, "111-01615"),
            ("5 x kit with 111-01615", tie, "111-01615"),
            ("5 x 10 x 2 mm 111-01615", tie, "111-01615"),
            ("5 x 1000 x 2 mm strip", "Strip, 5 mm", "1000"),
            ("5 x 10x2 ring", "Ring, 5 mm", "10x2"),
            ("4 x M2.5x4 screws", "Insert M2.5x4, 4 mm long", "M2.5x4"),
            ("2 x WCP-2713", "Tube plug (2-Pack)", "WCP-2713"),
            ("2 x ABC-12 servo", "2 x ABC-12 servo", "ABC-12"),
        ] {
            assert_eq!(held(line, name, code), 0, "{line}");
        }
    }

    fn kind(p: &ShopProfile, name: &str, category: BuyCategory) -> Option<String> {
        match_buy_item_in_shop(&buy(name, category, None, None), p).map(|m| m.match_kind)
    }

    #[test]
    fn fastener_kits_match_by_thread_kind_head_and_length_range_without_overmatching() {
        let home = find_shop_preset("home-maker").unwrap().profile();
        for yes in
            ["M3x10 SHCS Socket Head Cap Screw", "ISO 4762 M3×8 socket head cap screw", "M3×0.5×10 SHCS", "ISO4762-M3x12", "M3 Brass Heat-Set Insert", "M3 hex nut", "M2.5x6 BHCS"]
        {
            assert_eq!(kind(&home, yes, BuyCategory::Fastener).as_deref(), Some("fastener_kit"), "{yes}");
        }
        for no in ["M3x30 SHCS", "M30x10 SHCS", "PM3x8 SHCS", "M3.5x10 SHCS", "M4x10 SHCS", "M3x10 BHCS", "M3x10 FHCS countersunk"] {
            assert_eq!(kind(&home, no, BuyCategory::Fastener), None, "{no}");
        }
        let frc = find_shop_preset("frc-team").unwrap().profile();
        for yes in ["#10-32 x 1/2\" BHCS", "1/4-20 x 1\" SHCS", "10-32 Nylock Nut"] {
            assert_eq!(kind(&frc, yes, BuyCategory::Fastener).as_deref(), Some("fastener_kit"), "{yes}");
        }
        assert_eq!(kind(&frc, "#8-32 x 1/2\" SHCS", BuyCategory::Fastener), None);
        assert_eq!(kind(&frc, "#10-32 Washer", BuyCategory::Fastener), None, "the line names screws and nuts, not washers");
    }

    #[test]
    fn sku_mpn_and_on_hand_lines_match_conservatively() {
        let mut p = ShopProfile::new("lab");
        p.body =
            "## On-Hand Stock & Hardware\n- WEMOS LOLIN S2 Mini (SKU C12345)\n- 608-2RS skate bearings ×10\n- \"Feetech STS3215 Servo\"\n\n## Wishlist\n- NEMA 17 stepper motor"
                .to_owned();
        let esp = buy("ESP32 S2 Board", BuyCategory::Electronics, Some("c12345"), None);
        assert_eq!(match_buy_item_in_shop(&esp, &p).unwrap().match_kind, "sku");
        let short = buy("Board", BuyCategory::Electronics, Some("C12"), Some("S2"));
        assert!(match_buy_item_in_shop(&short, &p).is_none(), "codes under 4 characters never match");
        assert_eq!(kind(&p, "608-2RS Bearing", BuyCategory::Mechanical).as_deref(), Some("on_hand"));
        assert_eq!(kind(&p, "Feetech STS3215 Servo", BuyCategory::Motion).as_deref(), Some("on_hand"));
        assert_eq!(kind(&p, "NEMA 17 Stepper Motor", BuyCategory::Motion), None, "only on-hand headings count");
        p.body = "- WEMOS LOLIN S2 Mini (SKU C12345)\n## Preferred Vendors\n- 608-2RS bearings from VXB".to_owned();
        assert_eq!(match_buy_item_in_shop(&esp, &p).unwrap().match_kind, "sku", "a line under no heading is on hand");
        assert_eq!(kind(&p, "608-2RS Bearing", BuyCategory::Mechanical), None, "a vendor line is no possession");
        assert_eq!(kind(&p, "Bearing", BuyCategory::Mechanical), None, "one word is too short to trust");
        assert_eq!(kind(&p, "6200-2RS Bearing", BuyCategory::Mechanical), None);
    }

    #[test]
    fn a_migrated_legacy_kit_still_covers_its_fasteners() {
        let v = serde_json::json!({"items": [{"name": "M3 SHCS Kit", "category": "fasteners", "spec": {"thread": "M3", "lengths_mm": [6, 8, 20], "includes": ["nuts"]}}]});
        let p = legacy_profile(&v);
        assert_eq!(kind(&p, "M3x16 SHCS", BuyCategory::Fastener).as_deref(), Some("fastener_kit"));
        assert_eq!(kind(&p, "M3x30 SHCS", BuyCategory::Fastener), None, "outside the migrated (6–20 mm) range");
    }
}
