//! `ink-bom`: a buyable bill of materials for an .ink assembly.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Map, Value};

use ink_bom::{
    BomOptions, BomReport, BuildReportFormat, check_previous_carts, extract::extract_bom_in, render_bom_build_packet_html, render_bom_build_packet_md, render_csv, render_html,
    render_json, render_markdown, render_vendor_carts,
};

const USAGE: &str = "\
Usage: ink-bom [inspect | export | help] <file.ink> [OPTIONS]

Actions (optional; bare `ink-bom <file.ink> [OPTIONS]` works as before):
  inspect                Read only: print the BOM, refuse --out and --vendor-csv
  export                 Write the BOM (--out) and/or vendor carts (--vendor-csv)
  help                   Show usage

Options (each valued option also takes --flag=value):
  --target <NAME>        Assembly or body target (default: root)
  --units <N>            Scale BOM for N complete assembly builds (default: 1; shares packs, MOQs & bar stock)
  --param <NAME=VALUE>   A model param's value in place of its file's default; repeatable,
                         or several at once: --param th=2,r=3 (ranges are for require)
  --at-time <S>          Evaluation time in seconds
  --pcb <FILE>           Additional PCB source (.circuit.json, -bom.csv, .tsx); repeatable
  --auto-pcb             Auto-discover sibling PCB files (e.g. ../pcb/)
  --format <FMT>         json | csv | md | html | all (default: md; all requires --out)
  --report <FMT>         md | html — emit a complete self-contained Build Procurement Packet
                         (executive summary, vendor breakdown, harness cut-list, custom-fab schedule)
  --json                 Answer with one JSON document on stdout (also silences stderr timing;
                         --format json unless --format names the --out files' format)
  --out <DIR_OR_FILE>    File or directory (end a new directory with /); all requires a directory
  --vendor-csv <DIR>     Write vendor-ready cart CSVs into DIR
  --skip-volume          Skip SDF volume integration
  --accuracy <F>         Relative volume accuracy target (default: 0.05)
  --bench <PROFILE>      Shop Profile (.md path or id) to cross-check (default: the active ~/.ink/profiles one)
  --no-bench             Do not cross-check against the user's Shop Profile
  -q, --quiet            Suppress stderr timing summary
  -V, --version          Show version
  -h, --help             Show usage

Exit codes: 0 BOM extracted, 1 the model could not be read into a BOM or a file could not be
written, 2 usage or input error.
";

#[derive(Clone, Copy, Default, PartialEq)]
enum Format {
    Json,
    Csv,
    #[default]
    Markdown,
    Html,
    All,
}

impl Format {
    fn parse(value: &str) -> Result<Self, String> {
        match value {
            "json" => Ok(Self::Json),
            "csv" => Ok(Self::Csv),
            "md" => Ok(Self::Markdown),
            "html" => Ok(Self::Html),
            "all" => Ok(Self::All),
            _ => Err(format!("invalid --format {value:?}, expected json, csv, md, html, or all")),
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Csv => "csv",
            Self::Markdown => "md",
            Self::Html => "html",
            Self::All => "all",
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Action {
    /// No action word: `ink-bom <file.ink> [OPTIONS]`, writing what `--out` / `--vendor-csv` name.
    Bare,
    Inspect,
    Export,
}

enum Parsed {
    Help,
    Version,
    Run(Cli),
}

struct Cli {
    action: Action,
    input: PathBuf,
    options: BomOptions,
    format: Format,
    /// Optional complete Build Procurement Packet format (`--report md|html`).
    report: Option<BuildReportFormat>,
    /// The answer on stdout is one JSON document.
    json: bool,
    output: Option<PathBuf>,
    vendor_dir: Option<PathBuf>,
    quiet: bool,
}

/// The `--json` answer: the report's own keys, with whether it passed and the files written.
#[derive(Serialize)]
struct Answer<'a> {
    command: &'static str,
    passed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    action: Option<&'static str>,
    #[serde(flatten)]
    report: &'a BomReport,
    #[serde(skip_serializing_if = "Option::is_none")]
    files: Option<Map<String, Value>>,
}

/// Why a run stopped: a usage or input error (exit 2), or a BOM that could not be made or written (exit 1).
enum Fail {
    Usage(String),
    Run(String),
}

/// The options that take a value; any other `--flag=value` is refused.
const VALUED: [&str; 11] = ["--target", "--units", "--param", "--at-time", "--pcb", "--format", "--report", "--out", "--vendor-csv", "--accuracy", "--bench"];

impl Cli {
    fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Parsed, String> {
        let mut args = args.into_iter().peekable();
        let action = match args.peek().and_then(|a| a.to_str()) {
            Some("help") => return Ok(Parsed::Help),
            Some("inspect") => Some(Action::Inspect),
            Some("export") => Some(Action::Export),
            _ => None,
        };
        if action.is_some() {
            args.next();
        }
        let action = action.unwrap_or(Action::Bare);
        let mut input = None;
        let mut options = BomOptions::default();
        let mut format = None;
        let mut report = None;
        let mut json = false;
        let mut output = None;
        let mut vendor_dir = None;
        let mut quiet = false;
        let mut positional = false;
        let mut params = Vec::new();
        while let Some(arg) = args.next() {
            if positional {
                set_input(&mut input, arg)?;
                continue;
            }
            // `--flag=value` is `--flag value`: `ink mcp` passes every option so.
            let (flag, inline) = match arg.to_str().and_then(|a| a.strip_prefix("--").and(a.split_once('='))) {
                Some((flag, v)) => (flag.to_owned(), Some(OsString::from(v))),
                None => (arg.to_str().unwrap_or_default().to_owned(), None),
            };
            let flag = flag.as_str();
            if inline.is_some() && !VALUED.contains(&flag) {
                return Err(format!("{flag} takes no value, got {arg:?}"));
            }
            let mut next = |flag: &str| match inline.clone() {
                Some(v) if !v.is_empty() => Ok(v),
                Some(_) => Err(format!("{flag} requires a value")),
                None => value(&mut args, flag),
            };
            match flag {
                "-h" | "--help" => return Ok(Parsed::Help),
                "-V" | "--version" => return Ok(Parsed::Version),
                "--" => positional = true,
                "--target" => options.target = Some(text(next(flag)?, flag)?),
                "--units" => {
                    let raw = text(next(flag)?, flag)?;
                    let max = ink_bom::types::MAX_BATCH_UNITS;
                    let n = raw.parse::<usize>().ok().filter(|&n| (1..=max).contains(&n)).ok_or_else(|| format!("--units requires an integer from 1 to {max}, got {raw:?}"))?;
                    options.units = n;
                }
                "--param" => params.push(text(next(flag)?, flag)?),
                "--at-time" => options.at_time_s = Some(number(next(flag)?, flag)?),
                "--pcb" => options.pcb_files.push(PathBuf::from(next(flag)?)),
                "--auto-pcb" => options.auto_pcb = true,
                "--format" => format = Some(Format::parse(&text(next(flag)?, flag)?)?),
                "--report" => report = Some(BuildReportFormat::parse(&text(next(flag)?, flag)?)?),
                "--json" => json = true,
                "--out" => output = Some(PathBuf::from(next(flag)?)),
                "--vendor-csv" => vendor_dir = Some(PathBuf::from(next(flag)?)),
                "--skip-volume" => options.skip_volume = true,
                "--bench" => options.bench_path = Some(PathBuf::from(next(flag)?)),
                "--no-bench" => options.no_bench = true,
                "--accuracy" => {
                    let accuracy = number(next(flag)?, flag)?;
                    if accuracy <= 0.0 {
                        return Err("--accuracy requires a positive number".to_owned());
                    }
                    options.volume_accuracy = Some(accuracy);
                }
                "-q" | "--quiet" => quiet = true,
                _ if arg.to_string_lossy().starts_with('-') => return Err(format!("unexpected option {arg:?}")),
                _ => set_input(&mut input, arg)?,
            }
        }
        let input = input.ok_or("missing <file.ink>")?;
        options.params = ink::lang::command::one_value_params("bom", params).map_err(|e| e.message)?;
        let explicit_format = format;
        let format = match format {
            Some(Format::Json) | None if json => Format::Json,
            Some(f) if json && output.is_none() => return Err(format!("--json prints JSON; --format {} goes to a file, so it needs --out", f.key())),
            f => f.unwrap_or_default(),
        };
        if let Some(rf) = report
            && json
            && output.is_none()
        {
            return Err(format!("--json prints JSON; --report {} goes to a file, so it needs --out", rf.ext()));
        }
        if report.is_some() && explicit_format.is_some_and(|f| !matches!(f, Format::All | Format::Json)) && output.is_none() {
            return Err("cannot combine --report with --format when printing to stdout; pass --out or drop one flag".to_owned());
        }
        json |= format == Format::Json && output.is_none();
        if matches!(format, Format::All) && output.is_none() {
            return Err("--format all requires --out <DIR>".to_owned());
        }
        match action {
            Action::Inspect if output.is_some() || vendor_dir.is_some() => return Err("inspect writes no files: drop --out and --vendor-csv, or use export".to_owned()),
            Action::Export if output.is_none() && vendor_dir.is_none() => return Err("export writes files: give --out <DIR_OR_FILE> and/or --vendor-csv <DIR>".to_owned()),
            _ => {}
        }
        Ok(Parsed::Run(Self { action, input, options, format, report, json, output, vendor_dir, quiet }))
    }

    fn run(self, host: Option<&'static ink::lang::Registry>) -> Result<(), Fail> {
        if !self.input.is_file() {
            return Err(Fail::Usage(format!("no file at {}", self.input.display())));
        }
        let report = extract_bom_in(host, &self.input, &self.options).map_err(Fail::Run)?;
        // Before anything is written: an order is not left half made.
        let carts = self.vendor_dir.as_ref().map(|_| render_vendor_carts(&report)).unwrap_or_default();
        if let Some(directory) = &self.vendor_dir {
            check_previous_carts(directory, &carts, |_| false).map_err(Fail::Run)?;
        }
        let mut files = Map::new();
        if let Some(output) = self.output.as_deref() {
            let is_dir_target = output.is_dir() || output.to_string_lossy().ends_with(std::path::is_separator);
            if let Some(rf) = self.report
                && self.format != Format::All
            {
                let mut path = output.to_owned();
                if is_dir_target {
                    create_directory(output).map_err(Fail::Run)?;
                    let stem = self.input.file_stem().and_then(|s| s.to_str()).unwrap_or("bom");
                    path.push(format!("{stem}-build-packet.{}", rf.ext()));
                }
                let content = match rf {
                    BuildReportFormat::Markdown => render_bom_build_packet_md(&report),
                    BuildReportFormat::Html => render_bom_build_packet_html(&report),
                };
                write_file(&path, &content, self.json).map_err(Fail::Run)?;
                files.insert(rf.file_key().to_owned(), path.display().to_string().into());
            } else {
                let mut path = output.to_owned();
                if self.format != Format::All && is_dir_target {
                    create_directory(output).map_err(Fail::Run)?;
                    let mut name = self.input.file_stem().unwrap().to_owned();
                    name.push(".");
                    name.push(self.format.key());
                    path.push(name);
                }
                write_report(&report, self.format, &path, &mut files, self.json).map_err(Fail::Run)?;
                if let Some(rf) = self.report {
                    let pkt_path = output.join(format!("build-packet.{}", rf.ext()));
                    let content = match rf {
                        BuildReportFormat::Markdown => render_bom_build_packet_md(&report),
                        BuildReportFormat::Html => render_bom_build_packet_html(&report),
                    };
                    write_file(&pkt_path, &content, self.json).map_err(Fail::Run)?;
                    files.insert(rf.file_key().to_owned(), pkt_path.display().to_string().into());
                }
            }
        }
        if let Some(directory) = &self.vendor_dir {
            create_directory(directory).map_err(Fail::Run)?;
            for (filename, csv) in carts {
                let path = directory.join(&filename);
                write_file(&path, &csv, self.json).map_err(Fail::Run)?;
                files.insert(filename.trim_end_matches(".csv").to_owned(), path.display().to_string().into());
            }
        }
        let answer = if self.json {
            let action = match self.action {
                Action::Bare => None,
                Action::Inspect => Some("inspect"),
                Action::Export => Some("export"),
            };
            let answer = Answer { command: "bom", passed: true, action, report: &report, files: (!files.is_empty()).then_some(files) };
            Some(format!("{}\n", serde_json::to_string_pretty(&answer).map_err(|error| Fail::Run(error.to_string()))?))
        } else if self.output.is_none() {
            Some(if let Some(rf) = self.report {
                match rf {
                    BuildReportFormat::Markdown => render_bom_build_packet_md(&report),
                    BuildReportFormat::Html => render_bom_build_packet_html(&report),
                }
            } else {
                match self.format {
                    Format::Csv => render_csv(&report),
                    Format::Html => render_html(&report),
                    _ => render_markdown(&report),
                }
            })
        } else {
            None
        };
        if let Some(answer) = answer {
            write_stdout(&answer).map_err(Fail::Run)?;
        }
        // A cart is read by its vendor and takes no such line: it is said beside what is written.
        if let Some(note) = report.not_laid_note.as_ref().filter(|_| !self.json) {
            eprintln!("INCOMPLETE: {note}");
        }
        if !self.quiet && !self.json {
            eprintln!("Loaded in {:.1} ms, extracted in {:.1} ms", report.load_ms, report.extract_ms);
        }
        Ok(())
    }
}

fn set_input(input: &mut Option<PathBuf>, arg: OsString) -> Result<(), String> {
    if input.is_some() {
        return Err(format!("unexpected positional argument {arg:?}"));
    }
    *input = Some(PathBuf::from(arg));
    Ok(())
}

fn value(args: &mut impl Iterator<Item = OsString>, flag: &str) -> Result<OsString, String> {
    args.next().filter(|value| !value.is_empty() && !value.to_string_lossy().starts_with("--") && value != "-q" && value != "-h").ok_or_else(|| format!("{flag} requires a value"))
}

fn text(value: OsString, flag: &str) -> Result<String, String> {
    value.into_string().map_err(|_| format!("{flag} requires UTF-8 text"))
}

fn number(value: OsString, flag: &str) -> Result<f64, String> {
    let text = text(value, flag)?;
    text.parse::<f64>().ok().filter(|number| number.is_finite()).ok_or_else(|| format!("{flag} requires a finite number, got {text:?}"))
}

/// Writes the report where `--out` says, naming each file written in `files` by its format.
fn write_report(report: &BomReport, format: Format, output: &Path, files: &mut Map<String, Value>, json_mode: bool) -> Result<(), String> {
    let json = || render_json(report).map(|json| format!("{json}\n"));
    let mut write = |key: &str, path: &Path, contents: &str| {
        files.insert(key.to_owned(), path.display().to_string().into());
        write_file(path, contents, json_mode)
    };
    match format {
        Format::Json => write("json", output, &json()?),
        Format::Csv => write("csv", output, &render_csv(report)),
        Format::Markdown => write("md", output, &render_markdown(report)),
        Format::Html => write("html", output, &render_html(report)),
        Format::All => {
            create_directory(output)?;
            write("json", &output.join("bom.json"), &json()?)?;
            write("csv", &output.join("bom.csv"), &render_csv(report))?;
            write("md", &output.join("bom.md"), &render_markdown(report))?;
            write("html", &output.join("bom.html"), &render_html(report))
        }
    }
}

fn write_stdout(contents: &str) -> Result<(), String> {
    io::stdout().lock().write_all(contents.as_bytes()).map_err(|error| format!("could not write stdout: {error}"))
}

fn create_directory(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|error| format!("could not create {}: {error}", path.display()))
}

fn write_file(path: &Path, contents: &str, json_mode: bool) -> Result<(), String> {
    fs::write(path, contents).map_err(|error| format!("could not write {}: {error}", path.display()))?;
    if !json_mode {
        eprintln!("Wrote {}", path.display());
    }
    Ok(())
}

/// Runs `ink-bom ARGS...` (the arguments after the program name) and returns its exit code.
pub fn run_cli(args: Vec<OsString>, host: Option<fn() -> &'static ink::lang::Registry>) -> i32 {
    let json = args.iter().any(|a| a == "--json" || a == "--format=json") || args.windows(2).any(|w| w[0] == "--format" && w[1] == "json");
    let result = match Cli::parse(args) {
        Ok(Parsed::Help) => write_stdout(USAGE).map_err(Fail::Run),
        Ok(Parsed::Version) => write_stdout(&format!("ink-bom {}\n", env!("CARGO_PKG_VERSION"))).map_err(Fail::Run),
        Ok(Parsed::Run(cli)) => cli.run(host.map(|registry| registry())),
        Err(error) => Err(Fail::Usage(format!("{error}\nSee ink-bom --help."))),
    };
    let (code, error) = match result {
        Ok(()) => return 0,
        Err(Fail::Usage(error)) => (2, error),
        Err(Fail::Run(error)) => (1, error),
    };
    if json {
        println!("{}", serde_json::json!({"command": "bom", "passed": false, "error": error, "exit_code": code}));
    }
    eprintln!("ink-bom: {error}");
    code
}
