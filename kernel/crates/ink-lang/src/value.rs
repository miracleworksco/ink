use crate::graph::{Graph, NodeId};
use crate::sexp::Sexp;
use crate::{InkError, OwnedClause, Quantity, R, Xf, family, units};
use ink_core::save::{Loader, Save, Saver};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::{FxMap, Zone};

ink_core::saved! {
#[derive(Clone, Debug)]
pub struct BridgeRegion {
    pub dirs: Vec<[NodeId; 2]>,
    pub span: NodeId,
    pub step: NodeId,
    pub fail_on_unbridged: bool,
}
}

ink_core::saved! {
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

ink_core::saved! {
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
}

ink_core::saved! {
/// An instance that a placement or joint rests on, relative to the assembly that holds it:
/// `up` steps up to an enclosing assembly (0 for the assembly itself), then `path` downward.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Rest {
    pub up: usize,
    pub path: String,
}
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

ink_core::saved! {
#[derive(Debug)]
pub struct RelationValue {
    pub kind: String,
    pub zone: Option<(String, Zone)>,
    pub claims: Vec<(String, NodeId, NodeId, NodeId, (Option<f64>, bool))>,
    pub data: Vec<(String, Value)>,
    pub clauses: Vec<OwnedClause>,
}
}

impl RelationValue {
    pub fn fields(&self) -> Vec<NodeId> {
        let zone = self.zone.iter().flat_map(|(_, z)| std::iter::once(z.a).chain(z.b));
        let owned = self.clauses.iter().flat_map(|c| c.reads.fields.iter().chain(&c.reads.own_clock).copied());
        zone.chain(self.claims.iter().flat_map(|c| [c.1, c.2, c.3])).chain(owned).collect()
    }
}

ink_core::saved! {
#[derive(Clone, Debug)]
pub enum Callable {
    Builtin(String),
    User(String, Arc<FnDef>),
    Closure(Arc<Closure>),
}
}

ink_core::saved! {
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
}

ink_core::saved! {
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Scope {
    pub file: u32,
}
}

impl Scope {
    pub const STD: Scope = Scope { file: 0 };
}

ink_core::saved! {
#[derive(Clone)]
pub(crate) struct Binding {
    pub(crate) file: u32,
    pub(crate) line: u32,
    pub(crate) value: BoundName,
}
}

ink_core::saved! {
#[derive(Clone)]
pub(crate) enum BoundName {
    Param(usize),
    Def(usize),
    Text { param: usize, def: usize },
    Function(Arc<FnDef>),
}
}

impl Binding {
    pub(crate) fn def(&self) -> Option<usize> {
        match self.value {
            BoundName::Def(i) | BoundName::Text { def: i, .. } => Some(i),
            _ => None,
        }
    }
}

ink_core::saved! {
#[derive(Clone, Default)]
pub(crate) struct SourceFile {
    pub(crate) span: Option<(f64, f64)>,
    /// The least span holding those of what it imports, and of what they do.
    pub(crate) imported_span: Option<(f64, f64)>,
    pub(crate) name: Arc<str>,
    pub(crate) path: PathBuf,
    pub(crate) ns: Option<String>,
    pub(crate) dir: PathBuf,
    pub(crate) dir_canon: PathBuf,
    pub(crate) bindings: FxMap<String, Binding>,
    pub(crate) objects: FxMap<String, String>,
    pub(crate) ahead: FxMap<String, u32>,
    pub(crate) declared: HashSet<String>,
    pub(crate) given: Vec<ImportValue>,
    pub(crate) own: FxMap<String, (u32, u32)>,
    pub(crate) built_in_read: FxMap<String, u32>,
    pub(crate) member: Option<family::Member>,
    pub(crate) stem: Option<String>,
    pub(crate) members_read: bool,
}
}

impl SourceFile {
    pub(crate) fn new(name: Arc<str>, path: PathBuf, ns: Option<String>, dir: PathBuf) -> SourceFile {
        let lookup_dir = if dir.as_os_str().is_empty() { Path::new(".") } else { dir.as_path() };
        let dir_canon = crate::load::real_dir(lookup_dir).unwrap_or_else(|| dir.clone());
        SourceFile { name, path, ns, dir, dir_canon, ..Self::default() }
    }
}

ink_core::saved! {
#[derive(Clone)]
pub(crate) struct TolEnd {
    pub(crate) value: f64,
    /// It as written, where a fraction carries it.
    pub(crate) exact: Option<ink_core::exact::Ratio>,
    pub(crate) said: Option<Arc<units::Said>>,
    pub(crate) line: u32,
    pub(crate) col: u32,
}
}

impl TolEnd {
    pub(crate) fn check(&self, rule: &units::UnitRequirement, name: &str) -> Result<(), String> {
        rule.check(name, &format!("tol bound {}", self.value), self.said.as_ref().is_some_and(|s| s.explicit_when.is_none()), self.value == 0.0)
    }
}

ink_core::saved! {
#[derive(Clone)]
pub(crate) struct ImportValue {
    pub(crate) name: String,
    pub(crate) value: f64,
    /// It as written, where a fraction carries it.
    pub(crate) exact: Option<ink_core::exact::Ratio>,
    pub(crate) text: Option<Arc<str>>,
    pub(crate) said: Option<Arc<units::Said>>,
    pub(crate) tol: Option<(f64, f64)>,
    pub(crate) file: Arc<str>,
    pub(crate) line: u32,
    pub(crate) col: u32,
    pub(crate) ends: Vec<TolEnd>,
    pub(crate) requirement: Option<units::UnitRequirement>,
    /// The params it was worked out from (`load_reads`).
    pub(crate) reads: crate::load_reads::ReadSet,
}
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

#[derive(Clone)]
pub struct Data(DataRepr);

#[derive(Clone)]
enum DataRepr {
    Eager { root: Arc<serde_json::Value>, at: Arc<str> },
    Lazy(Arc<LazyJson>),
}

type LazyIndex = crate::FxMap<Box<str>, (usize, usize, usize)>;

/// Made where it is first asked for.
type Index = Arc<std::sync::OnceLock<Option<LazyIndex>>>;

/// A place while anything holds it, and its index as long as the file is held: what a thousand parts each look one
/// record up in is read through once.
type Places = Arc<std::sync::Mutex<crate::FxMap<usize, (std::sync::Weak<LazyJson>, Index)>>>;

struct LazyJson {
    bytes: Arc<[u8]>,
    start: usize,
    end: usize,
    /// Immediate keys of this JSON object (None if unindexable, e.g. escaped key, which falls back to `parsed`).
    index: Index,
    /// Materialized `serde_json::Value` if `value()` is ever requested for this slice.
    parsed: std::sync::OnceLock<serde_json::Value>,
    /// The places asked for in this file, by where they start: each indexed and read once, however often it is asked
    /// for, so what they take is bounded by the file.
    places: Places,
}

/// A record as JSON, written once however many hold a place in it.
impl Save for Data {
    fn save(&self, w: &mut Saver) {
        match &self.0 {
            DataRepr::Eager { root, at } => {
                false.save(w);
                w.share(root, |v, w| w.bytes(&serde_json::to_vec(v).expect("JSON")));
                at.save(w);
            }
            DataRepr::Lazy(lazy) => {
                true.save(w);
                let child = lazy.places.lock().unwrap_or_else(|e| e.into_inner()).get(&lazy.start).is_some_and(|p| p.0.as_ptr() == Arc::as_ptr(lazy));
                child.save(w);
                w.share(lazy, |l, w| {
                    let LazyJson { bytes, start, end, index: _, parsed: _, places } = l;
                    w.share(bytes, |_, w| {
                        w.blobs.len().save(w);
                        w.blobs.push(bytes.clone());
                    });
                    ink_core::saved!(to w; start, end);
                    w.share(places, |_, _| {});
                });
            }
        }
    }
    fn load(r: &mut Loader) -> Option<Data> {
        if !bool::load(r)? {
            let root = r.share(|r| serde_json::from_slice(r.bytes()?).ok().map(Arc::new))?;
            return Some(Data(DataRepr::Eager { root, at: Save::load(r)? }));
        }
        let child = bool::load(r)?;
        let lazy = r.share(|r| {
            let bytes: Arc<[u8]> = r.share(|r| usize::load(r).and_then(|i| r.blob(i)))?;
            let (start, end) = <(usize, usize)>::load(r)?;
            let places = r.share(|_| Some(Places::default()))?;
            bytes.get(start..end)?;
            Some(Arc::new(LazyJson { bytes, start, end, index: Default::default(), parsed: Default::default(), places }))
        })?;
        if child {
            lazy.places.lock().unwrap_or_else(|e| e.into_inner()).insert(lazy.start, (Arc::downgrade(&lazy), lazy.index.clone()));
        }
        Some(Data(DataRepr::Lazy(lazy)))
    }
}

impl std::fmt::Debug for Data {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            DataRepr::Eager { root, at } => f.debug_struct("Data").field("root", root).field("at", at).finish(),
            DataRepr::Lazy(_) => f.debug_struct("Data").field("root", self.value()).field("at", &"").finish(),
        }
    }
}

/// Minimum JSON byte slice size to keep lazy instead of eagerly building a `serde_json::Value`.
const LAZY_JSON_MIN_BYTES: usize = 8 * 1024;
/// Minimum nested object byte slice size to stay lazy when accessed via `Data::get`.
const LAZY_CHILD_MIN_BYTES: usize = 4 * 1024;
/// Match `serde_json`'s default recursion limit.
const JSON_MAX_DEPTH: usize = 128;

impl Data {
    pub fn new(v: serde_json::Value) -> Data {
        Data(DataRepr::Eager { root: Arc::new(v), at: Arc::from("") })
    }

    /// Parses JSON bytes, keeping large root objects lazy so catalog lookups only materialize
    /// the sub-records actually read. Falls back to `serde_json::from_slice` on any syntax error
    /// or edge case so diagnostics and semantics match `serde_json` exactly.
    pub(crate) fn from_json_bytes(bytes: Arc<[u8]>) -> Result<Data, serde_json::Error> {
        if bytes.len() >= LAZY_JSON_MIN_BYTES
            && let Some((start, end, index)) = validate_and_index_root(&bytes)
        {
            let lock = Index::default();
            let _ = lock.set(Some(index));
            return Ok(Data(DataRepr::Lazy(Arc::new(LazyJson { bytes, start, end, index: lock, parsed: std::sync::OnceLock::new(), places: Places::default() }))));
        }
        let v: serde_json::Value = serde_json::from_slice(&bytes)?;
        Ok(Data::new(v))
    }

    pub(crate) fn is_object(&self) -> bool {
        match &self.0 {
            DataRepr::Eager { .. } => self.value().is_object(),
            DataRepr::Lazy(lazy) => lazy.bytes.get(lazy.start) == Some(&b'{'),
        }
    }

    #[cfg(test)]
    pub(crate) fn same_place(&self, other: &Self) -> bool {
        matches!((&self.0, &other.0), (DataRepr::Lazy(a), DataRepr::Lazy(b)) if Arc::ptr_eq(a, b))
    }

    /// Where its index stands, made if it was not.
    #[cfg(test)]
    pub(crate) fn index_at(&self) -> Option<usize> {
        let DataRepr::Lazy(l) = &self.0 else { return None };
        l.index().map(|i| std::ptr::from_ref(i) as usize)
    }

    #[cfg(test)]
    pub(crate) fn same_backing(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (DataRepr::Eager { root: a, .. }, DataRepr::Eager { root: b, .. }) => Arc::ptr_eq(a, b),
            (DataRepr::Lazy(a), DataRepr::Lazy(b)) => Arc::ptr_eq(&a.bytes, &b.bytes),
            _ => false,
        }
    }

    pub(crate) fn keys(&self) -> Vec<String> {
        match &self.0 {
            DataRepr::Eager { .. } => self.value().as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default(),
            DataRepr::Lazy(lazy) => match lazy.index() {
                Some(map) => {
                    let mut ks: Vec<(usize, &str)> = map.iter().map(|(k, &(ord, _, _))| (ord, k.as_ref())).collect();
                    ks.sort_unstable_by_key(|&(ord, _)| ord);
                    ks.into_iter().map(|(_, k)| k.to_string()).collect()
                }
                None => self.value().as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default(),
            },
        }
    }

    /// Whether it is a record with this entry.
    pub fn has(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    pub(crate) fn get(&self, key: &str) -> Option<Data> {
        match &self.0 {
            DataRepr::Eager { root, at } => {
                self.value().get(key)?;
                Some(Data(DataRepr::Eager { root: root.clone(), at: Arc::from(format!("{at}/{}", key.replace('~', "~0").replace('/', "~1"))) }))
            }
            DataRepr::Lazy(lazy) => {
                let Some(index) = lazy.index() else {
                    let v = lazy.materialize().get(key)?;
                    return Some(Data::new(v.clone()));
                };
                let &(_, vs, ve) = index.get(key)?;
                if ve - vs >= LAZY_CHILD_MIN_BYTES && lazy.bytes.get(vs) == Some(&b'{') {
                    let mut places = lazy.places.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(place) = places.get(&vs).and_then(|p| p.0.upgrade()) {
                        return Some(Data(DataRepr::Lazy(place)));
                    }
                    let index = places.get(&vs).map(|p| p.1.clone()).unwrap_or_default();
                    let place =
                        Arc::new(LazyJson { bytes: lazy.bytes.clone(), start: vs, end: ve, index: index.clone(), parsed: std::sync::OnceLock::new(), places: lazy.places.clone() });
                    places.insert(vs, (Arc::downgrade(&place), index));
                    return Some(Data(DataRepr::Lazy(place)));
                }
                let v: serde_json::Value = serde_json::from_slice(&lazy.bytes[vs..ve]).expect("validated JSON slice");
                Some(Data::new(v))
            }
        }
    }

    /// The document it is a place in, where that is read whole: else it is a file's, held once.
    pub(crate) fn root(&self) -> Option<&Arc<serde_json::Value>> {
        match &self.0 {
            DataRepr::Eager { root, .. } => Some(root),
            DataRepr::Lazy(_) => None,
        }
    }

    pub(crate) fn nth(&self, i: usize) -> Data {
        match &self.0 {
            DataRepr::Eager { root, at } => Data(DataRepr::Eager { root: root.clone(), at: Arc::from(format!("{at}/{i}")) }),
            DataRepr::Lazy(lazy) => {
                let v = lazy.materialize().get(i).cloned().expect("a place made from the document");
                Data::new(v)
            }
        }
    }

    pub fn value(&self) -> &serde_json::Value {
        match &self.0 {
            DataRepr::Eager { root, at } => root.pointer(at).expect("a place made from the document"),
            DataRepr::Lazy(lazy) => lazy.materialize(),
        }
    }
}

impl LazyJson {
    fn index(&self) -> Option<&LazyIndex> {
        self.index.get_or_init(|| index_validated_object(&self.bytes, self.start, self.end)).as_ref()
    }

    fn materialize(&self) -> &serde_json::Value {
        self.parsed.get_or_init(|| serde_json::from_slice(&self.bytes[self.start..self.end]).expect("validated JSON slice"))
    }
}

struct JsonScanner<'a> {
    src: &'a str,
    b: &'a [u8],
    i: usize,
    depth: usize,
}

impl<'a> JsonScanner<'a> {
    #[inline]
    fn skip_ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\r' | b'\n') {
            self.i += 1;
        }
    }

    #[inline]
    fn hex4(&mut self) -> Option<u16> {
        let s = self.b.get(self.i..self.i + 4)?;
        let mut v = 0u16;
        for &c in s {
            let d = match c {
                b'0'..=b'9' => (c - b'0') as u16,
                b'a'..=b'f' => (c - b'a' + 10) as u16,
                b'A'..=b'F' => (c - b'A' + 10) as u16,
                _ => return None,
            };
            v = (v << 4) | d;
        }
        self.i += 4;
        Some(v)
    }

    /// Scans and strictly validates a JSON string. Returns `(inner_start, inner_end, had_escape)`.
    fn scan_string(&mut self) -> Option<(usize, usize, bool)> {
        if *self.b.get(self.i)? != b'"' {
            return None;
        }
        self.i += 1;
        let start = self.i;
        let mut escaped = false;
        while self.i < self.b.len() {
            let c = self.b[self.i];
            if c == b'"' {
                let end = self.i;
                self.i += 1;
                return Some((start, end, escaped));
            }
            if c < 0x20 {
                return None;
            }
            if c == b'\\' {
                escaped = true;
                self.i += 1;
                match *self.b.get(self.i)? {
                    b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => self.i += 1,
                    b'u' => {
                        self.i += 1;
                        let u = self.hex4()?;
                        if (0xD800..=0xDBFF).contains(&u) {
                            if self.b.get(self.i..self.i + 2) != Some(b"\\u") {
                                return None;
                            }
                            self.i += 2;
                            let lo = self.hex4()?;
                            if !(0xDC00..=0xDFFF).contains(&lo) {
                                return None;
                            }
                        } else if (0xDC00..=0xDFFF).contains(&u) {
                            return None;
                        }
                    }
                    _ => return None,
                }
            } else {
                self.i += 1;
            }
        }
        None
    }

    fn scan_number(&mut self) -> Option<()> {
        if self.b.get(self.i) == Some(&b'-') {
            self.i += 1;
        }
        let int_start = self.i;
        match *self.b.get(self.i)? {
            b'0' => {
                self.i += 1;
                if self.b.get(self.i).is_some_and(u8::is_ascii_digit) {
                    return None;
                }
            }
            b'1'..=b'9' => {
                self.i += 1;
                while self.i < self.b.len() && self.b[self.i].is_ascii_digit() {
                    self.i += 1;
                }
                if self.i - int_start > 300 {
                    return None;
                }
            }
            _ => return None,
        }
        if self.b.get(self.i) == Some(&b'.') {
            self.i += 1;
            if !self.b.get(self.i).is_some_and(u8::is_ascii_digit) {
                return None;
            }
            while self.i < self.b.len() && self.b[self.i].is_ascii_digit() {
                self.i += 1;
            }
        }
        if matches!(self.b.get(self.i), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.b.get(self.i), Some(b'+' | b'-')) {
                self.i += 1;
            }
            if !self.b.get(self.i).is_some_and(u8::is_ascii_digit) {
                return None;
            }
            let mut exp: u32 = 0;
            while self.i < self.b.len() && self.b[self.i].is_ascii_digit() {
                exp = exp.saturating_mul(10).saturating_add((self.b[self.i] - b'0') as u32);
                self.i += 1;
            }
            if exp > 300 {
                return None;
            }
        }
        Some(())
    }

    fn scan_value(&mut self) -> Option<()> {
        match *self.b.get(self.i)? {
            b'"' => {
                self.scan_string()?;
                Some(())
            }
            b'{' => {
                self.scan_object(false)?;
                Some(())
            }
            b'[' => self.scan_array(),
            b't' => {
                if self.b.get(self.i..self.i + 4) == Some(b"true") {
                    self.i += 4;
                    Some(())
                } else {
                    None
                }
            }
            b'f' => {
                if self.b.get(self.i..self.i + 5) == Some(b"false") {
                    self.i += 5;
                    Some(())
                } else {
                    None
                }
            }
            b'n' => {
                if self.b.get(self.i..self.i + 4) == Some(b"null") {
                    self.i += 4;
                    Some(())
                } else {
                    None
                }
            }
            b'-' | b'0'..=b'9' => self.scan_number(),
            _ => None,
        }
    }

    fn scan_array(&mut self) -> Option<()> {
        self.depth += 1;
        if self.depth > JSON_MAX_DEPTH {
            return None;
        }
        self.i += 1;
        self.skip_ws();
        if self.b.get(self.i) == Some(&b']') {
            self.i += 1;
            self.depth -= 1;
            return Some(());
        }
        loop {
            self.scan_value()?;
            self.skip_ws();
            match *self.b.get(self.i)? {
                b',' => {
                    self.i += 1;
                    self.skip_ws();
                }
                b']' => {
                    self.i += 1;
                    self.depth -= 1;
                    return Some(());
                }
                _ => return None,
            }
        }
    }

    fn scan_object(&mut self, collect: bool) -> Option<LazyIndex> {
        self.depth += 1;
        if self.depth > JSON_MAX_DEPTH {
            return None;
        }
        self.i += 1;
        let mut map = LazyIndex::default();
        self.skip_ws();
        if self.b.get(self.i) == Some(&b'}') {
            self.i += 1;
            self.depth -= 1;
            return Some(map);
        }
        loop {
            let (ks, ke, escaped) = self.scan_string()?;
            if collect && escaped {
                return None;
            }
            self.skip_ws();
            if *self.b.get(self.i)? != b':' {
                return None;
            }
            self.i += 1;
            self.skip_ws();
            let vs = self.i;
            self.scan_value()?;
            let ve = self.i;
            if collect {
                let ord = map.len();
                let key = &self.src[ks..ke];
                if let Some(slot) = map.get_mut(key) {
                    slot.1 = vs;
                    slot.2 = ve;
                } else {
                    map.insert(Box::from(key), (ord, vs, ve));
                }
            }
            self.skip_ws();
            match *self.b.get(self.i)? {
                b',' => {
                    self.i += 1;
                    self.skip_ws();
                }
                b'}' => {
                    self.i += 1;
                    self.depth -= 1;
                    return Some(map);
                }
                _ => return None,
            }
        }
    }
}

fn validate_and_index_root(bytes: &[u8]) -> Option<(usize, usize, LazyIndex)> {
    let src = std::str::from_utf8(bytes).ok()?;
    let mut sc = JsonScanner { src, b: bytes, i: 0, depth: 0 };
    sc.skip_ws();
    let start = sc.i;
    if sc.b.get(start) != Some(&b'{') {
        return None;
    }
    let map = sc.scan_object(true)?;
    let end = sc.i;
    sc.skip_ws();
    if sc.i != bytes.len() {
        return None;
    }
    Some((start, end, map))
}

fn index_validated_object(bytes: &[u8], start: usize, end: usize) -> Option<LazyIndex> {
    let slice = bytes.get(start..end)?;
    let src = std::str::from_utf8(slice).ok()?;
    let mut sc = JsonScanner { src, b: slice, i: 0, depth: 0 };
    if sc.b.first() != Some(&b'{') {
        return None;
    }
    let mut map = sc.scan_object(true)?;
    for (_, s, e) in map.values_mut() {
        *s += start;
        *e += start;
    }
    Some(map)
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

ink_core::saved! {
#[derive(Debug)]
pub struct FnDef {
    pub params: Vec<String>,
    pub rest: bool,
    pub body: Sexp,
    pub file: Arc<str>,
    pub scope: Scope,
}
}

pub fn unnamed_range(name: &str) -> bool {
    name.contains(' ')
}

ink_core::saved! {
#[derive(Clone, Debug)]
pub struct TextParam {
    pub name: String,
    pub default: String,
    pub value: String,
    pub chars: Option<String>,
    pub len: Option<(usize, usize)>,
    pub set_at: Option<String>,
}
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

ink_core::saved! {
#[derive(Clone, Debug, PartialEq)]
pub enum Refusal {
    Length { n: usize, lo: usize, hi: usize },
    Char { at: usize, c: char },
}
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

ink_core::saved! {
#[derive(Clone)]
pub struct Param {
    pub name: String,
    pub default: f64,
    pub tol: Option<(f64, f64)>,
}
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
