//! Cross-check the stock H3C Palette archive against Ink's plan. The XML reader
//! deliberately accepts Ink's one-tag-per-line format, not arbitrary Studio jobs.

use crate::bambu_3mf::h3c;
use serde_json::Value;

// Each full fan update on a direct N10 rack contains the part fan and
// both independent auxiliaries. An extra part-only restore precedes each
// switch. The firmware macro has its own separate fan controls.
pub(super) fn fan_groups(gcode: &str) -> bool {
    use crate::bambu_3mf::{PRINT_BODY_END, PRINT_BODY_START};
    use crate::multimaterial::{TOOLCHANGE_BLOCK_END, TOOLCHANGE_BLOCK_START};
    let mut inside = false;
    let mut stage = 0;
    let mut groups = 0;
    let mut switching = false;
    for l in gcode
        .lines()
        .skip_while(|l| *l != PRINT_BODY_START)
        .take_while(|l| *l != PRINT_BODY_END)
    {
        match l.trim() {
            TOOLCHANGE_BLOCK_START => {
                inside = true;
                continue;
            }
            TOOLCHANGE_BLOCK_END => {
                inside = false;
                continue;
            }
            _ if inside => continue,
            _ if l.starts_with("; TOOLCHANGE T") => {
                if stage != 1 || !switching {
                    return false;
                }
                stage = 0;
                switching = false;
                continue;
            }
            "M220 S100" => switching = true,
            _ => {}
        }
        let code = l.split(';').next().unwrap().trim();
        if code.starts_with("M107") {
            return false;
        }
        if !code.starts_with("M106 ") {
            continue;
        }
        let prefix = ["M106 S", "M106 P2 S", "M106 P10 S"][stage];
        if code
            .strip_prefix(prefix)
            .and_then(|s| s.parse::<u8>().ok())
            .is_none()
        {
            return false;
        }
        stage += 1;
        if stage == 3 {
            groups += 1;
            stage = 0;
        }
    }
    groups > 0 && stage == 0 && !inside && !switching
}

pub(super) fn check_plate(
    xml: &str,
    gcode: &str,
    project: &Value,
    assignments: &[usize],
    supports: bool,
    failures: &mut Vec<String>,
) {
    let cfg = gcode
        .lines()
        .skip_while(|l| *l != "; CONFIG_BLOCK_START")
        .take_while(|l| *l != "; CONFIG_BLOCK_END");
    let field = |key: &str, value: &str, sep: char| {
        let prefix = format!("; {key} = ");
        cfg.clone()
            .filter_map(|l| l.strip_prefix(&prefix))
            .eq([value])
            && project[key] == serde_json::json!(value.split(sep).collect::<Vec<_>>())
    };
    for key in ["enable_pre_heating", "handle_hotend_as_extruder"] {
        let prefix = format!("; {key} = ");
        if project[key] != "1"
            || !cfg
                .clone()
                .filter_map(|l| l.strip_prefix(&prefix))
                .eq(["1"])
        {
            failures.push(format!("H3C missing stock setting {key}"));
        }
    }
    for (key, csv) in h3c::rack_fields() {
        if !field(key, &csv, ',') {
            failures.push(format!("H3C stock rack mismatch in {key}"));
        }
    }
    // The direct rack has one extruder. Job groups are dense, independent of
    // what physical tray each tool maps to at submission time.
    let tools = assignments.len();
    let mut ordered = assignments.to_vec();
    ordered.sort_unstable();
    if !ordered.into_iter().eq(0..tools) {
        failures.push("H3C nozzle groups must be a permutation of the job tools".into());
    }
    let groups = assignments
        .iter()
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let carriage = vec!["1"; tools];
    if !field("filament_map", &carriage.join(","), ',')
        || !field("filament_nozzle_map", &groups, ',')
        || !field("filament_ids", &vec![h3c::PROFILE; tools].join(";"), ';')
    {
        failures.push("H3C G-code or project tool mapping mismatch".into());
    }
    let metadata = |key: &str, value: &str| {
        let prefix = format!("<metadata key=\"{key}\" ");
        xml.lines()
            .filter_map(|l| l.trim().strip_prefix(&prefix))
            .eq([format!("value=\"{value}\"/>")])
    };
    if !metadata("filament_maps", &carriage.join(" "))
        || !metadata("nozzle_diameters", "0.4")
        || !metadata("has_filament_switcher", "false")
    {
        failures.push("H3C plate nozzle or filament map mismatch".into());
    }
    let support_setting = if supports { "1" } else { "0" };
    if !metadata("support_used", &supports.to_string())
        || !cfg
            .clone()
            .filter_map(|l| l.strip_prefix("; enable_support = "))
            .eq([support_setting])
    {
        failures.push("H3C support settings disagree".into());
    }
    if !supports {
        let tower = gcode
            .lines()
            .take_while(|l| *l != "; HEADER_BLOCK_END")
            .filter_map(|l| l.strip_prefix("; support_material_on_wipe_tower: "));
        if !tower.eq(["0"])
            || !metadata("support_material_on_wipe_tower", "false")
            || !metadata("multi_nozzle_diameter_mode", "0")
            || !metadata("pause_count", "0")
            || !metadata("limit_filament_maps", &vec!["0"; tools].join(" "))
        {
            failures.push("H3C support, nozzle mode or tool limits mismatch".into());
        }
    }
    let mut filaments = xml
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("<filament "));
    let mut nozzles = xml
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("<nozzle "));
    for (t, group) in assignments.iter().enumerate() {
        let row = filaments.next().unwrap_or("");
        let nozzle = format!(
            r#"<nozzle id="{t}" extruder_id="1" nozzle_diameter="0.4" volume_type="Standard"/>"#
        );
        if !row.starts_with(&format!("<filament id=\"{}\" ", t + 1))
            || !row.contains(&format!(" group_id=\"{group}\" "))
            || !row.contains(r#" tray_info_idx="GFA20" "#)
            || !row.contains(r#" nozzle_diameter="0.40" volume_type="Standard" "#)
            || !row.contains(r#" directly_used="true""#)
            || row.matches(" directly_used=").count() != 1
            || nozzles.next() != Some(nozzle.as_str())
        {
            failures.push(format!(
                "H3C direct-use filament or nozzle mismatch for T{t}"
            ));
        }
    }
    if filaments.next().is_some() || nozzles.next().is_some() {
        failures.push("unexpected extra H3C filament or nozzle".into());
    }
}

// Expand each inclusive range against the actual schedule. A reordered printing
// pass still uses the same set of tools. Gaps, overlaps and missing layers fail.
pub(super) fn layers_match<'a>(xml: &str, mut expected: impl Iterator<Item = &'a [usize]>) -> bool {
    let Some((_, lists)) = xml.split_once("<layer_filament_lists>") else {
        return false;
    };
    let Some((body, _)) = lists.split_once("</layer_filament_lists>") else {
        return false;
    };
    let mut next = 0;
    for row in body.trim().lines().map(str::trim) {
        let Some((tools, range)) = row
            .strip_prefix(r#"<layer_filament_list filament_list=""#)
            .and_then(|s| s.strip_suffix(r#"" />"#))
            .and_then(|s| s.split_once(r#"" layer_ranges=""#))
        else {
            return false;
        };
        let Some((start, end)) = range.split_once(' ') else {
            return false;
        };
        let Ok(end) = end.parse::<usize>() else {
            return false;
        };
        if start != next.to_string() || end < next {
            return false;
        }
        let Some(stop) = end.checked_add(1) else {
            return false;
        };
        for _ in next..stop {
            let Some(order) = expected.next() else {
                return false;
            };
            let mut slots = order.to_vec();
            slots.sort_unstable();
            slots.dedup();
            if !tools
                .split_whitespace()
                .eq(slots.iter().map(usize::to_string))
            {
                return false;
            }
        }
        next = stop;
    }
    next > 0
        && expected.next().is_none()
        && xml.matches("<layer_filament_list ").count() == body.trim().lines().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_ranges_cover_the_planned_tools_exactly_once() {
        let xml = r#"<layer_filament_lists>
        <layer_filament_list filament_list="4" layer_ranges="0 3" />
        <layer_filament_list filament_list="0 1 4" layer_ranges="4 5" />
        </layer_filament_lists>"#;
        let matches = |s: &str| {
            layers_match(
                s,
                [&[4][..], &[4], &[4], &[4], &[1, 4, 0], &[4, 1, 0]].into_iter(),
            )
        };
        assert!(matches(xml));
        for wrong in ["3 5", "5 5", "4 4", "4 6", "5 4", "4 invalid"] {
            assert!(!matches(&xml.replace("4 5", wrong)), "{wrong}");
        }
        assert!(!matches(&xml.replace("0 1 4", "0 2 4")));
    }
}
