//! Shared plumbing for Ink's exact-SDF command-line tools (`ink-verify`, `ink-manual`).
//!
//! Exit codes are a contract: `0` passed or nothing to check, `3` failed or incomplete, `1` usage, input or file error.
//! With `--json`, stdout carries exactly one JSON document (errors included); human-readable
//! text and diagnostics never mix into it. Every option takes its value as `--flag value` or
//! `--flag=value` (the form `ink mcp` uses).

// The `ink-verify` app's modules name this crate as their binary did.
extern crate self as ink_verify_cli;

pub use ink_verify::CheckVerdict;

pub mod args;
pub mod info;
pub mod output;
pub mod paths;
pub mod self_test;
mod verify_app;

pub use self_test::self_test;
pub use verify_app::{CLI, run_verify};

use args::Args;
use output::{Out, write_stdout};
use serde_json::json;
use std::process::ExitCode;

pub type V3 = [f64; 3];

/// One subcommand: its name, the question it answers, its synopsis, and option table.
pub struct CommandSpec {
    pub name: &'static str,
    /// Other names that run this command.
    pub aliases: &'static [&'static str],
    /// The question it answers. Every list of the commands (usage, `ink help verify`, MCP) says this.
    pub about: &'static str,
    pub synopsis: &'static str,
    /// `(long name, takes value)`; `-q` and `-h` are aliases of `quiet` and `help`.
    pub flags: &'static [(&'static str, bool)],
    /// Loads a scene, so accepts `--target` and `--at-time`.
    pub scene: bool,
    /// Accepts `--precision`.
    pub precision: bool,
    /// The command that answers this question now. The name still runs, for whoever calls it, and no list has it.
    pub now: Option<&'static str>,
}

impl CommandSpec {
    pub const fn new(name: &'static str, about: &'static str, synopsis: &'static str, flags: &'static [(&'static str, bool)]) -> Self {
        Self { name, aliases: &[], about, synopsis, flags, scene: true, precision: true, now: None }
    }

    pub const fn aliases(self, aliases: &'static [&'static str]) -> Self {
        Self { aliases, ..self }
    }

    pub const fn no_scene(self) -> Self {
        Self { scene: false, ..self }
    }

    pub const fn no_precision(self) -> Self {
        Self { precision: false, ..self }
    }

    pub const fn now(self, command: &'static str) -> Self {
        Self { now: Some(command), ..self }
    }

    fn usage(&self, bin: &str) -> String {
        let now = self.now.map_or_else(String::new, |cmd| format!("\nThis is an old name: {cmd} answers it."));
        format!(
            "{}{now}\n\nUsage: {bin} {}\n\nCommon options: --json, -q/--quiet{}{}",
            self.about,
            self.synopsis,
            if self.precision { ", --precision P" } else { "" },
            if self.scene { ", --target NAME, --at-time S (or --t S), --param K=V" } else { "" }
        )
    }
}

/// A binary: its name, what `--help` says before and after its commands, the commands, and the dispatcher that runs one.
pub struct Cli {
    pub bin: &'static str,
    pub usage: &'static str,
    pub options: &'static str,
    pub commands: &'static [CommandSpec],
    pub dispatch: fn(&CommandSpec, &Args, &Out) -> Result<CheckVerdict, String>,
    /// Rewrites an action word into another command line before parsing (`Ok` for none).
    pub rewrite: fn(Vec<String>) -> Result<Vec<String>, String>,
}

impl Cli {
    fn usage(&self) -> String {
        let commands: String = self.commands.iter().filter(|c| c.now.is_none()).map(|c| format!("  {:<16} {}\n", c.name, c.about)).collect();
        format!("{}\n\nCommands:\n{commands}{}", self.usage, self.options)
    }

    fn run(&self, raw: &[String], out: &mut Out) -> Result<CheckVerdict, String> {
        let raw = &(self.rewrite)(raw.to_vec())?;
        let cmd = raw.first().map(String::as_str).unwrap_or_default();
        let spec = self.commands.iter().find(|c| c.name == cmd || c.aliases.contains(&cmd)).ok_or_else(|| format!("unknown command '{cmd}'\n\n{}", self.usage()))?;
        let args = Args::parse(spec, &raw[1..])?;
        out.json = args.flag("json");
        out.quiet = args.flag("quiet");
        out.not_laid = args.not_laid.clone();
        out.spring = args.spring.clone();
        if args.flag("help") {
            let usage = spec.usage(self.bin);
            return out.emit(spec.name, true, json!({ "usage": usage }), || usage.clone());
        }
        match (self.dispatch)(spec, &args, out) {
            // A part with no value for its place or shape: what is asked of the design has no answer, and it is no fault.
            Err(e) if ink_lang::says_not_available(&e) => {
                let open: Vec<String> = e.lines().map(str::to_owned).collect();
                out.emit_open(spec.name, CheckVerdict::Incomplete, &open, json!({}), || format!("{}  {} · not asked", CheckVerdict::Incomplete.word(), spec.name))
            }
            answer => answer,
        }
    }

    /// Parse the process arguments, run one command, and map its outcome to the exit-code contract.
    pub fn main(&self) -> ExitCode {
        self.run_with_args(std::env::args_os().skip(1).collect())
    }

    /// [`Cli::main`] on these arguments (those after the program name).
    pub fn run_with_args(&self, raw_os: Vec<std::ffi::OsString>) -> ExitCode {
        ExitCode::from(self.run_code(raw_os))
    }

    /// [`Cli::run_with_args`], its exit code as a number: as `ink`'s own proofs exit, 0 passed (or nothing to check), 3 failed
    /// or incomplete, 1 an error.
    pub fn run_code(&self, raw_os: Vec<std::ffi::OsString>) -> u8 {
        let wants_json = raw_os.iter().any(|a| a == "--json");
        let mut raw = Vec::with_capacity(raw_os.len());
        for arg in raw_os {
            match arg.into_string() {
                Ok(s) => raw.push(s),
                Err(bad) => {
                    let msg = format!("non-UTF-8 command-line argument: {}", bad.to_string_lossy());
                    eprintln!("error: {msg}");
                    if wants_json {
                        let cmd = raw.first().map(String::as_str).unwrap_or("");
                        let _ = write_stdout(&format!("{}\n", json!({ "command": cmd, "passed": false, "exit_code": 1, "error": msg })));
                    }
                    return 1;
                }
            }
        }
        match raw.first().map(String::as_str) {
            None => {
                eprintln!("{}", self.usage());
                return 1;
            }
            Some("--help" | "-h" | "help") => {
                if wants_json {
                    let _ = write_stdout(&format!("{}\n", json!({ "command": "help", "passed": true, "usage": self.usage() })));
                } else {
                    let _ = write_stdout(&format!("{}\n", self.usage()));
                }
                return 0;
            }
            Some("--version" | "-V") => {
                if wants_json {
                    let _ = write_stdout(&format!("{}\n", json!({ "command": "version", "passed": true, "version": env!("CARGO_PKG_VERSION") })));
                } else {
                    let _ = write_stdout(&format!("{} {}\n", self.bin, env!("CARGO_PKG_VERSION")));
                }
                return 0;
            }
            _ => {}
        }
        // Known before parsing so even usage errors come back as JSON when asked.
        let mut out = Out { json: wants_json, quiet: false, not_laid: Default::default(), spring: Default::default() };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.run(&raw, &mut out))).unwrap_or_else(|_| Err("internal error (panic); see stderr".into()));
        match result {
            Ok(CheckVerdict::Passed | CheckVerdict::NothingToCheck) => 0,
            Ok(CheckVerdict::Failed | CheckVerdict::Incomplete) => 3,
            Err(e) => {
                eprintln!("error: {e}{}", out.unlaid());
                if out.json {
                    let first_line = e.lines().next().unwrap_or_default();
                    let mut doc = json!({ "command": raw[0], "passed": false, "exit_code": 1, "error": first_line });
                    out.unlaid_in(&mut doc);
                    let _ = write_stdout(&format!("{doc}\n"));
                }
                1
            }
        }
    }
}
