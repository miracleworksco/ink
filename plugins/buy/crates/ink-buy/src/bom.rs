//! Typed interface to `ink bom inspect --json` (and saved `bom.json` files).

mod export;
mod invoke;
#[cfg(test)]
mod tests;

pub use export::{export_ink_slice_to_dxf, export_ink_to_cad, export_ink_to_step, export_ink_to_stl, step_bounds_size_mm};
pub use ink_bom_schema::*;
pub use invoke::{BomInvokeOptions, extract_bom_if_available, is_bom_json, load_or_extract_bom, parse_bom_json};

/// [`ink_bom_schema::scale_bom_report`], with what planning would hold already held: a new quantity must not pick another seller for
/// a line whose part is in question.
pub fn scale_bom_report(report: &BomReport, units: usize) -> Result<BomReport, String> {
    let mut report = report.clone();
    (report.buy_by_vendor, report.summary.batch_scaling) = ink_bom_schema::holds::hold_open_lines(&report);
    ink_bom_schema::scale_bom_report(&report, units)
}

/// A syntactically valid three-letter currency code, normalized for comparisons.
pub fn currency_code(raw: &str) -> Option<String> {
    let code = raw.trim();
    (code.len() == 3 && code.bytes().all(|c| c.is_ascii_alphabetic())).then(|| normalize_currency(code))
}
