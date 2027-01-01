use super::paths::{is_stdout_path, output_paths_collide};
use crate::bambu_3mf::{BuildPlateType, X2dNozzleSlot};
use crate::nesting::NestConfig;
use crate::orca_profile::{OrcaProfileLibrary, ProfileSelection, ResolvedOrcaBundle};
use crate::seam::ScarfConfig;
use crate::spectrum::{photo::PhotoOptions, wrap::Wall};
use crate::supports::{SupportBodySpec, SupportConfig, SupportMode};
use crate::toolhead::ToolheadEnvelope;
use crate::{
    GcodeFlavor, InfillPattern, MachineSpec, MaterialSpec, MotionQualityConfig, PrintIntent,
    SliceConfig, SlicerError,
};
use std::path::PathBuf;

/// Fully parsed and validated command-line options.
pub(super) struct Options {
    pub(super) photo: Option<PhotoOptions>,
    pub(super) explicit_mixes: bool,
    pub(super) spectrum_weave: bool,
    pub(super) optical_pass_mm: Option<f64>,
    pub(super) optical_raster_y: bool,
    pub(super) spectrum: Option<PathBuf>,
    pub(super) h3c_palette: Option<PathBuf>,
    pub(super) recipe: Option<crate::intent::Recipe>,
    pub(super) input_path: PathBuf,
    /// `--param name=value`: the model's params at these values instead of its file's defaults.
    pub(super) params: Vec<crate::sdf::Param>,
    pub(super) target: Option<String>,
    pub(super) targets: Vec<String>,
    pub(super) all_printable: bool,
    pub(super) copies: usize,
    pub(super) nest_config: NestConfig,
    pub(super) plate_index: Option<usize>,
    /// `--orient auto`: lay each part on the axis-aligned face that prints best (see
    /// [`crate::orient`]) instead of printing it as placed.
    pub(super) orient_auto: bool,
    pub(super) gcode_out: Option<PathBuf>,
    pub(super) gcode_3mf_out: Option<PathBuf>,
    pub(super) plate_type: BuildPlateType,
    pub(super) filament_color_hex: String,
    pub(super) nozzle_slot: X2dNozzleSlot,
    pub(super) plan_out: Option<PathBuf>,
    pub(super) report_out: Option<PathBuf>,
    pub(super) run_verify: bool,
    pub(super) json_stdout: bool,
    pub(super) adaptive: bool,
    pub(super) arachne: bool,
    pub(super) nonplanar: bool,
    pub(super) supports: bool,
    pub(super) support_mode_explicit: Option<SupportMode>,
    pub(super) support_config: SupportConfig,
    pub(super) support_bodies: SupportBodySpec,
    /// Dedicated dissimilar polymer for dual-nozzle zero-gap support interfaces (e.g. `pla` or
    /// `petg` on Bambu Lab X2D right nozzle).
    pub(super) support_interface_material: Option<String>,
    pub(super) toolhead: ToolheadEnvelope,
    /// Conformal passes of the `--nonplanar` skin: `1` (variable thickness) or `2` (leveling
    /// pass plus a constant-thickness finishing shell).
    pub(super) conformal_passes: usize,
    pub(super) scarf: Option<ScarfConfig>,
    pub(super) preview_html: Option<PathBuf>,
    pub(super) preview_svg: Option<PathBuf>,
    pub(super) preview_layer: Option<usize>,
    pub(super) config: SliceConfig,
    /// The filament was asked for (`--material` or an Orca filament profile), not the default.
    pub(super) material_explicit: bool,
    /// Layer 2 print-quality motion settings (auto-populated from `--machine-profile`, or
    /// `--quality bambu` for built-in presets).
    pub(super) quality: MotionQualityConfig,
    /// The Orca / Bambu profiles the configuration came from (`--machine-profile`).
    pub(super) profile: Option<ResolvedOrcaBundle>,
}

impl Options {
    pub(super) fn uses_nesting(&self) -> bool {
        !self.targets.is_empty()
            || self.all_printable
            || self.copies > 1
            || self.plate_index.is_some()
    }

    pub(super) fn requests_slice_output(&self) -> bool {
        self.gcode_out.is_some()
            || self.gcode_3mf_out.is_some()
            || self.plan_out.is_some()
            || self.report_out.is_some()
            || self.preview_html.is_some()
            || self.preview_svg.is_some()
            || self.run_verify
    }

    pub(super) fn nest_selection(&self) -> crate::nesting::NestSelection {
        if !self.targets.is_empty() {
            crate::nesting::NestSelection::Targets(self.targets.clone())
        } else if self.all_printable {
            crate::nesting::NestSelection::AllPrintable {
                scope: self.target.clone(),
                declared_only: true,
            }
        } else if let Some(t) = &self.target {
            crate::nesting::NestSelection::Targets(vec![t.clone()])
        } else {
            crate::nesting::NestSelection::AllPrintable {
                scope: None,
                declared_only: false,
            }
        }
    }
}

/// What the command line asks for.
pub(super) enum Command {
    Slice(Box<Options>),
    PhotoInk {
        input: PathBuf,
        recipes: PathBuf,
        output: PathBuf,
        photo: PhotoOptions,
        wall: Option<Wall>,
        json: bool,
    },
    /// `--list-profiles`: the selectable profiles under `dir`, those usable with `machine` when
    /// one is named.
    ListProfiles {
        dir: PathBuf,
        machine: Option<String>,
        json: bool,
    },
    /// `--list-builtin-profiles`: all built-in printer presets, plates, and qualification status.
    ListBuiltinProfiles {
        json: bool,
    },
}

pub(super) const PHOTO_IMPORT: &str = "Standalone photo import (ink-slicer only)\n\
         \x20 --photo-ink <out.ink> Convert a photo to editable Ink with --spectrum, without a printer\n\
         \x20 --vertical-wall       Make a flat upright inlay with --photo-ink\n\
         \x20 --wrap-radius <mm>    Wrap a flush inlay around a cylinder with --photo-ink\n";

pub(super) const USAGE: &str = "Usage: ink print fit <input.ink> [--machine PRESET] [--target NAME]\n\
         ink print nest <input.ink> [--targets a,b | --all-printable] [--copies N] [--spacing MM] [--bed-margin MM] [OPTIONS]\n\
         ink print slice <input.ink> [OPTIONS] (always verifies)\n\
         ink print discover | printers | status | events | queue | submit FILE [--printer ID]\n\
         ink print upload | start | pause | resume | cancel | remove --printer ID --job ID --confirm\n\
         ink-slicer <input.ink|photo.png|photo.jpg> [OPTIONS]\n\
         \n\
         Options:\n\
         \x20 --directives PATH     Verified v1 manufacturing recipe (--directives-schema prints JSON Schema)\n\
         \x20 --target <name>       Body or assembly target name (default: root / all bodies)\n\
         \x20 --param NAME=VALUE    A model param's value in place of its file's default; repeatable,\n\
         \x20                       or several at once: --param th=2,r=3\n\
         \x20 --targets <a,b,...>   Comma-separated (or repeatable) targets to auto-nest onto build plate(s)\n\
         \x20 --all-printable       Auto-discover all printable bodies/instances in an assembly for nesting\n\
         \x20 --copies <n>          Repeat each selected part N times on the build plate(s) (default: 1)\n\
         \x20 --spacing <mm>        Minimum XY part-to-part clearance for nesting in mm (default: 5.0)\n\
         \x20 --bed-margin <mm>     Minimum XY bed-edge margin for nesting in mm (default: 5.0)\n\
         \x20 --no-rotate           Disable 90 deg Z-rotation during build-plate auto-nesting\n\
         \x20 --orient <mode>       as-placed (default) | auto: if as-placed does not fit or walls,\n\
         \x20                       islands or ledges start over air, lay each part on the axis-aligned\n\
         \x20                       face that fits with the fewest (then least overhang, then lowest)\n\
         \x20 --plate-index <n>     1-based plate number to slice when a multi-part layout spans >1 plate\n\
         \x20 --machine <preset>    bambu | x1c | p1s | x2d | a1 | a1mini | voron | voron24-300 | voron24 | prusa | coreone | mk4s | mini (default: bambu)\n\
         \x20 --list-builtin-profiles  List built-in printer profiles, plates, and export/control qualification and exit\n\
         \x20 --material <preset>   pla | petg | abs (default: pla)\n\
         \x20 --intent <preset>     draft | everyday | fine | strong (default: everyday)\n\
         \x20 --quality <preset>    off | bambu Layer 2 motion quality rules (auto with --machine-profile)\n\
         \x20 --infill <pattern>    gyroid | cubic (default: gyroid)\n\
         \x20 --no-arcs             Disable G2/G3 circular arc fitting\n\
         \x20 --adaptive            Adaptive variable layer height driven by SDF curvature & shelves\n\
         \x20 --arachne             Solve variable-width walls before skin and infill\n\
         \x20 --scarf [mm]          Sloped scarf seams on outer and hole walls (default 10 mm;\n\
         \x20                       combines with --nonplanar, --supports and --arachne)\n\
         \x20 --nonplanar           Conformal 3D non-planar top-surface finishing skin (combines with\n\
         \x20                       --supports and --scarf)\n\
         \x20 --supports            Enable supports (auto tree, or hybrid if designed support bodies exist)\n\
         \x20 --support-mode <m>    auto | designed | hybrid (implies --supports)\n\
         \x20 --support-body <name> Tag .ink body/instance as designed support (repeatable; implies --supports)\n\
         \x20 --support-interface-body <name>  Tag .ink body/instance as designed support interface\n\
         \x20 --support-z-gap <mm>  Top Z contact gap in mm (minimum 0.05 for printing)\n\
         \x20 --support-dissimilar-interface  Geometry only unless a recipe or dual-nozzle interface schedules a distinct tool\n\
         \x20 --support-interface-material <m>  Schedule zero-gap support interfaces onto independent nozzle 1 (e.g. pla|petg on X2D)\n\
         \x20 --support-xy-gap <mm> Horizontal XY breakaway gap in mm for interfaces and designed supports\n\
         \x20 --support-build-plate-only  Restrict auto tree roots strictly to the build plate\n\
         \x20 --no-support-bridge-exclude Do not exclude printable bridges from support targets\n\
         \x20 --toolhead <preset>   bambu | x2d | voron | prusa | mini toolhead envelope (for --nonplanar)\n\
         \x20 --conformal-passes <n>  1 | 2 conformal skin passes for --nonplanar (default 1;\n\
         \x20                       2 adds a leveling pass under a constant-thickness shell)\n\
         \n\
         OrcaSlicer / Bambu Studio profiles (instead of --machine/--material/--intent):\n\
         \x20 --profile-dir <path>  Orca/Bambu/PancakeSlicer profile tree (profiles/ or one vendor)\n\
         \x20 --machine-profile <name>   Machine profile (exact name or unambiguous substring)\n\
         \x20 --filament-profile <name>  Filament profile (default: the machine's default)\n\
         \x20 --process-profile <name>   Process profile (default: the machine's default)\n\
         \x20 --extruder <idx>      Extruder whose profile columns to use (default 0; 1 for\n\
         \x20                       --nozzle-slot right)\n\
         \x20 --list-profiles       List selectable profiles under --profile-dir (with\n\
         \x20                       --machine-profile: those usable with that machine) and exit\n\
         \n\
         \x20 --spectrum-mixes <json> Exact Ink paint to CMYKW percentages (experimental)\n\
         \x20 --optical-axis X|Y    Direction of raised optical raster lines (default X)\n\
         \x20 --optical-pass-mm H   Fix thickness of programmed passes above a common backing\n\
         \x20 --spectrum-weave      Mix backed multi-spool relief in planar rows (experimental)\n\
         \x20 --spectrum <recipes.json> Match Ink or PNG/JPEG colors to measured Palette recipes\n\
         \x20 --photo-width <mm>    Photo width (default 48)\n\
         \x20 --photo-cell <mm>     Minimum photo cell size (default 1.5)\n\
         \x20 --photo-colors <n>    Photo recipe limit (default 12)\n\
         \x20 --no-dither           Disable photo error diffusion\n\
         \x20 --h3c-palette <status.json>  Offline H3C study (requires --profile-dir and --gcode-3mf NAME.offline.zip)\n\
         \x20 --gcode <path>        Write Stage 2 G-code to file\n\
         \x20 --gcode-3mf <path>    Write verified Bambu Lab .gcode.3mf package to file\n\
         \x20 --plate <type>        Build plate for --gcode-3mf: textured | smooth (default: textured)\n\
         \x20 --filament-color <hex>  Filament color for --gcode-3mf metadata (#RRGGBB)\n\
         \x20 --nozzle-slot <side>  X2D nozzle for --gcode-3mf: left | right (default: left)\n\
         \x20 --plan <path>         Write Stage 1 PrintPlan JSON to file\n\
         \x20 --report <path>       Write Stage 1 RiskReport JSON to file\n\
         \x20 --verify              Run independent G-code SDF & physics verifier\n\
         \x20 --json                Print structured JSON summary to stdout\n\
         \x20 --preview-html <path> Write a self-contained interactive toolpath viewer\n\
         \x20 --preview-svg <path>  Write an SVG of one layer (see --preview-layer)\n\
         \x20 --preview-layer <n>   Layer for --preview-svg (default: middle layer)\n\
         \x20 -h, --help            Show this help message\n\
         \x20 -V, --version         Print the version\n\
         \n\
         Every valued option also takes `--option=value` (`--scarf=10`).\n\
         Exit codes: 0 sliced (and verified when asked), 1 slicing or verification failed,\n\
         2 usage, input or file error.";

fn need_val<'a>(flag: &str, v: Option<&'a String>) -> Result<&'a str, SlicerError> {
    match v {
        Some(s) if !s.starts_with('-') => Ok(s.as_str()),
        _ => Err(SlicerError::InvalidConfig(format!(
            "{flag} requires a value"
        ))),
    }
}

/// A valued option's value: inline (`--flag=value`, taken verbatim) or the next argument.
fn value<'a>(
    flag: &str,
    inline: Option<&'a str>,
    next: Option<&'a String>,
    i: &mut usize,
) -> Result<&'a str, SlicerError> {
    match inline {
        Some("") => Err(SlicerError::InvalidConfig(format!(
            "{flag} requires a value"
        ))),
        Some(v) => Ok(v),
        None => {
            let v = need_val(flag, next)?;
            *i += 1;
            Ok(v)
        }
    }
}

/// Options that take no value, so refuse `--flag=value`.
const SWITCHES: &[&str] = &[
    "--all-printable",
    "--no-rotate",
    "--vertical-wall",
    "--spectrum-weave",
    "--no-dither",
    "--no-arcs",
    "--adaptive",
    "--arachne",
    "--nonplanar",
    "--supports",
    "--support-dissimilar-interface",
    "--support-build-plate-only",
    "--no-support-bridge-exclude",
    "--verify",
    "--json",
    "--list-profiles",
    "--list-builtin-profiles",
];

fn parse_toolhead(name: &str) -> Result<ToolheadEnvelope, SlicerError> {
    match name.to_ascii_lowercase().as_str() {
        "bambu" | "x1" | "x1c" => Ok(ToolheadEnvelope::bambu_x1()),
        "x2d" | "bambux2d" => Ok(ToolheadEnvelope::bambu_x2d()),
        "voron" | "stealthburner" => Ok(ToolheadEnvelope::voron_stealthburner()),
        "prusa" | "nextruder" => Ok(ToolheadEnvelope::prusa_nextruder()),
        "mini" | "prusa-mini" => Ok(ToolheadEnvelope::prusa_mini()),
        other => Err(SlicerError::InvalidConfig(format!(
            "unknown toolhead preset '{other}' (expected bambu|x2d|voron|prusa|mini)"
        ))),
    }
}

fn is_bambu_x2d(machine: &MachineSpec, profile: Option<&ResolvedOrcaBundle>) -> bool {
    machine.bambu_model() == Some(crate::BambuModel::X2D)
        || profile.is_some_and(ResolvedOrcaBundle::is_bambu_x2d)
}

fn default_toolhead_for(
    machine: &MachineSpec,
    profile: Option<&ResolvedOrcaBundle>,
) -> ToolheadEnvelope {
    if is_bambu_x2d(machine, profile) {
        return ToolheadEnvelope::bambu_x2d();
    }
    match machine.flavor {
        GcodeFlavor::Bambu => ToolheadEnvelope::bambu_x1(),
        GcodeFlavor::Klipper => ToolheadEnvelope::voron_stealthburner(),
        GcodeFlavor::Prusa if machine.is_prusa_mini() => ToolheadEnvelope::prusa_mini(),
        GcodeFlavor::Prusa => ToolheadEnvelope::prusa_nextruder(),
    }
}

/// Whether the resolved machine is a Bambu Lab X2D with a 0.40 mm nozzle (the only hardware
/// `--gcode-3mf` packages for).
fn is_bambu_x2d_04(machine: &MachineSpec, profile: Option<&ResolvedOrcaBundle>) -> bool {
    is_bambu_x2d(machine, profile) && (machine.nozzle_diameter_mm - 0.40).abs() <= 1e-6
}

/// Parse `args` (without the program name), reject conflicting modes and aliasing output paths,
/// and resolve the required input path and toolhead envelope.
pub(super) fn parse(args: &[String]) -> Result<Command, SlicerError> {
    let mut photo = PhotoOptions::default();
    let mut photo_ink = None;
    let mut wall = None;
    let mut spectrum = None;
    let mut explicit_mixes = false;
    let mut spectrum_weave = false;
    let mut optical_pass_mm = None;
    let mut optical_axis = None;
    let mut h3c_palette = None;
    let mut flags = Vec::new();
    let mut input: Option<PathBuf> = None;
    let mut raw_params: Vec<String> = Vec::new();
    let mut target: Option<String> = None;
    let mut targets: Vec<String> = Vec::new();
    let mut all_printable = false;
    let mut copies: usize = 1;
    let mut nest_config = NestConfig::default();
    let mut plate_index: Option<usize> = None;
    let mut orient_auto = false;
    let mut gcode_out: Option<PathBuf> = None;
    let mut gcode_3mf_out: Option<PathBuf> = None;
    let mut plate_type = BuildPlateType::TexturedPei;
    let mut filament_color_hex = crate::Bambu3mfOptions::default().filament_color_hex;
    let mut nozzle_slot = X2dNozzleSlot::Left;
    let mut plan_out: Option<PathBuf> = None;
    let mut report_out: Option<PathBuf> = None;
    let mut run_verify = false;
    let mut json_stdout = false;
    let mut adaptive = false;
    let mut arachne = false;
    let mut nonplanar = false;
    let mut supports = false;
    let mut support_mode_explicit: Option<SupportMode> = None;
    let mut support_z_gap_explicit = false;
    let mut support_config = SupportConfig::default();
    let mut support_bodies = SupportBodySpec::default();
    let mut support_interface_material: Option<String> = None;
    let mut toolhead_opt: Option<ToolheadEnvelope> = None;
    let mut conformal_passes: Option<usize> = None;
    let mut scarf: Option<ScarfConfig> = None;
    let mut preview_html: Option<PathBuf> = None;
    let mut preview_svg: Option<PathBuf> = None;
    let mut preview_layer: Option<usize> = None;
    let mut config = SliceConfig::default();
    let mut quality = MotionQualityConfig::default();
    let mut profile_dir: Option<PathBuf> = None;
    let mut machine_profile: Option<String> = None;
    let mut filament_profile: Option<String> = None;
    let mut process_profile: Option<String> = None;
    let mut extruder: Option<usize> = None;
    let mut list_profiles = false;
    let mut list_builtin_profiles = false;
    let mut plate_explicit = false;
    // Preset flags, which an Orca profile replaces.
    let mut preset_flags: Vec<&str> = Vec::new();
    let mut infill_explicit = false;

    let mut recipe = None;
    let mut i = 0;
    while i < args.len() {
        let (flag, inline) = match args[i].split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v)),
            _ => (args[i].as_str(), None),
        };
        let next = args.get(i + 1);
        if inline.is_some() && SWITCHES.contains(&flag) {
            return Err(SlicerError::InvalidConfig(format!(
                "{flag} does not take a value"
            )));
        }
        if flag.starts_with("--") {
            flags.push(flag);
        }
        match flag {
            "--vertical-wall" | "--wrap-radius" => {
                if wall.is_some() {
                    return Err(SlicerError::InvalidConfig(
                        "pick one photo wall geometry".into(),
                    ));
                }
                wall = Some(if flag == "--vertical-wall" {
                    Wall::Flat
                } else {
                    let radius_mm = value(flag, inline, next, &mut i)?
                        .parse()
                        .map_err(|_| SlicerError::InvalidConfig("invalid wrap radius".into()))?;
                    Wall::Cylinder { radius_mm }
                });
            }
            "--photo-ink" => {
                if photo_ink.is_some() {
                    return Err(SlicerError::InvalidConfig("duplicate --photo-ink".into()));
                }
                photo_ink = Some(PathBuf::from(value(flag, inline, next, &mut i)?));
            }
            "--photo-width" | "--photo-cell" | "--photo-colors" => {
                let v = value(flag, inline, next, &mut i)?;
                let invalid = || SlicerError::InvalidConfig(format!("invalid {flag}: {v}"));
                match flag {
                    "--photo-width" => photo.width_mm = v.parse().map_err(|_| invalid())?,
                    "--photo-cell" => photo.cell_mm = v.parse().map_err(|_| invalid())?,
                    _ => photo.max_colors = v.parse().map_err(|_| invalid())?,
                }
            }
            "--optical-axis" => {
                let along_y = match value(flag, inline, next, &mut i)? {
                    "x" | "X" => false,
                    "y" | "Y" => true,
                    _ => {
                        return Err(SlicerError::InvalidConfig(
                            "expected --optical-axis X or Y".into(),
                        ));
                    }
                };
                if optical_axis.replace(along_y).is_some() {
                    return Err(SlicerError::InvalidConfig(
                        "duplicate --optical-axis".into(),
                    ));
                }
            }
            "--optical-pass-mm" => {
                let v = value(flag, inline, next, &mut i)?;
                let height = v
                    .parse::<f64>()
                    .map_err(|_| SlicerError::InvalidConfig(format!("invalid {flag}: {v}")))?;
                if !height.is_finite() || height <= 0. || optical_pass_mm.replace(height).is_some()
                {
                    return Err(SlicerError::InvalidConfig(format!(
                        "expected one positive {flag}"
                    )));
                }
            }
            "--spectrum-weave" => spectrum_weave = true,
            "--no-dither" => photo.dither = false,
            "--spectrum" | "--spectrum-mixes" => {
                explicit_mixes = flag == "--spectrum-mixes";
                if spectrum.is_some() {
                    return Err(SlicerError::InvalidConfig("duplicate --spectrum".into()));
                }
                spectrum = Some(PathBuf::from(value(flag, inline, next, &mut i)?));
            }
            "--h3c-palette" => {
                if h3c_palette.is_some() {
                    return Err(SlicerError::InvalidConfig("duplicate --h3c-palette".into()));
                }
                h3c_palette = Some(PathBuf::from(value(flag, inline, next, &mut i)?));
            }
            "--directives" => {
                if recipe.is_some() {
                    return Err(SlicerError::InvalidConfig("duplicate --directives".into()));
                }
                let path = value(flag, inline, next, &mut i)?;
                let text = std::fs::read_to_string(path)
                    .map_err(|e| SlicerError::Io(format!("{path}: {e}")))?;
                recipe = Some(crate::intent::Recipe::from_json(&text)?);
            }
            "--target" => {
                target = Some(value(flag, inline, next, &mut i)?.to_string());
            }
            "--param" => raw_params.push(value(flag, inline, next, &mut i)?.to_string()),
            "--targets" => {
                let raw = value(flag, inline, next, &mut i)?;
                let mut added = 0usize;
                for item in raw.split(',') {
                    let trimmed = item.trim();
                    if trimmed.is_empty() {
                        return Err(SlicerError::InvalidConfig(format!(
                            "--targets contains an empty target in '{raw}'"
                        )));
                    }
                    targets.push(trimmed.to_string());
                    added += 1;
                }
                if added == 0 {
                    return Err(SlicerError::InvalidConfig(
                        "--targets requires at least one target name".into(),
                    ));
                }
            }
            "--all-printable" => all_printable = true,
            "--copies" => {
                let v = value(flag, inline, next, &mut i)?;
                copies = v.parse::<usize>().map_err(|_| {
                    SlicerError::InvalidConfig(format!(
                        "--copies requires a positive integer, got '{v}'"
                    ))
                })?;
                if copies == 0 || copies > 256 {
                    return Err(SlicerError::InvalidConfig(format!(
                        "--copies must be in 1..=256, got {copies}"
                    )));
                }
            }
            "--spacing" => {
                let v = value(flag, inline, next, &mut i)?;
                nest_config.spacing_mm = v.parse::<f64>().map_err(|_| {
                    SlicerError::InvalidConfig(format!(
                        "--spacing expects a number in mm, got '{v}'"
                    ))
                })?;
            }
            "--bed-margin" => {
                let v = value(flag, inline, next, &mut i)?;
                nest_config.bed_margin_mm = v.parse::<f64>().map_err(|_| {
                    SlicerError::InvalidConfig(format!(
                        "--bed-margin expects a number in mm, got '{v}'"
                    ))
                })?;
            }
            "--no-rotate" => nest_config.allow_rotation_90 = false,
            "--orient" => {
                orient_auto = match value(flag, inline, next, &mut i)? {
                    "auto" => true,
                    "as-placed" => false,
                    v => {
                        return Err(SlicerError::InvalidConfig(format!(
                            "--orient expects auto or as-placed, got '{v}'"
                        )));
                    }
                }
            }
            "--plate-index" => {
                let v = value(flag, inline, next, &mut i)?;
                let idx = v.parse::<usize>().map_err(|_| {
                    SlicerError::InvalidConfig(format!(
                        "--plate-index requires a positive integer, got '{v}'"
                    ))
                })?;
                if idx == 0 {
                    return Err(SlicerError::InvalidConfig(
                        "--plate-index is 1-based (minimum 1)".into(),
                    ));
                }
                plate_index = Some(idx);
            }
            "--machine" => {
                preset_flags.push("--machine");
                let v = value(flag, inline, next, &mut i)?;
                config.machine = MachineSpec::preset(v).ok_or_else(|| {
                    SlicerError::InvalidConfig(format!("unknown machine preset '{v}' (expected bambu|x1c|p1s|x2d|a1|a1mini|voron|voron24-300|voron24|prusa|coreone|mk4s|mini)"))
                })?;
            }
            "--material" => {
                preset_flags.push("--material");
                let v = value(flag, inline, next, &mut i)?;
                config.material = match v.to_ascii_lowercase().as_str() {
                    "pla" => MaterialSpec::pla(),
                    "petg" => MaterialSpec::petg(),
                    "abs" => MaterialSpec::abs(),
                    other => {
                        return Err(SlicerError::InvalidConfig(format!(
                            "unknown material preset '{other}' (expected pla|petg|abs)"
                        )));
                    }
                };
            }
            "--intent" => {
                preset_flags.push("--intent");
                let v = value(flag, inline, next, &mut i)?;
                config.intent = match v.to_ascii_lowercase().as_str() {
                    "draft" => PrintIntent::Draft,
                    "everyday" => PrintIntent::Everyday,
                    "fine" => PrintIntent::Fine,
                    "strong" => PrintIntent::Strong,
                    other => {
                        return Err(SlicerError::InvalidConfig(format!(
                            "unknown intent '{other}' (expected draft|everyday|fine|strong)"
                        )));
                    }
                };
            }
            "--quality" => {
                preset_flags.push("--quality");
                let v = value(flag, inline, next, &mut i)?;
                quality = match v.to_ascii_lowercase().as_str() {
                    "off" | "none" | "default" => MotionQualityConfig::default(),
                    "bambu" | "bambu-pla" | "standard" => MotionQualityConfig::bambu_pla_standard(),
                    other => {
                        return Err(SlicerError::InvalidConfig(format!(
                            "unknown quality preset '{other}' (expected off|bambu)"
                        )));
                    }
                };
            }
            "--infill" => {
                infill_explicit = true;
                let v = value(flag, inline, next, &mut i)?;
                config.infill_pattern = match v.to_ascii_lowercase().as_str() {
                    "gyroid" => InfillPattern::Gyroid,
                    "cubic" => InfillPattern::Cubic,
                    other => {
                        return Err(SlicerError::InvalidConfig(format!(
                            "unknown infill pattern '{other}' (expected gyroid|cubic)"
                        )));
                    }
                };
            }
            "--no-arcs" => config.enable_arcs = false,
            "--adaptive" => adaptive = true,
            "--arachne" => arachne = true,
            "--nonplanar" => nonplanar = true,
            "--supports" => supports = true,
            "--support-mode" => {
                let v = value(flag, inline, next, &mut i)?;
                let mode = SupportMode::parse(v).ok_or_else(|| {
                    SlicerError::InvalidConfig(format!(
                        "unknown --support-mode '{v}' (expected auto|designed|hybrid)"
                    ))
                })?;
                support_mode_explicit = Some(mode);
                support_config.mode = mode;
                supports = true;
            }
            "--support-body" => {
                let v = value(flag, inline, next, &mut i)?;
                support_bodies.support_bodies.push(v.to_string());
                supports = true;
            }
            "--support-interface-body" => {
                let v = value(flag, inline, next, &mut i)?;
                support_bodies.interface_bodies.push(v.to_string());
                supports = true;
            }
            "--support-z-gap" => {
                let v = value(flag, inline, next, &mut i)?;
                let gap = v.parse::<f64>().map_err(|_| {
                    SlicerError::InvalidConfig(format!(
                        "--support-z-gap expects a number in mm, got '{v}'"
                    ))
                })?;
                support_config.z_contact_gap_mm = gap;
                if gap <= 1e-9 {
                    support_config.bottom_z_distance_mm = 0.0;
                } else if support_config.bottom_z_distance_mm <= 1e-9 {
                    support_config.bottom_z_distance_mm = gap;
                }
                support_z_gap_explicit = true;
                supports = true;
            }
            "--support-dissimilar-interface" => {
                support_config.dissimilar_interface_material = true;
                if !support_z_gap_explicit {
                    support_config.z_contact_gap_mm = 0.0;
                    support_config.bottom_z_distance_mm = 0.0;
                }
                supports = true;
            }
            "--support-interface-material" => {
                let v = value(flag, inline, next, &mut i)?;
                support_interface_material = Some(v.to_string());
                support_config.dissimilar_interface_material = true;
                if !support_z_gap_explicit {
                    support_config.z_contact_gap_mm = 0.0;
                    support_config.bottom_z_distance_mm = 0.0;
                }
                supports = true;
            }
            "--support-xy-gap" => {
                let v = value(flag, inline, next, &mut i)?;
                let gap = v.parse::<f64>().map_err(|_| {
                    SlicerError::InvalidConfig(format!(
                        "--support-xy-gap expects a number in mm, got '{v}'"
                    ))
                })?;
                support_config.interface_xy_clearance_mm = gap;
                supports = true;
            }
            "--support-build-plate-only" => {
                support_config.build_plate_only = true;
                supports = true;
            }
            "--no-support-bridge-exclude" => {
                support_config.exclude_bridges = false;
                supports = true;
            }
            "--toolhead" => {
                toolhead_opt = Some(parse_toolhead(value(flag, inline, next, &mut i)?)?);
            }
            "--conformal-passes" => {
                let v = value(flag, inline, next, &mut i)?;
                conformal_passes = Some(match v {
                    "1" => 1,
                    "2" => 2,
                    other => {
                        return Err(SlicerError::InvalidConfig(format!(
                            "--conformal-passes expects 1 or 2, got '{other}'"
                        )));
                    }
                });
            }
            "--gcode" => {
                gcode_out = Some(PathBuf::from(value(flag, inline, next, &mut i)?));
            }
            "--gcode-3mf" => {
                gcode_3mf_out = Some(PathBuf::from(value(flag, inline, next, &mut i)?));
            }
            "--plate" => {
                plate_explicit = true;
                let v = value(flag, inline, next, &mut i)?;
                plate_type = BuildPlateType::parse(v).ok_or_else(|| {
                    SlicerError::InvalidConfig(format!(
                        "unknown plate type '{v}' (expected textured|smooth)"
                    ))
                })?;
            }
            "--filament-color" => {
                let v = value(flag, inline, next, &mut i)?;
                if v.len() != 7
                    || !v.starts_with('#')
                    || !v[1..].bytes().all(|b| b.is_ascii_hexdigit())
                {
                    return Err(SlicerError::InvalidConfig(
                        "expected --filament-color '#RRGGBB'".into(),
                    ));
                }
                filament_color_hex = v.to_ascii_uppercase();
            }
            "--nozzle-slot" => {
                let v = value(flag, inline, next, &mut i)?;
                nozzle_slot = X2dNozzleSlot::parse(v).ok_or_else(|| {
                    SlicerError::InvalidConfig(format!(
                        "unknown nozzle slot '{v}' (expected left|right)"
                    ))
                })?;
            }
            "--plan" => {
                plan_out = Some(PathBuf::from(value(flag, inline, next, &mut i)?));
            }
            "--report" => {
                report_out = Some(PathBuf::from(value(flag, inline, next, &mut i)?));
            }
            "--profile-dir" => {
                profile_dir = Some(PathBuf::from(value(flag, inline, next, &mut i)?));
            }
            "--machine-profile" => {
                machine_profile = Some(value(flag, inline, next, &mut i)?.to_string());
            }
            "--filament-profile" => {
                filament_profile = Some(value(flag, inline, next, &mut i)?.to_string());
            }
            "--process-profile" => {
                process_profile = Some(value(flag, inline, next, &mut i)?.to_string());
            }
            "--extruder" => {
                let v = value(flag, inline, next, &mut i)?;
                extruder = Some(v.parse::<usize>().map_err(|_| {
                    SlicerError::InvalidConfig("--extruder requires a non-negative integer".into())
                })?);
            }
            "--list-profiles" => list_profiles = true,
            "--list-builtin-profiles" => list_builtin_profiles = true,
            "--verify" => run_verify = true,
            "--json" => json_stdout = true,
            "--scarf" => {
                let mut cfg = ScarfConfig::default();
                if let Some(v) = inline {
                    cfg.scarf_length_mm = v.parse::<f64>().map_err(|_| {
                        SlicerError::InvalidConfig(format!(
                            "--scarf expects a length in mm, got '{v}'"
                        ))
                    })?;
                } else if let Some(s) = next
                    && !s.starts_with('-')
                    && let Ok(len) = s.parse::<f64>()
                {
                    cfg.scarf_length_mm = len;
                    i += 1;
                }
                cfg.validate()?;
                scarf = Some(cfg);
            }
            "--preview-html" => {
                preview_html = Some(PathBuf::from(value(flag, inline, next, &mut i)?));
            }
            "--preview-svg" => {
                preview_svg = Some(PathBuf::from(value(flag, inline, next, &mut i)?));
            }
            "--preview-layer" => {
                let v = value(flag, inline, next, &mut i)?;
                preview_layer = Some(v.parse::<usize>().map_err(|_| {
                    SlicerError::InvalidConfig(
                        "--preview-layer requires a non-negative integer".into(),
                    )
                })?);
            }
            arg if arg.starts_with('-') => {
                return Err(SlicerError::InvalidConfig(format!(
                    "unknown option '{arg}' (--help lists them; layer height, walls and infill density follow --intent)"
                )));
            }
            arg => {
                if input.is_some() {
                    return Err(SlicerError::InvalidConfig(format!(
                        "unexpected extra positional argument '{arg}'"
                    )));
                }
                input = Some(PathBuf::from(arg));
            }
        }
        i += 1;
    }

    if list_builtin_profiles {
        return Ok(Command::ListBuiltinProfiles { json: json_stdout });
    }
    let raster = input
        .as_ref()
        .and_then(|p| p.extension()?.to_str())
        .is_some_and(|ext| {
            ["png", "jpg", "jpeg"]
                .iter()
                .any(|s| ext.eq_ignore_ascii_case(s))
        });
    if wall.is_some() && photo_ink.is_none() {
        return Err(SlicerError::InvalidConfig(
            "wall artwork requires --photo-ink".into(),
        ));
    }
    let photo_flag = |f: &str| {
        f.starts_with("--photo-")
            || matches!(f, "--no-dither" | "--vertical-wall" | "--wrap-radius")
    };
    if !raster && flags.iter().any(|f| photo_flag(f)) {
        return Err(SlicerError::InvalidConfig(
            "photo options need PNG or JPEG input".into(),
        ));
    }
    if explicit_mixes && (raster || photo_ink.is_some()) {
        return Err(SlicerError::InvalidConfig(
            "--spectrum-mixes requires Ink paint".into(),
        ));
    }
    if raster && (spectrum.is_none() || target.is_some()) {
        return Err(SlicerError::InvalidConfig(
            "PNG/JPEG input needs --spectrum and cannot select --target".into(),
        ));
    }
    if let Some(output) = photo_ink {
        let input = input.ok_or_else(|| SlicerError::InvalidConfig("missing photo".into()))?;
        if flags
            .iter()
            .any(|f| !photo_flag(f) && !matches!(*f, "--spectrum" | "--json"))
        {
            return Err(SlicerError::InvalidConfig(
                "--photo-ink is a standalone import, omit slicing options".into(),
            ));
        }
        let recipes =
            spectrum.ok_or_else(|| SlicerError::InvalidConfig("missing --spectrum".into()))?;
        if output.extension().and_then(|s| s.to_str()) != Some("ink")
            || is_stdout_path(&output)
            || output_paths_collide(&input, &output)
            || output_paths_collide(&recipes, &output)
        {
            return Err(SlicerError::InvalidConfig(
                "--photo-ink needs a separate .ink output file".into(),
            ));
        }
        return Ok(Command::PhotoInk {
            input,
            recipes,
            output,
            photo,
            wall,
            json: json_stdout,
        });
    }
    if optical_axis.is_some() && !(explicit_mixes && spectrum_weave) {
        return Err(SlicerError::InvalidConfig(
            "--optical-axis requires --spectrum-mixes and --spectrum-weave".into(),
        ));
    }
    if optical_pass_mm.is_some() && !(explicit_mixes && spectrum_weave) {
        return Err(SlicerError::InvalidConfig(
            "--optical-pass-mm requires --spectrum-mixes and --spectrum-weave".into(),
        ));
    }
    if spectrum_weave && (spectrum.is_none() || raster) {
        return Err(SlicerError::InvalidConfig(
            "--spectrum-weave needs --spectrum and an Ink model".into(),
        ));
    }
    if spectrum.is_some() && h3c_palette.is_none() {
        return Err(SlicerError::InvalidConfig(
            "--spectrum requires --h3c-palette".into(),
        ));
    }
    if let Some(status) = &h3c_palette {
        if let Some(flag) = flags.into_iter().find(|f| {
            !photo_flag(f)
                && !matches!(
                    *f,
                    "--h3c-palette"
                        | "--spectrum-mixes"
                        | "--spectrum-weave"
                        | "--optical-pass-mm"
                        | "--optical-axis"
                        | "--spectrum"
                        | "--target"
                        | "--profile-dir"
                        | "--gcode-3mf"
                        | "--json"
                        | "--verify"
                        | "--plate"
                )
        }) {
            return Err(SlicerError::InvalidConfig(format!(
                "{flag} cannot be combined with --h3c-palette"
            )));
        }
        let Some(out) = &gcode_3mf_out else {
            return Err(SlicerError::InvalidConfig(
                "--h3c-palette requires --gcode-3mf".into(),
            ));
        };
        if is_stdout_path(out)
            || output_paths_collide(status, out)
            || spectrum
                .as_ref()
                .is_some_and(|p| output_paths_collide(p, out))
            || input.as_ref().is_some_and(|p| output_paths_collide(p, out))
        {
            return Err(SlicerError::InvalidConfig(
                "--h3c-palette needs a separate output file".into(),
            ));
        }
        if plate_type != BuildPlateType::TexturedPei {
            return Err(SlicerError::InvalidConfig(
                "--h3c-palette requires textured PEI".into(),
            ));
        }
        plate_explicit = true;
        machine_profile = Some(crate::bambu_3mf::h3c::MACHINE.into());
        filament_profile = Some(crate::bambu_3mf::h3c::FILAMENT.into());
    }
    if list_profiles {
        let dir = profile_dir.ok_or_else(|| {
            SlicerError::InvalidConfig("--list-profiles requires --profile-dir".into())
        })?;
        return Ok(Command::ListProfiles {
            dir,
            machine: machine_profile,
            json: json_stdout,
        });
    }

    if !targets.is_empty() && target.is_some() {
        return Err(SlicerError::InvalidConfig(
            "--targets cannot be combined with --target".into(),
        ));
    }
    if !targets.is_empty() && all_printable {
        return Err(SlicerError::InvalidConfig(
            "--targets cannot be combined with --all-printable".into(),
        ));
    }
    let uses_nesting = !targets.is_empty() || all_printable || copies > 1 || plate_index.is_some();
    if orient_auto && recipe.is_some() {
        return Err(SlicerError::InvalidConfig("--orient auto cannot be combined with --directives: its zones are written for the part as placed".into()));
    }
    if orient_auto && !support_bodies.is_empty() {
        return Err(SlicerError::InvalidConfig("--orient auto cannot be combined with designed support bodies: they are modelled for the part as placed".into()));
    }
    if uses_nesting && recipe.is_some() {
        return Err(SlicerError::InvalidConfig("--directives cannot be combined with multi-part nesting (--targets, --all-printable, --copies, --plate-index)".into()));
    }
    if uses_nesting && !support_bodies.is_empty() {
        return Err(SlicerError::InvalidConfig(
            "--support-body / --support-interface-body cannot be combined with multi-part nesting"
                .into(),
        ));
    }

    if adaptive && (nonplanar || supports) {
        return Err(SlicerError::InvalidConfig(
            "--adaptive cannot be combined with --nonplanar or --supports".into(),
        ));
    }
    if conformal_passes.is_some() && !nonplanar {
        return Err(SlicerError::InvalidConfig(
            "--conformal-passes requires --nonplanar".into(),
        ));
    }
    if adaptive && scarf.is_some() {
        return Err(SlicerError::InvalidConfig(
            "--adaptive cannot be combined with --scarf".into(),
        ));
    }
    if json_stdout {
        for (flag, path) in [
            ("--gcode", &gcode_out),
            ("--gcode-3mf", &gcode_3mf_out),
            ("--plan", &plan_out),
            ("--report", &report_out),
            ("--preview-html", &preview_html),
            ("--preview-svg", &preview_svg),
        ] {
            if let Some(p) = path
                && is_stdout_path(p)
            {
                return Err(SlicerError::InvalidConfig(format!(
                    "{flag} cannot write to stdout when --json is enabled"
                )));
            }
        }
    }

    // Refuse aliasing output paths (including symlinks, hardlinks, and relative aliases) so a
    // report/plan/preview write can never overwrite a withheld `--gcode` or another output.
    let output_flags: [(&str, &Option<PathBuf>); 6] = [
        ("--gcode", &gcode_out),
        ("--gcode-3mf", &gcode_3mf_out),
        ("--plan", &plan_out),
        ("--report", &report_out),
        ("--preview-html", &preview_html),
        ("--preview-svg", &preview_svg),
    ];
    for (idx, (flag_a, path_a)) in output_flags.iter().enumerate() {
        let Some(pa) = path_a else { continue };
        for (flag_b, path_b) in &output_flags[idx + 1..] {
            let Some(pb) = path_b else { continue };
            if output_paths_collide(pa, pb) {
                return Err(SlicerError::InvalidConfig(format!(
                    "{flag_a} and {flag_b} cannot target the same path ({})",
                    pa.display()
                )));
            }
        }
    }

    let input_path =
        input.ok_or_else(|| SlicerError::InvalidConfig("missing input .ink file path".into()))?;
    let params = ink_lang::command::one_value_params("print", raw_params)
        .map_err(|e| SlicerError::InvalidConfig(e.message))?;
    let profile = match (machine_profile, &profile_dir) {
        (None, _) => {
            let stray = [
                ("--profile-dir", profile_dir.is_some()),
                ("--filament-profile", filament_profile.is_some()),
                ("--process-profile", process_profile.is_some()),
                ("--extruder", extruder.is_some()),
            ];
            if let Some((flag, _)) = stray.iter().find(|(_, set)| *set) {
                return Err(SlicerError::InvalidConfig(format!(
                    "{flag} needs --machine-profile (or --list-profiles)"
                )));
            }
            None
        }
        (Some(_), None) => {
            return Err(SlicerError::InvalidConfig(
                "--machine-profile requires --profile-dir".into(),
            ));
        }
        (Some(machine), Some(dir)) => {
            if let Some(flag) = preset_flags.first() {
                return Err(SlicerError::InvalidConfig(format!(
                    "{flag} cannot be combined with --machine-profile (the Orca profiles set it)"
                )));
            }
            let right_slot = gcode_3mf_out.is_some() && nozzle_slot == X2dNozzleSlot::Right;
            if gcode_3mf_out.is_some()
                && let Some(ext) = extruder
                && ext != usize::from(right_slot)
            {
                return Err(SlicerError::InvalidConfig(format!(
                    "--extruder {ext} conflicts with --nozzle {} (expected --extruder {})",
                    if right_slot { "right" } else { "left" },
                    usize::from(right_slot)
                )));
            }
            let selection = ProfileSelection {
                machine,
                filament: filament_profile,
                process: process_profile,
                extruder_idx: extruder.unwrap_or(usize::from(right_slot)),
                bed_type: plate_explicit.then(|| plate_type.gcode_name().to_string()),
            };
            let bundle = OrcaProfileLibrary::from_dir(dir)?.resolve(&selection)?;
            if !plate_explicit {
                plate_type = if bundle.bed_type.to_ascii_lowercase().contains("textured") {
                    BuildPlateType::TexturedPei
                } else {
                    BuildPlateType::SmoothPei
                };
            }
            let infill_pattern = config.infill_pattern;
            let enable_arcs = config.enable_arcs;
            config = bundle.to_slice_config()?;
            if adaptive {
                // Adaptive slicing selects per-layer heights dynamically within the nozzle bounds
                // while keeping every other machine, filament, process, and motion-quality setting
                // from the Orca profile bundle.
                config.layer_height_override_mm = None;
            }
            quality = bundle.to_motion_quality()?;
            if scarf.is_none()
                && !adaptive
                && let Some(sc) = &bundle.process.seam.scarf
                && sc.length_mm > 0.0
            {
                let include_hole_walls = match sc.applies_to.trim().to_ascii_lowercase().as_str() {
                    "all" => true,
                    "external" | "contour" => false,
                    other => {
                        return Err(SlicerError::InvalidConfig(format!(
                            "unsupported seam_slope_type '{other}' (expected 'external' or 'all')"
                        )));
                    }
                };
                let cfg = ScarfConfig {
                    scarf_length_mm: sc.length_mm,
                    include_hole_walls,
                    ..ScarfConfig::default()
                };
                cfg.validate()?;
                scarf = Some(cfg);
            }
            if infill_explicit {
                config.infill_pattern = infill_pattern;
            }
            config.enable_arcs &= enable_arcs;
            Some(bundle)
        }
    };

    let mut recipe = recipe.filter(|r| !r.directives.is_empty());
    if let Some(r) = &mut recipe {
        r.bind_ink_file(&input_path, target.as_deref(), &params)?;
        if adaptive || nonplanar {
            return Err(SlicerError::InvalidConfig(
                "use uniform layers and declare finish in --directives".into(),
            ));
        }
        use crate::intent::{Closure, Directive};
        if r.directives.iter().any(
            |d| matches!(d, Directive::Insert { window, .. } if window.closure == Closure::Seal),
        ) {
            quality.enable_bridge_paths = true;
        }
        if let Some(on) = r.configure(&mut config, &mut support_config)? {
            supports = on;
            support_mode_explicit = Some(support_config.mode);
        }
        run_verify = true;
    } else if let Some(ref iface_mat) = support_interface_material {
        if adaptive || nonplanar {
            return Err(SlicerError::InvalidConfig(
                "--support-interface-material cannot be combined with --adaptive or --nonplanar"
                    .into(),
            ));
        }
        // Eagerly validate the interface material profile name & machine nozzle support.
        crate::multimaterial::DualNozzleSupportConfig::for_machine(&config.machine, iface_mat)?;
    } else if supports && (gcode_out.is_some() || gcode_3mf_out.is_some()) {
        crate::supports::check_interface_schedule(
            support_config.is_zero_gap_top() || support_config.is_zero_gap_bottom(),
        )?;
    }
    // The dual-nozzle job always puts the part on nozzle 0 and the interface on nozzle 1, and it
    // writes only G-code and `.gcode.3mf`: refuse every flag it would otherwise drop silently.
    if support_interface_material.is_some() {
        if recipe.is_some() {
            return Err(SlicerError::InvalidConfig(
                "--support-interface-material cannot be combined with --directives".into(),
            ));
        }
        if nozzle_slot == X2dNozzleSlot::Right {
            return Err(SlicerError::InvalidConfig(
                "--support-interface-material prints the part on the left nozzle and the interface on the right; drop --nozzle-slot right".into(),
            ));
        }
        for (flag, path) in [
            ("--plan", &plan_out),
            ("--report", &report_out),
            ("--preview-html", &preview_html),
            ("--preview-svg", &preview_svg),
        ] {
            if path.is_some() {
                return Err(SlicerError::InvalidConfig(format!(
                    "{flag} is not written for --support-interface-material slices (only --gcode and --gcode-3mf are)"
                )));
            }
        }
    }
    let supports_gcode_3mf = profile
        .as_ref()
        .is_some_and(ResolvedOrcaBundle::has_printable_bambu_templates)
        || is_bambu_x2d_04(&config.machine, profile.as_ref());
    if gcode_3mf_out.is_some() && !supports_gcode_3mf {
        return Err(SlicerError::InvalidConfig(format!(
            "--gcode-3mf requires a Bambu Lab profile with printable start/end G-code templates (--profile-dir with --machine-profile) or the built-in Bambu Lab X2D 0.40 mm (--machine x2d); got '{}' with {:.2} mm nozzle",
            config.machine.name, config.machine.nozzle_diameter_mm
        )));
    }

    if (gcode_out.is_some() || gcode_3mf_out.is_some())
        && is_bambu_x2d(&config.machine, profile.as_ref())
    {
        run_verify = true;
    }

    // The X2D's right nozzle is Bowden-fed: it needs Bambu's long Bowden retraction, not the
    // left direct-drive nozzle's 0.4 mm.
    if gcode_3mf_out.is_some()
        && nozzle_slot == X2dNozzleSlot::Right
        && config.machine == MachineSpec::bambu_x2d()
    {
        config.machine = MachineSpec::bambu_x2d_right_bowden(&config.material);
    }

    let toolhead = toolhead_opt
        .or_else(|| profile.as_ref().and_then(|p| p.toolhead.clone()))
        .unwrap_or_else(|| default_toolhead_for(&config.machine, profile.as_ref()));

    // Non-planar G-code moves the nozzle in 3D near already-printed plastic; never emit a
    // printable G-code file or `.gcode.3mf` package without running the independent swept-toolhead
    // collision verifier.
    if nonplanar && (gcode_out.is_some() || gcode_3mf_out.is_some()) {
        run_verify = true;
    }

    if profile.is_none() {
        config.cap_flow();
    }

    quality.variable_walls = arachne.then(Default::default);
    let material_explicit = preset_flags.contains(&"--material") || profile.is_some();
    Ok(Command::Slice(Box::new(Options {
        photo: raster.then_some(photo),
        explicit_mixes,
        spectrum_weave,
        optical_pass_mm,
        optical_raster_y: optical_axis.unwrap_or(false),
        spectrum,
        h3c_palette,
        recipe,
        input_path,
        params,
        target,
        targets,
        all_printable,
        copies,
        nest_config,
        plate_index,
        orient_auto,
        gcode_out,
        gcode_3mf_out,
        plate_type,
        filament_color_hex,
        nozzle_slot,
        plan_out,
        report_out,
        run_verify,
        json_stdout,
        adaptive,
        arachne,
        nonplanar,
        supports,
        support_mode_explicit,
        support_config,
        support_bodies,
        support_interface_material,
        toolhead,
        conformal_passes: conformal_passes.unwrap_or(1),
        scarf,
        preview_html,
        preview_svg,
        preview_layer,
        config,
        material_explicit,
        quality,
        profile,
    })))
}
