//! `ink-draw MODEL.ink`: an engineering drawing of an ink model, as PDF, PNG, SVG and DXF. Also the
//! `ink drawing` plugin (`ink-drawing.ink-plugin.json`): every valued option is taken as
//! `--flag value` or `--flag=value`, `--json` answers with one JSON document, and the exit
//! code is 0 drawn, 1 a model that cannot be drawn, 2 a usage or input error.

use crate::drawing::{Cut, Datum, DrawError, Gdt, Options, Projection, UnmatchedThreads, scale_label};
use crate::geom::Prim;
use crate::{Drawing, Model};
use serde_json::{Value as J, json};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Extensions that make `--out` name the sheet files instead of an output directory.
pub const OUT_FILE_EXTENSIONS: &[&str] = &["pdf", "svg", "dxf", "png"];

const USAGE: &str = "\
ink-draw MODEL.ink [options]: an engineering drawing traced from the model's exact field

  --die-opening MM       V-die opening instead of eight thicknesses
  --brake-profile NAME   nominal forming rules: auto (default), standard or oshcut-5052
  --target NAME          the body, assembly or instance to draw (root where none)
  --param NAME=VALUE     a model param's value in place of its file's default; repeatable,
                         or several at once: --param th=2,r=3 (ranges are for require)
  --out DIR              where MODEL.pdf, .svg and .dxf go (MODEL-TARGET.pdf ... with --target; current dir where none);
                         --out NAME.pdf (or NAME.svg, NAME.dxf, NAME.png) names them all
  --package DIR          export a numbered multi-sheet shop-floor package into DIR (assembly sheet 1 of N,
                         every fabricated part sheet 2..N, drawings.pdf with them all, 1:1 flat-pattern DXFs, and manifest.json)
  --all-parts            export the multi-sheet package into --out DIR (or MODEL-package)
  --hole-table           ASME Y14.5 hole coordinate table (TAG | X | Y | SIZE) with A1, A2, B1... tags
                         and lower-left (0, 0) datum origin on the primary hole view
  --svg FILE, --dxf FILE name either output yourself
  --png FILE             the same sheet as a PNG too (--out NAME.png or --dpi alone does it as well)
  --dpi N                the PNG's dots per inch of paper, 72 to 1200 (300): A3 at 300 is 4961 x 3508
  --profile-z MM         DXF only, 1:1 XY cut contours at this Z, in model coordinates
  --sheet SIZE           a4 a3 a2 a1 ansi-b ansi-c ansi-d (a3 for a part, a2 for an assembly)
  --projection first|third
                         where the other views go: third angle (the default; top view above the
                         front) or first angle (top view below it)
  --scale S              1:2, 2:1, 0.5 (the largest standard scale that fits where none)
  --section WHERE        auto, none, x=NUMBER, y=NUMBER or z=NUMBER: the plane the section
                         cuts at, square to that axis (auto: widest bore on a part, material on an assembly)
  --no-detail            no magnified detail view
  --simplify-threads     show metric threads with thin root lines and end arcs in principal views and axial sections
  --hidden, --no-hidden  draw hidden edges or not (a part's are drawn, an assembly's not)
  --title TEXT           the title block's title (the file's name where none)
  --note TEXT            a line of the sheet's notes, after its own; repeatable (a fit, a finish, a deburr)
  --fit SIZE=TEXT        fit all matching diameters (d28=H7) or linear sizes (54=±0.05), excluding coordinates
                         one fit per nominal, up to six decimal places in mm, subject to tracing precision
  --tolerance TEXT       the title block's general tolerance (ISO 2768-m), in place of the model's (attr tolerance ...)
  --revision \"ID DATE CHANGE\"
                         add a revision row, oldest first (repeatable). Use a single word each for ID and date.
  --date TEXT            date of issue (default: last supplied revision's date, otherwise not stated)
  --drawn-by TEXT        the title block's author
  --owner TEXT, --approved-by TEXT, --number TEXT
                         its legal owner, who approved it, and its identification number (the file's name where none)
  --decimal comma|point  how figures are written on the sheet (point): ISO 129-1 has a comma
  --thread X,Y,Z=SPEC    a thread's designation for the hole at a model point (M3x0.5 - 6H),
                         a point on its axis within its bore; one that names no hole is an
                         error (exit 2), never a plain bore
  --thread FRAMES=SPEC   the same for the holes at frames' mouths (bk-*=M6x1 - 6H; * is any
                         run of a name): a thread modelled as a helix is no circle, and the
                         frame at its mouth, z out of it, names it
  --gdt VIEW:X,Y:CHARACTERISTIC:TOLERANCE[:DATUM...]
                         a frame on the nearest edge. For coaxiality give a point on a full
                         circular rim, zone diameter in mm and one datum on another coaxial
                         rim in the same view. Marks apply to a single sheet only.
  --datum VIEW:X,Y:LETTER a datum feature on the edge nearest a view's point
  --pitch MM             how far apart rays are on paper (0.12)
  --json                 answer with one JSON document on stdout
  -V, --version          print the version
  -h, --help             print this help

Every valued option also takes --flag=value. Exit codes: 0 drawn, 1 the model cannot be
drawn, 2 a usage or input error.
";

/// Why a run stopped: a usage or input error (exit 2) or a model that cannot be drawn (exit 1).
enum Fail {
    Usage(String),
    Draw(String),
    /// Thread designations that name no hole: an input error, answered hole by hole.
    Threads(UnmatchedThreads),
    /// A package written with sheets that failed, whose answer (`--json`) is already printed.
    Package(String),
}

impl From<DrawError> for Fail {
    fn from(e: DrawError) -> Fail {
        match e {
            DrawError::Model(e) => Fail::Draw(e),
            DrawError::Input(e) => Fail::Usage(e),
            DrawError::Threads(u) => Fail::Threads(u),
        }
    }
}

impl From<String> for Fail {
    fn from(e: String) -> Fail {
        Fail::Usage(e)
    }
}

impl From<&str> for Fail {
    fn from(e: &str) -> Fail {
        Fail::Usage(e.into())
    }
}

/// The options that take a value; any other `--flag=value` is refused.
const VALUED: [&str; 30] = [
    "--note",
    "--fit",
    "--tolerance",
    "--profile-z",
    "--die-opening",
    "--brake-profile",
    "--target",
    "--param",
    "--out",
    "--package",
    "--svg",
    "--dxf",
    "--png",
    "--dpi",
    "--projection",
    "--sheet",
    "--scale",
    "--section",
    "--title",
    "--date",
    "--revision",
    "--drawn-by",
    "--owner",
    "--approved-by",
    "--number",
    "--decimal",
    "--thread",
    "--gdt",
    "--datum",
    "--pitch",
];

/// The model's axes by name.
const AXES: [&str; 3] = ["x", "y", "z"];

fn numbers(s: &str, n: usize, what: &str) -> Result<Vec<f64>, String> {
    let v: Vec<f64> = s.split(',').map(|x| x.trim().parse::<f64>().map_err(|_| format!("{what}: '{x}' is not a number"))).collect::<Result<_, _>>()?;
    if !v.iter().all(|x| x.is_finite()) {
        return Err(format!("{what}: coordinates must be finite, got '{s}'"));
    }
    if v.len() == n { Ok(v) } else { Err(format!("{what}: {n} numbers, comma-separated, not '{s}'")) }
}

/// Whether two paths name one file, there or yet to be written: by another way to it, a symlink or a hard link.
fn same_file(a: &Path, b: &Path) -> bool {
    let place = |p: &Path| {
        let p = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
        let mut plain = PathBuf::new();
        for part in p.components() {
            match part {
                std::path::Component::ParentDir => {
                    plain.pop();
                }
                part => plain.push(part),
            }
        }
        let folder = p.parent().and_then(|d| d.canonicalize().ok()).or_else(|| plain.parent().and_then(|d| d.canonicalize().ok()));
        p.canonicalize().ok().or_else(|| Some(folder?.join(p.file_name()?))).unwrap_or(plain)
    };
    #[cfg(unix)]
    if let (Ok(a), Ok(b)) = (a.metadata(), b.metadata()) {
        use std::os::unix::fs::MetadataExt;
        return (a.dev(), a.ino()) == (b.dev(), b.ino());
    }
    place(a) == place(b)
}

/// A title block field: none where it is blank, and refused where it has a letter Ink cannot draw,
/// as a name is never lettered wrong.
fn stated(flag: &str, v: String) -> Result<Option<String>, String> {
    match crate::text::unlettered(&v) {
        Some(c) => Err(format!("{flag}: '{c}' has no letter on a sheet: Latin letters, accented or not, figures and ISO's symbols do")),
        None => Ok(Some(v.trim().to_uppercase()).filter(|v| !v.is_empty())),
    }
}

fn run(args: &[String], as_json: bool) -> Result<(), Fail> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        print!("{USAGE}");
        return Ok(());
    }
    if args.iter().any(|a| a == "-V" || a == "--version") {
        println!("ink-draw {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let (mut input, mut target, mut out, mut package_dir, mut svg, mut dxf): (Option<PathBuf>, Option<String>, Option<PathBuf>, Option<PathBuf>, Option<PathBuf>, Option<PathBuf>) =
        (None, None, None, None, None, None);
    let mut all_parts = false;
    let (mut png, mut dpi): (Option<PathBuf>, Option<f64>) = (None, None);
    let mut profile_z = None;
    let mut sheet_option = None;
    let mut opening = None;
    let mut profile = "auto".to_string();
    let mut opts = Options::default();
    let mut params: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        // `--flag=value` is `--flag value`: `ink mcp` passes every option so.
        let (arg, inline) = match args[i].split_once('=') {
            Some((flag, v)) if flag.starts_with("--") => (flag.to_string(), Some(v.to_string())),
            _ => (args[i].clone(), None),
        };
        if inline.is_some() && !VALUED.contains(&arg.as_str()) {
            return Err(format!("{arg} takes no value: '{}'", args[i]).into());
        }
        let mut value = |name: &str| -> Result<String, String> {
            if let Some(v) = inline.clone() {
                return Ok(v);
            }
            i += 1;
            args.get(i).cloned().ok_or_else(|| format!("{name} needs a value"))
        };
        if arg.starts_with("--") && !matches!(arg.as_str(), "--profile-z" | "--param" | "--target" | "--pitch" | "--out" | "--dxf" | "--json" | "--die-opening" | "--brake-profile")
        {
            sheet_option = Some(arg.clone());
        }
        match arg.as_str() {
            "--profile-z" => profile_z = Some(value("--profile-z")?.parse::<f64>().ok().filter(|z| z.is_finite()).ok_or("--profile-z needs a finite height in mm")?),
            "--die-opening" => opening = Some(value("--die-opening")?.parse().map_err(|_| "--die-opening expects mm")?),
            "--brake-profile" => profile = value("--brake-profile")?,
            "--target" => target = Some(value("--target")?),
            "--param" => params.push(value("--param")?),
            "--out" => out = Some(value("--out")?.into()),
            "--package" => package_dir = Some(value("--package")?.into()),
            "--all-parts" => all_parts = true,
            "--hole-table" => opts.hole_table = true,
            "--svg" => svg = Some(value("--svg")?.into()),
            "--dxf" => dxf = Some(value("--dxf")?.into()),
            "--png" => png = Some(value("--png")?.into()),
            "--dpi" => {
                let (v, range) = (value("--dpi")?, crate::png::DPI);
                let asked = v.parse::<f64>().ok().filter(|d| range.contains(d));
                dpi = Some(asked.ok_or_else(|| format!("--dpi: {} to {} dots per inch, not '{v}'", range.start(), range.end()))?);
            }
            "--projection" => {
                let v = value("--projection")?;
                opts.projection = [Projection::First, Projection::Third]
                    .into_iter()
                    .find(|p| p.name().eq_ignore_ascii_case(&v))
                    .ok_or_else(|| format!("--projection: first or third, not '{v}'"))?;
            }
            "--sheet" => {
                let v = value("--sheet")?;
                crate::sheet::Sheet::named(&v).ok_or_else(|| format!("--sheet: a4, a3, a2, a1, ansi-b, ansi-c or ansi-d, not '{v}'"))?;
                opts.sheet = Some(v);
            }
            "--scale" => {
                let v = value("--scale")?;
                let s = match v.split_once(':') {
                    Some((a, b)) => a.trim().parse::<f64>().ok().zip(b.trim().parse::<f64>().ok()).map(|(a, b)| a / b),
                    None => v.parse::<f64>().ok(),
                };
                opts.scale = Some(s.filter(|s| *s > 0.0 && s.is_finite()).ok_or_else(|| format!("--scale: '{v}' is not a scale (1:2, 2:1, 0.5)"))?);
            }
            "--section" => {
                let v = value("--section")?;
                let bad = || format!("--section: auto, none, x=NUMBER, y=NUMBER or z=NUMBER, not '{v}'");
                opts.section = match v.as_str() {
                    "auto" => Cut::Auto,
                    "none" => Cut::None,
                    _ => {
                        let (axis, at) = v.split_once('=').ok_or_else(bad)?;
                        let axis = AXES.iter().position(|a| a.eq_ignore_ascii_case(axis.trim())).ok_or_else(bad)?;
                        let at = at.trim().parse::<f64>().ok().filter(|a| a.is_finite()).ok_or_else(bad)?;
                        if axis == 0 { Cut::At(at) } else { Cut::plane(axis, at) }
                    }
                };
            }
            "--no-detail" => opts.detail = false,
            "--simplify-threads" => opts.simplify_threads = true,
            "--hidden" => opts.hidden = Some(true),
            "--no-hidden" => opts.hidden = Some(false),
            "--title" => opts.title = stated("--title", value("--title")?)?,
            "--note" => opts.notes.push(crate::text::capitals(&value("--note")?)),
            "--fit" => opts.fits.push(value("--fit")?.parse().map_err(|e| format!("--fit: {e}"))?),
            "--tolerance" => opts.tolerance = Some(crate::text::capitals(&value("--tolerance")?)),
            "--date" => opts.date = stated("--date", value("--date")?)?,
            "--revision" => {
                let text = value("--revision")?;
                let mut words = text.split_whitespace();
                opts.revisions.push(crate::Revision {
                    id: words.next().unwrap_or_default().to_uppercase(),
                    date: words.next().unwrap_or_default().to_uppercase(),
                    change: crate::text::capitals(&words.collect::<Vec<_>>().join(" ")),
                });
            }
            "--drawn-by" => opts.drawn_by = stated("--drawn-by", value("--drawn-by")?)?,
            "--owner" => opts.owner = stated("--owner", value("--owner")?)?,
            "--approved-by" => opts.approved_by = stated("--approved-by", value("--approved-by")?)?,
            "--number" => opts.number = stated("--number", value("--number")?)?,
            "--decimal" => {
                opts.decimal_comma = match value("--decimal")?.as_str() {
                    "comma" => true,
                    "point" => false,
                    v => return Err(format!("--decimal: comma or point, not '{v}'").into()),
                }
            }
            "--thread" => {
                let v = value("--thread")?;
                let (at, spec) = v.split_once('=').ok_or("--thread X,Y,Z=SPEC or FRAMES=SPEC")?;
                // A point of the hole's bore, or the frames at the holes' mouths: a frame's name
                // is no number, and a point's three are.
                if at.contains(',') || at.trim().parse::<f64>().is_ok() {
                    if spec.trim().is_empty() {
                        return Err("--thread needs a nonempty thread specification after =".into());
                    }
                    let p = numbers(at, 3, "--thread")?;
                    opts.threads.push(([p[0], p[1], p[2]], spec.replace('x', "\u{d7}")));
                } else {
                    opts.frame_threads.push(crate::model::frames_thread(&v).map_err(|e| format!("--thread: {e}"))?);
                }
            }
            "--gdt" => {
                let v = value("--gdt")?;
                let parts: Vec<&str> = v.split(':').map(str::trim).collect();
                if parts.len() < 4 || parts.iter().any(|p| p.is_empty()) {
                    return Err("--gdt VIEW:X,Y:CHARACTERISTIC:TOLERANCE[:DATUM...]".into());
                }
                let p = numbers(parts[1], 2, "--gdt")?;
                opts.gdt.push(Gdt {
                    view: parts[0].into(),
                    at: [p[0], p[1]],
                    characteristic: parts[2].into(),
                    tolerance: parts[3].into(),
                    datums: parts[4..].iter().map(|d| d.to_string()).collect(),
                });
            }
            "--datum" => {
                let v = value("--datum")?;
                let parts: Vec<&str> = v.split(':').map(str::trim).collect();
                if parts.len() != 3 || parts[2].is_empty() {
                    return Err("--datum VIEW:X,Y:LETTER".into());
                }
                let p = numbers(parts[1], 2, "--datum")?;
                opts.datums.push(Datum { view: parts[0].into(), at: [p[0], p[1]], letter: parts[2].into() });
            }
            "--pitch" => {
                let v = value("--pitch")?;
                opts.pitch = v.parse::<f64>().ok().filter(|p| *p >= 0.02 && *p <= 1.0).ok_or_else(|| format!("--pitch: between 0.02 and 1 mm, not '{v}'"))?;
            }
            "--json" => {}
            a if a.starts_with('-') => return Err(format!("unknown option '{a}'\n{USAGE}").into()),
            a if input.is_none() => input = Some(a.into()),
            a => return Err(format!("one model at a time: '{a}' after '{}'", input.unwrap().display()).into()),
        }
        i += 1;
    }
    let input = input.ok_or("no model: ink-draw MODEL.ink")?;
    let params = ink_lang::command::one_value_params("drawing", params).map_err(|e| e.message)?;
    let stem = default_output_stem(&input, target.as_deref());
    let has_explicit_files = svg.is_some() || dxf.is_some() || png.is_some();
    // `--out x.pdf` (or `x.svg`, `x.dxf`, `x.png`) names the sheet's files, not a directory.
    let is_file = |p: &&PathBuf| p.extension().is_some_and(|e| OUT_FILE_EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)));
    let out_file = out.as_ref().filter(is_file);
    if let Some(file) = out_file.or(package_dir.as_ref().filter(is_file)).filter(|_| package_dir.is_some() || all_parts) {
        return Err(format!("--package / --all-parts writes numbered files into a directory: give it a directory, not {}", file.display()).into());
    }
    let dir = out.clone().unwrap_or_else(|| PathBuf::from("."));
    let named = |ext: &str| out_file.map_or_else(|| dir.join(format!("{stem}.{ext}")), |f| f.with_extension(ext));
    let svg = svg.unwrap_or_else(|| named("svg"));
    let dxf = dxf.unwrap_or_else(|| named("dxf"));
    // Beside an SVG named by itself.
    let pdf = if out.is_none() && has_explicit_files { svg.with_extension("pdf") } else { named("pdf") };

    // Drawn only where asked: by its name, by its resolution, or by `--out NAME.png`.
    let wants_png = png.is_some() || dpi.is_some() || out_file.is_some_and(|f| f.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")));
    let png = wants_png.then(|| (png.unwrap_or_else(|| pdf.with_extension("png")), dpi.unwrap_or(crate::png::DEFAULT_DPI)));

    // Two outputs in one file would leave the last alone, and the others answered for.
    let mut files = vec![&svg, &dxf, &pdf];
    files.extend(png.as_ref().map(|(p, _)| p));
    if let Some(twice) = files.iter().enumerate().find_map(|(i, f)| files[..i].iter().any(|o| same_file(o, f)).then_some(f)) {
        return Err(format!("two outputs are named {}: give each its own file", twice.display()).into());
    }
    opts.check()?;

    let started = Instant::now();
    // A catalog family's member (`parts/gear-metric/SS1-20.ink`) is no file of its own: its
    // folder's `families.json` makes it, and the catalog's registry loads it.
    if !input.is_file() && !input.parent().is_some_and(|d| d.join("families.json").is_file()) {
        return Err(format!("no model at {}", input.display()).into());
    }
    if package_dir.is_some() || all_parts {
        if profile_z.is_some() {
            return Err("--package / --all-parts cannot be combined with --profile-z".into());
        }
        if !opts.fits.is_empty() {
            return Err("--fit is lettered on one part's sheet: draw it alone, with --target NAME".into());
        }
        if has_explicit_files {
            return Err("--package / --all-parts writes numbered files into its directory and cannot be combined with --svg, --dxf or --png".into());
        }
        let pkg_dir = package_dir.or(out).unwrap_or_else(|| PathBuf::from(format!("{stem}-package")));
        let rules = ink_lang::brake::Rules::named(&profile, opening)?;
        let manifest = crate::package::generate_package(&input, target.as_deref(), &params, rules, &opts, dpi, &pkg_dir).map_err(Fail::Draw)?;
        let failures = manifest.failures();
        if as_json {
            let mut body = manifest.to_json();
            if let Some(obj) = body.as_object_mut() {
                obj.insert("command".into(), json!("drawing"));
                obj.insert("passed".into(), json!(failures.is_empty() && manifest.sheets.iter().all(|s| s.uncalled_holes == 0 && s.undimensioned == 0)));
                if !failures.is_empty() {
                    obj.insert("error".into(), json!(failures.join("; ")));
                    obj.insert("exit_code".into(), json!(1));
                }
                obj.insert("mode".into(), json!("package"));
                obj.insert("package_dir".into(), json!(pkg_dir.display().to_string()));
                obj.insert("manifest".into(), json!(pkg_dir.join("manifest.json").display().to_string()));
                obj.insert("elapsed_ms".into(), json!(started.elapsed().as_secs_f64() * 1e3));
            }
            println!("{body}");
        } else {
            println!(
                "{}: {} sheet{} and {} 1:1 cut-profile DXF{} in {} ({:.2?})",
                manifest.model,
                manifest.sheet_count,
                if manifest.sheet_count == 1 { "" } else { "s" },
                manifest.cut_profiles.len(),
                if manifest.cut_profiles.len() == 1 { "" } else { "s" },
                pkg_dir.display(),
                started.elapsed()
            );
            for s in &manifest.sheets {
                let extra = match (&s.cut_profile_dxf, &s.cut_profile_error) {
                    (Some(d), _) => format!(" + {d} (1:1)"),
                    (None, Some(_)) => " + NO 1:1 CUT PROFILE (refused)".to_string(),
                    _ => String::new(),
                };
                println!("  sheet {:2}/{:2} [{}] {:8} {} {} ({}, {}){}", s.sheet_number, s.total_sheets, s.kind, s.sheet_size, s.scale, s.svg, s.title, s.dxf, extra);
            }
            println!("  manifest: {}", pkg_dir.join("manifest.json").display());
        }
        if !failures.is_empty() {
            return Err(Fail::Package(failures.join("\n")));
        }
        return Ok(());
    }
    let model = Model::load_for_drawing(&input, target.as_deref(), &params, ink_lang::brake::Rules::named(&profile, opening)?, opts.simplify_threads).map_err(Fail::Draw)?;
    let loaded = started.elapsed();
    if std::env::var_os("INK_DRAW_TIMING").is_some() {
        eprintln!("model {}: {} parts read and measured in {loaded:.2?}", model.name, model.parts.len());
    }
    let file = input.file_name().and_then(|f| f.to_str()).unwrap_or("model.ink").to_uppercase();
    let write = |path: &Path, text: String| {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
    };
    if let Some(z) = profile_z {
        if let Some(flag) = sheet_option {
            return Err(format!("{flag} applies to a drawing sheet and cannot be used with --profile-z").into());
        }
        let ((sheet, count, tolerance), pitch) = crate::package::cut_profile_refined(&model, z, opts.pitch).map_err(Fail::Usage)?;
        write(&dxf, sheet.dxf_from(1.0, [model.lo[0], model.lo[1]]).map_err(Fail::Draw)?)?;
        if as_json {
            println!(
                "{}",
                json!({
                    "command": "drawing", "passed": true, "target": model.parts[0].label, "files": {"dxf": dxf}, "units": "mm",
                    "scale": 1, "z": z, "pitch": pitch, "fit_tolerance": tolerance, "loops": count, "check": "sampled at section and both faces; smaller features may be missed", "entities": sheet.items.len()
                })
            );
        } else {
            println!("{count} closed contours at z={z} mm, 1:1 in {}. Sampled at section and both faces. Features below pitch can be missed.", dxf.display());
        }
        return Ok(());
    }
    let drawing = Drawing::new(&model, &opts, &file)?;
    write(&svg, drawing.to_svg())?;
    write(&dxf, drawing.to_dxf().map_err(Fail::Draw)?)?;
    std::fs::write(&pdf, crate::pdf::pdf(&drawing.title, &[&drawing.sheet])).map_err(|e| Fail::Usage(format!("{}: {e}", pdf.display())))?;
    let png = match png {
        Some((path, dpi)) => {
            crate::png::write(&drawing.sheet, dpi, &path).map_err(Fail::Usage)?;
            Some((path, dpi, crate::png::pixels(&drawing.sheet, dpi)))
        }
        None => None,
    };
    // A hole left off is never passed over in silence: on the sheet's notes, in the answer, and here.
    let framed: Vec<&str> = drawing.uncalled.iter().filter_map(|u| u.frame.as_deref()).collect();
    if let Some(first) = framed.first() {
        let n = framed.len();
        eprintln!(
            "ink-draw: {n} hole{} at frame{} {} {} not called out: no circle was traced round {} (a thread modelled as a helix is none) and no thread is named. Name each one's thread: --thread={first}=SPEC (FRAMES=SPEC, * any run of a name), or (attr threads \"FRAMES=SPEC\") on the body",
            if n == 1 { "" } else { "s" },
            if n == 1 { "" } else { "s" },
            framed.join(", "),
            if n == 1 { "is" } else { "are" },
            if n == 1 { "it" } else { "them" },
        );
    }
    let point = |u: &crate::drawing::Uncalled| u.at.map(|v| mm(v).to_string()).join(",");
    let helices: Vec<String> = drawing.uncalled.iter().filter(|u| u.frame.is_none() && !u.broken).map(point).collect();
    if let Some(first) = helices.first() {
        let n = helices.len();
        eprintln!(
            "ink-draw: {n} tapped hole{} at {} {} not called out: {} a thread modelled as a helix, which no frame marks and no thread is named for. Name each one's thread at its mouth: --thread={first}=SPEC",
            if n == 1 { "" } else { "s" },
            helices.join(" and "),
            if n == 1 { "is" } else { "are" },
            if n == 1 { "it is" } else { "they are" },
        );
    }
    let interrupted = || drawing.views[..3].iter().flat_map(|v| v.view.interrupted.iter().map(move |b| (&v.name, b)));
    for (view, bore) in interrupted() {
        eprintln!(
            "ink-draw: {view} Ø{} bore at {} has an interrupted wall below the rim, open at {}",
            mm(bore.dia),
            bore.mouth.map(|v| mm(v).to_string()).join(","),
            bore.opening.map(|v| mm(v).to_string()).join(","),
        );
    }
    let broken: Vec<String> = drawing.uncalled.iter().filter(|u| u.broken).map(|u| format!("Ø{} at {}", mm(u.width), point(u))).collect();
    if !broken.is_empty() {
        let n = broken.len();
        eprintln!(
            "ink-draw: {n} hole{} {} {} not called out: {} into another hole, so no one circle bounds {}. Move the holes apart, or make the opening one slot or pocket",
            if n == 1 { "" } else { "s" },
            broken.join(" and "),
            if n == 1 { "is" } else { "are" },
            if n == 1 { "it breaks" } else { "they break" },
            if n == 1 { "it" } else { "them" },
        );
    }
    if let [first, ..] = drawing.nominal_threads.as_slice() {
        let n = drawing.nominal_threads.len();
        eprintln!(
            "ink-draw: {n} thread{} {} lettered on a bore modelled at {} nominal diameter, which stands for its thread: {first}{}. No tap drill is modelled, so nothing here shows the thread can be cut in the bore as modelled (cut to that size it holds none). Model the tap drill or the thread itself to have it held to its bore",
            if n == 1 { "" } else { "s" },
            if n == 1 { "is" } else { "are" },
            if n == 1 { "its" } else { "their" },
            if n == 1 { String::new() } else { format!(" and {} more", n - 1) },
        );
    }
    for c in drawing.cutouts.iter().filter(|c| c.step) {
        eprintln!("ink-draw: {} Ø{} bore step at {} is broken by an edge or slot and is not in its hole's callout", c.view, mm(c.width), c.at.map(|v| mm(v).to_string()).join(","));
    }
    let each: Vec<String> = drawing
        .cutouts
        .iter()
        .filter(|c| !c.step)
        .map(|c| format!("Ø{} at {}{}", mm(c.width), c.at.map(|v| mm(v).to_string()).join(","), if c.flats { " (flats)" } else { " (a notch)" }))
        .collect();
    let n = each.len();
    if n > 0 {
        eprintln!(
            "ink-draw: {n} bore{} {} {} not called out: a keyway, slot, edge or flat breaks {} rim, and neither {} size nor what breaks it is lettered. Dimension {} yourself",
            if n == 1 { "" } else { "s" },
            each.join(" and "),
            if n == 1 { "is" } else { "are" },
            if n == 1 { "its" } else { "their" },
            if n == 1 { "its" } else { "their" },
            if n == 1 { "it" } else { "them" },
        );
    }
    for u in &drawing.undimensioned {
        eprintln!(
            "ink-draw: HOLD: {} {} {} mm across in {}, one at {}: no {}: {}. Try another sheet size, section or scale, or send the shop what is missing; a --note does not clear this",
            u.count,
            u.feature,
            mm(u.size),
            u.view,
            u.at.map(|v| mm(v).to_string()).join(","),
            u.missing.join(" or "),
            u.why,
        );
    }

    let count = |v: &crate::drawing::Placed, f: fn(&Prim) -> bool| v.view.curves.iter().filter(|c| f(&c.prim)).count();
    let fitted = |lines: Vec<String>| lines.iter().map(|l| crate::drawing::fitted(&opts.fits, l)).collect::<Vec<_>>().join(" / ");
    if as_json {
        let views: Vec<J> = drawing
            .views
            .iter()
            .map(|v| {
                json!({
                    "name": v.name,
                    "scale": scale_label(v.scale),
                    "lines": count(v, |p| matches!(p, Prim::Line { .. })),
                    "arcs": count(v, |p| matches!(p, Prim::Arc { .. })),
                    "circles": count(v, |p| matches!(p, Prim::Circle { .. })),
                    "free_curves": count(v, |p| matches!(p, Prim::Poly { .. })),
                    "hidden": v.view.curves.iter().filter(|c| !c.visible).count(),
                })
            })
            .collect();
        // What the title block has a place for and nobody has said (ISO 7200): none is guessed.
        let not_stated: Vec<&str> = [
            ("owner", opts.owner.as_deref()),
            ("approved-by", opts.approved_by.as_deref()),
            ("drawn-by", opts.drawn_by.as_deref()),
            ("date", opts.issue_date()),
            ("number", opts.number.as_deref()),
        ]
        .into_iter()
        .filter_map(|(field, said)| said.is_none().then_some(field))
        .collect();
        let mut answer = json!({
            "command": "drawing",
            // A sheet that leaves a feature off is drawn (exit 0) but is not one to make the part from.
            "passed": drawing.uncalled.is_empty() && drawing.undimensioned.is_empty(),
            "target": model.target,
            "sources": format!("{:032x}", model.sources.doc),
            "record_sources": model.sources.records,
            "files": {"pdf": pdf.display().to_string(), "svg": svg.display().to_string(), "dxf": dxf.display().to_string()},
            "title": drawing.title,
            "parts": model.parts.len(),
            "sheet": drawing.sheet.size,
            "projection": opts.projection.name(),
            "title_block_not_stated": not_stated,
            "scale": scale_label(drawing.scale),
            "size_mm": drawing.size,
            "size_slack_mm": drawing.size_loose,
            "volume_mm3": model.volume(),
            "volume_bounds_mm3": model.volume_bounds(),
            "mass_bounds_g": model.mass_bounds(),
            "mass_g": model.mass(),
            "views": views,
            "bends": drawing.bends.iter().map(|b| json!({
                "start_mm": b.start.map(mm), "end_mm": b.end.map(mm), "angle_deg": b.angle, "inside_radius_mm": b.radius,
                "step": b.step, "tool": b.tool
            })).collect::<Vec<_>>(),
            "brake": drawing.brake.as_ref().map(|p| json!({
                "profile":profile,"rules":p.rules,"tooling":ink_lang::brake::TOOLING,"clear": p.clear(), "opening_mm": mm(p.opening_mm), "order": p.steps.iter().map(|s| s.bend).collect::<Vec<_>>(), "issues": p.issues
            })),
            "holes": drawing.holes.iter().map(|(view, h)| {
                let mut j = json!({"view": view, "callout": fitted(h.callout())});
                let shop = fitted(h.shop_lines(h.callout()));
                if j["callout"] != shop {
                    j["shop_callout"] = json!(shop);
                }
                if let Some(note) = h.thread_note() {
                    j["thread_note"] = json!(note);
                }
                if let Some(span) = &h.wall {
                    j["cut_from_view_mm"] = json!(span);
                    if h.axis.is_some() {
                        j["cut_datum"] = json!("along bore from first face at rim on named side");
                    }
                }
                if let Some(bore) = h.thread_bore {
                    j["thread_bore"] = json!(bore.word());
                }
                if let Some(ax) = h.axis {
                    j["axis"] = json!(ax);
                }
                if let Some(bc) = h.bolt_circle {
                    j["bolt_circle"] = json!({"centre": bc.centre, "pcd": bc.pcd, "clock_deg": bc.clock_deg});
                }
                if let Some(grid) = h.grid {
                    let kind = match grid.kind {
                        crate::features::GridKind::Rect => "rect",
                        crate::features::GridKind::Hex => "hex",
                    };
                    j["grid"] = json!({
                        "kind": kind,
                        "count": h.at.len(),
                        "centre": grid.centre.map(mm),
                        "pitch_x_mm": mm(grid.pitch_x),
                        "pitch_y_mm": mm(grid.pitch_y),
                        "dims": grid.dims,
                        "omitted": grid.omitted,
                        "even_offset_mm": grid.stagger,
                    });
                }
                j
            }).collect::<Vec<_>>(),
            "hole_table": drawing.hole_table.iter().map(|e| json!({
                "tag": e.tag,
                "view": e.view,
                "x_mm": mm(e.x),
                "y_mm": mm(e.y),
                "size": e.size,
                "cut_from_view_mm": e.wall,
            })).collect::<Vec<_>>(),
            "slots": drawing.slots.iter().map(|(view, sl)| json!({"view": view, "callout": fitted(sl.callout())})).collect::<Vec<_>>(),
            "pockets": drawing.pockets.iter().filter(|(_, pk)| !pk.is_groove()).map(|(view, pk)| json!({"view": view, "callout": fitted(pk.callout())})).collect::<Vec<_>>(),
            "grooves": drawing.pockets.iter().filter(|(_, pk)| pk.is_groove()).map(|(view, pk)| json!({"view": view, "callout": fitted(pk.callout())})).collect::<Vec<_>>(),
            "half_bores": drawing.half_bores.iter().map(|(view, h)| json!({
                "view": view, "centre": h.c.map(mm), "radius_mm": mm(h.r), "length_mm": mm(h.span.1 - h.span.0), "seat": !h.near && !h.far
            })).collect::<Vec<_>>(),
            "uncalled_holes": drawing.uncalled.iter().map(|u| {
                let mut j = json!({"frame": u.frame, "view": u.view, "at": u.at.map(mm), "width_mm": mm(u.width), "through": u.through});
                if u.broken {
                    j["broken"] = json!(true);
                }
                j
            }).collect::<Vec<_>>(),
            "interrupted_bores": interrupted().map(|(view, b)| json!({
                "view": view, "at": b.mouth.map(mm), "dia": mm(b.dia), "opening": b.opening,
            })).collect::<Vec<_>>(),
            "uncalled_cutouts": drawing.cutouts.iter().map(|c| {
                let mut j = json!({"view": c.view, "at": c.at.map(mm), "width_mm": mm(c.width), "through": c.through, "broken_by": if c.flats { "flats" } else { "notch" }});
                if c.step {
                    j["step"] = json!(true);
                }
                j
            }).collect::<Vec<_>>(),
            "section": drawing.section.as_ref().map(|s| {
                let mut j = json!({"axis": AXES[s.axis], "at": s.at, "cut_area_mm2": s.area.iter().sum::<f64>()});
                if s.axis == 0 {
                    j["at_x"] = json!(s.at);
                }
                j
            }),
            "detail": drawing.detail.as_ref().map(|d| json!({"of": d.of, "centre": d.centre, "radius": d.radius, "scale": scale_label(d.scale), "reference": d.reference, "shop_reference": d.shop_reference})),
            "references": drawing.bom.iter().filter(|r| r.is_reference()).map(|r| json!({"item": r.item, "name": r.name, "instances": r.parts.len()})).collect::<Vec<_>>(),
            "bom": drawing.bom.iter().filter(|r| !r.is_reference()).map(|r| json!({"item": r.item, "name": r.name, "qty": r.qty, "material": r.material, "unit_mass_g": r.unit_mass, "unit_mass_bounds_g": r.unit_mass_bounds})).collect::<Vec<_>>(),
            "elapsed_ms": started.elapsed().as_secs_f64() * 1e3,
        });
        if opts.simplify_threads {
            answer["simplified_threads"] = model
                .parts
                .iter()
                .filter_map(|part| {
                    let display = part.thread_display.as_ref()?;
                    Some(json!({"path":part.label, "count":display.threads.len()}))
                })
                .collect();
        }
        answer["date_of_issue"] = json!(opts.issue_date());
        answer["revisions"] = opts.revisions.iter().map(|r| json!({"id":r.id,"date":r.date,"change":r.change})).collect();
        answer["undimensioned"] = drawing
            .undimensioned
            .iter()
            .map(|u| json!({"feature": u.feature, "view": u.view, "at": u.at.map(mm), "size_mm": mm(u.size), "count": u.count, "missing": u.missing, "why": u.why}))
            .collect();
        if let Some((path, dpi, pixels)) = &png {
            answer["files"]["png"] = json!(path.display().to_string());
            answer["png"] = json!({"dpi": dpi, "pixels": pixels});
        }
        println!("{answer}");
        return Ok(());
    }

    // What was drawn, for whoever reads the run.
    println!("{}: {} part{} on {} at {}", drawing.title, model.parts.len(), if model.parts.len() == 1 { "" } else { "s" }, drawing.sheet.size, scale_label(drawing.scale));
    println!(
        "  size {} mm, volume {} mm^3{}",
        size_summary(drawing.size, drawing.size_loose),
        crate::drawing::bounded(model.volume(), model.volume_bounds()),
        model.mass().zip(model.mass_bounds()).map_or(String::new(), |(m, b)| format!(", mass {} g", crate::drawing::bounded(m, b)))
    );
    for v in &drawing.views {
        println!(
            "  {:8} {:6} {:4} lines {:4} arcs {:4} circles {:4} free curves ({} hidden)",
            v.name,
            scale_label(v.scale),
            count(v, |p| matches!(p, Prim::Line { .. })),
            count(v, |p| matches!(p, Prim::Arc { .. })),
            count(v, |p| matches!(p, Prim::Circle { .. })),
            count(v, |p| matches!(p, Prim::Poly { .. })),
            v.view.curves.iter().filter(|c| !c.visible).count()
        );
    }
    for (view, hole) in &drawing.holes {
        let wall = match hole.wall.as_deref() {
            None => String::new(),
            Some("HOLD") => " / HOLD - VERIFY WALL".into(),
            Some(w) if hole.axis.is_some() => format!(" / {w} ALONG AXIS FROM {} SIDE", view.to_uppercase()),
            Some(w) => format!(" / {w} FROM {}", view.to_uppercase()),
        };
        println!("  hole ({view}): {}{wall}", fitted(hole.shop_lines(hole.callout())));
    }
    if let Some(first) = drawing.hole_table.first() {
        println!("  hole table ({}): {} tagged holes from lower-left datum (0, 0)", first.view, drawing.hole_table.len());
    }
    for (view, slot) in &drawing.slots {
        println!("  slot ({view}): {}", fitted(slot.callout()));
    }
    for (view, pocket) in &drawing.pockets {
        println!("  {} ({view}): {}", if pocket.is_groove() { "groove" } else { "pocket" }, fitted(pocket.callout()));
    }
    for u in &drawing.uncalled {
        let at = u.frame.as_ref().map_or_else(|| point(u), |frame| format!("frame {frame}"));
        let why = if u.broken { "it breaks into another hole" } else { "no thread named" };
        println!("  hole ({}) at {at}: NOT CALLED OUT, about {:.2} mm across, {why}", u.view, u.width);
    }
    for c in &drawing.cutouts {
        println!(
            "  bore{} ({}) at {}: NOT CALLED OUT, {:.2} mm across, {} breaks its rim",
            if c.step { " step" } else { "" },
            c.view,
            c.at.map(|v| mm(v).to_string()).join(","),
            c.width,
            if c.flats { "a flat" } else { "a keyway, slot or edge" }
        );
    }
    if let Some(s) = &drawing.section {
        println!("  section A-A at {} = {:.3}: cut area {:.3} mm^2", AXES[s.axis], s.at, s.area.iter().sum::<f64>());
    }
    if let Some(d) = &drawing.detail {
        println!("  detail B of {} at ({:.3}, {:.3}), {}", d.of, d.centre[0], d.centre[1], scale_label(d.scale));
    }
    for r in &drawing.bom {
        let qty = if r.is_reference() { "REF".into() } else { format!("x{}", r.qty) };
        println!("  item {:2}: {} {} {}", r.item, r.name, qty, r.material.as_deref().unwrap_or("-"));
    }
    if let Some((path, dpi, [w, h])) = &png {
        println!("  {} at {dpi} dpi, {w} x {h} pixels", path.display());
    }
    println!("  {}, {} and {} in {:.2?} (model read in {:.2?})", pdf.display(), svg.display(), dxf.display(), started.elapsed(), loaded);
    Ok(())
}

/// Runs `ink-draw ARGS...` (the arguments after the program name) and returns its exit code.
pub fn run_cli(args: &[String]) -> i32 {
    let as_json = args.iter().any(|a| a == "--json");
    let (code, error, threads) = match run(args, as_json) {
        Ok(()) => return 0,
        Err(Fail::Usage(e)) => (2, e, None),
        Err(Fail::Draw(e)) => (1, e, None),
        Err(Fail::Threads(u)) => (2, u.to_string(), Some(u)),
        Err(Fail::Package(e)) => {
            eprintln!("ink-draw: the package is written, but not whole:\n{e}");
            return 1;
        }
    };
    if as_json {
        let mut answer = json!({"command": "drawing", "passed": false, "error": error, "exit_code": code});
        if let Some(u) = threads {
            answer["threads"] = json!({"requested": u.requested, "matched": u.requested - u.unmatched.len()});
            answer["unmatched_threads"] = unmatched_threads(&u);
        }
        println!("{answer}");
    }
    eprintln!("ink-draw: {error}");
    code
}

/// A length to the thousandth of a millimetre, as an answer gives one.
fn mm(v: f64) -> f64 {
    (v * 1e3).round() / 1e3 + 0.0
}

/// Each thread designation that named no hole: where and what was asked, and the hole nearest it
/// with a point (to the thousandth) that names it.
fn unmatched_threads(u: &UnmatchedThreads) -> J {
    u.unmatched
        .iter()
        .map(|t| {
            json!({
                "at": t.at,
                "thread": t.thread,
                "nearest_hole": t.nearest.as_ref().map(|h| json!({"view": h.view, "dia": mm(h.dia), "off_mm": mm(h.off), "at": h.at.map(mm)})),
                "nearest_frame": t.frame.as_ref().map(|(frame, off)| json!({"frame": frame, "off_mm": mm(*off)})),
            })
        })
        .collect()
}

/// Sanitize a `--target` body/assembly name into a safe filename suffix (preventing path separators
/// or punctuation from escaping `--out`).
fn sanitize_target_suffix(raw: &str) -> String {
    crate::package::sanitize_slug(raw)
}

/// Default output filename stem (`MODEL` when untargeted, `MODEL-TARGET` when `--target` is passed).
fn default_output_stem(input: &Path, target: Option<&str>) -> String {
    let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("drawing");
    match target.map(sanitize_target_suffix).filter(|s| !s.is_empty()) {
        Some(suffix) => format!("{stem}-{suffix}"),
        None => stem.to_owned(),
    }
}

fn size_summary(size: [f64; 3], loose: [f64; 3]) -> String {
    [0, 1, 2]
        .map(|k| {
            if loose[k] > 0.0005 {
                let (upper, slack) = ink_kernel::query::round_bound(size[k], loose[k], 3);
                format!("at most {upper:.3} (within {slack:.3} mm)")
            } else {
                format!("{:.3}", size[k])
            }
        })
        .join(" x ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_bounds_include_rounding_in_the_slack() {
        assert_eq!(size_summary([120.0042, 60.0, 30.0], [0.4003, 0.0, 0.0]), "at most 120.005 (within 0.402 mm) x 60.000 x 30.000");
    }

    #[test]
    fn target_suffix_prevents_filename_collisions_and_sanitizes_paths() {
        let model = Path::new("build_a_frc_drive.ink");
        assert_eq!(default_output_stem(model, None), "build_a_frc_drive");
        assert_eq!(default_output_stem(model, Some("drive-plate")), "build_a_frc_drive-drive-plate");
        assert_eq!(default_output_stem(model, Some("root/plate-drive")), "build_a_frc_drive-root-plate-drive");
        assert_eq!(default_output_stem(model, Some("../sub.body::1")), "build_a_frc_drive-sub-body-1");
        assert_eq!(default_output_stem(model, Some("///")), "build_a_frc_drive");
    }
}
