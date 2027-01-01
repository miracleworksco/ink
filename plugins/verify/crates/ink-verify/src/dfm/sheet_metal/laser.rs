//! Shop limits are conditional on the order. A missing laser table or a
//! shop the customer never named cannot turn an estimate into a refusal.
use super::super::rules::LaserRow;
use super::{DfmDiagnostic, DfmSeverity, PartCtx, diag};
use ink_core::V3;

#[derive(Clone, Copy)]
pub(super) struct Laser<'a> {
    pub t: f64,
    pub row: Option<&'a LaserRow>,
    pub named: bool,
    pub temper: bool,
    pub osh: bool,
}

impl<'a> Laser<'a> {
    pub fn read(ctx: &'a PartCtx, t: f64) -> Self {
        let part = &ctx.scene.parts[ctx.idx];
        let material = ctx.material().unwrap_or("").to_ascii_lowercase().replace([' ', '_'], "-").replace("aluminium", "aluminum");
        let alloy = material.strip_prefix("aluminum-").unwrap_or(&material);
        let temper = matches!(alloy, "5052-h32" | "5052-h32-sheet");
        let named = part.manufacturer.as_deref().is_some_and(super::laser::sendcutsend);
        let row = ctx.rules.sendcutsend_5052.iter().find(|r| named && (temper || alloy == "5052") && (r.thickness * 1000.).round() == (t * 1000.).round());
        Self { row, t, named, temper, osh: part.manufacturer.as_deref() == Some("OSH Cut") }
    }

    pub fn question(self, name: &str, at: V3, why: &str) -> DfmDiagnostic {
        diag(
            DfmSeverity::Warning,
            "sheet_stock_unknown",
            name,
            "matching shop, alloy, temper and gauge",
            self.t,
            0.,
            "mm",
            at,
            why,
            "State the grade and temper and confirm the available thickness and tooling with the shop.",
        )
    }

    pub fn cut(self, name: &str, at: V3, width: f64, round: bool) -> Option<DfmDiagnostic> {
        let t = self.t;
        let (limit, hard, source) = if let Some(r) = self.row.filter(|_| round) {
            let hard = width < r.hole - 1e-6;
            let rule = if hard { "minimum".to_string() } else { format!("minimum {:.4} mm, recommended", r.hole) };
            (if hard { r.hole } else { r.advised.unwrap_or(r.hole) }, hard, format!("SendCutSend {} {rule} hole diameter", r.stock))
        } else {
            (t, false, "Ask your shop about cuts narrower than the sheet thickness".to_string())
        };
        if width >= limit - 1e-6 {
            return None;
        }
        let feature = if round { "Hole diameter" } else { "Cutout width" };
        Some(diag(
            if hard { DfmSeverity::Error } else { DfmSeverity::Warning },
            "sheet_small_hole",
            name,
            &source,
            width,
            limit,
            "mm",
            at,
            format!("{feature} {width:.4} mm in {t:.4} mm stock. {source} ({limit:.4} mm)."),
            format!("Check this cut with the shop, enlarge it to {:.3} mm or finish it after laser cutting.", super::repair_mm(limit)),
        ))
    }

    pub fn web(self, name: &str, at: V3, width: f64, bridge: bool) -> Option<DfmDiagnostic> {
        let t = self.t;
        let feature = if bridge { "bridge between open cuts" } else { "hole to edge or another cut" };
        let (limit, source) = if let Some(r) = self.row {
            (if bridge { r.bridge } else { r.edge }, format!("SendCutSend {} minimum", r.stock))
        } else {
            (if bridge || self.osh { t } else { 2. * t }, "Ask your shop about this spacing".to_string())
        };
        if width >= limit - 1e-6 {
            return None;
        }
        let code = if !bridge && self.row.is_none() && width >= t - 1e-6 { "sheet_edge_spacing" } else { "sheet_narrow_web" };
        Some(diag(
            if self.row.is_some() { DfmSeverity::Error } else { DfmSeverity::Warning },
            code,
            name,
            format!("{source} for {feature}"),
            width,
            limit,
            "mm",
            at,
            format!("Metal remaining ({feature}) is {width:.4} mm in {t:.4} mm stock. {source} ({limit:.4} mm)."),
            format!("Leave at least {:.3} mm between the cut edges, or confirm the spacing with your shop.", super::repair_mm(limit)),
        ))
    }
}

pub(in crate::dfm) fn sendcutsend(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().replace([' ', ',', '.'], "").as_str(), "sendcutsend" | "sendcutsendllc")
}
