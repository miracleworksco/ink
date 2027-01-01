//! HTML rendering for the shared parts page (grouped-by-vendor and spreadsheet views, detail drawers, checkout bar).

use std::collections::BTreeSet;
use std::fmt::Write;

use super::assets::{Thumb, asset_css, brand, slug, vendor};
use super::text::{attr, chevron, esc, icon, is_cli_hint, money, plural, prose};
use super::{Action, Group, GroupKind, INK_UI_CSS, Page, Part, Price, REPORT_CSS, REPORT_JS};

/// Render the page as one static, dependency-free HTML document.
pub fn render(page: &Page) -> String {
    let mut h = String::with_capacity(96 * 1024);
    let vendors: BTreeSet<&str> = page.groups.iter().filter(|group| group.kind == GroupKind::Vendor).filter_map(|group| vendor(&group.title)).map(|vendor| vendor.key).collect();
    let thumbs: BTreeSet<Thumb> = page.groups.iter().flat_map(|group| &group.parts).filter(|part| part.image().is_none()).map(|part| part.thumb).collect();
    document_head(&mut h, &page.doc_title, &page.generator, &asset_css(&vendors, &thumbs));

    h.push_str("<main class=\"page\"");
    for (name, value) in &page.attrs {
        let _ = write!(h, " data-{name}=\"{}\"", esc(value));
    }
    let _ = write!(h, ">\n<header class=\"head\"><div class=\"head-text\"><h1>{}</h1><p class=\"sub\">{}</p></div>", esc(&page.title), esc(&page.subtitle));
    let _ = writeln!(
        h,
        "<div class=\"actions no-print\"><div class=\"ink-seg\" role=\"group\" aria-label=\"Layout\"><button type=\"button\" data-view-set=\"vendor\" aria-pressed=\"true\">By vendor</button><button type=\"button\" data-view-set=\"sheet\" aria-pressed=\"false\">Spreadsheet</button></div>{}</div></header>",
        page_buttons()
    );

    for note in &page.notes {
        let _ = writeln!(h, "<p class=\"fine\">{}</p>", esc(note));
    }
    if let Some(bench) = &page.bench {
        let _ = write!(h, "<details class=\"ink-disclosure bench\" data-section=\"bench\"><summary>{} {}</summary><ul>", esc(&bench.summary), chevron());
        for line in &bench.lines {
            let _ = write!(h, "<li><span>{}</span><span>{}</span><span>{}</span></li>", line.quantity, esc(&line.name), esc(&line.have));
        }
        h.push_str("</ul></details>\n");
    }

    h.push_str(
        "<div class=\"parts\">\n<div class=\"cols\" aria-hidden=\"true\"><span></span><span>Part</span><span>Vendor</span><span class=\"r\">Qty</span><span class=\"r\">Price</span></div>\n",
    );
    let mut part_id = 0usize;
    for (index, group) in page.groups.iter().enumerate() {
        group_section(&mut h, group, index, &mut part_id);
    }
    h.push_str("</div>\n");
    checkout_bar(&mut h, page);
    let _ = writeln!(
        h,
        "<dialog class=\"drawer\" id=\"detail\" aria-label=\"Details\"><button type=\"button\" class=\"ink-btn drawer-close\" data-variant=\"ghost\" data-size=\"icon\" data-close aria-label=\"Close\">{}</button><div class=\"drawer-body\"></div></dialog>\n</main>\n<script>{REPORT_JS}</script>\n</body>\n</html>",
        icon("x")
    );
    h
}

/// Render a page that carries only a refusal: no rows, links or prices.
pub fn render_refusal(doc_title: &str, generator: &str, title: &str, subtitle: &str, reason: &str) -> String {
    let mut h = String::with_capacity(32 * 1024);
    document_head(&mut h, doc_title, generator, "");
    let _ = writeln!(
        h,
        "<main class=\"page\">\n<header class=\"head\"><div class=\"head-text\"><h1>{}</h1><p class=\"sub\">{}</p></div><div class=\"actions no-print\">{}</div></header>\n<div class=\"ink-alert\" data-variant=\"error\" role=\"alert\" data-refused>{}<div><strong>Refused to render this packet.</strong> {}.</div></div>\n</main>\n<script>{REPORT_JS}</script>\n</body>\n</html>",
        esc(title),
        esc(subtitle),
        page_buttons(),
        icon("circle-x"),
        esc(reason)
    );
    h
}

fn group_section(h: &mut String, group: &Group, index: usize, part_id: &mut usize) {
    let kind = match group.kind {
        GroupKind::Vendor => "vendor",
        GroupKind::Make => "make",
        GroupKind::Unsourced => "unsourced",
    };
    let known = (group.kind == GroupKind::Vendor).then(|| vendor(&group.title)).flatten();
    let _ = write!(h, "<section class=\"group\" data-section=\"{kind}\" data-vendor=\"{}\"", known.map_or_else(|| slug(&group.title), |vendor| vendor.key.to_owned()));
    for (name, value) in &group.attrs {
        let _ = write!(h, " data-{name}=\"{}\"", esc(value));
    }
    if group.private {
        h.push_str(" data-private");
    }
    if let Some((file, csv)) = &group.csv {
        let _ = write!(h, " data-csv=\"{}\" data-filename=\"{}\"", attr(csv), esc(file));
    }
    let detail_id = group.detail.as_ref().map(|_| format!("g{index}"));
    h.push_str(">\n<header class=\"group-head\">");
    if group.kind == GroupKind::Vendor {
        h.push_str("<h2 class=\"brand\">");
        brand(h, &group.title, false);
        h.push_str("</h2>");
    } else {
        let _ = write!(h, "<h2 class=\"brand plain\">{}</h2>", esc(&group.title));
    }
    // The vendor's total, set as large as the heading and flush with the price column. A custom
    // part with no price yet reads `Quote`; a catalog line with no price adds nothing here.
    if let Some((first, rest)) = group.subtotals.split_first() {
        let partial = group.parts.iter().any(|part| matches!(part.price, Price::None));
        let _ = write!(h, "<span class=\"subtotal\">{}", esc(first));
        for subtotal in rest {
            let _ = write!(h, " + {}", esc(subtotal));
        }
        if partial {
            h.push_str("<span class=\"subtotal-note\">partial</span>");
        }
        h.push_str("</span>");
    } else if group.parts.iter().any(|part| matches!(part.price, Price::Quote)) {
        h.push_str("<span class=\"subtotal quote\">Quote</span>");
    }
    h.push_str("</header>\n");
    for part in &group.parts {
        let id = format!("p{part_id}");
        *part_id += 1;
        let name = esc(&part.name);
        let link = part.link().map(|(label, url)| (esc(label), esc(url)));
        h.push_str("<div class=\"row\">");
        thumbnail(h, part);
        let _ = write!(h, "<span class=\"part\"><span class=\"name\"><button type=\"button\" class=\"open\" data-detail=\"{id}\">{name}</button>");
        if let (true, Some((label, url))) = (part.link_on_row, &link) {
            let _ = write!(
                h,
                "<a class=\"go no-print\" href=\"{url}\" target=\"_blank\" rel=\"noopener noreferrer\" aria-label=\"{label}\" title=\"{label}\">{}</a>",
                icon("arrow-up-right")
            );
        }
        h.push_str("</span>");
        let line = part.number.as_deref().or(part.spec.as_deref());
        if line.is_some() || part.flag.is_some() {
            h.push_str("<span class=\"pn\">");
            h.push_str(&esc(line.unwrap_or_default()));
            if let Some(flag) = &part.flag {
                let _ = write!(h, "{}<span class=\"bad\">{}</span>", if line.is_some() { " · " } else { "" }, esc(flag));
            }
            h.push_str("</span>");
        }
        if let Some(note) = &part.price_note {
            let _ = write!(h, "<span class=\"price-note\">{}</span>", esc(note));
        }
        h.push_str("</span><span class=\"vendor\">");
        match (group.kind, &part.source) {
            (GroupKind::Vendor, _) => brand(h, &group.title, false),
            (_, Some(source)) => h.push_str(&esc(source)),
            _ => h.push('–'),
        }
        let _ = write!(h, "</span><span class=\"qty\">{}", part.quantity);
        if let Some(note) = &part.quantity_note {
            let _ = write!(h, "<small>{}</small>", esc(note));
        }
        h.push_str("</span>");
        match &part.price {
            Price::Amount(amount) => {
                let _ = write!(h, "<span class=\"price\">{}</span>", esc(amount));
            }
            Price::Quote => h.push_str("<span class=\"price quote\">Quote</span>"),
            Price::None => h.push_str("<span class=\"price none\">–</span>"),
        }
        h.push_str("</div>\n");
        part_detail(h, part, &id, &name, link);
    }
    group_foot(h, group, detail_id.as_deref());
    if let (Some(id), Some(detail)) = (&detail_id, &group.detail) {
        let _ = write!(h, "<template id=\"{id}\"><h2 class=\"d-name\">");
        brand(h, &group.title, false);
        let _ = writeln!(h, "</h2>{detail}</template>");
    }
    h.push_str("</section>\n");
}

/// Under the vendor's rows: what stopped an order (quiet, on the left), the `⋯` menu and the one
/// action. Nothing at all when the vendor has none of these.
fn group_foot(h: &mut String, group: &Group, detail_id: Option<&str>) {
    let mut foot = String::new();
    for flag in &group.flags {
        match detail_id {
            Some(id) => {
                let _ = write!(foot, "<button type=\"button\" class=\"flag\" data-detail=\"{id}\">{}</button>", esc(flag));
            }
            None => {
                let _ = write!(foot, "<span class=\"flag\">{}</span>", esc(flag));
            }
        }
    }
    overflow_menu(&mut foot, group, detail_id);
    if let Some(action) = group.action() {
        action_button(&mut foot, action, detail_id, None);
    }
    if !foot.is_empty() {
        let _ = writeln!(h, "<footer class=\"group-foot\">{foot}</footer>");
    }
    match group.action() {
        Some(Action::Link { .. }) if group.private => h.push_str("<div class=\"print-only\">Private link, open from the digital packet</div>\n"),
        Some(Action::Link { url, .. }) => {
            let _ = writeln!(h, "<div class=\"print-only\">{}</div>", esc(url));
        }
        _ => {}
    }
}

/// The group's one action, as the footer button or (with `pay`) as its logo button in the bar.
fn action_button(h: &mut String, action: &Action, detail_id: Option<&str>, pay: Option<&str>) {
    let class = if pay.is_some() { "pay" } else { "act" };
    let mut label = String::new();
    let text = match action {
        Action::Link { label, .. } | Action::Copy { label, .. } | Action::Detail { label } => *label,
    };
    match pay {
        Some(vendor) => brand(&mut label, vendor, true),
        None => label.push_str(text),
    }
    match action {
        Action::Link { url, copy, .. } => {
            let _ = write!(h, "<a class=\"ink-btn {class} no-print\" data-variant=\"outline\" href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\"", esc(url));
            if let Some(copy) = copy {
                let _ = write!(h, " data-copy=\"{}\"", attr(copy));
            }
            if let Some(vendor) = pay {
                let _ = write!(h, " title=\"{text} at {}\"", esc(vendor));
            }
            // The arrow becomes a check for a moment only when the click also copied something.
            let copied = if copy.is_some() { icon("check") } else { String::new() };
            let _ = write!(h, ">{label}{}{copied}</a>", icon("arrow-up-right").replacen("class=\"", "class=\"swap ", 1));
        }
        Action::Copy { text: list, .. } => {
            let _ = write!(h, "<button type=\"button\" class=\"ink-btn {class} no-print\" data-variant=\"outline\" data-copy=\"{}\"", attr(list));
            if let Some(vendor) = pay {
                let _ = write!(h, " title=\"{text} for {}\"", esc(vendor));
            }
            let _ = write!(h, ">{label}{}{}</button>", icon("copy").replacen("class=\"", "class=\"swap ", 1), icon("check"));
        }
        Action::Detail { .. } => {
            let _ = write!(h, "<button type=\"button\" class=\"ink-btn {class} no-print\" data-variant=\"outline\" data-detail=\"{}\"", detail_id.unwrap_or_default());
            if let Some(vendor) = pay {
                let _ = write!(h, " title=\"{text} at {}\"", esc(vendor));
            }
            let _ = write!(h, ">{label}</button>");
        }
    }
}

/// The quiet `⋯` beside the action: whatever the action itself does not already do.
fn overflow_menu(h: &mut String, group: &Group, detail_id: Option<&str>) {
    let mut items = String::new();
    if let (Some(id), false) = (detail_id, matches!(group.action(), Some(Action::Detail { .. }))) {
        let _ = write!(items, "<button type=\"button\" role=\"menuitem\" data-detail=\"{id}\">Order details</button>");
    }
    let action_copies = matches!(group.action(), Some(Action::Copy { .. }) | Some(Action::Link { copy: Some(_), .. }));
    if let (Some(list), false) = (&group.copy_list, action_copies) {
        let _ = write!(items, "<button type=\"button\" role=\"menuitem\" data-copy=\"{}\">Copy part list{}</button>", attr(list), icon("check"));
    }
    if group.csv.is_some() {
        items.push_str("<button type=\"button\" role=\"menuitem\" data-download>Download CSV</button>");
    }
    if !items.is_empty() {
        let _ = write!(
            h,
            "<details class=\"menu no-print\"><summary class=\"ink-btn\" data-variant=\"ghost\" data-size=\"icon\" aria-label=\"More for {}\">{}</summary><div class=\"menu-list\" role=\"menu\">{items}</div></details>",
            esc(&group.title),
            icon("ellipsis")
        );
    }
}

/// The part's small tile: its own photo, else the line-art glyph of its kind.
fn thumbnail(h: &mut String, part: &Part) {
    match part.image() {
        Some(url) => {
            let _ = write!(h, "<span class=\"thumb photo\"><img src=\"{}\" alt=\"\" loading=\"lazy\"/></span>", esc(url));
        }
        None => {
            let _ = write!(h, "<span class=\"thumb th-{}\"></span>", part.thumb.key());
        }
    }
}

/// The part's drawer: its photo large when it has one (a glyph is never blown up to hero size),
/// its number (click to copy), facts, notes, how many the model uses, and its page at the vendor.
/// Kept in an inert `<template>` until the row is opened.
fn part_detail(h: &mut String, part: &Part, id: &str, name: &str, link: Option<(String, String)>) {
    let _ = write!(h, "<template id=\"{id}\">");
    let image = part.image();
    if let Some(url) = image {
        let _ = write!(h, "<div class=\"d-hero\"><img src=\"{}\" alt=\"\" loading=\"lazy\"/></div>", esc(url));
    }
    h.push_str("<div class=\"d-head\">");
    if image.is_none() {
        thumbnail(h, part);
    }
    let _ = write!(h, "<div class=\"d-title\"><h2 class=\"d-name\">{name}</h2>");
    if let Some(number) = &part.number {
        let _ = write!(
            h,
            "<button type=\"button\" class=\"d-pn\" data-copy=\"{}\" title=\"Copy part number\"><span>{}</span>{}{}</button>",
            attr(part.copy.as_deref().unwrap_or(number)),
            esc(number),
            icon("copy").replacen("class=\"", "class=\"swap ", 1),
            icon("check")
        );
    }
    h.push_str("</div></div>");
    if let Some(flag) = &part.flag {
        let _ = write!(h, "<p class=\"d-flag\">{}</p>", esc(flag));
    }
    if !part.facts.is_empty() {
        h.push_str("<dl class=\"d-facts\">");
        for (label, value) in &part.facts {
            let _ = write!(h, "<dt>{}</dt><dd>{}</dd>", esc(label), esc(value));
        }
        h.push_str("</dl>");
    }
    // A count, never the model tree: one placement of a single part says nothing new.
    let in_model = part.used_in.len();
    if in_model > 1 || (in_model == 1 && part.quantity != 1) {
        let _ = write!(h, "<p class=\"d-used\">{in_model} in model</p>");
    }
    for note in part.price_note.iter().chain(&part.notes).filter(|note| !is_cli_hint(note)) {
        let _ = write!(h, "<p class=\"d-note\">{}</p>", prose(note));
    }
    if let Some((label, url)) = link {
        let _ =
            write!(h, "<a class=\"ink-btn d-link\" data-variant=\"outline\" href=\"{url}\" target=\"_blank\" rel=\"noopener noreferrer\">{label}{}</a>", icon("arrow-up-right"));
    }
    h.push_str("</template>\n");
}

/// The bar under the list: the total, and in the spreadsheet view one logo button per vendor.
///
/// Only real money is totalled: `$142.50 + 2 quotes`, or just `3 quotes` while nothing is priced,
/// and never `$0.00`. While a line has no price on file it is no total, and says of how many lines.
fn checkout_bar(h: &mut String, page: &Page) {
    let usd: f64 = page.groups.iter().map(|group| group.usd).sum();
    // Other currencies are never converted or folded into the dollar figure.
    let mut amounts: Vec<String> = page.groups.iter().flat_map(|group| &group.subtotals).filter(|subtotal| !subtotal.starts_with('$')).cloned().collect();
    if usd >= 0.005 {
        amounts.insert(0, money(usd, "USD"));
    }
    let quotes = page.groups.iter().flat_map(|group| &group.parts).filter(|part| matches!(part.price, Price::Quote)).count();
    let pays: Vec<(usize, &Group)> = page.groups.iter().enumerate().filter(|(_, group)| group.kind == GroupKind::Vendor && group.action().is_some()).collect();
    let total = !amounts.is_empty() || quotes > 0;
    if !total && pays.is_empty() {
        return;
    }
    let _ = write!(h, "<footer class=\"bar{}\">", if total { "" } else { " bare" });
    let quotes_text = format!("{quotes} {}", plural(quotes, "quote", "quotes"));
    let unpriced = page.groups.iter().flat_map(|group| &group.parts).filter(|part| matches!(part.price, Price::None)).count();
    if let Some((first, rest)) = amounts.split_first() {
        let _ = write!(h, "<div class=\"total\"><span class=\"label\">{}</span><span class=\"amount\">{}</span>", if unpriced > 0 { "Priced so far" } else { "Total" }, esc(first));
        let mut plus: Vec<String> = rest.to_vec();
        if quotes > 0 {
            plus.push(quotes_text);
        }
        if unpriced > 0 {
            plus.push(format!("{unpriced} with no price"));
        }
        for more in plus {
            let _ = write!(h, "<span class=\"plus\">+ {}</span>", esc(&more));
        }
        h.push_str("</div>");
    } else if quotes > 0 {
        let _ = write!(h, "<div class=\"total\"><span class=\"amount quote\">{quotes_text}</span></div>");
    }
    h.push_str("<span class=\"spacer\"></span><div class=\"pays no-print\">");
    for (index, group) in pays {
        if let Some(action) = group.action() {
            action_button(h, action, Some(&format!("g{index}")), Some(&group.title));
        }
    }
    h.push_str("</div></footer>\n");
}

fn document_head(h: &mut String, title: &str, generator: &str, asset_css: &str) {
    let _ = writeln!(
        h,
        "<!DOCTYPE html>\n<html lang=\"en\" data-view=\"vendor\">\n<head>\n<meta charset=\"utf-8\"/>\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"/>\n<meta name=\"color-scheme\" content=\"light dark\"/>\n<meta name=\"generator\" content=\"{}\"/>\n<title>{}</title>\n<script>(function(){{var d=document.documentElement;try{{var q=new URLSearchParams(location.search),t=q.get(\"theme\"),\nv=q.get(\"view\")||localStorage.getItem(\"ink:parts-view\");t=t===\"dark\"||t===\"light\"?t:localStorage.getItem(\"ink:theme\");\nif(t===\"dark\"||t===\"light\")d.dataset.theme=t;if(v===\"sheet\")d.dataset.view=v}}catch(e){{}}}})();</script>\n<style>{INK_UI_CSS}{REPORT_CSS}{asset_css}</style>\n</head>\n<body>",
        esc(generator),
        esc(title)
    );
}

fn page_buttons() -> String {
    format!(
        "<button type=\"button\" class=\"ink-btn\" id=\"btnTheme\" data-variant=\"ghost\" data-size=\"icon\" aria-label=\"Switch to dark theme\">{}{}</button><button type=\"button\" class=\"ink-btn\" data-variant=\"ghost\" data-size=\"icon\" data-print aria-label=\"Print\">{}</button>",
        icon("moon"),
        icon("sun"),
        icon("printer")
    )
}
