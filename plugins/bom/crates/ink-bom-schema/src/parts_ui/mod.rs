//! The parts page: one design shared by the BOM report and the Order Packet.
//!
//! Two views of the same rows (grouped by vendor, or one spreadsheet with a checkout bar), a
//! detail drawer for every part, real vendor logos in light and dark, and a line-art glyph per
//! part kind when a line carries no image of its own. Everything is inlined: no network, no
//! dependencies, light/dark, printable.

mod assets;
mod render;
#[cfg(test)]
mod tests;
mod text;

pub use assets::{Thumb, VENDORS, Vendor, canonical_vendor, slug, vendor};
pub use render::{render, render_refusal};
pub use text::{attr, chevron, esc, humanize, icon, is_cli_hint, is_pack_note, money, part_name, places, plural, prose};

/// The shared Ink UI stylesheet, byte-identical to the canonical copy in `ink-manual`.
pub const INK_UI_CSS: &str = include_str!("../assets/ink-ui.css");
/// Page layout on top of [`INK_UI_CSS`]. Sets no monospace type anywhere.
pub const REPORT_CSS: &str = include_str!("../assets/report.css");
const REPORT_JS: &str = include_str!("../assets/report.js");

/// One page: a title, an optional bench line, and groups of part rows.
pub struct Page {
    /// Browser tab title.
    pub doc_title: String,
    /// `<meta name="generator">`, e.g. `ink-bom 1.0.0`.
    pub generator: String,
    pub title: String,
    pub subtitle: String,
    pub bench: Option<Bench>,
    pub groups: Vec<Group>,
    /// Quiet lines under the list (plain text).
    pub notes: Vec<String>,
    /// Extra `data-*` attributes on `<main>`.
    pub attrs: Vec<(&'static str, String)>,
}

/// Parts the user already has: one quiet line that opens to the list.
pub struct Bench {
    /// e.g. `3 on your bench · $18.40 saved`.
    pub summary: String,
    pub lines: Vec<BenchLine>,
}

impl Bench {
    pub fn new(lines: Vec<BenchLine>, saved_usd: Option<f64>) -> Self {
        let mut summary = format!("{} on your bench", lines.len());
        if let Some(saved) = saved_usd.filter(|s| *s >= 0.005) {
            summary.push_str(&format!(" · {} saved", money(saved, "USD")));
        }
        Self { summary, lines }
    }
}

pub fn batch_note(batch: Option<&crate::BatchScalingSummary>, total_label: &str) -> Option<String> {
    let bs = batch.filter(|bs| bs.total_cots_savings_usd > 0.0)?;
    Some(format!(
        "Batch of {} units: {} {total_label} ({} / unit), saving {} vs {} separate single-unit orders.",
        bs.units,
        money(bs.batch_cots_order_cost_usd, "USD"),
        money(bs.per_unit_cots_order_cost_usd, "USD"),
        money(bs.total_cots_savings_usd, "USD"),
        bs.units,
    ))
}

/// What to order of a part sold in packs: `1 pack of 100`, or `1 pack` where no size is stated.
pub fn pack_note(packs: usize, size: Option<usize>) -> String {
    let of = size.map(|n| format!(" of {n}")).unwrap_or_default();
    format!("{packs} {}{of}", plural(packs, "pack", "packs"))
}

pub struct BenchLine {
    pub quantity: usize,
    pub name: String,
    /// What on the bench covers it.
    pub have: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum GroupKind {
    /// Bought from a vendor: logo, subtotal, one action.
    Vendor,
    /// Made, not bought.
    Make,
    /// No vendor or price yet.
    Unsourced,
}

pub struct Group {
    pub kind: GroupKind,
    /// Vendor name, or the heading of a make or unsourced group.
    pub title: String,
    /// Extra `data-*` attributes on the section.
    pub attrs: Vec<(&'static str, String)>,
    /// Formatted subtotals, one per currency.
    pub subtotals: Vec<String>,
    /// The USD part of the subtotal, added into the page total.
    pub usd: f64,
    pub action: Option<Action>,
    /// `part<TAB>quantity` lines for the overflow menu's copy.
    pub copy_list: Option<String>,
    /// `(file name, content)` for the overflow menu's download.
    pub csv: Option<(String, String)>,
    /// Exceptional states only: failed checks, parts a cart could not hold.
    pub flags: Vec<String>,
    /// Trusted HTML for this group's drawer (order steps, files, checks).
    pub detail: Option<String>,
    /// The action link carries a private token: never print it.
    pub private: bool,
    pub parts: Vec<Part>,
}

/// A group's single action.
pub enum Action {
    /// Open a vendor page; `copy` is put on the clipboard first (an order pad to paste into).
    Link { label: &'static str, url: String, copy: Option<String> },
    /// Copy a part list.
    Copy { label: &'static str, text: String },
    /// Open this group's drawer.
    Detail { label: &'static str },
}

pub enum Price {
    /// A formatted amount.
    Amount(String),
    /// The vendor prices it on request.
    Quote,
    /// No price on file.
    None,
}

pub struct Part {
    pub name: String,
    /// Part number as shown (never monospace).
    pub number: Option<String>,
    /// What the copy control copies, when it differs from `number`.
    pub copy: Option<String>,
    /// Shown in place of a part number, e.g. `CNC mill · Aluminum 6061`.
    pub spec: Option<String>,
    /// An exceptional state on this line, e.g. `Out of stock`.
    pub flag: Option<String>,
    /// A product photo or render: an `https://` URL or a `data:image/` URI.
    pub image: Option<String>,
    pub thumb: Thumb,
    /// The spreadsheet's vendor cell for a row with no vendor, e.g. `CNC mill`.
    pub source: Option<String>,
    pub quantity: usize,
    /// e.g. `1 pack of 100`.
    pub quantity_note: Option<String>,
    pub price: Price,
    /// Conditions on the displayed price, including any order-level fees.
    pub price_note: Option<String>,
    /// `(label, url)` of the part's page at the vendor.
    pub link: Option<(String, String)>,
    /// Also show the link on the row (vendors with no cart to open).
    pub link_on_row: bool,
    /// `(label, value)` pairs for the drawer.
    pub facts: Vec<(String, String)>,
    /// Prose for the drawer; `backticks` set inline code.
    pub notes: Vec<String>,
    /// Where the part sits in the assembly; the drawer shows only how many.
    pub used_in: Vec<String>,
}

impl Part {
    pub fn new(name: impl Into<String>, thumb: Thumb, quantity: usize) -> Self {
        Self {
            name: name.into(),
            number: None,
            copy: None,
            spec: None,
            flag: None,
            image: None,
            thumb,
            source: None,
            quantity,
            quantity_note: None,
            price: Price::None,
            price_note: None,
            link: None,
            link_on_row: false,
            facts: Vec::new(),
            notes: Vec::new(),
            used_in: Vec::new(),
        }
    }

    pub fn fact(&mut self, label: &str, value: Option<String>) {
        if let Some(value) = value {
            self.facts.push((label.to_owned(), value));
        }
    }

    pub(super) fn image(&self) -> Option<&str> {
        self.image.as_deref().map(str::trim).filter(|url| is_web(url) || url.starts_with("data:image/"))
    }

    /// The part's page, only when it is a web address.
    pub(super) fn link(&self) -> Option<(&str, &str)> {
        self.link.as_ref().map(|(label, url)| (label.as_str(), url.as_str())).filter(|(_, url)| is_web(url))
    }
}

/// Links and images come from catalog and vendor data: only web addresses are ever put on the page.
fn is_web(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

impl Group {
    /// The group's action, unless it would open something that is not a web address.
    pub(super) fn action(&self) -> Option<&Action> {
        self.action.as_ref().filter(|action| !matches!(action, Action::Link { url, .. } if !is_web(url)))
    }

    pub fn new(kind: GroupKind, title: impl Into<String>) -> Self {
        Self {
            kind,
            title: title.into(),
            attrs: Vec::new(),
            subtotals: Vec::new(),
            usd: 0.0,
            action: None,
            copy_list: None,
            csv: None,
            flags: Vec::new(),
            detail: None,
            private: false,
            parts: Vec::new(),
        }
    }
}
