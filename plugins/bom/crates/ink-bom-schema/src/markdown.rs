//! Markdown pieces shared by `ink bom` and `ink buy` reports, so both say the same thing the same way.

use std::fmt::Write;

use crate::{BatchScalingSummary, CategoryCostRow, CustomFabEstimate, HarnessConductor, HarnessCutEntry, HarnessCutSummary};

/// Escape free text for a Markdown table cell or line: no HTML, no emphasis, no cell breaks.
pub fn text(value: &str) -> String {
    let mut escaped = String::new();
    for ch in value.chars() {
        match ch {
            '\r' => {}
            '\n' => escaped.push(' '),
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '\\' | '|' | '`' | '*' | '_' | '[' | ']' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            ch => escaped.push(ch),
        }
    }
    escaped
}

/// A code span showing `value` verbatim. Backslash escapes are literal inside one, so only line
/// breaks are folded and the fence outgrows any backtick run in the value.
pub fn code(value: &str) -> String {
    let value = value.replace(['\r', '\n'], " ");
    let longest_run = value.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest_run + 1);
    let pad = if value.starts_with('`') || value.ends_with('`') { " " } else { "" };
    format!("{fence}{pad}{value}{pad}{fence}")
}

/// What a list was worked out with, where that is not its file as it is.
pub fn made_with(made: Option<&crate::command::MadeWith>) -> Option<String> {
    made.map(crate::command::MadeWith::options).filter(|o| !o.is_empty()).map(|o| format!("- **Made with:** {}", code(&o)))
}

/// [`code`] for a table cell: GFM reads `\|` as a literal pipe even inside a code span there.
pub fn cell_code(value: &str) -> String {
    code(&value.replace('|', "\\|"))
}

/// A Markdown link whose URL cannot close the link or break a table cell.
pub fn link(label: &str, url: &str) -> String {
    let mut escaped = String::new();
    for ch in url.chars() {
        if matches!(ch, '(' | ')' | '<' | '>' | '\\' | '|') || ch.is_whitespace() {
            for byte in ch.encode_utf8(&mut [0; 4]).bytes() {
                let _ = write!(escaped, "%{byte:02X}");
            }
        } else {
            escaped.push(ch);
        }
    }
    format!("[{}]({escaped})", text(label))
}

/// Sides to 0.01 mm, or 0.001 mm where that digit is real (`2.032`, a 0.080 in sheet).
pub fn dimensions(sides: [f64; 3]) -> String {
    let side = |v: f64| if ((v * 100.0).round() - v * 100.0).abs() < 1e-6 { format!("{v:.2}") } else { format!("{v:.3}") };
    sides.map(side).join(" × ")
}

/// The 1-unit vs N-unit COTS comparison, with what the batch saves and what it leaves out.
pub fn write_batch_scaling(md: &mut String, bs: &BatchScalingSummary) {
    let pct = bs.cots_savings_pct.map_or_else(String::new, |p| format!(" ({p:.1}%)"));
    let _ = writeln!(md, "\n## Batch Build Scaling (1 unit vs {} units)\n", bs.units);
    let _ = writeln!(md, "| Metric | 1 Unit | {}× Linear | {}× Batch | Per Unit (Batch) | Savings |", bs.units, bs.units);
    let _ = writeln!(md, "| --- | ---: | ---: | ---: | ---: | ---: |");
    let _ = writeln!(
        md,
        "| Known COTS Order (USD) | ${:.2} | ${:.2} | ${:.2} | ${:.2} | ${:.2}{pct} |",
        bs.single_unit_cots_order_cost_usd, bs.linear_cots_order_cost_usd, bs.batch_cots_order_cost_usd, bs.per_unit_cots_order_cost_usd, bs.total_cots_savings_usd
    );
    for (cur, c) in &bs.non_usd {
        let cpct = c.savings_pct.map_or_else(String::new, |p| format!(" ({p:.1}%)"));
        let _ = writeln!(
            md,
            "| Known COTS Order ({}) | {:.2} {cur} | {:.2} {cur} | {:.2} {cur} | {:.2} {cur} | {:.2} {cur}{cpct} |",
            text(cur),
            c.single_unit_order_cost,
            c.linear_order_cost,
            c.batch_order_cost,
            c.per_unit_order_cost,
            c.total_savings
        );
    }
    let mut notes = Vec::new();
    if bs.pack_and_moq_savings_usd > 0.0 || bs.packs_saved > 0 {
        notes.push(format!("pack/MOQ sharing: ${:.2} ({} packs avoided)", bs.pack_and_moq_savings_usd, bs.packs_saved));
    }
    if bs.price_break_savings_usd > 0.0 {
        notes.push(format!("quantity-break tiers: ${:.2}", bs.price_break_savings_usd));
    }
    if bs.stock_nesting_savings_usd > 0.0 || bs.bars_saved > 0 {
        notes.push(format!("bar-stock nesting: ${:.2} ({} stock lengths avoided)", bs.stock_nesting_savings_usd, bs.bars_saved));
    }
    if !notes.is_empty() {
        let _ = writeln!(md, "\nBatch savings breakdown: {}.", notes.join("; "));
    }
    if bs.excluded_tier_overflow_lines > 0 {
        let names = if bs.excluded_tier_overflow_names.is_empty() { String::new() } else { format!(" ({})", bs.excluded_tier_overflow_names.join(", ")) };
        let _ = writeln!(
            md,
            "\nNote: {} line(s) priced at 1 unit exceeded published quantity-break ceilings at {} units and are excluded from apples-to-apples batch comparison{names}.",
            bs.excluded_tier_overflow_lines, bs.units
        );
    }
    if let Some(warning) = bs.currency_change_warning() {
        let _ = writeln!(md, "\nNote: {}", text(&warning));
    }
}

/// The offline custom-fab estimate, kept separate from verified COTS totals.
pub fn write_custom_fab_estimate(md: &mut String, est: &CustomFabEstimate) {
    let units = est.batch_units.max(1);
    let _ = writeln!(md, "\n## Estimated Custom Fabrication (Offline Planning — Separate from Verified COTS)\n");
    let _ = writeln!(md, "> **Offline estimate (`estimated: true`):** {}\n", text(&est.disclaimer));
    let _ = writeln!(
        md,
        "- Known COTS order cost (USD): **${:.2}** *(untouched; verified/observed only)*\n- Estimated custom fabrication (USD, {} unit{}): **${:.2}** (${:.2}/unit · 3D Print ${:.2} · Sheet/Laser ${:.2} · CNC ${:.2} · PCB ${:.2})\n- Known COTS and estimated fabrication together (USD): **${:.2}**",
        est.cots_total_usd,
        units,
        if units == 1 { "" } else { "s" },
        est.estimated_custom_fab_usd,
        est.per_assembly_custom_fab_usd,
        est.print_3d_usd,
        est.sheet_metal_usd,
        est.cnc_machined_usd,
        est.pcb_fab_usd,
        est.estimated_total_build_usd,
    );
    if units > 1 && est.batch_amortization_savings_usd > 0.0 {
        let _ = writeln!(
            md,
            "- Custom-fab setup amortization savings vs {units}× linear: **${:.2}** (${:.2} linear → ${:.2} batch)",
            est.batch_amortization_savings_usd, est.linear_custom_fab_usd, est.estimated_custom_fab_usd
        );
    }
    let _ = writeln!(
        md,
        "\n| Part | Process | Material | Qty | Mass (g) | Est. Unit @ 1 | Est. Unit @ {units} | Est. Total (USD) |\n| --- | --- | --- | ---: | ---: | ---: | ---: | ---: |"
    );
    for p in &est.parts {
        let mass = p.total_mass_g.map_or_else(|| "—".to_owned(), |g| format!("{g:.1}"));
        let _ = writeln!(
            md,
            "| {} | {} | {} | {} | {mass} | ${:.2} | ${:.2} | ${:.2} |",
            text(&p.name),
            text(&p.process_label),
            text(&p.material),
            p.quantity,
            p.unit_cost_at_1_usd,
            p.unit_cost_at_batch_usd,
            p.total_cost_usd,
        );
    }
}

/// Known cost per category; non-USD amounts stay in their own column.
pub fn write_category_breakdown(md: &mut String, rows: &[CategoryCostRow]) {
    let has_non_usd = rows.iter().any(|r| !r.non_usd_subtotals.is_empty());
    md.push_str("\n## Cost Breakdown by Category\n\n");
    if has_non_usd {
        md.push_str("| Category | Lines | Priced / Unpriced | Known USD | USD Share | Other Currencies |\n| --- | ---: | ---: | ---: | ---: | --- |\n");
    } else {
        md.push_str("| Category | Lines | Priced / Unpriced | Known USD | USD Share |\n| --- | ---: | ---: | ---: | ---: |\n");
    }
    for row in rows {
        let usd = if row.known_usd > 0.0 || row.priced_lines > 0 && row.non_usd_subtotals.is_empty() { format!("${:.2}", row.known_usd) } else { "—".to_owned() };
        let share = row.share_usd_pct.map_or_else(|| "—".to_owned(), |p| format!("{p:.1}%"));
        if has_non_usd {
            let other = if row.non_usd_subtotals.is_empty() {
                "—".to_owned()
            } else {
                row.non_usd_subtotals.iter().map(|(cur, amt)| format!("{amt:.2} {}", text(cur))).collect::<Vec<_>>().join(", ")
            };
            let _ = writeln!(md, "| {} | {} | {} / {} | {usd} | {share} | {other} |", row.category.label(), row.line_items, row.priced_lines, row.unpriced_lines);
        } else {
            let _ = writeln!(md, "| {} | {} | {} / {} | {usd} | {share} |", row.category.label(), row.line_items, row.priced_lines, row.unpriced_lines);
        }
    }
}

/// Cut lengths and spool totals per harness, plus reel totals to buy.
pub fn write_harness_cut_list(md: &mut String, entries: &[HarnessCutEntry], summary: Option<&HarnessCutSummary>) {
    md.push_str("\n## Harness Cut List\n\n");
    md.push_str("| Harness | Type | Qty | Conductors | Spec / Gauge | Cut Lengths (mm) | Spool Total (mm) |\n| --- | --- | ---: | ---: | --- | --- | ---: |\n");
    for entry in entries {
        let _ = writeln!(
            md,
            "| {} | {} | {} | {} | {} | {} | {} |",
            text(&entry.label()),
            entry.kind.label(),
            entry.quantity,
            entry.conductor_count,
            text(&harness_spec(entry)),
            text(&format_cut_lengths(entry)),
            entry.spool_mm().map_or("—".to_owned(), |mm| format!("{mm:.3}")),
        );
    }
    if let Some(s) = summary {
        let mut parts = Vec::new();
        if s.total_wire_spool_mm > 0.0 {
            parts.push(format!("{:.3} mm ({:.3} m) wire", s.total_wire_spool_mm, s.total_wire_spool_mm / 1000.0));
        }
        if s.total_ribbon_length_mm > 0.0 {
            parts.push(format!("{:.3} mm ({:.3} m) ribbon", s.total_ribbon_length_mm, s.total_ribbon_length_mm / 1000.0));
        }
        let detail = if parts.len() > 1 { format!(" — {}", parts.join(" + ")) } else { String::new() };
        let _ = writeln!(md, "\nTotal spool length: {:.3} mm ({:.3} m){detail}.", s.total_spool_length_mm, s.total_spool_length_mm / 1000.0);
        if !s.reels.is_empty() {
            let reel_parts: Vec<String> = s.reels.iter().map(|r| format!("{} ({}): {:.2} m / {:.1} ft", r.spec(), r.order_as(), r.total_length_m, r.total_length_ft)).collect();
            let _ = writeln!(md, "Wire / ribbon reel totals: {}.", reel_parts.join("; "));
        }
    }
}

/// Gauge, jacket OD and ribbon size as plain text (also a CSV cell).
pub fn harness_spec(entry: &HarnessCutEntry) -> String {
    let mut parts = Vec::new();
    if let Some(gauge) = &entry.gauge {
        parts.push(gauge.clone());
    }
    if let Some(od) = entry.jacket_diameter_mm {
        parts.push(format!("OD {od:.2} mm"));
    }
    match (entry.width_mm, entry.thickness_mm) {
        (Some(w), Some(t)) => parts.push(format!("{w:.2} x {t:.2} mm")),
        (Some(w), None) => parts.push(format!("width {w:.2} mm")),
        _ => {}
    }
    if parts.is_empty() { "—".to_owned() } else { parts.join(", ") }
}

/// Compact unnamed bundles only when every cut is whole. Keep a partial stretch with its reason, even in a mixed bundle.
pub fn format_cut_lengths(entry: &HarnessCutEntry) -> String {
    if entry.conductors.is_empty() {
        return "—".to_owned();
    }
    let by_name = |c: &HarnessConductor| {
        let on = match (&c.from, &c.to) {
            (Some(a), Some(b)) => Some(format!("{a} to {b}")),
            (end, None) | (None, end) => end.clone(),
        };
        let not_whole = c.incomplete.as_ref().map(|why| format!("INCOMPLETE: {why}"));
        let more: Vec<String> = on.into_iter().chain(c.also.as_ref().map(|a| format!("with {a}"))).chain(not_whole).collect();
        let more = if more.is_empty() { String::new() } else { format!(" ({})", more.join(", ")) };
        let name = c.name.clone().unwrap_or_else(|| format!("#{}", c.index));
        format!("{name} {:.3}{more}", c.cut_length_mm)
    };
    if entry.conductors.iter().all(|c| c.name.is_some()) || entry.conductors.iter().any(|c| c.incomplete.is_some()) {
        return entry.conductors.iter().map(by_name).collect::<Vec<_>>().join(", ");
    }
    let first = entry.conductors[0].cut_length_mm;
    let all_same = entry.conductors.iter().all(|c| (c.cut_length_mm - first).abs() < 1e-6);
    if all_same {
        if entry.conductors.len() == 1 { format!("{first:.3}") } else { format!("{} x {first:.3}", entry.conductors.len()) }
    } else if entry.conductors.len() <= 8 {
        entry.conductors.iter().map(|c| format!("{:.3}", c.cut_length_mm)).collect::<Vec<_>>().join(", ")
    } else {
        format!("{:.3}..{:.3} ({} cuts)", entry.min_cut_length_mm, entry.max_cut_length_mm, entry.conductors.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_spans_show_values_verbatim_and_table_cells_stay_closed() {
        // Backslash escapes are literal in a code span, so `text` there would show `my\_robot`.
        assert_eq!(code("my_robot*v2.ink"), "`my_robot*v2.ink`");
        assert_eq!(code("a`b"), "``a`b``");
        assert_eq!(code("`x"), "`` `x ``");
        assert_eq!(cell_code("A|B\r\nC"), "`A\\|B  C`");
        // A trailing backslash cannot escape the cell's closing pipe.
        assert_eq!(text("C:\\dir\\|x"), "C:\\\\dir\\\\\\|x");
    }
}
