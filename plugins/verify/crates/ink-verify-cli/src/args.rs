//! Argument parsing: the per-command flag tables applied to raw arguments, and value parsers.

use crate::{CommandSpec, V3};
use ink_verify::AssemblyScene;
use ink_verify::types::PrecisionPreset;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

const COMMON: &[(&str, bool)] = &[("json", false), ("quiet", false), ("help", false)];
const SCENE: &[(&str, bool)] = &[("target", true), ("at-time", true), ("param", true)];
const PREC: &[(&str, bool)] = &[("precision", true)];

pub struct Args {
    cmd: &'static str,
    pub spring: Arc<std::sync::OnceLock<String>>,
    pub pos: Vec<String>,
    vals: HashMap<&'static str, Vec<String>>,
    /// Of the scene it loaded last ([`AssemblyScene::not_laid`]), for [`crate::output::Out`] to say.
    pub not_laid: Arc<Mutex<Vec<ink_lang::NotLaid>>>,
}

impl Args {
    pub fn parse(spec: &CommandSpec, raw: &[String]) -> Result<Self, String> {
        let lookup = |name: &str| -> Option<(&'static str, bool)> {
            let in_scene = if spec.scene { SCENE } else { &[] };
            let in_prec = if spec.precision { PREC } else { &[] };
            COMMON.iter().chain(in_scene).chain(in_prec).chain(spec.flags).find(|(n, _)| *n == name).copied()
        };
        let mut pos = Vec::new();
        let mut vals: HashMap<&'static str, Vec<String>> = HashMap::new();
        let mut it = raw.iter();
        while let Some(tok) = it.next() {
            let name = match tok.as_str() {
                "-q" => "quiet",
                "-h" => "help",
                t if t.starts_with("--") && t.len() > 2 => &t[2..],
                t if t.starts_with('-') && t.len() > 1 => {
                    return Err(format!("unknown option '{t}' for '{}'", spec.name));
                }
                _ => {
                    pos.push(tok.clone());
                    continue;
                }
            };
            let (name, inline) = match name.split_once('=') {
                Some((n, v)) => (n, Some(v.to_string())),
                None => (name, None),
            };
            // Spellings kept from the former `ink-dfm` binary.
            fn canonical_flag(raw: &str) -> &str {
                match raw {
                    "clearance" => "min-clearance",
                    "parts" => "part",
                    // `ink --help` promises `--t` on every command that takes a file.
                    "t" => "at-time",
                    n => n,
                }
            }
            let raw_name = name;
            let name = canonical_flag(name);
            let (key, takes_value) = lookup(name).ok_or_else(|| format!("unknown option '--{raw_name}' for '{}'", spec.name))?;
            let value = if takes_value {
                // Values are consumed verbatim so `--dir -1,0,0` works without `=`, while
                // rejecting known flags like `--json` or `-h` accidentally consumed as values.
                match inline {
                    Some(v) => v,
                    None => {
                        let next = it.next().ok_or_else(|| format!("option '--{name}' needs a value"))?;
                        let looks_like_flag = matches!(next.as_str(), "-q" | "-h")
                            || next.strip_prefix("--").is_some_and(|rest| {
                                let flag_name = canonical_flag(rest.split_once('=').map_or(rest, |(n, _)| n));
                                lookup(flag_name).is_some()
                            });
                        if looks_like_flag {
                            return Err(format!("option '--{name}' needs a value (got flag '{next}')"));
                        }
                        next.clone()
                    }
                }
            } else if inline.is_some() {
                return Err(format!("option '--{name}' does not take a value"));
            } else {
                String::new()
            };
            vals.entry(key).or_default().push(value);
        }
        Ok(Self { cmd: spec.name, pos, vals, not_laid: Default::default(), spring: Default::default() })
    }

    pub fn flag(&self, name: &str) -> bool {
        self.vals.contains_key(name)
    }

    pub fn all(&self, name: &str) -> &[String] {
        self.vals.get(name).map_or(&[], Vec::as_slice)
    }

    /// Every value of a repeatable, comma-separated list flag (`--part a,b --part c`).
    pub fn list(&self, name: &str) -> Vec<String> {
        self.all(name).iter().flat_map(|v| v.split(',')).map(str::trim).filter(|t| !t.is_empty()).map(str::to_string).collect()
    }

    /// Every value of a repeatable direction flag (`--prefer +z --prefer 1,0,0`).
    pub fn axes(&self, name: &str) -> Result<Vec<V3>, String> {
        self.all(name).iter().map(|v| parse_axis(v, name)).collect()
    }

    pub fn one(&self, name: &str) -> Result<Option<&str>, String> {
        match self.all(name) {
            [] => Ok(None),
            [v] => Ok(Some(v)),
            _ => Err(format!("option '--{name}' given more than once")),
        }
    }

    pub fn f64(&self, name: &str) -> Result<Option<f64>, String> {
        self.one(name)?.map(|v| parse_f64(v, name)).transpose()
    }

    pub fn f64_min(&self, name: &str, min: f64) -> Result<Option<f64>, String> {
        match self.f64(name)? {
            Some(v) if v < min => Err(format!("--{name} must be >= {min}, got {v}")),
            v => Ok(v),
        }
    }

    pub fn usize(&self, name: &str) -> Result<Option<usize>, String> {
        self.one(name)?.map(|v| v.trim().parse::<usize>().map_err(|_| format!("--{name} expects a non-negative integer, got '{v}'"))).transpose()
    }

    pub fn vec3(&self, name: &str) -> Result<Option<V3>, String> {
        self.one(name)?.map(|v| parse_vec3(v, name)).transpose()
    }

    pub fn axis(&self, name: &str) -> Result<Option<V3>, String> {
        self.one(name)?.map(|v| parse_axis(v, name)).transpose()
    }

    pub fn precision(&self) -> Result<PrecisionPreset, String> {
        Ok(self.precision_opt()?.unwrap_or_default())
    }

    pub fn precision_opt(&self) -> Result<Option<PrecisionPreset>, String> {
        self.one("precision")?.map(PrecisionPreset::parse).transpose()
    }

    /// Exactly `n` positionals, named for the error message.
    pub fn positionals(&self, names: &[&str]) -> Result<&[String], String> {
        if self.pos.len() != names.len() {
            return Err(format!("'{}' expects {} ({}), got {} positional argument(s)", self.cmd, names.len(), names.join(", "), self.pos.len()));
        }
        Ok(&self.pos)
    }

    pub fn load_scene(&self, path: &str) -> Result<AssemblyScene, String> {
        self.load_scene_at(path, self.at_time()?)
    }

    /// [`Self::load_scene`], at the moment `at` rather than the one asked.
    pub fn load_scene_at(&self, path: &str, at: Option<f64>) -> Result<AssemblyScene, String> {
        let p = Path::new(path);
        if !p.is_file() {
            return Err(format!("file not found: {path}"));
        }
        let scene = AssemblyScene::load_file_with_param_strs(p, self.one("target")?, at, self.all("param"))?;
        self.note_scene(&scene);
        Ok(scene)
    }

    pub fn note_scene(&self, scene: &AssemblyScene) {
        self.not_laid.lock().unwrap().clone_from(&scene.not_laid);
        if let Some(why) = &scene.spring_motion {
            let _ = self.spring.set(why.warning());
        }
    }

    /// `--at-time` (or its alias `--t`) in seconds, units allowed as `ink` takes them (`0.5s`).
    pub fn at_time(&self) -> Result<Option<f64>, String> {
        match self.all("at-time") {
            [] => Ok(None),
            [v] => parse_time_s(v, "at-time").map(Some),
            _ => Err("--at-time and --t both set the moment; pass only one".into()),
        }
    }
}

fn parse_f64(s: &str, name: &str) -> Result<f64, String> {
    match s.trim().parse::<f64>() {
        Ok(v) if v.is_finite() => Ok(v),
        _ => Err(format!("--{name} expects a finite number, got '{s}'")),
    }
}

pub fn parse_list(s: &str, name: &str, n: usize) -> Result<Vec<f64>, String> {
    let v: Vec<f64> = s.split(',').map(|c| parse_f64(c, name)).collect::<Result<_, _>>()?;
    if v.len() != n {
        return Err(format!("--{name} expects {n} comma-separated numbers, got '{s}'"));
    }
    Ok(v)
}

fn parse_time_s(raw: &str, name: &str) -> Result<f64, String> {
    let s = raw.trim();
    let (num, scale) = if let Some(v) = s.strip_suffix("ms") {
        (v, 1e-3)
    } else if let Some(v) = s.strip_suffix("min") {
        (v, 60.0)
    } else if let Some(v) = s.strip_suffix("sec") {
        (v, 1.0)
    } else if let Some(v) = s.strip_suffix("hr") {
        (v, 3600.0)
    } else if let Some(v) = s.strip_suffix('s') {
        (v, 1.0)
    } else if let Some(v) = s.strip_suffix('h') {
        (v, 3600.0)
    } else {
        (s, 1.0)
    };
    let v = num.trim().parse::<f64>().ok().map(|x| x * scale).filter(|x| x.is_finite());
    v.ok_or_else(|| format!("--{name} expects finite times (e.g. 0s:1s or 0,1), got '{raw}'"))
}

fn parse_vec3(s: &str, name: &str) -> Result<V3, String> {
    let v = parse_list(s, name, 3)?;
    Ok([v[0], v[1], v[2]])
}

/// Named axis (`x`, `+y`, `-z`) or explicit `dx,dy,dz` (must be non-zero).
fn parse_axis(s: &str, name: &str) -> Result<V3, String> {
    let t = s.trim().to_ascii_lowercase();
    let (sign, letter) = match t.strip_prefix('-') {
        Some(rest) => (-1.0, rest),
        None => (1.0, t.strip_prefix('+').unwrap_or(&t)),
    };
    let named = match letter {
        "x" => Some([1.0, 0.0, 0.0]),
        "y" => Some([0.0, 1.0, 0.0]),
        "z" => Some([0.0, 0.0, 1.0]),
        _ => None,
    };
    let v = match named {
        Some(a) => a.map(|c: f64| c * sign),
        None => parse_vec3(s, name)?,
    };
    if v.iter().all(|c| *c == 0.0) {
        return Err(format!("--{name} must be a non-zero direction"));
    }
    Ok(v)
}

pub fn part_name(scene: &AssemblyScene, name: &str) -> Result<String, String> {
    Ok(scene.parts[scene.find_part(name)?].name.clone())
}
