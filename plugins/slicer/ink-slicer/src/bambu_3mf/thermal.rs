//! Stock switch templates omit the heater commands inserted after Studio
//! computes the time between uses. Keep the offline H3C timing work
//! separate from the print gate until the *entire* cycle is verified.
mod clock;
pub(super) mod schedule;
use super::{MmPlan, ResolvedOrcaBundle, Result, SlicerError};
use serde_json::{Map, Value};

fn single_heater(machine: &Map<String, Value>) -> bool {
    let off = |key| match machine.get(key) {
        Some(Value::String(s)) => s == "0",
        Some(Value::Bool(false)) => true,
        Some(Value::Number(n)) => n.as_u64() == Some(0),
        _ => false,
    };
    off("enable_pre_heating")
        && (!machine.contains_key("handle_hotend_as_extruder") || off("handle_hotend_as_extruder"))
        && machine
            .get("nozzle_diameter")
            .and_then(Value::as_array)
            .is_some_and(|a| a.len() == 1)
        && machine
            .get("extruder_max_nozzle_count")
            .and_then(Value::as_array)
            .is_some_and(|a| a.len() == 1 && (a[0] == "1" || a[0] == 1))
}

pub(crate) fn require_cycle(plan: &MmPlan, bundle: Option<&ResolvedOrcaBundle>) -> Result<()> {
    if plan.tool_changes == 0
        && plan
            .layers
            .iter()
            .all(|l| l.order.iter().all(|&t| t == plan.initial_slot))
    {
        return Ok(());
    }
    // The built-in X2D support-interface program addresses two fixed heaters.
    // A rack, an imported profile, or a logical slot number is not evidence
    // of this physical mapping. Readback must still verify every deposit.
    if bundle.is_none()
        && plan.config.slice.machine.bambu_model() == Some(crate::BambuModel::X2D)
        && plan.support_interface_slot == Some(1)
        && plan.config.thermal_management
        && plan.zones.len() == 2
        && [0, 1].into_iter().all(|s| {
            plan.zones.iter().any(|z| z.slot == s)
                && plan.nozzle_id_for_slot(s) == s
                && plan.heater_t_for_slot(s) == Some(1 - s)
        })
    {
        return plan.check_interface_schedule();
    }
    if bundle.is_some_and(|b| single_heater(b.raw_machine()))
        && plan
            .zones
            .iter()
            .all(|z| plan.nozzle_id_for_slot(z.slot) == plan.nozzle_id_for_slot(plan.initial_slot))
    {
        return Ok(());
    }
    Err(SlicerError::VerificationFailed(format!(
        "{} tool changes require a verified vendor heater schedule. Ink cannot certify timed preheating and cooling for this profile. Do not print. Use Bambu Studio.",
        bundle.map_or("Bambu Lab X2D", |b| b.machine_profile.as_str())
    )))
}

/// Verify the final emitted body too. A nominally single-tool plan must
/// never smuggle a change through a plain core or a layer template.
pub(super) fn check_single_body(plate: &str) -> Result<()> {
    let mut phase = 0;
    for line in plate.lines().map(str::trim) {
        match line {
            super::PRINT_BODY_START if phase == 0 => phase = 1,
            super::PRINT_BODY_END if phase == 1 => phase = 2,
            super::PRINT_BODY_START | super::PRINT_BODY_END => {
                return Err(SlicerError::VerificationFailed(
                    "ambiguous single-tool print body".into(),
                ));
            }
            _ if phase == 1 => {
                let mut words = line.split(';').next().unwrap_or("").split_whitespace();
                let mut command = words.next().unwrap_or("");
                if command.starts_with(['N', 'n']) {
                    command = command[1..].trim_start_matches(|c: char| c.is_ascii_digit());
                    if command.is_empty() {
                        command = words.next().unwrap_or("");
                    }
                }
                if command.starts_with(['T', 't']) {
                    return Err(SlicerError::VerificationFailed(
                        "unscheduled tool selection in single-tool print body".into(),
                    ));
                }
            }
            _ => {}
        }
    }
    if phase != 2 {
        return Err(SlicerError::VerificationFailed(
            "incomplete single-tool print body".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orca_profile::{OrcaProfileLibrary, ProfileSelection};

    #[test]
    fn final_plate_cannot_add_a_switch_to_a_single_tool_job() {
        use super::super::{PRINT_BODY_END as END, PRINT_BODY_START as START};
        let check = |body| check_single_body(&format!("T0\n{START}\n{body}\n{END}\nT65535"));
        assert!(check("M104 T0 S220\n; T1").is_ok());
        for change in ["T1", " t1", "N38 T1", "N38T1", END, START] {
            assert!(check(change).is_err(), "{change}");
        }
        assert!(check_single_body(START).is_err());
    }

    #[test]
    fn ambiguous_or_scheduled_heaters_are_not_a_single_heater() {
        let mut machine = serde_json::json!({
            "nozzle_diameter":["0.4"], "enable_pre_heating":"0",
            "extruder_max_nozzle_count":["1"], "handle_hotend_as_extruder":"0"
        });
        let raw = machine.as_object_mut().unwrap();
        assert!(single_heater(raw));
        for (key, value) in [
            ("enable_pre_heating", serde_json::json!("1")),
            ("enable_pre_heating", serde_json::json!(null)),
            ("handle_hotend_as_extruder", serde_json::json!("1")),
            ("extruder_max_nozzle_count", serde_json::json!(["9"])),
            ("nozzle_diameter", serde_json::json!(["0.4", "0.4"])),
        ] {
            let mut bad = raw.clone();
            bad.insert(key.into(), value);
            assert!(!single_heater(&bad), "{key}");
        }
    }

    #[test]
    #[ignore = "requires full Studio 02.09.02.65 BBL profiles"]
    fn resolved_studio_heater_capabilities() {
        let dir = std::env::var_os("INK_BAMBU_PROFILES").unwrap();
        let library = OrcaProfileLibrary::from_dir(std::path::Path::new(&dir)).unwrap();
        for model in [
            "A1",
            "A1 mini",
            "A2L",
            "H2C",
            "H2D",
            "H2D Pro",
            "H2S",
            "H3C",
            "P1P",
            "P1S",
            "P2S",
            "P3C",
            "X1",
            "X1 Carbon",
            "X1E",
            "X2D",
        ] {
            let name = format!("Bambu Lab {model} 0.4 nozzle");
            let bundle = library.resolve(&ProfileSelection::machine(&name)).unwrap();
            let scheduled = matches!(model, "H2C" | "H2D" | "H2D Pro" | "H3C" | "P3C" | "X2D");
            assert_eq!(single_heater(bundle.raw_machine()), !scheduled, "{name}");
        }
    }
}
