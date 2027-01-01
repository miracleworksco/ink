//! Datasheet-backed built-in printer profile registry.
//!
//! Each entry pairs a [`MachineSpec`] with plate definitions, thermal limits, default filament
//! compatibility, and an explicit [`ControlQualification`] record separating **verified file
//! export** from **hardware-qualified live physical control** per `GRADUATION.md`.

use super::MachineSpec;
use serde::{Deserialize, Serialize};

/// A build-plate surface definition supported by a built-in printer profile.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlateDefinition {
    pub id: String,
    pub name: String,
    pub default_z_offset_mm: f64,
    pub recommended_materials: Vec<String>,
}

/// Separation between verified file export and hardware-qualified live printer control
/// (see `GRADUATION.md`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlQualification {
    /// Independent SDF + kinematic verification passes on emitted plain G-code.
    pub verified_gcode_export: bool,
    /// Built-in `.gcode.3mf` packager is available without an external `--profile-dir`.
    pub builtin_bambu_3mf_export: bool,
    /// `crate::print_server` drivers that accept this preset (empty = export-only).
    pub managed_service_drivers: Vec<String>,
    /// True ONLY after supervised coupon trials on the target printer + firmware per
    /// `GRADUATION.md` Step 4. Unverified profiles must never be marked hardware-qualified.
    pub hardware_qualified_control: bool,
    /// Human-readable status explaining what is verified and what requires operator trials.
    pub status_note: String,
}

/// Complete built-in printer profile entry with datasheet parameters, plates, and qualification.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BuiltInProfile {
    pub id: String,
    pub aliases: Vec<String>,
    pub display_name: String,
    pub vendor: String,
    pub kinematics: String,
    pub enclosed: bool,
    pub default_material: String,
    pub supported_materials: Vec<String>,
    pub max_nozzle_temp_c: f64,
    pub max_bed_temp_c: f64,
    pub default_plate: String,
    pub plates: Vec<PlateDefinition>,
    pub start_end_gcode_note: String,
    pub qualification: ControlQualification,
    pub machine: MachineSpec,
}

fn svec(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

fn plate(id: &str, name: &str, materials: &[&str]) -> PlateDefinition {
    PlateDefinition { id: id.into(), name: name.into(), default_z_offset_mm: 0.0, recommended_materials: svec(materials) }
}

fn prusa_plates(powder_coated_extra: &str) -> Vec<PlateDefinition> {
    vec![
        plate("smooth", "Smooth PEI Sheet", &["pla"]),
        plate("satin", "Satin Powder-coated Sheet", &["pla", "petg", powder_coated_extra]),
        plate("textured", "Textured Powder-coated Sheet", &["petg", powder_coated_extra]),
    ]
}

struct Family {
    vendor: &'static str,
    supported_materials: &'static [&'static str],
    /// Given the supported materials, list the plates with the default first.
    plates: fn(&[&str]) -> Vec<PlateDefinition>,
    start_end_gcode_note: &'static str,
    builtin_bambu_3mf_export: bool,
    managed_service_drivers: &'static [&'static str],
    status_note: &'static str,
}

const BAMBU: Family = Family {
    vendor: "Bambu Lab",
    supported_materials: &["pla", "petg", "abs"],
    plates: |materials| vec![plate("textured", "Textured PEI Plate", materials), plate("smooth", "Smooth PEI / High Temp Plate", materials)],
    start_end_gcode_note: "Safe G21/G90/M83 + M140/M104/G28/M190/M109 + M204 start; M107/M104 S0/M140 S0/park/M84 end. Use --profile-dir for vendor .gcode.3mf templates.",
    builtin_bambu_3mf_export: false,
    managed_service_drivers: &[],
    status_note: "Verified file export only; not hardware-qualified for live Bambu LAN control.",
};

const PRUSA: Family = Family {
    vendor: "Prusa Research",
    supported_materials: &["pla", "petg", "abs"],
    plates: |_| prusa_plates("abs"),
    start_end_gcode_note: "Safe G21/G90/M83 + M140/M104/G28/M190/M109 + M204/M572 start; M107/M104 S0/M140 S0/park/M84 end.",
    builtin_bambu_3mf_export: false,
    managed_service_drivers: &["prusalink", "octoprint"],
    status_note: "Verified G-code export; PrusaLink/OctoPrint service integration requires supervised operator trials before hardware qualification.",
};

const VORON_24: Family = Family {
    vendor: "Voron Design",
    supported_materials: &["pla", "petg", "abs"],
    plates: |materials| vec![plate("textured", "Textured PEI Spring Steel", materials), plate("smooth", "Smooth PEI Spring Steel", &["pla", "abs"])],
    start_end_gcode_note: "G21/G90/M83 + M190 bed/M109 S150 nozzle/G28/QUAD_GANTRY_LEVEL/G28 Z/M109 print temp + SET_VELOCITY_LIMIT start (needs [quad_gantry_level] in printer.cfg); M107/M104 S0/M140 S0/park/M84 end.",
    builtin_bambu_3mf_export: false,
    managed_service_drivers: &["moonraker", "octoprint"],
    status_note: "Verified Klipper G-code export; Moonraker/OctoPrint service integration requires supervised operator trials before hardware qualification.",
};

struct Printer {
    id: &'static str,
    aliases: &'static [&'static str],
    display_name: &'static str,
    kinematics: &'static str,
    enclosed: bool,
    family: Family,
}

static PRINTERS: &[Printer] = &[
    Printer {
        id: "a1mini",
        aliases: &["a1-mini", "a1_mini", "bambua1mini", "bambu-a1-mini"],
        display_name: "Bambu Lab A1 mini",
        kinematics: "Cartesian cantilever bed-slinger",
        enclosed: false,
        family: Family { supported_materials: &["pla", "petg"], ..BAMBU },
    },
    Printer { id: "a1", aliases: &["bambua1", "bambu-a1"], display_name: "Bambu Lab A1", kinematics: "Cartesian bed-slinger", enclosed: false, family: BAMBU },
    Printer { id: "p1s", aliases: &["bambup1s", "bambu-p1s"], display_name: "Bambu Lab P1S", kinematics: "CoreXY", enclosed: true, family: BAMBU },
    Printer { id: "x1c", aliases: &["bambux1c", "bambu-x1c"], display_name: "Bambu Lab X1 Carbon", kinematics: "CoreXY", enclosed: true, family: BAMBU },
    Printer {
        id: "x2d",
        aliases: &["bambux2d", "bambu-x2d"],
        display_name: "Bambu Lab X2D",
        kinematics: "CoreXY dual-nozzle",
        enclosed: true,
        family: Family {
            start_end_gcode_note: "Built-in verified .gcode.3mf X2D 0.4 mm start/layer/end macros plus safe plain G-code start/end.",
            builtin_bambu_3mf_export: true,
            managed_service_drivers: &["bambu"],
            status_note: "Verified G-code and built-in .gcode.3mf export; managed Bambu LAN left-nozzle external-spool profile requires supervised operator trials before hardware qualification.",
            ..BAMBU
        },
    },
    Printer {
        id: "bambu",
        aliases: &["bambux1"],
        display_name: "Bambu Lab X1-class (generic)",
        kinematics: "CoreXY",
        enclosed: true,
        family: Family {
            start_end_gcode_note: "Safe G21/G90/M83 + M140/M104/G28/M190/M109 + M204 start; M107/M104 S0/M140 S0/park/M84 end.",
            status_note: "Verified file export only; generic X1-class preset is not hardware-qualified for live physical control.",
            ..BAMBU
        },
    },
    Printer {
        id: "mini",
        aliases: &["prusa-mini", "prusamini", "mini+", "mini-plus", "prusa-mini-plus"],
        display_name: "Prusa MINI / MINI+",
        kinematics: "Cartesian cantilever bed-slinger, Bowden extruder",
        enclosed: false,
        family: Family {
            // Open frame: no ABS. TPU can bond permanently to smooth PEI, so only
            // recommend it on the powder-coated sheets. It isn't a managed material.
            supported_materials: &["pla", "petg"],
            plates: |_| prusa_plates("tpu"),
            start_end_gcode_note: "Prusa's MINI sequence: M862 printer, nozzle and input-shaper checks, G28/G29 at 170 C, purge line, M73 progress start; heaters and fan off, retract, lift, park with the bed presented (within 2 mm of full height it stays put instead), motors off end.",
            ..PRUSA
        },
    },
    Printer { id: "mk4s", aliases: &["prusamk4s", "prusa-mk4s"], display_name: "Prusa MK4S", kinematics: "Cartesian bed-slinger", enclosed: false, family: PRUSA },
    Printer {
        id: "coreone",
        aliases: &["core-one", "core_one", "prusacoreone", "prusa-core-one"],
        display_name: "Prusa CORE One",
        kinematics: "CoreXY",
        enclosed: true,
        family: PRUSA,
    },
    Printer { id: "prusa", aliases: &["prusacore"], display_name: "Prusa CORE-class (generic)", kinematics: "CoreXY", enclosed: true, family: PRUSA },
    Printer {
        id: "voron24-300",
        aliases: &["voron24_300", "voron24300", "voron-2.4-300", "voron24r2-300"],
        display_name: "Voron 2.4 300",
        kinematics: "CoreXY flying gantry",
        enclosed: true,
        family: VORON_24,
    },
    Printer {
        id: "voron24",
        aliases: &["voron24klipper", "voron24-350", "voron24_350", "voron-2.4-350"],
        display_name: "Voron 2.4 350",
        kinematics: "CoreXY flying gantry",
        enclosed: true,
        family: VORON_24,
    },
    Printer {
        id: "voron",
        aliases: &["voronklipper", "klipper"],
        display_name: "Voron Trident 300",
        kinematics: "CoreXY, bed on three leadscrews",
        enclosed: true,
        family: Family {
            start_end_gcode_note: "G21/G90/M83 + M190 bed/M109 S150 nozzle/G28/Z_TILT_ADJUST/G28 Z/M109 print temp + SET_VELOCITY_LIMIT start (needs [z_tilt] in printer.cfg); M107/M104 S0/M140 S0/park/M84 end.",
            ..VORON_24
        },
    },
];

impl BuiltInProfile {
    fn from_printer(printer: &Printer) -> Self {
        let family = &printer.family;
        let machine = MachineSpec::preset(printer.id).expect("built-in machine preset");
        let plates = (family.plates)(family.supported_materials);
        Self {
            id: printer.id.into(),
            aliases: svec(printer.aliases),
            display_name: printer.display_name.into(),
            vendor: family.vendor.into(),
            kinematics: printer.kinematics.into(),
            enclosed: printer.enclosed,
            default_material: "pla".into(),
            supported_materials: svec(family.supported_materials),
            max_nozzle_temp_c: machine.max_nozzle_temp_c.expect("built-in nozzle limit"),
            max_bed_temp_c: machine.max_bed_temp_c.expect("built-in bed limit"),
            default_plate: plates[0].id.clone(),
            plates,
            start_end_gcode_note: family.start_end_gcode_note.into(),
            qualification: ControlQualification {
                verified_gcode_export: true,
                builtin_bambu_3mf_export: family.builtin_bambu_3mf_export,
                managed_service_drivers: svec(family.managed_service_drivers),
                hardware_qualified_control: false,
                status_note: family.status_note.into(),
            },
            machine,
        }
    }

    /// All built-in printer profiles in display order.
    pub fn all() -> Vec<Self> {
        PRINTERS.iter().map(Self::from_printer).collect()
    }

    /// Look up a built-in profile by canonical id, alias, or machine name (case-insensitive).
    pub fn lookup(name: &str) -> Option<Self> {
        // Each machine name is already an alias, so only build the matching profile.
        let name = name.trim();
        PRINTERS.iter().find(|p| p.id.eq_ignore_ascii_case(name) || p.aliases.iter().any(|a| a.eq_ignore_ascii_case(name))).map(Self::from_printer)
    }
}

#[test]
fn profile_names_agree_with_machine_presets() {
    for profile in BuiltInProfile::all() {
        for name in [&profile.id, &profile.machine.name].into_iter().chain(&profile.aliases) {
            assert_eq!(BuiltInProfile::lookup(name).as_ref(), Some(&profile), "{name}");
            assert_eq!(MachineSpec::preset(name).as_ref(), Some(&profile.machine), "{name}");
        }
    }
}
