use crate::graph::{Graph, NodeId};
use crate::sexp::Sexp;
use crate::{InkError, OwnedClause, Quantity, R, Xf, family, units};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::{FastMap, Zone};

#[derive(Clone, Debug)]
pub struct BridgeRegion {
    pub dirs: Vec<[NodeId; 2]>,
    pub span: NodeId,
    pub step: NodeId,
    pub fail_on_unbridged: bool,
}

#[derive(Clone, Debug)]
pub struct PrintRegion {
    pub shape: NodeId,
    pub region: Option<NodeId>,
    pub exclude: Option<NodeId>,
    pub bed: NodeId,
    pub slope: NodeId,
    pub height: NodeId,
    pub bridge: Option<BridgeRegion>,
}

impl PrintRegion {
    pub fn nodes(&self) -> Vec<NodeId> {
        let mut out = vec![self.shape];
        if let Some(r) = self.region {
            out.push(r);
        }
        if let Some(ex) = self.exclude {
            out.push(ex);
        }
        out.extend([self.bed, self.slope, self.height]);
        if let Some(b) = &self.bridge {
            out.extend([b.span, b.step]);
            for d in &b.dirs {
                out.extend(*d);
            }
        }
        out
    }

    pub fn clipped(&self, g: &mut Graph, r: NodeId) -> PrintRegion {
        let region = Some(match self.region {
            Some(prev) => g.max(prev, r),
            None => r,
        });
        PrintRegion { region, ..self.clone() }
    }

    pub fn excluded(&self, g: &mut Graph, target: NodeId) -> PrintRegion {
        let exclude = Some(match self.exclude {
            Some(prev) => g.min(prev, target),
            None => target,
        });
        PrintRegion { exclude, ..self.clone() }
    }

    pub fn map_nodes(&self, mut f: impl FnMut(NodeId) -> NodeId) -> PrintRegion {
        PrintRegion {
            shape: f(self.shape),
            region: self.region.map(&mut f),
            exclude: self.exclude.map(&mut f),
            bed: f(self.bed),
            slope: f(self.slope),
            height: f(self.height),
            bridge: self.bridge.as_ref().map(|b| BridgeRegion {
                dirs: b.dirs.iter().map(|[x, y]| [f(*x), f(*y)]).collect(),
                span: f(b.span),
                step: f(b.step),
                fail_on_unbridged: b.fail_on_unbridged,
            }),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Value {
    Field(NodeId, Option<Arc<units::Said>>),
    Print(PrintRegion),
    Point([NodeId; 3]),
    Str(String),
    Vec(Arc<Vec<Value>>),
    Data(Data),
    Fn(Callable),
    /// A frame, and the instances it rests on: each `(depth, path)` records the assembly build depth
    /// where `frame-of` created it and the path relative to that assembly, carried through `at`, `select`,
    /// closures, and vectors without mutating arguments or colliding with literal `..` instance names.
    Frame(Xf, Arc<[(usize, String)]>),
    Relation(Arc<RelationValue>),
}

/// An instance that a placement or joint rests on, relative to the assembly that holds it:
/// `up` steps up to an enclosing assembly (0 for the assembly itself), then `path` downward.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Rest {
    pub up: usize,
    pub path: String,
}

/// The empty path denotes the surrounding coordinates. Keep this alongside a
/// frame-of when the result need not move rigidly with that instance. It is
/// not an instance itself and never enters the list of mechanical attachments.
pub(crate) fn with_outer(on: &Arc<[(usize, String)]>, depth: usize) -> Arc<[(usize, String)]> {
    if on.is_empty() || on.iter().any(|(_, path)| path.is_empty()) {
        return on.clone();
    }
    on.iter().cloned().chain([(depth, String::new())]).collect()
}

/// What two frames rest on together (`Value::Frame`), each entry once.
pub(crate) fn rests_both<T: Clone + PartialEq>(a: &Arc<[T]>, b: &Arc<[T]>) -> Arc<[T]> {
    match (a.is_empty(), b.is_empty()) {
        (_, true) => a.clone(),
        (true, false) => b.clone(),
        (false, false) => a.iter().chain(b.iter().filter(|x| !a.contains(x))).cloned().collect(),
    }
}

/// Whether `v` carries (or may return, via a closure) a frame anchored to an instance at a specific assembly depth.
pub(crate) fn value_carries_depth(v: &Value) -> bool {
    match v {
        Value::Frame(_, on) => !on.is_empty(),
        Value::Fn(_) => true,
        Value::Vec(vs) => vs.iter().any(value_carries_depth),
        _ => false,
    }
}

#[derive(Debug)]
pub struct RelationValue {
    pub kind: String,
    pub zone: Option<(String, Zone)>,
    pub claims: Vec<(String, NodeId, NodeId, NodeId, Option<f64>)>,
    pub data: Vec<(String, Value)>,
    pub clauses: Vec<OwnedClause>,
}

impl RelationValue {
    pub fn fields(&self) -> Vec<NodeId> {
        let zone = self.zone.iter().flat_map(|(_, z)| std::iter::once(z.a).chain(z.b));
        let owned = self.clauses.iter().flat_map(|c| c.reads.fields.iter().chain(&c.reads.own_clock).copied());
        zone.chain(self.claims.iter().flat_map(|c| [c.1, c.2, c.3])).chain(owned).collect()
    }
}

#[derive(Clone, Debug)]
pub enum Callable {
    Builtin(String),
    User(String, Arc<FnDef>),
    Closure(Arc<Closure>),
}

#[derive(Debug)]
pub struct Closure {
    pub params: Vec<String>,
    pub rest: bool,
    pub body: Sexp,
    pub env: Vec<(String, Value)>,
    pub file: Arc<str>,
    pub scope: Scope,
    pub(crate) assembly: Option<Arc<str>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Scope {
    pub file: u32,
}

impl Scope {
    pub const STD: Scope = Scope { file: 0 };
}

#[derive(Clone)]
pub(crate) struct Binding {
    pub(crate) file: u32,
    pub(crate) line: u32,
    pub(crate) value: BoundName,
}

#[derive(Clone)]
pub(crate) enum BoundName {
    Param(usize),
    Def(usize),
    Text { param: usize, def: usize },
    Function(Arc<FnDef>),
}

impl Binding {
    pub(crate) fn def(&self) -> Option<usize> {
        match self.value {
            BoundName::Def(i) | BoundName::Text { def: i, .. } => Some(i),
            _ => None,
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct SourceFile {
    pub(crate) span: Option<(f64, f64)>,
    pub(crate) name: Arc<str>,
    pub(crate) path: PathBuf,
    pub(crate) ns: Option<String>,
    pub(crate) dir: PathBuf,
    pub(crate) dir_canon: PathBuf,
    pub(crate) bindings: FastMap<String, Binding>,
    pub(crate) objects: FastMap<String, String>,
    pub(crate) ahead: FastMap<String, u32>,
    pub(crate) declared: HashSet<String>,
    pub(crate) given: Vec<ImportValue>,
    pub(crate) own: FastMap<String, (u32, u32)>,
    pub(crate) built_in_read: FastMap<String, u32>,
    pub(crate) member: Option<family::Member>,
    pub(crate) stem: Option<String>,
    pub(crate) members_read: bool,
}

impl SourceFile {
    pub(crate) fn new(name: Arc<str>, path: PathBuf, ns: Option<String>, dir: PathBuf) -> SourceFile {
        let lookup_dir = if dir.as_os_str().is_empty() { Path::new(".") } else { dir.as_path() };
        let dir_canon = crate::load::real_dir(lookup_dir).unwrap_or_else(|| dir.clone());
        SourceFile { name, path, ns, dir, dir_canon, ..Self::default() }
    }
}

#[derive(Clone)]
pub(crate) struct TolEnd {
    pub(crate) value: f64,
    pub(crate) said: Option<Arc<units::Said>>,
    pub(crate) line: u32,
    pub(crate) col: u32,
}

impl TolEnd {
    pub(crate) fn check(&self, rule: &units::UnitRequirement, name: &str) -> Result<(), String> {
        rule.check(name, &format!("tol bound {}", self.value), self.said.as_ref().is_some_and(|s| s.explicit_when.is_none()), self.value == 0.0)
    }
}

#[derive(Clone)]
pub(crate) struct ImportValue {
    pub(crate) name: String,
    pub(crate) value: f64,
    pub(crate) text: Option<Arc<str>>,
    pub(crate) said: Option<Arc<units::Said>>,
    pub(crate) tol: Option<(f64, f64)>,
    pub(crate) file: Arc<str>,
    pub(crate) line: u32,
    pub(crate) col: u32,
    pub(crate) ends: Vec<TolEnd>,
    pub(crate) requirement: Option<units::UnitRequirement>,
}

impl ImportValue {
    pub(crate) fn error(&self, message: String, line: u32, col: u32) -> InkError {
        InkError { file: self.file.to_string(), line, col, ..InkError::msg(message) }
    }

    pub(crate) fn check_units(&self, rule: &units::UnitRequirement, name: &str) -> R<()> {
        rule.check(name, &format!("the import value {}", self.value), self.said.as_ref().is_some_and(|s| s.explicit_when.is_none()), self.value == 0.0)
            .map_err(|m| self.error(m, self.line, self.col))?;
        for end in &self.ends {
            end.check(rule, name).map_err(|m| self.error(m, end.line, end.col))?;
        }
        Ok(())
    }

    pub(crate) fn fits(&self, q: Quantity, what: &str) -> R<()> {
        let mut units = self.said.iter().map(|s| (s, self.line, self.col)).chain(self.ends.iter().filter_map(|e| Some((e.said.as_ref()?, e.line, e.col))));
        match units.find_map(|(s, line, col)| Some((s.misfit(q, what)?, line, col))) {
            Some((message, line, col)) => Err(self.error(message, line, col)),
            None => Ok(()),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Data {
    pub(crate) root: Arc<serde_json::Value>,
    at: Arc<str>,
}

impl Data {
    pub fn new(v: serde_json::Value) -> Data {
        Data { root: Arc::new(v), at: Arc::from("") }
    }

    pub(crate) fn get(&self, key: &str) -> Option<Data> {
        self.value().get(key)?;
        Some(Data { root: self.root.clone(), at: Arc::from(format!("{}/{}", self.at, key.replace('~', "~0").replace('/', "~1"))) })
    }

    pub(crate) fn nth(&self, i: usize) -> Data {
        Data { root: self.root.clone(), at: Arc::from(format!("{}/{i}", self.at)) }
    }

    pub fn value(&self) -> &serde_json::Value {
        self.root.pointer(&self.at).expect("a place made from the document")
    }
}

pub(crate) fn said(v: &Value) -> Vec<&units::Said> {
    match v {
        Value::Field(_, Some(s)) => vec![s],
        Value::Vec(items) => items.iter().flat_map(said).collect(),
        _ => Vec::new(),
    }
}

impl Value {
    pub fn strings_first(list: &Value) -> Vec<String> {
        let Value::Vec(items) = list else { return Vec::new() };
        items.iter().filter_map(|item| if let Value::Vec(parts) = item { if let Some(Value::Str(s)) = parts.first() { Some(s.to_string()) } else { None } } else { None }).collect()
    }

    pub fn list(items: Vec<Value>) -> Value {
        Value::Vec(Arc::new(items))
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Value::Field(..) => "field",
            Value::Print(..) => "region bounded for empty",
            Value::Point(..) => "point",
            Value::Str(_) => "string",
            Value::Vec(_) => "vec",
            Value::Data(_) => "data",
            Value::Fn(_) => "function",
            Value::Frame(..) => "frame",
            Value::Relation(_) => "relation",
        }
    }

    pub fn fields_into(&self, out: &mut Vec<NodeId>, closures: bool) {
        match self {
            Value::Field(f, _) => out.push(*f),
            Value::Print(p) => out.extend(p.nodes()),
            Value::Point(p) => out.extend(p),
            Value::Vec(items) => items.iter().for_each(|x| x.fields_into(out, closures)),
            Value::Fn(Callable::Closure(c)) if closures => c.env.iter().for_each(|(_, x)| x.fields_into(out, closures)),
            Value::Frame(xf, _) => out.extend(xf.r.iter().flatten().chain(&xf.t)),
            Value::Relation(r) => {
                out.extend(r.fields());
                r.data.iter().for_each(|(_, x)| x.fields_into(out, closures));
            }
            Value::Str(_) | Value::Data(_) | Value::Fn(_) => {}
        }
    }
}

#[derive(Debug)]
pub struct FnDef {
    pub params: Vec<String>,
    pub rest: bool,
    pub body: Sexp,
    pub file: Arc<str>,
    pub scope: Scope,
}

pub fn unnamed_range(name: &str) -> bool {
    name.contains(' ')
}

#[derive(Clone, Debug)]
pub struct TextParam {
    pub name: String,
    pub default: String,
    pub value: String,
    pub chars: Option<String>,
    pub len: Option<(usize, usize)>,
    pub set_at: Option<String>,
}

impl TextParam {
    pub fn refuses(&self, v: &str) -> Option<Refusal> {
        let n = v.chars().count();
        if let Some((lo, hi)) = self.len
            && !(lo..=hi).contains(&n)
        {
            return Some(Refusal::Length { n, lo, hi });
        }
        let allowed = self.chars.as_deref()?;
        let (at, c) = v.chars().enumerate().find(|(_, c)| !allowed.contains(*c))?;
        Some(Refusal::Char { at, c })
    }

    pub(crate) fn refused(&self, v: &str, by: &str) -> Option<String> {
        self.refuses(v).map(|r| format!("{by}: {}", r.said(self, v)))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Refusal {
    Length { n: usize, lo: usize, hi: usize },
    Char { at: usize, c: char },
}

impl Refusal {
    pub fn said(&self, p: &TextParam, v: &str) -> String {
        let v = serde_json::json!(v);
        match *self {
            Refusal::Length { n, lo, hi } => format!("{v} holds {n} characters; {} holds {lo} to {hi}", p.name),
            Refusal::Char { at, c } => format!(
                "{v} holds {} (character {}), which {} does not allow; it allows {}",
                serde_json::json!(c.to_string()),
                at + 1,
                p.name,
                serde_json::json!(p.chars.as_deref().unwrap_or_default())
            ),
        }
    }
}

#[derive(Clone)]
pub struct Param {
    pub name: String,
    pub default: f64,
    pub tol: Option<(f64, f64)>,
}

impl Param {
    pub fn band(&self, value: f64) -> Option<(f64, f64)> {
        let (lo, hi) = self.tol?;
        let (a, b) = (add_rounded(value, lo, false), add_rounded(value, hi, true));
        (a.is_finite() && b.is_finite()).then_some((a, b))
    }

    pub fn outside_band(&self) -> Option<String> {
        let (v, (a, b)) = (self.default, self.band(self.default)?);
        if a <= v && v <= b {
            return None;
        }
        let num = |x: f64| (x * 1e9).round() / 1e9;
        let (a, b, mid) = (num(a), num(b), num(0.5 * a + 0.5 * b));
        let (name, half) = (&self.name, num(0.5 * (b - a)));
        Some(format!(
            "param {name} is {v} with its band {a}..{b}, which excludes {v} (a basic size with a fit's deviations): require and interfere cover the band, but the commands that work at one value (distance, mass, eval, render, mesh) measure {v}, a size no real part has, and say so (outside_band). \
             Write the value as a size in the band, e.g. (param {name} {mid} (tol -{half} {half})), or measure one with --param {name}=V"
        ))
    }
}

fn add_rounded(a: f64, b: f64, up: bool) -> f64 {
    let s = a + b;
    let bb = s - a;
    let err = (a - (s - bb)) + (b - bb);
    match (up, err) {
        (false, e) if e < 0.0 => s.next_down(),
        (true, e) if e > 0.0 => s.next_up(),
        _ => s,
    }
}

pub(crate) fn turn_sin_cos(g: &mut Graph, deg: NodeId) -> [NodeId; 2] {
    let (angle, quadrant) = match g.as_const(deg).filter(|d| d.is_finite()) {
        Some(d) => {
            let r = d % 360.0;
            let q = (r / 90.0).round();
            (g.constant(r - 90.0 * q), q.rem_euclid(4.0) as u8)
        }
        None => (deg, 0),
    };
    let [s, c] = g.turn_components(angle);
    match quadrant {
        0 => [s, c],
        1 => [c, g.neg(s)],
        2 => [g.neg(s), g.neg(c)],
        _ => [g.neg(c), s],
    }
}
