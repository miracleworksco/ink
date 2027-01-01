//! Text formatting, HTML escaping, prose markup, and inline Lucide icon helpers shared by both parts pages.

/// `$1,234.50`, `1,234.50 INR`; sub-cent prices keep their digits; never `-0.00`.
pub fn money(value: f64, currency: &str) -> String {
    let value = if value.abs() < 5e-7 { 0.0 } else { value };
    let amount = if value != 0.0 && value.abs() < 0.005 {
        format!("{value:.6}").trim_end_matches('0').to_owned()
    } else {
        let fixed = format!("{:.2}", value.abs());
        let (whole, cents) = fixed.split_once('.').unwrap_or((&fixed, "00"));
        let mut grouped = String::new();
        for (index, digit) in whole.chars().enumerate() {
            if index > 0 && (whole.len() - index) % 3 == 0 {
                grouped.push(',');
            }
            grouped.push(digit);
        }
        format!("{}{grouped}.{cents}", if value < 0.0 && fixed != "0.00" { "-" } else { "" })
    };
    match currency {
        "USD" | "usd" => format!("${amount}"),
        "" => amount,
        other => format!("{amount} {other}"),
    }
}

/// A bare identifier (`balance-ring`, `aluminum-6061`) as words (`Balance ring`, `Aluminum 6061`).
/// Anything already written for people (spaces, capitals, punctuation) is returned unchanged.
pub fn humanize(name: &str) -> String {
    const UPPER: &[&str] = &["tpu", "pla", "petg", "abs", "asa", "pcb", "usb", "cnc", "led", "imu", "fdm"];
    // More than one segment with digits is a part number (`p-1678-26c-1907`), not a phrase.
    let is_identifier = !name.is_empty()
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        && name.bytes().any(|b| b.is_ascii_lowercase())
        && name.split(['-', '_']).filter(|word| word.bytes().any(|b| b.is_ascii_digit())).count() <= 1;
    if !is_identifier {
        return name.to_owned();
    }
    let mut out = String::with_capacity(name.len());
    for (index, word) in name.split(['-', '_']).filter(|word| !word.is_empty()).enumerate() {
        if index > 0 {
            out.push(' ');
        }
        if UPPER.contains(&word) {
            out.push_str(&word.to_ascii_uppercase());
        } else if index == 0 {
            let mut chars = word.chars();
            out.extend(chars.next().map(|first| first.to_ascii_uppercase()));
            out.push_str(chars.as_str());
        } else {
            out.push_str(word);
        }
    }
    out
}

/// A catalog name without the part number it leads with: the number has its own line.
/// `WCP-0784 flanged ball bearing` with number `WCP-0784` → `Flanged ball bearing`.
pub fn part_name(name: &str, number: Option<&str>) -> String {
    let rest = number.filter(|number| number.len() >= 3).and_then(|number| name.strip_prefix(number)).and_then(|rest| rest.strip_prefix([' ', ',', ':'])).map(str::trim_start);
    match rest.filter(|rest| rest.chars().any(char::is_alphabetic)) {
        Some(rest) => {
            let mut chars = rest.chars();
            chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
        }
        None => name.to_owned(),
    }
}

/// Assembly instance paths as places: `root/gimbal/yoke/ring-screw-0` → `gimbal › yoke › ring-screw-0`.
pub fn places(instance_paths: &[String]) -> Vec<String> {
    instance_paths
        .iter()
        .map(|path| path.split('/').filter(|segment| !segment.is_empty()).skip_while(|segment| *segment == "root").collect::<Vec<_>>().join(" › "))
        .filter(|place| !place.is_empty())
        .collect()
}

pub fn plural(n: usize, one: &'static str, many: &'static str) -> &'static str {
    if n == 1 { one } else { many }
}

/// Command-line plumbing (`--live`, offline mode, catalog snapshots, `via ink step/mesh/drawing`)
/// that means nothing on a page.
pub fn is_cli_hint(text: &str) -> bool {
    let lower = text.to_lowercase();
    ["--live", "offline mode", "offline:", "catalog snapshot", "no live price check", "via `ink ", "via ink "].iter().any(|hint| lower.contains(hint))
}

/// Pack and minimum-order prose (`Sold in packs of 10; ordering 1 pack(s)`), which the quantity
/// column and the Order fact already say.
pub fn is_pack_note(text: &str) -> bool {
    let lower = text.to_lowercase();
    ["sold in packs of", "pack of ", "pack size", "vendor moq", "minimum order"].iter().any(|prose| lower.contains(prose)) || (lower.contains("ordering") && lower.contains("pack"))
}

fn escape(out: &mut String, value: &str, multiline: bool) {
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '\r' if multiline => out.push_str("&#13;"),
            '\n' if multiline => out.push_str("&#10;"),
            '\t' if multiline => out.push_str("&#9;"),
            ch => out.push(ch),
        }
    }
}

pub fn esc(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    escape(&mut out, value, false);
    out
}

/// Keep tabs and line breaks exact in a data attribute.
pub fn attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    escape(&mut out, value, true);
    out
}

/// Escape prose, then set paired backticks as inline code. Leave an unmatched one literal.
pub fn prose(mut text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    while let Some((before, rest)) = text.split_once('`')
        && let Some((code, after)) = rest.split_once('`')
    {
        escape(&mut out, before, false);
        out.push_str("<code>");
        escape(&mut out, code, false);
        out.push_str("</code>");
        text = after;
    }
    escape(&mut out, text, false);
    out
}

pub fn chevron() -> String {
    icon("chevron-down").replacen("class=\"", "class=\"ink-chevron ", 1)
}

/// An inline Lucide icon.
pub fn icon(name: &str) -> String {
    let body = match name {
        "moon" => "<path d=\"M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z\"/>",
        "sun" => {
            "<circle cx=\"12\" cy=\"12\" r=\"4\"/><path d=\"M12 2v2\"/><path d=\"M12 20v2\"/><path d=\"m4.93 4.93 1.41 1.41\"/><path d=\"m17.66 17.66 1.41 1.41\"/><path d=\"M2 12h2\"/><path d=\"M20 12h2\"/><path d=\"m6.34 17.66-1.41 1.41\"/><path d=\"m19.07 4.93-1.41 1.41\"/>"
        }
        "printer" => {
            "<path d=\"M6 18H4a2 2 0 0 1-2-2v-5a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v5a2 2 0 0 1-2 2h-2\"/><path d=\"M6 9V3a1 1 0 0 1 1-1h10a1 1 0 0 1 1 1v6\"/><rect x=\"6\" y=\"14\" width=\"12\" height=\"8\" rx=\"1\"/>"
        }
        "check" => "<path d=\"M20 6 9 17l-5-5\"/>",
        "copy" => "<rect width=\"14\" height=\"14\" x=\"8\" y=\"8\" rx=\"2\" ry=\"2\"/><path d=\"M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2\"/>",
        "x" => "<path d=\"M18 6 6 18\"/><path d=\"m6 6 12 12\"/>",
        "ellipsis" => "<circle cx=\"12\" cy=\"12\" r=\"1\"/><circle cx=\"19\" cy=\"12\" r=\"1\"/><circle cx=\"5\" cy=\"12\" r=\"1\"/>",
        "arrow-up-right" => "<path d=\"M7 7h10v10\"/><path d=\"M7 17 17 7\"/>",
        "circle-x" => "<circle cx=\"12\" cy=\"12\" r=\"10\"/><path d=\"m15 9-6 6\"/><path d=\"m9 9 6 6\"/>",
        "chevron-down" => "<path d=\"m6 9 6 6 6-6\"/>",
        _ => "",
    };
    format!("<svg class=\"ink-icon ink-i-{name}\" viewBox=\"0 0 24 24\" aria-hidden=\"true\">{body}</svg>")
}
