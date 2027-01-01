//! Why a bought line is not to be ordered, asked once for every bill, cart and plan: what the bill itself says, a design's words that
//! nothing on the line answers, and one shop number given for two products.

use std::collections::HashMap;

use crate::{BatchScalingSummary, BomReport, BuyItem, VendorGroup};

/// These group labels stand in for a missing seller, including in saved order packets.
pub fn is_unsourced(vendor: &str) -> bool {
    crate::missing_identifier(vendor) || matches!(crate::parts_ui::slug(vendor).as_str(), "" | "unmatchedvendor" | "unknown")
}

/// The keys that only say that words follow. Under any other, `do not order: ABC-123`, the key is part of what is said.
const LABELS: [&str; 10] = ["note", "notes", "comment", "description", "material-note", "stock-note", "finish", "coating", "surface-finish", "color"];

/// The words of a text, lower case, where nothing in it but them and plain punctuation could change what it says. `None` of a text with
/// a sign (`?`, `≠`, `~`) or with no word at all.
pub fn words(text: &str) -> Option<Vec<String>> {
    let plain = |c: char| c.is_alphanumeric() || c.is_ascii_whitespace() || matches!(c, '-' | '–' | '—' | '.' | '/' | '(' | ')' | '_' | ':' | '&' | '#');
    let words: Vec<String> = text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect();
    (text.chars().all(plain) && !words.is_empty()).then_some(words)
}

pub fn clauses(note: &str) -> impl Iterator<Item = &str> {
    note.split([',', ';', '\n']).map(|c| c.trim().trim_end_matches('.').trim()).filter(|c| !c.is_empty())
}

/// Only a check of this very line can survive reloading a bill.
fn stale_match(vendor: &str, item: &BuyItem) -> bool {
    let Some(m) = &item.catalog_match else { return item.needs_catalog_match() };
    item.vendor != vendor
        || m.vendor != vendor
        || item.manufacturer != m.manufacturer
        || item.mpn != m.mpn
        || item.sku != m.sku
        || item.catalog_path.as_ref() != Some(&m.catalog_path)
}

/// Of a bought part, the words that its line is ordered by. `ABC-123` is one, and `123-ABC` is not it.
fn unread_of_bought(vendor: &str, item: &BuyItem) -> Option<String> {
    if item.status.as_deref().is_some_and(|s| s.trim().eq_ignore_ascii_case("concept")) {
        return Some("The design marks this part as a concept. Confirm the installed part before buying.".into());
    }
    let fields = [Some(&item.name), item.manufacturer.as_ref(), item.mpn.as_ref(), item.sku.as_ref(), item.or_equal.as_ref()];
    let fields: Vec<Vec<String>> =
        fields.into_iter().flatten().map(|f| f.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()).collect();
    let said = |token: &str| {
        let Some(token) = words(token) else { return token.chars().all(|c| matches!(c, '-' | '–' | '—')) };
        let denies = ["not", "no", "non", "never", "without", "except"].contains(&token[0].as_str());
        !denies && fields.iter().any(|f| f.windows(token.len()).any(|run| run == token))
    };
    let known = |clause: &str| words(clause).is_some() && clause.split_whitespace().all(said);
    // Credit only the complete material requirement. Adding these words to the search above
    // would also excuse unrelated finishes, partial grades and extra clauses.
    let maker = item
        .catalog_match
        .as_ref()
        .filter(|m| {
            item.has_vendor
                && !is_unsourced(vendor)
                && m.manufacturer.as_deref() == Some(vendor)
                && m.mpn.as_deref().is_some_and(|n| !crate::missing_identifier(n))
                && m.sku == m.mpn
                && item.alternate_suppliers.is_empty()
                && item.or_equal.is_none()
        })
        .and_then(|m| m.material.as_deref());
    lines(None, &item.design_notes).find_map(|(line, says)| {
        if line.starts_with("material-note: ") && maker.is_some_and(|m| m.eq_ignore_ascii_case(says)) {
            return None;
        }
        clauses(says).find(|c| !known(c)).map(|c| format!("the design says “{line}”, but the order details do not confirm “{c}”"))
    })
}

/// Each note as it is shown, and what of it is to be read.
pub fn lines<'a>(material: Option<&'a str>, others: &'a [String]) -> impl Iterator<Item = (&'a str, &'a str)> {
    material.map(|note| (note, note)).into_iter().chain(others.iter().map(|line| {
        let says = line.split_once(": ").filter(|(key, _)| LABELS.iter().any(|label| key.eq_ignore_ascii_case(label))).map_or(line.as_str(), |(_, says)| says);
        (line.as_str(), says)
    }))
}

/// The number that a shop sells a line by.
fn shop_number(vendor: &str, item: &BuyItem) -> Option<[String; 2]> {
    let sku = item.sku.as_deref().filter(|sku| !is_unsourced(vendor) && !crate::missing_identifier(sku))?;
    Some([vendor, sku].map(|s| s.trim().to_lowercase()))
}

/// A line, and what stock on hand leaves of it to buy. A saved bill may say different things of the two.
fn whole_and_left(item: &BuyItem) -> impl Iterator<Item = &BuyItem> {
    std::iter::once(item).chain(item.on_bench.as_ref().and_then(|m| m.remaining.as_deref()))
}

/// The shop numbers that the bill gives for two different makers' numbers, and what to say of them: one of the two is wrong.
fn numbers_of_two_products(groups: &[VendorGroup]) -> HashMap<[String; 2], String> {
    let mut makers: HashMap<[String; 2], (String, Vec<String>)> = HashMap::new();
    for (group, item) in groups.iter().flat_map(|g| g.items.iter().flat_map(whole_and_left).map(move |i| (g, i))) {
        let Some(mpn) = item.mpn.as_deref().map(str::trim).filter(|mpn| !crate::missing_identifier(mpn)) else { continue };
        let Some(at) = shop_number(&group.vendor, item) else { continue };
        let named = format!("{} {mpn}", item.manufacturer.as_deref().unwrap_or_default().trim()).trim().to_owned();
        let shop = format!("{} {}", group.vendor, item.sku.as_deref().unwrap_or_default().trim());
        let (_, said) = makers.entry(at).or_insert((shop, Vec::new()));
        if !said.iter().any(|one| one.eq_ignore_ascii_case(&named)) {
            said.push(named);
        }
    }
    makers.retain(|_, (_, said)| said.len() > 1);
    makers.into_iter().map(|(at, (shop, said))| (at, format!("{shop} is given for {}, and is one product: say which", said.join(" and for ")))).collect()
}

/// The bought lines, with written on each why it goes in no shop's cart. Done before anything is planned or scaled, for a new quantity
/// could change the seller and number that was asked of. Also what the bill says a batch saves, unless it counted a line that it did not
/// know to hold.
pub fn hold_open_lines(bom: &BomReport) -> (Vec<VendorGroup>, Option<BatchScalingSummary>) {
    let mut groups = bom.buy_by_vendor.clone();
    let shared = numbers_of_two_products(&groups);
    let mut fresh = false;
    for group in &mut groups {
        for item in &mut group.items {
            let known = item.purchase_hold.is_some();
            item.hold_discontinued();
            item.share_questions();
            if whole_and_left(item).any(|i| stale_match(&group.vendor, i)) {
                // A mistaken part number could also have matched stock on the bench.
                item.on_bench = None;
                item.purchase_hold.get_or_insert_with(|| "The catalog match for this part is missing or has changed. Make the list again from the design.".into());
            }
            let asked = || {
                let unread = whole_and_left(item).find_map(|i| unread_of_bought(&group.vendor, i));
                unread.or_else(|| whole_and_left(item).find_map(|i| shared.get(&shop_number(&group.vendor, i)?).cloned()))
            };
            let Some(why) = item.order_hold().or_else(asked) else { continue };
            fresh |= !known;
            if let Some(net) = item.on_bench.as_mut().and_then(|m| m.remaining.as_mut()) {
                net.purchase_hold = Some(why.clone());
            }
            item.purchase_hold = Some(why);
        }
    }
    (groups, bom.summary.batch_scaling.clone().filter(|_| !fresh))
}
