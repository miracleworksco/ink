//! XML/JSON metadata renderers and ZIP archive assembly for Bambu Lab `.gcode.3mf` packages.

use super::x2d_gcode::{BambuFilamentEntry, BambuProfileMeta};
use super::{Bambu3mfPackage, md5, plan_uses_support, png_thumb};
use crate::error::Result;
use crate::multimaterial::{MmGcode, MmPlan};
use crate::plan::PrintPlan;
use crate::risk::PrintSummary;
use serde_json::{Map, Value};
use std::collections::BTreeSet;

impl BambuFilamentEntry {
    // Single-material plans have no slot table. Normalize them to one job tool
    // so both paths write the same XML, project fields and header statistics.
    pub(super) fn single(
        plan: &PrintPlan,
        meta: &BambuProfileMeta,
        summary: &PrintSummary,
    ) -> Self {
        let mat = &plan.material;
        Self {
            slot: 0,
            nozzle_id: meta.nozzle_group_id as usize,
            filament_map_id: meta.filament_map_id,
            filament_type: meta.filament_type.clone(),
            tray_info_idx: meta.tray_info_idx.clone(),
            filament_settings_id: meta.filament_settings_id.clone(),
            color_hex: meta.filament_color_hex.clone(),
            nozzle_temp_c: mat.nozzle_temp_c.round() as i32,
            init_nozzle_temp_c: mat.effective_initial_layer_nozzle_temp_c().round() as i32,
            bed_temp_c: mat.bed_temp_c.round() as i32,
            init_bed_temp_c: mat.effective_initial_layer_bed_temp_c().round() as i32,
            density_g_cm3: mat.density_g_cm3,
            filament_diameter_mm: mat.filament_diameter_mm,
            max_volumetric_flow_mm3_s: plan.machine.max_volumetric_flow_mm3_s,
            flow_ratio: plan.motion_quality.filament_flow_ratio,
            chamber_temp_c: meta.chamber_temp_c,
            used_mm: summary.filament_length_mm,
            used_volume_mm3: summary.filament_volume_mm3,
            used_g: summary.filament_mass_g,
        }
    }
}

impl BambuProfileMeta {
    pub(super) fn has_rack_metadata(&self, multi: bool) -> bool {
        self.is_h3c_palette() || (multi && self.printer_model_id == "N10")
    }
}

pub(super) fn plate_uses_support(plan: &PrintPlan, multi: Option<&MmPlan>) -> bool {
    match multi {
        Some(mm) => mm.zones.iter().any(|z| plan_uses_support(&z.stage1.plan)),
        None => plan_uses_support(plan),
    }
}

pub(super) fn assemble_bambu_3mf_package(
    plan: &PrintPlan,
    accounting: &crate::plan::ProgramAccounting,
    plate_gcode: String,
    meta: &BambuProfileMeta,
) -> Result<Bambu3mfPackage> {
    let filaments = [BambuFilamentEntry::single(plan, meta, &accounting.summary)];
    let filament_maps = meta.filament_map_id.to_string();
    let slice_info = render_slice_info_xml(
        plan,
        meta,
        &filaments,
        &filament_maps,
        None,
        accounting.summary.layer_count,
        accounting.summary.estimated_time_s,
        accounting.layer_times.first().copied().unwrap_or_default(),
    );
    let model_settings = render_model_settings_config(plan, meta, &filament_maps, "0");
    let project_settings = render_project_settings_config(plan, meta, &filaments, None);
    let (lo, hi) = plan.bed_bounds_mm;
    let plate_json = render_plate_bbox_json(
        plan,
        meta,
        [lo[0], lo[1]],
        [hi[0], hi[1]],
        &plan.part_name,
        vec![meta.filament_color_hex.clone()],
        vec![0],
        meta.nozzle_group_id as usize,
        accounting.layer_times.first().copied().unwrap_or_default(),
    );
    pack_bambu_3mf_archive(
        plan,
        None,
        plate_gcode,
        &slice_info,
        &model_settings,
        &project_settings,
        &plate_json,
        "{\"plate_1\":{\"sequence\":[]}}\n",
    )
}

pub(super) fn assemble_multimaterial_bambu_3mf_package(
    mm_plan: &MmPlan,
    mm_gcode: &MmGcode,
    base_plan: &PrintPlan,
    plate_gcode: String,
    meta: &BambuProfileMeta,
    filaments: &[BambuFilamentEntry],
    est_time_s: f64,
) -> Result<Bambu3mfPackage> {
    let filament_maps = filaments
        .iter()
        .map(|f| f.filament_map_id.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    let multi = Some((mm_plan, mm_gcode));
    let slice_info = render_slice_info_xml(
        base_plan,
        meta,
        filaments,
        &filament_maps,
        multi,
        mm_plan.layers.len(),
        est_time_s,
        base_plan.layers.first().map_or(30., |l| l.estimated_time_s),
    );
    let vol_maps = vec!["0"; filaments.len().max(1)].join(" ");
    let model_settings = render_model_settings_config(base_plan, meta, &filament_maps, &vol_maps);
    let project_settings = render_project_settings_config(base_plan, meta, filaments, multi);
    let (lo, hi) = base_plan.bed_bounds_mm;
    let all_lo = [
        lo[0].min(mm_plan.tower.lo[0]),
        lo[1].min(mm_plan.tower.lo[1]),
    ];
    let all_hi = [
        hi[0].max(mm_plan.tower.hi[0]),
        hi[1].max(mm_plan.tower.hi[1]),
    ];
    let plate_json = render_plate_bbox_json(
        base_plan,
        meta,
        all_lo,
        all_hi,
        &mm_plan.part_name,
        filaments.iter().map(|f| f.color_hex.clone()).collect(),
        filaments.iter().map(|f| f.slot).collect(),
        mm_plan.initial_slot,
        base_plan
            .layers
            .first()
            .map_or(30., |l| l.estimated_time_s.max(1.)),
    );
    let tools = mm_plan.tool_sequence();
    let filament_seq = serde_json::json!({ "plate_1": {
        "sequence": tools.iter().map(|t| t + 1).collect::<Vec<_>>(),
        "nozzle_sequence": tools.iter().map(|&t| mm_plan.nozzle_id_for_slot(t)).collect::<Vec<_>>(),
        "optimal_assignment": filaments.iter().map(|f| f.filament_map_id - 1).collect::<Vec<_>>(),
    }})
    .to_string();
    pack_bambu_3mf_archive(
        base_plan,
        Some((mm_plan, filaments)),
        plate_gcode,
        &slice_info,
        &model_settings,
        &project_settings,
        &plate_json,
        &filament_seq,
    )
}

fn pack_bambu_3mf_archive(
    plan: &PrintPlan,
    multi: Option<(&MmPlan, &[BambuFilamentEntry])>,
    plate_gcode: String,
    slice_info: &str,
    model_settings: &str,
    project_settings: &str,
    plate_json: &str,
    filament_seq: &str,
) -> Result<Bambu3mfPackage> {
    let gcode_md5 = md5::md5_hex_upper(plate_gcode.as_bytes());
    let (thumbnail_png, thumbnail_small_png) = png_thumb::render_plate_thumbnails_png(plan, multi);
    let model_xml = render_sliced_3dmodel_xml(plan);

    let entries: Vec<(&str, &[u8])> = vec![
        ("[Content_Types].xml", CONTENT_TYPES_XML.as_bytes()),
        ("_rels/.rels", RELS_XML.as_bytes()),
        ("3D/3dmodel.model", model_xml.as_bytes()),
        (
            "Metadata/_rels/model_settings.config.rels",
            MODEL_SETTINGS_RELS_XML.as_bytes(),
        ),
        ("Metadata/plate_1.gcode", plate_gcode.as_bytes()),
        ("Metadata/plate_1.gcode.md5", gcode_md5.as_bytes()),
        ("Metadata/slice_info.config", slice_info.as_bytes()),
        ("Metadata/model_settings.config", model_settings.as_bytes()),
        (
            "Metadata/project_settings.config",
            project_settings.as_bytes(),
        ),
        ("Metadata/plate_1.json", plate_json.as_bytes()),
        ("Metadata/filament_sequence.json", filament_seq.as_bytes()),
        ("Metadata/plate_1.png", thumbnail_png.as_slice()),
        ("Metadata/plate_1_small.png", thumbnail_small_png.as_slice()),
        ("Metadata/plate_no_light_1.png", thumbnail_png.as_slice()),
        ("Metadata/top_1.png", thumbnail_png.as_slice()),
        ("Metadata/pick_1.png", thumbnail_png.as_slice()),
    ];
    let archive_bytes =
        ink_io::export::zip_3mf(&entries).map_err(crate::SlicerError::InvalidConfig)?;
    Ok(Bambu3mfPackage {
        archive_bytes,
        plate_gcode,
        gcode_md5,
        thumbnail_png,
    })
}

fn active_vol_for(meta: &BambuProfileMeta, group_id: usize) -> &str {
    meta.nozzle_volume_types
        .get(group_id)
        .or_else(|| meta.nozzle_volume_types.first())
        .map(String::as_str)
        .unwrap_or("Standard")
}

// Studio records zero-based inclusive layer ranges. A change in print
// order alone does not change the set of tools used on that layer.
fn layer_filament_lists(multi: Option<&MmPlan>, layer_count: usize) -> String {
    if layer_count == 0 {
        return String::new();
    }
    let mut ranges = Vec::<(Vec<usize>, usize, usize)>::new();
    if let Some(mm) = multi {
        for (idx, layer) in mm.layers.iter().enumerate() {
            let mut tools = layer.order.clone();
            tools.sort_unstable();
            tools.dedup();
            match ranges.last_mut() {
                Some((prev, _, end)) if *prev == tools => *end = idx,
                _ => ranges.push((tools, idx, idx)),
            }
        }
    } else {
        ranges.push((vec![0], 0, layer_count - 1));
    }
    let mut xml = String::from("\n    <layer_filament_lists>");
    for (tools, start, end) in ranges {
        let ids = tools
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(" ");
        xml.push_str(&format!(
            r#"
      <layer_filament_list filament_list="{ids}" layer_ranges="{start} {end}" />"#
        ));
    }
    xml.push_str("\n    </layer_filament_lists>");
    xml
}

fn render_slice_info_xml(
    plan: &PrintPlan,
    meta: &BambuProfileMeta,
    filaments: &[BambuFilamentEntry],
    filament_maps: &str,
    multi: Option<(&MmPlan, &MmGcode)>,
    layer_count: usize,
    est_time_s: f64,
    first_layer_time_s: f64,
) -> String {
    let mm_plan = multi.map(|(mm, _)| mm);
    let part_name = xml_escape(mm_plan.map_or(&plan.part_name, |mm| &mm.part_name));
    let support_used = plate_uses_support(plan, mm_plan);
    let has_switcher = filaments.len() > 1 && meta.printer_model_id != "N10";
    let weight_g: f64 = filaments.iter().map(|f| f.used_g).sum();
    let pred_s = est_time_s.round() as u64;
    let first_layer_s = first_layer_time_s.round() as u64;
    let d = plan.machine.nozzle_diameter_mm;
    let rack = meta.has_rack_metadata(multi.is_some());
    let labels = !(meta.is_h3c_palette() && mm_plan.is_some_and(|mm| mm.tool_changes > 0));
    let diameter = if rack {
        format!("{d:.2}")
    } else {
        format!("{d:.1}")
    };
    let direct = if rack { r#" directly_used="true""# } else { "" };
    let mut fil_lines = String::new();
    let mut used_nozzles = BTreeSet::new();
    for (idx, f) in filaments.iter().enumerate() {
        let active_vol = active_vol_for(meta, f.nozzle_id);
        used_nozzles.insert((f.nozzle_id, f.filament_map_id, active_vol));
        let tool_support = support_used
            && mm_plan.is_none_or(|mm| {
                mm.zones
                    .iter()
                    .any(|zone| zone.slot == f.slot && plan_uses_support(&zone.stage1.plan))
            });
        fil_lines.push_str(&format!(
            "\n    <filament id=\"{}\" tray_info_idx=\"{}\" type=\"{}\" color=\"{}\" used_m=\"{:.2}\" used_g=\"{:.2}\" group_id=\"{}\" nozzle_diameter=\"{diameter}\" volume_type=\"{}\" used_for_object=\"true\" used_for_support=\"{tool_support}\"{direct}/>",
            idx + 1,
            xml_escape(&f.tray_info_idx),
            xml_escape(&f.filament_type),
            xml_escape(&f.color_hex),
            f.used_mm / 1000.0,
            f.used_g,
            f.nozzle_id,
            xml_escape(active_vol),
        ));
    }
    let mut nozzle_lines = String::new();
    for (nid, map_id, active_vol) in used_nozzles {
        nozzle_lines.push_str(&format!(
            "\n    <nozzle id=\"{nid}\" extruder_id=\"{map_id}\" nozzle_diameter=\"{d:.1}\" volume_type=\"{}\"/>",
            xml_escape(active_vol),
        ));
    }
    if rack {
        nozzle_lines.push_str(&layer_filament_lists(mm_plan, layer_count));
    }
    let ext_codes = meta.slice_info_extruder_type_codes();
    let vol_codes = meta.slice_info_volume_type_codes();
    let nozzle_csv = meta.nozzle_diameters_csv();
    let model_id_line = if meta.printer_model_id.is_empty() {
        String::new()
    } else {
        format!(
            "\n    <metadata key=\"printer_model_id\" value=\"{}\"/>",
            xml_escape(&meta.printer_model_id)
        )
    };
    let rack_info = if rack && !support_used {
        let limits = vec!["0"; filaments.len()].join(" ");
        format!(
            r#"
    <metadata key="pause_count" value="0"/>
    <metadata key="support_material_on_wipe_tower" value="false"/>
    <metadata key="multi_nozzle_diameter_mode" value="0"/>
    <metadata key="limit_filament_maps" value="{limits}"/>"#
        )
    } else {
        String::new()
    };
    let mm_lines = match multi {
        Some((_, gcode)) => format!(
            "\n    <metadata key=\"toolchange_count\" value=\"{tc}\"/>\n    <metadata key=\"prime_tower_volume\" value=\"{pt_vol:.2}\"/>",
            tc = gcode.report.tool_changes,
            pt_vol = gcode.report.prime_tower_volume_mm3,
        ),
        None => String::new(),
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<config>
  <header>
    <header_item key="X-BBL-Client-Type" value="slicer"/>
    <header_item key="X-BBL-Client-Version" value="02.04.00.00"/>
    <header_item key="ink-slicer-Version" value="{version}"/>
  </header>
  <plate>
    <metadata key="index" value="1"/>
    <metadata key="extruder_type" value="{ext_codes}"/>
    <metadata key="nozzle_volume_type" value="{vol_codes}"/>{model_id_line}
    <metadata key="nozzle_diameters" value="{nozzle_csv}"/>
    <metadata key="timelapse_type" value="0"/>
    <metadata key="prediction" value="{pred_s}"/>
    <metadata key="weight" value="{weight_g:.2}"/>
    <metadata key="first_layer_time" value="{first_layer_s}"/>
    <metadata key="outside" value="false"/>
    <metadata key="support_used" value="{support_used}"/>
    <metadata key="label_object_enabled" value="{labels}"/>
    <metadata key="enable_filament_dynamic_map" value="false"/>
    <metadata key="has_filament_switcher" value="{has_switcher}"/>
    <metadata key="filament_maps" value="{filament_maps}"/>{rack_info}{mm_lines}
    <object identify_id="1" name="{part_name}" skipped="false" />{fil_lines}{nozzle_lines}
  </plate>
</config>
"#,
        version = env!("CARGO_PKG_VERSION"),
    )
}

fn render_model_settings_config(
    plan: &PrintPlan,
    meta: &BambuProfileMeta,
    filament_maps: &str,
    vol_maps: &str,
) -> String {
    let part_name = xml_escape(&plan.part_name);
    let bed_type = xml_escape(&meta.bed_type_gcode);
    // Matches Bambu Studio's `SaveStrategy::WithGcode | SaveStrategy::SkipModel`:
    // plate metadata + pre-sliced G-code links, with no raw mesh object instances.
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<config>
  <plate>
    <metadata key="plater_id" value="1"/>
    <metadata key="plater_name" value="{part_name}"/>
    <metadata key="locked" value="false"/>
    <metadata key="bed_type" value="{bed_type}"/>
    <metadata key="print_sequence" value="by layer"/>
    <metadata key="filament_map_mode" value="Auto For Flush"/>
    <metadata key="filament_maps" value="{filament_maps}"/>
    <metadata key="filament_volume_maps" value="{vol_maps}"/>
    <metadata key="gcode_file" value="Metadata/plate_1.gcode"/>
    <metadata key="thumbnail_file" value="Metadata/plate_1.png"/>
    <metadata key="thumbnail_no_light_file" value="Metadata/plate_no_light_1.png"/>
    <metadata key="top_file" value="Metadata/top_1.png"/>
    <metadata key="pick_file" value="Metadata/pick_1.png"/>
    <metadata key="pattern_bbox_file" value="Metadata/plate_1.json"/>
  </plate>
</config>
"#
    )
}

fn render_sliced_3dmodel_xml(plan: &PrintPlan) -> String {
    let title = xml_escape(&plan.part_name);
    // Authentic Bambu Studio `.gcode.3mf` (`SaveStrategy::WithGcode | SaveStrategy::SkipModel`):
    // carries Bambu Studio's namespace + version markers so Bambu Studio opens `Metadata/plate_1.gcode`
    // directly in Preview without discarding toolpaths, and intentionally omits any placeholder mesh.
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" xml:lang="en-US" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02" xmlns:BambuStudio="http://schemas.bambulab.com/package/2021">
 <metadata name="Application">BambuStudio-02.04.00.00</metadata>
 <metadata name="BambuStudio:3mfVersion">1</metadata>
 <metadata name="Description">Direct-SDF toolpath generated by ink-slicer {version}</metadata>
 <metadata name="Title">{title}</metadata>
 <resources>
 </resources>
 <build/>
</model>
"#,
        version = env!("CARGO_PKG_VERSION"),
    )
}

fn str_arr(v: Vec<String>) -> Value {
    Value::Array(v.into_iter().map(Value::String).collect())
}

fn project_settings_base(plan: &PrintPlan, meta: &BambuProfileMeta) -> Map<String, Value> {
    let m = &plan.machine;
    let d = m.nozzle_diameter_mm;
    let first_lh = plan
        .layers
        .first()
        .map_or(plan.settings.layer_height_mm, |l| l.layer_height_mm);
    let (bed_lo, bed_hi) = m.bed_xy_bounds();
    let (x0, y0) = (bed_lo[0].round() as i32, bed_lo[1].round() as i32);
    let (x1, y1) = (bed_hi[0].round() as i32, bed_hi[1].round() as i32);
    let bed_z = m.bed_size_mm[2].round() as i32;
    let nozzle_diams: Vec<String> = meta
        .nozzle_diameters
        .iter()
        .map(|v| format!("{v:.1}"))
        .collect();

    let mut obj = Map::new();
    let mut put = |k: &str, v: Value| {
        obj.insert(k.to_string(), v);
    };
    put("version", Value::String("02.04.00.00".into()));
    put("name", Value::String("project_settings".into()));
    put("from", Value::String("project".into()));
    put("printer_model", Value::String(meta.printer_model.clone()));
    put(
        "printer_settings_id",
        Value::String(meta.printer_settings_id.clone()),
    );
    put("printer_variant", Value::String(format!("{d:.1}")));
    put(
        "print_settings_id",
        Value::String(meta.print_settings_id.clone()),
    );
    put(
        "print_compatible_printers",
        str_arr(vec![meta.printer_settings_id.clone()]),
    );
    put("gcode_flavor", Value::String("marlin".into()));
    put("curr_bed_type", Value::String(meta.bed_type_gcode.clone()));
    put(
        "printable_area",
        str_arr(vec![
            format!("{x0}x{y0}"),
            format!("{x1}x{y0}"),
            format!("{x1}x{y1}"),
            format!("{x0}x{y1}"),
        ]),
    );
    put("printable_height", Value::String(format!("{bed_z}")));
    put("nozzle_diameter", str_arr(nozzle_diams));
    put("nozzle_type", str_arr(meta.nozzle_types.clone()));
    put(
        "nozzle_volume_type",
        str_arr(meta.nozzle_volume_types.clone()),
    );
    put("extruder_type", str_arr(meta.extruder_types.clone()));
    put(
        "layer_height",
        Value::String(format!("{:.2}", plan.settings.layer_height_mm)),
    );
    put(
        "initial_layer_print_height",
        Value::String(format!("{first_lh:.2}")),
    );
    put(
        "line_width",
        Value::String(format!("{:.2}", plan.settings.outer_wall_width_mm)),
    );
    put(
        "outer_wall_line_width",
        Value::String(format!("{:.2}", plan.settings.outer_wall_width_mm)),
    );
    put(
        "inner_wall_line_width",
        Value::String(format!("{:.2}", plan.settings.inner_wall_width_mm)),
    );
    put(
        "sparse_infill_line_width",
        Value::String(format!("{:.2}", plan.settings.infill_width_mm)),
    );
    if let Some(width) = plan.settings.support_width_mm {
        put("support_line_width", Value::String(format!("{width:.2}")));
    }
    put(
        "enable_arc_fitting",
        Value::String(u8::from(plan.settings.enable_arcs).to_string()),
    );
    if meta.is_h3c_palette() {
        for key in ["enable_pre_heating", "handle_hotend_as_extruder"] {
            obj.insert(key.into(), Value::String("1".into()));
        }
        for (key, csv) in super::h3c::rack_fields() {
            obj.insert(
                key.into(),
                str_arr(csv.split(',').map(str::to_owned).collect()),
            );
        }
    }
    obj
}

fn finish_project_settings(mut obj: Map<String, Value>) -> String {
    obj.insert("timelapse_type".into(), Value::String("0".into()));
    Value::Object(obj).to_string() + "\n"
}

fn render_project_settings_config(
    plan: &PrintPlan,
    meta: &BambuProfileMeta,
    filaments: &[BambuFilamentEntry],
    multi: Option<(&MmPlan, &MmGcode)>,
) -> String {
    let mut obj = project_settings_base(plan, meta);
    let map_fil = |f: fn(&BambuFilamentEntry) -> String| str_arr(filaments.iter().map(f).collect());

    if multi.is_none() && meta.is_h3c_palette() {
        obj.insert(
            "filament_nozzle_map".into(),
            map_fil(|f| f.nozzle_id.to_string()),
        );
    }
    let pre_mode: &[(&str, fn(&BambuFilamentEntry) -> String)] = &[
        ("filament_type", |f| f.filament_type.clone()),
        ("filament_colour", |f| f.color_hex.clone()),
        ("filament_diameter", |f| {
            format!("{:.2}", f.filament_diameter_mm)
        }),
        ("filament_density", |f| format!("{:.2}", f.density_g_cm3)),
        ("filament_settings_id", |f| f.filament_settings_id.clone()),
        ("filament_ids", |f| f.tray_info_idx.clone()),
        ("filament_map", |f| format!("{}", f.filament_map_id)),
    ];
    for &(k, f) in pre_mode {
        obj.insert(k.to_string(), map_fil(f));
    }
    if multi.is_some() {
        obj.insert(
            "filament_nozzle_map".into(),
            map_fil(|f| f.nozzle_id.to_string()),
        );
    }
    obj.insert(
        "filament_map_mode".into(),
        Value::String("Auto For Flush".into()),
    );
    obj.insert(
        "filament_max_volumetric_speed".into(),
        map_fil(|f| format!("{:.1}", f.max_volumetric_flow_mm3_s)),
    );
    if let Some((mm_plan, _)) = multi {
        obj.insert(
            "filament_flow_ratio".into(),
            map_fil(|f| format!("{:.3}", f.flow_ratio)),
        );
        obj.insert(
            "chamber_temperatures".into(),
            map_fil(|f| f.chamber_temp_c.to_string()),
        );
        obj.insert(
            "flush_volumes_matrix".into(),
            str_arr(
                mm_plan
                    .purge_matrix_flat()
                    .iter()
                    .map(|v| format!("{v:.1}"))
                    .collect(),
            ),
        );
    }
    let temp_fields: &[(&str, fn(&BambuFilamentEntry) -> String)] = &[
        ("nozzle_temperature", |f| format!("{}", f.nozzle_temp_c)),
        ("nozzle_temperature_initial_layer", |f| {
            format!("{}", f.init_nozzle_temp_c)
        }),
        ("textured_plate_temp", |f| format!("{}", f.bed_temp_c)),
        ("textured_plate_temp_initial_layer", |f| {
            format!("{}", f.init_bed_temp_c)
        }),
        ("hot_plate_temp", |f| format!("{}", f.bed_temp_c)),
        ("hot_plate_temp_initial_layer", |f| {
            format!("{}", f.init_bed_temp_c)
        }),
    ];
    for &(k, f) in temp_fields {
        obj.insert(k.to_string(), map_fil(f));
    }
    let Some((mm_plan, mm_gcode)) = multi else {
        return finish_project_settings(obj);
    };
    let has_tower = mm_plan.layers.iter().any(|l| l.tower);
    obj.insert(
        "enable_prime_tower".into(),
        Value::String((if has_tower { "1" } else { "0" }).into()),
    );
    obj.insert(
        "prime_volume".into(),
        Value::String(format!("{:.1}", mm_plan.config.tower.purge_volume_mm3)),
    );
    obj.insert(
        "toolchange_count".into(),
        Value::String(format!("{}", mm_gcode.report.tool_changes)),
    );
    obj.insert(
        "prime_tower_volume_mm3".into(),
        Value::String(format!("{:.2}", mm_gcode.report.prime_tower_volume_mm3)),
    );
    finish_project_settings(obj)
}

#[allow(clippy::too_many_arguments)]
fn render_plate_bbox_json(
    plan: &PrintPlan,
    meta: &BambuProfileMeta,
    all_lo: [f64; 2],
    all_hi: [f64; 2],
    part_name: &str,
    filament_colors: Vec<String>,
    filament_ids: Vec<usize>,
    first_extruder: usize,
    first_layer_time: f64,
) -> String {
    let (lo, hi) = plan.bed_bounds_mm;
    let area = (hi[0] - lo[0]).max(0.1) * (hi[1] - lo[1]).max(0.1);
    let first_lh = plan
        .layers
        .first()
        .map_or(plan.settings.layer_height_mm, |l| l.layer_height_mm);
    serde_json::json!({
        "bbox_all": [all_lo[0], all_lo[1], all_hi[0], all_hi[1]],
        "bbox_objects": [
            {
                "area": area,
                "bbox": [lo[0], lo[1], hi[0], hi[1]],
                "id": 1,
                "layer_height": first_lh,
                "name": part_name,
            }
        ],
        "bed_type": meta.bed_type_plate_json,
        "filament_colors": filament_colors,
        "filament_ids": filament_ids,
        "first_extruder": first_extruder,
        "first_layer_time": first_layer_time,
        "is_seq_print": false,
        "nozzle_diameter": plan.machine.nozzle_diameter_mm,
        "version": 2
    })
    .to_string()
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

const CONTENT_TYPES_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
 <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
 <Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/>
 <Default Extension="png" ContentType="image/png"/>
 <Default Extension="gcode" ContentType="text/x.gcode"/>
</Types>"#;

const RELS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
 <Relationship Target="/3D/3dmodel.model" Id="rel-1" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/>
 <Relationship Target="/Metadata/plate_1.png" Id="rel-2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail"/>
 <Relationship Target="/Metadata/plate_1.png" Id="rel-4" Type="http://schemas.bambulab.com/package/2021/cover-thumbnail-middle"/>
 <Relationship Target="/Metadata/plate_1_small.png" Id="rel-5" Type="http://schemas.bambulab.com/package/2021/cover-thumbnail-small"/>
</Relationships>"#;

const MODEL_SETTINGS_RELS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
 <Relationship Target="/Metadata/plate_1.gcode" Id="rel-1" Type="http://schemas.bambulab.com/package/2021/gcode"/>
</Relationships>"#;
