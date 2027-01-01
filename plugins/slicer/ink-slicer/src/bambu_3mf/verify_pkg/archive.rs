//! 3MF ZIP structure, XML/JSON metadata, PNG thumbnail, MD5, and G-code header/config verification.

use super::Bambu3mfExpectations;
use crate::bambu_3mf::md5::md5_hex_upper;
use std::collections::BTreeMap;

pub(super) struct ArchiveHeaderInfo {
    pub md5_matches: bool,
    pub computed_md5: String,
    pub max_hop: f64,
}

pub(super) fn verify_archive_and_header(
    entries: &BTreeMap<String, Vec<u8>>,
    exp: &Bambu3mfExpectations,
    expected_layers: usize,
    failures: &mut Vec<String>,
) -> ArchiveHeaderInfo {
    for required in [
        "[Content_Types].xml",
        "_rels/.rels",
        "3D/3dmodel.model",
        "Metadata/_rels/model_settings.config.rels",
        "Metadata/plate_1.gcode",
        "Metadata/plate_1.gcode.md5",
        "Metadata/slice_info.config",
        "Metadata/model_settings.config",
        "Metadata/project_settings.config",
        "Metadata/plate_1.json",
        "Metadata/plate_1.png",
        "Metadata/plate_1_small.png",
        "Metadata/plate_no_light_1.png",
        "Metadata/top_1.png",
        "Metadata/pick_1.png",
    ] {
        if !entries.contains_key(required) {
            failures.push(format!("missing required 3MF entry '{required}'"));
        }
    }

    // Validate PNG headers & end chunks.
    for png_name in [
        "Metadata/plate_1.png",
        "Metadata/plate_1_small.png",
        "Metadata/plate_no_light_1.png",
        "Metadata/top_1.png",
        "Metadata/pick_1.png",
    ] {
        if let Some(png) = entries.get(png_name) {
            let valid_png = png.len() > 32
                && png.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10])
                && png.windows(4).any(|w| w == b"IHDR")
                && png.windows(4).any(|w| w == b"IDAT")
                && png.windows(4).any(|w| w == b"IEND");
            if !valid_png {
                failures.push(format!("{png_name} is not a valid PNG"));
            }
        }
    }

    // Validate 3D/3dmodel.model has native Bambu Studio markers and NO placeholder mesh.
    if let Some(model3d_xml) = entries
        .get("3D/3dmodel.model")
        .and_then(|b| std::str::from_utf8(b).ok())
    {
        for needle in [
            "xmlns:BambuStudio=\"http://schemas.bambulab.com/package/2021\"",
            "<metadata name=\"Application\">BambuStudio-",
            "<metadata name=\"BambuStudio:3mfVersion\">1</metadata>",
        ] {
            if !model3d_xml.contains(needle) {
                failures.push(format!("3D/3dmodel.model missing {needle}"));
            }
        }
        if model3d_xml.contains("<mesh") {
            failures.push(
                "3D/3dmodel.model must not contain a placeholder <mesh> in sliced .gcode.3mf"
                    .into(),
            );
        }
    } else {
        failures.push("3D/3dmodel.model is missing or invalid UTF-8".into());
    }

    if let Some(model_rels) = entries
        .get("Metadata/_rels/model_settings.config.rels")
        .and_then(|b| std::str::from_utf8(b).ok())
        && (!model_rels.contains("Target=\"/Metadata/plate_1.gcode\"")
            || !model_rels.contains("http://schemas.bambulab.com/package/2021/gcode"))
    {
        failures.push("Metadata/_rels/model_settings.config.rels missing gcode link".into());
    }

    // Validate Metadata/project_settings.config JSON.
    if let Some(proj_json) = entries
        .get("Metadata/project_settings.config")
        .and_then(|b| std::str::from_utf8(b).ok())
    {
        match serde_json::from_str::<serde_json::Value>(proj_json) {
            Ok(v) => {
                if v.get("printer_model").and_then(|x| x.as_str())
                    != Some(exp.printer_model.as_str())
                {
                    failures.push(format!(
                        "project_settings.config printer_model is not {}",
                        exp.printer_model
                    ));
                }
                if v.get("printer_settings_id").and_then(|x| x.as_str())
                    != Some(exp.printer_settings_id.as_str())
                {
                    failures.push("project_settings.config printer_settings_id mismatch".into());
                }
            }
            Err(e) => failures.push(format!("project_settings.config invalid JSON: {e}")),
        }
    }

    // Validate Metadata/plate_1.json bbox metadata.
    if let Some(plate_json) = entries
        .get("Metadata/plate_1.json")
        .and_then(|b| std::str::from_utf8(b).ok())
    {
        match serde_json::from_str::<serde_json::Value>(plate_json) {
            Ok(v) => {
                if v.get("version").and_then(|x| x.as_i64()) != Some(2) {
                    failures.push("plate_1.json version is not 2".into());
                }
                let has_objs = v
                    .get("bbox_objects")
                    .and_then(|x| x.as_array())
                    .is_some_and(|a| !a.is_empty());
                if !has_objs {
                    failures.push("plate_1.json missing bbox_objects".into());
                }
            }
            Err(e) => failures.push(format!("plate_1.json invalid JSON: {e}")),
        }
    }

    // Validate slice_info.config & model_settings.config required Bambu fields.
    if let Some(slice_xml) = entries
        .get("Metadata/slice_info.config")
        .and_then(|b| std::str::from_utf8(b).ok())
    {
        if let Some(model_id) = &exp.printer_model_id {
            let needle = format!("key=\"printer_model_id\" value=\"{model_id}\"");
            if !slice_xml.contains(&needle) {
                failures.push(format!("slice_info.config missing {needle}"));
            }
        }
        for needle in [
            "key=\"filament_maps\"",
            if exp.h3c_palette && exp.expected_toolchange_blocks.is_some_and(|n| n > 0) {
                "key=\"label_object_enabled\" value=\"false\""
            } else {
                "key=\"label_object_enabled\" value=\"true\""
            },
            "group_id=",
            "used_for_object=\"true\"",
            "nozzle_diameter=",
        ] {
            if !slice_xml.contains(needle) {
                failures.push(format!("slice_info.config missing {needle}"));
            }
        }
    } else {
        failures.push("Metadata/slice_info.config is missing or invalid UTF-8".into());
    }

    if let Some(model_xml) = entries
        .get("Metadata/model_settings.config")
        .and_then(|b| std::str::from_utf8(b).ok())
    {
        for needle in [
            "key=\"filament_maps\"",
            "key=\"filament_volume_maps\"",
            "key=\"plater_id\" value=\"1\"",
            "key=\"gcode_file\" value=\"Metadata/plate_1.gcode\"",
            "key=\"pattern_bbox_file\" value=\"Metadata/plate_1.json\"",
        ] {
            if !model_xml.contains(needle) {
                failures.push(format!("model_settings.config missing {needle}"));
            }
        }
    } else {
        failures.push("Metadata/model_settings.config is missing or invalid UTF-8".into());
    }

    let gcode_bytes = entries
        .get("Metadata/plate_1.gcode")
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let computed_md5 = md5_hex_upper(gcode_bytes);
    let stored_md5 = entries
        .get("Metadata/plate_1.gcode.md5")
        .and_then(|b| std::str::from_utf8(b).ok())
        .map(str::trim)
        .unwrap_or("");
    let md5_matches = !gcode_bytes.is_empty() && stored_md5 == computed_md5;
    if !md5_matches {
        failures.push(format!(
            "plate_1.gcode.md5 mismatch: stored '{stored_md5}', computed '{computed_md5}'"
        ));
    }

    let gcode = std::str::from_utf8(gcode_bytes).unwrap_or("");
    if !gcode.contains("; HEADER_BLOCK_START")
        || !gcode.contains("; CONFIG_BLOCK_START")
        || !gcode.contains("; CONFIG_BLOCK_END")
        || !gcode.contains("; EXECUTABLE_BLOCK_START")
        || !gcode.contains(if exp.h3c_palette {
            "; generated by ink-slicer "
        } else {
            "; generated by BambuStudio "
        })
        || !gcode.contains("; start printing object, unique label id: 1")
        || !gcode.contains("; stop printing object, unique label id: 1")
    {
        failures.push(
            "plate_1.gcode missing required Bambu Studio header/config/object markers".into(),
        );
    }
    if exp.h3c_palette && !exp.allow_toolchange_blocks {
        let xml = entries
            .get("Metadata/slice_info.config")
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .unwrap_or("");
        let project = entries
            .get("Metadata/project_settings.config")
            .and_then(|bytes| serde_json::from_slice(bytes).ok())
            .unwrap_or_default();
        let supports = xml.contains(r#"key="support_used" value="true""#);
        super::palette::check_plate(xml, gcode, &project, &[0], supports, failures);
        if !super::palette::layers_match(xml, std::iter::repeat_n(&[0][..], expected_layers)) {
            failures.push("H3C single-tool layer ranges mismatch".into());
        }
    }
    let config_pairs = gcode
        .lines()
        .skip_while(|l| l.trim() != "; CONFIG_BLOCK_START")
        .skip(1)
        .take_while(|l| l.trim() != "; CONFIG_BLOCK_END")
        .filter(|l| l.starts_with("; ") && l.contains(" = "))
        .count();
    let max_hop = gcode
        .lines()
        .skip_while(|l| l.trim() != "; CONFIG_BLOCK_START")
        .take_while(|l| l.trim() != "; CONFIG_BLOCK_END")
        .find_map(|l| l.trim().strip_prefix("; z_hop = "))
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(0.0);
    if config_pairs < 90 {
        failures.push(format!(
            "plate_1.gcode CONFIG_BLOCK has only {config_pairs} pairs (Bambu Studio requires >= 80)"
        ));
    }

    ArchiveHeaderInfo {
        md5_matches,
        computed_md5,
        max_hop,
    }
}
