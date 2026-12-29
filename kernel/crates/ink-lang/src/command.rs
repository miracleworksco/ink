use crate::InkError;
use crate::units::Quantity;
use crate::view::ModelView;
use crate::{Form, Inexact, Item};
use ink_core::V3;
use ink_core::graph::NodeId;
use serde_json::{Value as J, json};
use std::collections::HashMap;

pub use crate::records::{Records, to_compact, to_pretty};

pub struct Command {
    pub name: &'static str,
    pub options: &'static [Opt],
    /// `ink help` text: a line, then its options each indented 16 spaces.
    pub help: &'static str,
    /// The MCP tool description: one line, with its options as JSON (`{"name": "duct"}`).
    pub tool: &'static str,
    pub run: Run,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Opt {
    pub name: &'static str,
    pub writes: Writes,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Writes {
    No,
    File,
    FileOrOwn,
}

impl Opt {
    pub const fn reads(name: &'static str) -> Opt {
        Opt { name, writes: Writes::No }
    }
    pub const fn writes(name: &'static str) -> Opt {
        Opt { name, writes: Writes::File }
    }
    pub const fn writes_or_own(name: &'static str) -> Opt {
        Opt { name, writes: Writes::FileOrOwn }
    }
}

pub enum Run {
    Model(fn(&mut ModelView, &Args) -> Result<J, InkError>),
    Words { run: fn(&'static crate::Registry, &Args, &(dyn Fn() -> bool + Sync)) -> Result<J, InkError>, here: fn(&Args) -> bool },
}

pub struct Args {
    pub cmd: String,
    pub file: Option<String>,
    pub opts: HashMap<String, Vec<String>>,
    pub extra: Vec<String>,
}

impl Args {
    pub fn parse(v: &[String]) -> Args {
        if v.len() == 1 && matches!(v[0].as_str(), "--help" | "-h") {
            return Args { cmd: "help".into(), file: None, opts: HashMap::new(), extra: Vec::new() };
        }
        let mut pos = Vec::new();
        let mut opts: HashMap<String, Vec<String>> = HashMap::new();
        let mut i = 0;
        while i < v.len() {
            if v[i] == "--" {
                pos.extend(v[i + 1..].iter().cloned());
                break;
            }
            if let Some(k) = option(&v[i]) {
                let (k, val) = match k.split_once('=') {
                    Some((k, val)) => (k.to_string(), val.to_string()),
                    None if v.get(i + 1).is_some_and(|w| option(w).is_none()) => {
                        i += 1;
                        (k.to_string(), v[i].clone())
                    }
                    None if matches!(k, "out" | "hide") => (k.to_string(), String::new()),
                    None => (k.to_string(), "true".to_string()),
                };
                opts.entry(k).or_default().push(val);
            } else {
                pos.push(v[i].clone());
            }
            i += 1;
        }
        let mut pos = pos.into_iter();
        Args { cmd: pos.next().unwrap_or_else(|| "help".into()), file: pos.next(), opts, extra: pos.collect() }
    }

    pub fn get(&self, k: &str) -> Option<&str> {
        self.opts.get(k).and_then(|v| v.last()).map(|s| s.as_str())
    }

    pub fn flag(&self, k: &str) -> Result<bool, InkError> {
        match self.get(k) {
            None => Ok(false),
            Some("true") => Ok(true),
            Some(v) => Err(InkError::msg(format!("--{k} takes no value, got '{v}'"))),
        }
    }

    pub fn f64(&self, k: &str) -> Result<Option<f64>, InkError> {
        let q = match k {
            "res" | "max-res" | "accuracy" | "min-clearance" | "at" | "layer-height" | "bead-width" | "max-bridge" => Some(Quantity::Length),
            "max-overhang" => Some(Quantity::Angle),
            "t" | "timeout" => Some(Quantity::Time),
            _ => None,
        };
        self.get(k)
            .map(|s| match (s.parse::<f64>(), q) {
                (Ok(v), _) => Ok(v),
                (Err(_), Some(q)) => option_number(s, q, &format!("--{k}"), s),
                (Err(_), None) => Err(InkError::msg(format!("--{k} expects a number, got '{s}'"))),
            })
            .transpose()
    }

    pub fn timeout(&self) -> Result<Option<f64>, InkError> {
        match self.f64("timeout")? {
            Some(s) if !(s > 0.0 && s.is_finite()) => Err(InkError::msg(format!("--timeout expects seconds above 0, got '{}'", self.get("timeout").unwrap_or_default()))),
            s => Ok(s),
        }
    }

    pub fn moment(&self) -> Result<f64, InkError> {
        match self.f64("t")? {
            Some(t) if !t.is_finite() => Err(InkError::msg(format!("--t expects a moment, a finite number of seconds, got '{}'", self.get("t").unwrap_or_default()))),
            t => Ok(t.unwrap_or(0.0)),
        }
    }

    pub fn cell(&self, k: &str) -> Result<Option<f64>, InkError> {
        match self.f64(k)? {
            Some(h) if !(h > 0.0 && h.is_finite()) => Err(InkError::msg(format!("--{k} expects a cell size above 0, got '{}'", self.get(k).unwrap_or_default()))),
            h => Ok(h),
        }
    }
}

/// An option's number, its error naming the option: `--at 5mmm: unknown unit 'mmm' ...`.
pub fn option_number(s: &str, q: Quantity, flag: &str, given: &str) -> Result<f64, InkError> {
    crate::sexp::number_of(s, q, flag).map_err(|e| InkError::msg(if e.starts_with(flag) { e } else { format!("{flag} {given}: {e}") }))
}

/// Refuses a cell size `h` giving more than `limit` cells across `ext` mm, naming the finest it takes.
pub fn too_fine(flag: &str, h: f64, ext: f64, limit: f64, across: &str) -> Result<(), InkError> {
    if ext <= limit * h {
        return Ok(());
    }
    let short = |x: f64| match x.is_finite() && (1e-3..1e6).contains(&x) {
        true => crate::claims::sig(x),
        false => format!("{x:.2e}").replacen(".00e", "e", 1).replacen("0e", "e", 1),
    };
    let min_h = ext / limit;
    let step = 10f64.powf(min_h.log10().floor() - 2.0);
    let mut finest = (min_h / step).ceil() * step;
    if !(ext <= limit * finest) {
        finest += step;
    }
    let formatted = short(finest);
    let hint_h = match formatted.parse::<f64>() {
        Ok(v) if v.is_finite() && ext <= limit * v => formatted,
        _ => {
            let mut v = min_h;
            if !(ext <= limit * v) {
                v = v.next_up();
            }
            format!("{v:e}")
        }
    };
    Err(InkError {
        hint: Some(format!("give {flag} {hint_h} or coarser")),
        ..InkError::msg(format!("{flag} {} gives {} cells across {across}; the limit is {}", short(h), short(ext / h), short(limit)))
    })
}

fn option(w: &str) -> Option<&str> {
    match w {
        "-o" => Some("out"),
        _ => w.strip_prefix("--"),
    }
}

/// Unix seconds as f64 bits; 0: none.
static DEADLINE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn set_limit(at: f64) {
    DEADLINE.store(at.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

/// The call's limit (Unix seconds as f64 bits; 0: INK_DEADLINE's), for a process that answers one
/// call after another (`ink mcp`'s worker) and so cannot take it from its environment.
static CALL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Starts a call `ink mcp`'s worker answers: its limit in place of INK_DEADLINE's, and no `--timeout`'s yet.
pub fn set_call_limit(at: f64) {
    CALL.store(at.to_bits(), std::sync::atomic::Ordering::Relaxed);
    DEADLINE.store(0, std::sync::atomic::Ordering::Relaxed);
}

/// Unix seconds: `ink mcp` sets INK_DEADLINE (its worker, `set_call_limit`); the CLI sets it from `--timeout`.
pub fn limit() -> Option<f64> {
    let from_flag = f64::from_bits(DEADLINE.load(std::sync::atomic::Ordering::Relaxed));
    let call = f64::from_bits(CALL.load(std::sync::atomic::Ordering::Relaxed));
    let from_env = if call > 0.0 { Some(call) } else { std::env::var("INK_DEADLINE").ok().and_then(|v| v.parse::<f64>().ok()) };
    match (from_flag > 0.0, from_env) {
        (true, Some(e)) => Some(from_flag.min(e)),
        (true, None) => Some(from_flag),
        (false, e) => e,
    }
}

pub fn solved(s: &ModelView) -> Result<(), InkError> {
    match s.unsolved.first() {
        Some((_, e)) => Err(e.clone()),
        None => Ok(()),
    }
}

pub fn items(s: &mut ModelView, a: &Args) -> Result<Vec<Item>, InkError> {
    let Some(given) = a.opts.get("target") else { return Ok(s.doc.default_items()?) };
    let mut items: Vec<Item> = Vec::new();
    for name in names(given) {
        for it in s.doc.items(name)? {
            // One named, and again under an assembly named.
            if !items.iter().any(|i| i.label == it.label) {
                items.push(it);
            }
        }
    }
    Ok(items)
}

/// The targets `a` names, none where it leaves that open.
pub fn targets(a: &Args) -> impl Iterator<Item = &str> {
    names(a.opts.get("target").map_or(&[], Vec::as_slice))
}

/// The targets named: `--target` repeated, or several between commas.
fn names(given: &[String]) -> impl Iterator<Item = &str> {
    given.iter().flat_map(|g| g.split(',')).map(str::trim)
}

/// The name of the form `a` asks to run, with all that it reads worked out: a refusal of any of that is the answer, for a
/// solver would take it as 0.
pub fn form_named<T: Form>(s: &mut ModelView, kind: &str, a: &Args, flag: &str) -> Result<String, InkError> {
    let picked = s.doc.picked::<T>(kind, a.get(flag)).map(|e| (e.name.clone(), s.doc.form_inputs(e)));
    let (name, inputs) = picked.map_err(|e| match s.doc.forms::<T>().next() {
        Some(_) if e.hint.is_none() => InkError { hint: Some(format!("--{flag} NAME picks one")), ..e },
        _ => e,
    })?;
    s.read(&inputs)?;
    Ok(name)
}

pub fn param_word(w: &str) -> bool {
    let mut c = w.chars();
    c.next().is_some_and(|c| c.is_ascii_alphabetic()) && c.all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub struct ParamArgs {
    pub values: Vec<(String, crate::Given)>,
    pub ranges: Vec<(String, (f64, f64))>,
    pub pinned: Vec<String>,
}

fn param_specs(raw: &str) -> Vec<String> {
    let (mut out, mut cur, mut quoted, mut escaped) = (Vec::new(), String::new(), false, false);
    for c in raw.chars() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            // Only a leading quote starts JSON. In `name=1",w=2` the inch mark is ordinary text.
            '"' if quoted || cur.split_once('=').is_some_and(|(_, v)| v.trim_start().is_empty()) => quoted = !quoted,
            ',' if !quoted => {
                out.push(std::mem::take(&mut cur));
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    out.push(cur);
    out
}

pub fn not_a_number(k: &str, v: &str) -> String {
    if v.matches(':').count() > 1 {
        return format!("--param {k}={v}: a range is lo:hi, with one ':' (w=38:42)");
    }
    let num = |v: &str| crate::sexp::number(v.trim()).map(|_| ());
    let e = match v.split_once(':') {
        Some((lo, hi)) => num(lo).and_then(|_| num(hi)).err(),
        None => num(v).err(),
    };
    format!("--param {k}: {}", e.unwrap_or_else(|| format!("'{v}' is no number")))
}

/// `name=v` a value, `name=lo:hi` a range (valued at its middle), `name=v:v` a pin, `name="text"` a JSON string.
pub fn param_args(a: &Args) -> Result<ParamArgs, InkError> {
    let mut p = ParamArgs { values: Vec::new(), ranges: Vec::new(), pinned: Vec::new() };
    let num = |k: &str, v: &str| crate::sexp::number(v.trim()).map_err(|e| InkError::msg(format!("--param {k}: {e}")));
    for spec in a.opts.get("param").into_iter().flatten().flat_map(|s| param_specs(s)) {
        let (k, v) = spec.split_once('=').filter(|(k, _)| !k.trim().is_empty()).ok_or_else(|| InkError::msg(format!("--param expects name=value or name=lo:hi, got '{spec}'")))?;
        let k = k.trim().to_string();
        if p.values.iter().any(|(n, _)| *n == k) {
            return Err(InkError::msg(format!("--param {k} is given twice: give each param one value (name=v), range (name=lo:hi) or pin (name=v:v)")));
        }
        if v.trim_start().starts_with('"') {
            let t: String =
                serde_json::from_str(v.trim()).map_err(|e| InkError::msg(format!("--param {k}: a quoted text is a JSON string, \"...\" with escapes as JSON's ({e}), got {v}")))?;
            p.values.push((k, crate::Given::text(&t)));
            continue;
        }
        let text = Some(std::sync::Arc::<str>::from(v));
        let range = v.split_once(':').map(|(lo, hi)| (num(&k, lo), num(&k, hi)));
        match range {
            None | Some((Err(_), _) | (_, Err(_))) => match num(&k, v) {
                Ok((value, unit)) => p.values.push((k.clone(), crate::Given { value, unit, text, case: None })),
                Err(_) => p.values.push((k.clone(), crate::Given { value: f64::NAN, unit: None, text, case: None })),
            },
            Some((Ok((lo, ul)), Ok((hi, uh)))) => {
                let unit = match (ul, uh) {
                    (Some(a), Some(b)) => Some(crate::units::kept(a, b).map_err(|m| InkError::msg(format!("--param {k}: a range's ends {m}")))?),
                    (None, None) => None,
                    _ => return Err(InkError::msg(format!("--param {k}={v}: give both ends of the range a unit"))),
                };
                if !(lo <= hi && lo.is_finite() && hi.is_finite()) {
                    return Err(InkError::msg(format!("--param {k}={lo}:{hi}: a range needs finite lo <= hi")));
                }
                p.values.push((k.clone(), crate::Given { value: ink_core::eval::span_mid((lo, hi)), unit, text, case: None }));
                if lo == hi {
                    p.pinned.push(k);
                } else {
                    p.ranges.push((k, (lo, hi)));
                }
            }
        }
    }
    Ok(p)
}

/// A number `--param`'s ends in canonical units: a range's `lo` and `hi` as [`param_args`] reads them
/// (its value is their middle), else its one value twice.
pub fn given_ends(g: &crate::Given) -> (f64, f64) {
    let end = |s: &str| crate::sexp::number(s.trim()).ok().map(|(v, _)| v);
    let range = g.text.as_deref().and_then(|t| t.split_once(':'));
    range.and_then(|(lo, hi)| Some((end(lo)?, end(hi)?))).unwrap_or((g.value, g.value))
}

/// The `--param` values (each repeatable or comma-separated, as [`param_args`] reads them) of a
/// command that builds the model at one value of each param: a range is refused.
pub fn one_value_params(cmd: &str, given: Vec<String>) -> Result<Vec<(String, crate::Given)>, InkError> {
    let a = Args { cmd: cmd.into(), file: None, opts: HashMap::from([("param".to_string(), given)]), extra: Vec::new() };
    let p = param_args(&a)?;
    match p.ranges.first() {
        Some((k, _)) => Err(InkError::msg(format!("--param {k}=lo:hi: '{cmd}' works at one value of each param. Ranges are for require and interfere"))),
        None => Ok(p.values),
    }
}

pub fn nominal(a: &Args) -> Result<bool, InkError> {
    a.flag("nominal")
}

pub fn claim_scope(s: &ModelView, a: &Args) -> Result<crate::view::ClaimScope, InkError> {
    let (params, nominal) = (param_args(a)?, nominal(a)?);
    let given = t_span(a)?;
    let by_file = given.is_none() && a.get("t").is_none();
    let motion = given.or(s.doc.t_span.filter(|_| by_file));
    let mut spans: Vec<(usize, (f64, f64))> = if nominal { Vec::new() } else { s.declared_spans()? };
    let index = |k: &str| s.doc.param_index(k).ok_or_else(|| InkError::msg(format!("--param: unknown param '{k}'")));
    for k in &params.pinned {
        let i = index(k)?;
        spans.retain(|x| x.0 != i);
    }
    for (k, r) in &params.ranges {
        let i = index(k)?;
        // Each end, against the declaration the name resolves to (an import's too), before any proof covers it.
        if let Some(m) = s.doc.param_limits.get(&i).and_then(|&l| crate::given_beyond_limits(k, l, *r)) {
            return Err(InkError { hint: Some(format!("range {k} within its limits, or widen them where it is declared")), ..InkError::msg(m) });
        }
        spans.retain(|x| x.0 != i);
        spans.push((i, *r));
    }
    Ok(crate::view::ClaimScope { motion, by_file, spans })
}

pub fn t_span(a: &Args) -> Result<Option<(f64, f64)>, InkError> {
    let Some(raw) = a.get("t-span") else { return Ok(None) };
    let (x, y) = raw.split_once(':').ok_or_else(|| InkError::msg("--t-span expects a:b"))?;
    let time = |v: &str| crate::sexp::number_of(v.trim(), Quantity::Time, "--t-span").map_err(|e| InkError::msg(format!("--t-span a:b needs times: {e}")));
    let (x, y) = (time(x)?, time(y)?);
    if x == y {
        return Err(InkError::msg(format!("--t-span needs finite a < b. For commands that accept one moment, use --t {x} alone.")));
    }
    if !(x < y && x.is_finite() && y.is_finite()) {
        return Err(InkError::msg("--t-span needs finite a < b"));
    }
    Ok(Some((x, y)))
}

/// Inline JSON, or `@file` / `-` (stdin): large probe sets exceed the argument limit.
pub fn json_arg(a: &Args, key: &str) -> Result<Option<J>, InkError> {
    let Some(raw) = a.get(key) else { return Ok(None) };
    let text = match raw {
        "-" => std::io::read_to_string(std::io::stdin()).map_err(|e| InkError::msg(format!("--{key} -: {e}")))?,
        _ => match raw.strip_prefix('@') {
            Some(path) => std::fs::read_to_string(path).map_err(|e| InkError::msg(format!("--{key} @{path}: {e}")))?,
            None => raw.to_string(),
        },
    };
    serde_json::from_str(&text).map(Some).map_err(|e| InkError::msg(format!("--{key} is not valid JSON: {e}")))
}

pub fn json_v3(p: &J) -> Option<V3> {
    let a = p.as_array().filter(|a| a.len() == 3)?;
    Some([a[0].as_f64()?, a[1].as_f64()?, a[2].as_f64()?])
}

/// One bare comma-separated triple, with the same number syntax as a JSON vector.
pub fn typed_v3(p: &str) -> Option<V3> {
    json_v3(&serde_json::from_str(&format!("[{p}]")).ok()?)
}

/// Points as a shell writes them: `1,2,3`, several apart by spaces or `;`, or one to each `--points`.
fn typed_points(a: &Args) -> Option<Vec<V3>> {
    let words = a.opts.get("points")?.iter().flat_map(|raw| raw.split([' ', ';'])).filter(|p| !p.is_empty());
    let points: Vec<V3> = words.map(typed_v3).collect::<Option<_>>()?;
    (!points.is_empty()).then_some(points)
}

pub fn parse_points(a: &Args) -> Result<Vec<V3>, InkError> {
    if let Some(points) = typed_points(a) {
        return Ok(points);
    }
    let v = json_arg(a, "points")?.ok_or_else(|| InkError::msg("eval needs --points '[[x,y,z],...]'"))?;
    if let Some(p) = json_v3(&v) {
        return Ok(vec![p]);
    }
    let usage = || InkError::msg("--points must be [x,y,z] or [[x,y,z],...]");
    let arr = v.as_array().ok_or_else(usage)?;
    if arr.is_empty() {
        return Ok(Vec::new());
    }
    if arr.iter().any(|x| x.is_array()) {
        arr.iter()
            .enumerate()
            .map(|(i, p)| json_v3(p).ok_or_else(|| InkError { hint: Some(format!("point {i} (from 0) is {p}: each point is [x,y,z], three numbers")), ..usage() }))
            .collect()
    } else if arr.len() != 3 {
        Err(InkError { hint: Some(format!("got {} elements ({v}): each point is [x,y,z], three numbers", arr.len())), ..usage() })
    } else {
        let (i, bad) = arr.iter().enumerate().find(|(_, x)| !x.as_f64().is_some_and(f64::is_finite)).unwrap();
        Err(InkError { hint: Some(format!("coordinate {i} (from 0) is {bad}: each point is [x,y,z], three numbers")), ..usage() })
    }
}

/// Exact: rounding could move a bound past what it bounds.
pub fn n(v: f64) -> J {
    if v.is_finite() { json!(v) } else { J::Null }
}

pub fn v3(p: V3) -> J {
    json!([n(p[0]), n(p[1]), n(p[2])])
}

pub fn bounds(lo: f64, hi: f64) -> J {
    json!([n(lo), n(hi)])
}

/// An estimate, rounded to 10 significant digits; never a bound (use `n`).
pub fn measured(v: f64) -> J {
    if v.is_finite() { json!(format!("{v:.9e}").parse::<f64>().unwrap()) } else { J::Null }
}

pub fn extend(out: &mut J, more: J) {
    if let (Some(o), J::Object(m)) = (out.as_object_mut(), more) {
        o.extend(m);
    }
}

pub fn inexact_reads(s: &ModelView, out: &mut J, roots: &[NodeId]) {
    let x = s.inexact(roots, &s.certified());
    if x.any() && out.is_object() {
        let names: Vec<String> = s.doc.params.iter().map(|p| p.name.clone()).collect();
        inexact_fields(out, &x, &names);
        out["measured"] = json!(true);
    }
    outside_band_reads(s, out, roots);
}

fn outside_band_reads(s: &ModelView, out: &mut J, roots: &[NodeId]) {
    let mut ks = s.doc.params_read(roots);
    ks.sort_unstable();
    ks.dedup();
    let o: serde_json::Map<String, J> = ks
        .into_iter()
        .filter_map(|k| {
            let p = &s.doc.params[k];
            let at_declared = s.ctx.params.get(k) == Some(&p.default) && !s.overrides.iter().any(|(name, _)| *name == p.name);
            p.outside_band().filter(|_| at_declared).and(p.band(p.default)).map(|(a, b)| (p.name.clone(), json!({"value": n(p.default), "band": bounds(a, b)})))
        })
        .collect();
    if !o.is_empty() && out.is_object() {
        out["outside_band"] = J::Object(o);
    }
}

pub fn inexact_fields(r: &mut J, x: &Inexact, names: &[String]) {
    if !x.samples.is_empty() {
        r["samples"] = sources_json(&x.samples);
    }
    if !x.solved.is_empty() {
        r["solved_inputs"] = json!(x.solved.iter().map(|&k| &names[k as usize]).collect::<Vec<_>>());
    }
    if !x.unsettled.is_empty() {
        r["unsettled"] = J::Object(x.unsettled.iter().map(|(k, why)| (names[*k as usize].clone(), json!(why))).collect());
    }
    if !x.notes.is_empty() {
        r["notes"] = json!(x.notes);
    }
    if !x.typical.is_empty() {
        r["typical_strengths"] = json!(x.typical);
    }
    if !x.estimated.is_empty() {
        r["estimated"] = json!(x.estimated);
    }
    if !x.offsets.is_empty() {
        r["offsets"] = json!(x.offsets);
    }
}

pub fn sources_json(sources: &[std::sync::Arc<ink_core::grid::Source>]) -> J {
    J::Array(
        sources
            .iter()
            .map(|s| {
                let mut o = json!({"source": s.what, "kind": s.kind, "at": s.at, "res": n(s.res),
                    "error_bound": s.band.map_or(J::Null, |b| n(b.err))});
                if let Some((m, k)) = s.measured {
                    o["measured_error"] = json!({"max": n(m), "points": k});
                }
                if let Some(note) = &s.note {
                    o["note"] = json!(note);
                }
                o
            })
            .collect(),
    )
}
