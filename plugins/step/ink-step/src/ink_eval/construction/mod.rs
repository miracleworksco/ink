//! Kernel-first replay. The standalone plugin cannot link ink-lang. Read one
//! target-scoped v1 document at the export pose, then share only SolidCore
//! geometry builders with source replay. Verification still reads the field.

mod shape;

use super::*;
use crate::ink_cli::{InkCtx, common_args, run_ink};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Deserialize)]
struct Record {
    #[serde(skip)]
    placement: Option<Mat4>,
    #[serde(default)]
    assignments: BTreeMap<String, JsonVal>,
    schema_version: u32,
    units: String,
    pose_s: f64,
    #[serde(default)]
    thread_sources: Vec<PathBuf>,
    bodies: Vec<Definition>,
    instances: Vec<Instance>,
    #[serde(default)]
    assemblies: Vec<Assembly>,
}

#[derive(Clone, Deserialize, Serialize)]
enum BodyArgument {
    Number(f64, bool),
    Vector(Vec<BodyArgument>),
    Lambda(Vec<String>, String),
    Unsupported,
    Data(JsonVal),
}

impl BodyArgument {
    fn value(&self) -> Option<Val> {
        Some(match self {
            Self::Number(n, angle) => Val::Num(*n, *angle),
            Self::Vector(items) => Val::Vec(items.iter().map(Self::value).collect::<Option<_>>()?),
            Self::Lambda(params, expr) => Val::Closure(Rc::new(Closure {
                name: String::new(),
                params: params.clone(),
                body: parse_sexp(expr).ok()?,
                env: Rc::new(default_env().ok()?),
                source_file: PathBuf::new(),
            })),
            Self::Unsupported => return None,
            Self::Data(data) => json_to_val(data.clone()),
        })
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Definition {
    #[serde(default)]
    arguments: Option<Vec<BodyArgument>>,
    name: String,
    of: Option<String>,
    file: String,
    shape: JsonVal,
    #[serde(default)]
    belt: Option<JsonVal>,
    #[serde(default)]
    frames: Vec<Frame>,
    #[serde(default)]
    threads: Vec<Thread>,
    threads_error: Option<String>,
    #[serde(default)]
    material: JsonVal,
    #[serde(default)]
    attrs: JsonVal,
    #[serde(default)]
    folded_sheet: bool,
}

#[derive(Clone, Deserialize, Serialize)]
struct Frame {
    name: String,
    local: Mat4,
}

#[derive(Clone, Deserialize, Serialize)]
struct Thread {
    frame: String,
    spec: String,
    metric: Option<Metric>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Metric {
    major_mm: f64,
    pitch_mm: f64,
}

#[derive(Deserialize)]
struct Instance {
    body: String,
    path: String,
    transform: Mat4,
}

#[derive(Deserialize)]
struct Assembly {
    #[serde(default)]
    harness: bool,
    name: String,
    of: Option<String>,
    file: String,
    #[serde(default)]
    frames: Vec<Frame>,
    children: Vec<Child>,
}

#[derive(Clone, Deserialize)]
struct Child {
    name: String,
    child: String,
    transform: Mat4,
}

impl Record {
    // Generated looms are not STEP products. Keep their occurrence paths for the receipt.
    fn omit_wires(&mut self, root: &str, target: &str) -> Vec<String> {
        if !self.assemblies.iter().any(|a| a.harness) {
            return vec![];
        }
        let mut skipped = vec![];
        let by_name: HashMap<_, _> = self.assemblies.iter().map(|a| (a.name.as_str(), a)).collect();
        let mut todo = vec![(root, target.to_string())];
        while let Some((key, path)) = todo.pop() {
            if let Some(a) = by_name.get(key) {
                if a.harness {
                    skipped.push(path);
                    continue;
                }
                for c in &a.children {
                    todo.push((&c.child, format!("{path}/{}", c.name)));
                }
            }
        }
        let harnesses: std::collections::HashSet<_> = self.assemblies.iter().filter(|a| a.harness).map(|a| a.name.clone()).collect();
        for a in &mut self.assemblies {
            a.children.retain(|c| !harnesses.contains(&c.child));
        }
        self.instances.retain(|i| !skipped.iter().any(|p| i.path.strip_prefix(p).is_some_and(|s| s.starts_with('/'))));
        let kept: std::collections::HashSet<_> = self.instances.iter().map(|i| &i.body).collect();
        self.bodies.retain(|b| kept.contains(&b.name));
        skipped.into_iter().map(|p| format!("{LEFT_OUT}{p}")).collect()
    }
}

impl InkEvaluator {
    pub(super) fn params(&self) -> Vec<String> {
        self.param_overrides.iter().map(|(k, v)| format!("{k}={v}")).collect()
    }
    pub(super) fn recorded_frames(&self, key: &str) -> Result<HashMap<String, Mat4>, EvalError> {
        if self.frame_index.0.contains_key(key) {
            return self.frame_index.read(key);
        }
        let mut args = common_args(None, &self.params());
        args.extend(["--construction".into(), "--targets".into(), serde_json::json!([key]).to_string()]);
        let mut doc = run_ink(&InkCtx::default(), "inspect", &self.entry_file, &args).map_err(EvalError::Runtime)?;
        self.read.ink_read(&doc["files"]);
        let record: Record = serde_json::from_value(doc["targets"][0]["construction"].take()).map_err(|e| EvalError::Runtime(e.to_string()))?;
        FrameIndex::new(&record).read(key)
    }
}

/// An unplaced frame-of usually refers to a definition already in the selected
/// tree. Query Ink separately only for definitions outside that tree.
#[derive(Default)]
pub(super) struct FrameIndex(HashMap<String, (Vec<Frame>, Vec<Child>)>);

impl FrameIndex {
    fn new(record: &Record) -> Self {
        let bodies = record.bodies.iter().map(|b| (b.name.clone(), (b.frames.clone(), vec![])));
        let assemblies = record.assemblies.iter().map(|a| (a.name.clone(), (a.frames.clone(), a.children.clone())));
        Self(bodies.chain(assemblies).collect())
    }

    fn read(&self, key: &str) -> Result<HashMap<String, Mat4>, EvalError> {
        let mut frames = HashMap::new();
        let mut stack = vec![(key, String::new(), IDENTITY)];
        while let Some((name, prefix, at)) = stack.pop() {
            let bad = || EvalError::Runtime(format!("missing or invalid construction for {name}"));
            let (local, children) = self.0.get(name).ok_or_else(bad)?;
            for c in children {
                let path = format!("{prefix}{}/", c.name);
                let m = ops::mat_mul(&rigid(&c.transform).ok_or_else(bad)?, &at);
                frames.insert(path.clone(), m);
                stack.push((&c.child, path, m));
            }
            for f in local {
                frames.insert(format!("{prefix}{}", f.name), ops::mat_mul(&rigid(&f.local).ok_or_else(bad)?, &at));
            }
        }
        Ok(frames)
    }
}

// Kernel matrices multiply columns, SolidCore matrices multiply rows.
fn rigid(m: &Mat4) -> Option<Mat4> {
    let t = std::array::from_fn(|i| std::array::from_fn(|j| m[j][i]));
    crate::step_io::is_rigid_isometry(&t).then_some(t)
}

fn label(name: &str, of: Option<&str>) -> String {
    let def = of.unwrap_or(name);
    def.rsplit('.').next().unwrap_or(def).to_owned()
}

fn origin(file: &str) -> String {
    Path::new(file).file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

impl Definition {
    fn definition(&self, scope: &Env) -> Option<Rc<BodyDef>> {
        let mut names = self.of.as_ref().unwrap_or(&self.name).split('.');
        let mut v = scope.get(names.next()?)?;
        for name in names {
            let Val::Module(module) = v else { return None };
            v = module.bindings.get(name)?.clone();
        }
        let Val::BodyDef(def) = v else { return None };
        Some(def)
    }

    fn bind(&self, scope: &Env) -> Option<(Rc<BodyDef>, Vec<Val>)> {
        let def = self.definition(scope)?;
        let mut args = Vec::new();
        if self.of.is_some() {
            args = self.arguments.as_ref()?.iter().map(BodyArgument::value).collect::<Option<_>>()?;
            if args.len() != def.params.len() {
                return None;
            }
        }
        Some((def, args))
    }

    /// All of it but what it is called.
    fn key(&self, ev: &InkEvaluator) -> Option<u128> {
        let (program, mut to) = kept::inputs("body from construction", ev.keeping?)?;
        ev.settings(&mut to);
        to.str(&serde_json::to_string(&Self { name: String::new(), of: None, file: String::new(), ..self.clone() }).ok()?);
        Some(kept::key((program, to)))
    }

    /// The body as another export built it, where one with the solids of these `hands` is kept, else built here.
    fn made(&mut self, ev: &mut InkEvaluator, hands: [bool; 2]) -> Option<EvaluatedBody> {
        if let Some(args) = &self.belt {
            let name = self.name.rsplit('/').next()?.to_string();
            let key = ev.keeping.and_then(|ink| {
                let (program, mut to) = kept::inputs("drive belt", ink)?;
                ev.settings(&mut to);
                to.str(&args.to_string());
                Some(kept::key((program, to)))
            });
            let mut body = if let Some((k, stored)) = key.filter(|_| ev.reuse).and_then(|k| Some((k, kept::body(k, hands)?))) {
                EvaluatedBody::kept(name, k, stored)
            } else {
                let solid = ev.draw_belt(&name, &json_to_val(args.clone()), Path::new(&self.file)).ok()?;
                let mut body = EvaluatedBody { name, solid, color: None, frames: HashMap::new(), pmi: ProductPmi::default(), keep: None };
                body.keep_under(key);
                body
            };
            body.color = parse_color(&json_to_val(self.material["color"].clone()));
            return Some(body);
        }
        let key = self.key(ev);
        if let Some((key, body)) = key.filter(|_| ev.reuse).and_then(|key| Some((key, kept::body(key, hands)?))) {
            return Some(EvaluatedBody::kept(label(&self.name, self.of.as_deref()), key, body));
        }
        let mut body = self.lower(ev)?;
        body.keep_under(key);
        Some(body)
    }

    fn lower(&mut self, ev: &mut InkEvaluator) -> Option<EvaluatedBody> {
        // Preserve the source-aware diagnostic for bad thread annotations.
        if self.threads_error.is_some() {
            return None;
        }
        let value = shape::build(ev, self.shape.take())?;
        let mut pmi = ProductPmi { material: self.material["name"].as_str().map(str::to_owned), ..Default::default() };
        for t in self.threads.drain(..) {
            pmi.threads.push(ThreadPmi {
                feature: t.frame,
                designation: t.spec,
                nominal_diameter_mm: t.metric.as_ref().map(|m| m.major_mm),
                pitch_mm: t.metric.map(|m| m.pitch_mm),
                product: None,
            });
        }
        let mut frames = HashMap::new();
        for frame in self.frames.drain(..) {
            frames.insert(frame.name, rigid(&frame.local)?);
        }
        if let Some(attrs) = self.attrs.as_object() {
            for (k, v) in attrs {
                if matches!(k.as_str(), "tolerance" | "gdt" | "datum" | "datums") {
                    module::pmi_attribute(&mut pmi, k, &json_to_val(v.clone()));
                }
            }
        }
        let color = parse_color(&json_to_val(self.material["color"].clone()));
        let mut body = EvaluatedBody::finish(label(&self.name, self.of.as_deref()), value, color, frames, pmi).ok()?;
        if self.folded_sheet {
            body.solid.provenance.push("sheet-folded".into())
        }
        body.solid.provenance.push("construction-v1".into());
        Some(body)
    }
}

impl InkEvaluator {
    pub(crate) fn replay(&mut self, ctx: &InkCtx, path: &Path, target: Option<&str>, params: &[String], workers: usize, verify: bool) -> Result<ExportScene, EvalError> {
        // Without certification, retain the source evaluator's refusal for
        // calls through aliases. v1 stores only the resolved scalar result.
        let entry = self.read.text(path);
        let unchecked_alias = !verify
            && entry.ok().and_then(|s| parse_sexp(&s).ok()).is_some_and(|forms| {
                forms.iter().any(|f| matches!(f, SExpr::List(items) if matches!(items.as_slice(), [SExpr::Sym(head), SExpr::Sym(_), SExpr::Sym(_)] if head == "def")))
            });
        self.entry_file = path.to_path_buf();
        self.certified = verify;
        let mut warnings = Vec::new();
        if let Some((selected, root, mut record)) = self.record(ctx, path, target, params, unchecked_alias, &mut warnings) {
            let skipped = root.as_ref().map(|key| record.omit_wires(key, &selected)).unwrap_or_default();
            if record.instances.is_empty() {
                return Err(EvalError::Runtime("no exportable parts in the selected wiring".into()));
            }
            if !warnings.is_empty() || unchecked_alias {
                let mut scope = None;
                let mut refused = None;
                for b in &record.bodies {
                    if let Some(inst) = record.instances.iter().find(|i| i.body == b.name)
                        && let Err(e) = self.replay_source(path, &mut scope, b, &inst.path, [true; 2])
                    {
                        refused = Some(e);
                        break;
                    }
                }
                if !warnings.is_empty() {
                    return Err(with_warnings(&warnings, refused));
                }
                if let Some(e) = refused {
                    return Err(e);
                }
            }
            // Older kernels timed a mirrored wheel backwards. Their station records
            // predate the handedness used to solve the belt, so keep checking placement.
            for belt in record.bodies.iter().filter(|b| b.belt.is_some()) {
                let stations = belt.attrs["drive"]["stations"].as_array().into_iter().flatten().filter(|s| s["kind"] != "clamp");
                if stations.clone().all(|s| s["mirrored"].is_boolean()) {
                    continue;
                }
                let Some((stage, _)) = belt.name.rsplit_once('/') else { return Err(EvalError::Runtime(format!("missing stage for {}", belt.name))) };
                // A belt selected on its own has no siblings in the record.
                // Ask for the stage in its own coordinates, so a reflection of
                // the complete stage cannot be mistaken for a flipped wheel.
                let frames = self.recorded_frames(stage)?;
                for station in stations {
                    if let Some(part) = station["part"].as_str() {
                        match frames.get(&format!("{part}/")).map(|m| ops::mat_det3(m) < 0.) {
                            Some(true) => {
                                return Err(EvalError::Refused(Refusal::new(
                                    "drive",
                                    "class-2-drive-mirrored-wheel",
                                    format!("{}: wheel '{part}' is mirrored", belt.name),
                                    "Update Ink to time a mirrored wheel, or mirror the whole stage.",
                                )));
                            }
                            None => return Err(EvalError::Runtime(format!("cannot establish wheel placement for {part}"))),
                            _ => {}
                        }
                    }
                }
            }
            let hands = Self::hands(&record);
            let mut paths = HashMap::new();
            for i in &record.instances {
                paths.entry(&i.body).or_insert(i.path.as_str());
            }
            let mut built = HashMap::new();
            let mut source = None;
            // A probe suggests where to start. Confirm those definitions before
            // spending time on the rest, in an evaluator untouched by the probe.
            let suspects = if root.is_some() && record.bodies.len() > 1 { self.suspects(&record, path, params) } else { Default::default() };
            let (early, remaining): (Vec<_>, Vec<_>) = record.bodies.iter().partition(|b| suspects.contains(&b.name));
            for (defs, jobs) in [(early, 1), (remaining, workers)] {
                let mut batch = self.lower_parallel(defs.iter().copied().cloned().collect(), &hands, params, jobs);
                let mut error = None;
                for b in defs {
                    let Some(slot @ None) = batch.get_mut(&b.name) else { continue };
                    match self.replay_source(path, &mut source, b, paths[&b.name], hands[&b.name]) {
                        Ok(made) => *slot = made,
                        // Prefer a known unsupported operation to a failed boolean.
                        Err(e @ EvalError::Refused(_)) => return Err(e),
                        Err(e) => {
                            error.get_or_insert(e);
                        }
                    }
                }
                if let Some(e) = error {
                    return Err(e);
                }
                built.extend(batch);
            }
            if let Some(mut scene) = self.construct(selected, root, record, built) {
                scene.provenance.extend(skipped);
                return Ok(scene);
            }
        }

        self.source_replay = true;
        self.entry_default = implicit_target(path, params, target, false).map_err(EvalError::Runtime)?;
        let local = self.local_body(path, target);
        if warnings.is_empty() || (local.is_ok() && warnings.first().is_some_and(|m| m.starts_with("ink inspect:"))) {
            return local;
        }
        if let Some(message) = warnings.iter().find(|m| m.contains("-tooth pulley")) {
            return Err(EvalError::Refused(Refusal::new("drive", "class-2-drive-pulley", message.clone(), "Check the pulley profile and belt plane.")));
        }
        Err(with_warnings(&warnings, local.err()))
    }
}

fn with_warnings(warnings: &[String], err: Option<EvalError>) -> EvalError {
    let details = warnings.join("\n");
    match err {
        None => EvalError::Runtime(details),
        Some(EvalError::Runtime(msg)) => EvalError::Runtime(format!("{msg}\n{details}")),
        Some(EvalError::Refused(mut r)) => {
            if r.category != "invalid-attr-threads" {
                r.message = format!("{details}\n{}", r.message);
            }
            EvalError::Refused(r)
        }
    }
}

impl InkEvaluator {
    fn suspects(&self, record: &Record, path: &Path, params: &[String]) -> std::collections::HashSet<String> {
        let mut probe = self.probe_evaluator(params);
        let Ok((env, _, _)) = probe.scope(path) else { return Default::default() };
        record
            .bodies
            .iter()
            .filter_map(|b| {
                let (bd, args) = b.bind(&env)?;
                probe.probe_body(&bd, &args).then(|| b.name.clone())
            })
            .collect()
    }

    #[cfg(test)]
    pub(super) fn preflight(&self, path: &Path, target: Option<&str>, params: &[String]) -> (Vec<String>, std::collections::HashSet<String>) {
        let mut ev = self.probe_evaluator(params);
        let (_, _, record) = ev.record(&InkCtx::default(), path, target, params, false, &mut vec![]).unwrap();
        let suspects = ev.suspects(&record, path, params);
        let first = |name: &str| record.instances.iter().find(|i| i.body == name).unwrap().path.clone();
        (record.bodies.iter().map(|b| first(&b.name)).collect(), suspects.iter().map(|name| first(name)).collect())
    }

    fn replay_source(&mut self, path: &Path, scope: &mut Option<Rc<Env>>, b: &Definition, instance: &str, hands: [bool; 2]) -> Result<Option<EvaluatedBody>, EvalError> {
        if b.belt.is_some() {
            return Ok(None);
        }
        self.source_replay = true;
        if scope.is_none() {
            *scope = Some(self.scope(path)?.0);
        }
        let Some((def, args)) = b.bind(scope.as_ref().unwrap()) else {
            if let Some(member @ ("cable" | "chain" | "cable-chain")) = b.attrs["drive"]["member"].as_str() {
                let mut refusal = Refusal::new("drive", "class-2-drive-member", format!("STEP cannot draw the {member} drive member"), "Export mesh via `ink mesh`.");
                refusal.instance = Some(instance.to_owned());
                return Err(EvalError::Refused(refusal));
            }
            if let Some(def) = b.definition(scope.as_ref().unwrap())
                && let Some(args) = &b.arguments
                && let Some(((param, _), _)) = def.params.iter().zip(args).find(|(_, arg)| arg.value().is_none())
            {
                return Err(EvalError::Refused(Refusal::new(
                    "body",
                    "class-2-body-argument",
                    format!("{instance}: cannot replay argument '{param}' of body '{}'", def.name),
                    "Pass numbers or data instead of a captured function or spatial field.",
                )));
            }
            return Ok(None);
        };
        let at = |e: EvalError| e.at_part(Some(instance), || Site::of("body", &def.name, &def.source_file));
        let mut body = self.placed_body(&def, &args).map_err(at)?;
        if hands.iter().enumerate().any(|(i, needed)| *needed && body.lacks(i == 1)) {
            let key = body.keep.take();
            body = self.eval_body_def(&def, &args).map_err(at)?;
            body.keep_under(key.map(|k| k.key));
        }
        Ok(Some(body))
    }

    fn record(
        &mut self,
        ctx: &InkCtx,
        path: &Path,
        target: Option<&str>,
        params: &[String],
        unchecked_alias: bool,
        warnings: &mut Vec<String>,
    ) -> Option<(String, Option<String>, Record)> {
        let mut args = common_args(None, params);
        args.push("--construction".into());
        if let Some(t) = target {
            args.extend(["--targets".into(), serde_json::json!([t]).to_string()])
        }
        let mut result = run_ink(ctx, "inspect", path, &args).map_err(|err| warnings.push(err)).ok()?;
        self.revision = result["revision"].as_str().map(str::to_owned);
        self.read.ink_read(&result["files"]);
        // Multiple defaults require STEP's local-body disambiguation. Short
        // instance aliases are also resolved by the source-aware fallback.
        let [row] = result["targets"].as_array_mut()?.as_mut_slice() else { return None };
        if row["ok"] != true {
            return None;
        }
        let target = row["target"].as_str()?.to_string();
        let root = row["assembly"].as_str().map(str::to_owned);
        // One part alone is cheap to export again, and is moved to where it stands: only an assembly's are kept.
        if root.is_some() {
            self.keeping = kept::named(&result["program"]).filter(|_| kept::enabled());
        }
        let [row] = result["targets"].as_array_mut()?.as_mut_slice() else { return None };
        // Read warnings first. A non-finite matrix entry serializes as
        // null and prevents decoding the typed geometry. Older kernels
        // omitted the empty list and did not check scalar domains.
        *warnings = serde_json::from_value(row.get_mut("construction")?.get_mut("warnings")?.take()).ok()?;
        self.imports = Arc::new(serde_json::from_value(row["construction"]["imports"].take()).unwrap_or_default());
        if unchecked_alias && root.is_none() {
            return None;
        }
        let mut record: Record = serde_json::from_value(row["construction"].take()).ok()?;
        if root.is_some() && target.contains('/') {
            let mut placement = IDENTITY;
            for (r, key) in placement.iter_mut().zip(["x", "y", "z", "origin"]) {
                let xyz: [f64; 3] = serde_json::from_value(row["placement"][key].take()).ok()?;
                r[..3].copy_from_slice(&xyz);
            }
            record.placement = Some(placement);
        }
        self.frame_index = Arc::new(FrameIndex::new(&record));
        if record.schema_version != 1 || record.units != "mm" || record.pose_s != self.moment() || record.instances.is_empty() {
            return None;
        }
        // Shadows must also rewrite absolute imports through intermediate files.
        self.loaded_files.extend(record.thread_sources.iter().map(|p| p.canonicalize()).collect::<Result<Vec<_>, _>>().ok()?);
        Some((target, root, record))
    }

    /// Which hands each body is placed in: as drawn, mirrored.
    fn hands(record: &Record) -> HashMap<String, [bool; 2]> {
        let mut hands: HashMap<String, [bool; 2]> = HashMap::new();
        for i in &record.instances {
            hands.entry(i.body.clone()).or_default()[usize::from(ops::mat_det3(&i.transform) < 0.0)] = true;
        }
        hands
    }

    /// Builds `defs` side by side: each depends only on its own definition and this evaluator's
    /// settings. One whose worker did not return it is built here.
    fn lower_parallel(&mut self, defs: Vec<Definition>, hands: &HashMap<String, [bool; 2]>, params: &[String], workers: usize) -> HashMap<String, Option<EvaluatedBody>> {
        let next = AtomicUsize::new(0);
        let of = |def: &Definition| hands.get(&def.name).copied().unwrap_or([true; 2]);
        let mut slots: Vec<Mutex<Option<Option<prebuild::Built>>>> = defs.iter().map(|_| Mutex::new(None)).collect();
        if workers > 1 && defs.len() > 1 {
            let (thread_mode, entry_file, freeform, certified, keeping, reuse) =
                (self.thread_mode.clone(), self.entry_file.clone(), self.freeform, self.certified, self.keeping, self.reuse);
            let read = &self.read;
            let files = Mutex::new(BTreeSet::new());
            let imports = self.imports.clone();
            let frame_index = self.frame_index.clone();
            let routed_cache = self.routed_cache.clone();
            let ranges = self.ranges.clone();
            std::thread::scope(|s| {
                let work = || {
                    let Ok(mut ev) = InkEvaluator::new(&thread_mode, params) else { return };
                    ev.read = Arc::clone(read);
                    (ev.entry_file, ev.freeform, ev.certified, ev.keeping, ev.reuse) = (entry_file.clone(), freeform, certified, keeping, reuse);
                    ev.imports = imports.clone();
                    ev.frame_index = frame_index.clone();
                    ev.routed_cache = routed_cache.clone();
                    ev.ranges = ranges.clone();
                    let mut scope = None;
                    while let Some((def, slot)) = {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        defs.get(i).zip(slots.get(i))
                    } {
                        // A body that cannot be sent leaves its slot empty.
                        ev.source_replay = false;
                        let body = def.clone().made(&mut ev, of(def)).or_else(|| ev.replay_source(&entry_file, &mut scope, def, &def.name, of(def)).ok().flatten());
                        let built = match body {
                            None => Some(None),
                            Some(body) => prebuild::Built::of(body, ev.source_replay, std::mem::take(&mut ev.openings)).map(Some),
                        };
                        *slot.lock().unwrap_or_else(|e| e.into_inner()) = built;
                    }
                    files.lock().unwrap_or_else(|e| e.into_inner()).extend(ev.loaded_files);
                };
                // A helper the system will not start, or that panics, leaves its bodies to this thread.
                let helpers: Vec<_> = (0..workers.min(defs.len())).map_while(|_| std::thread::Builder::new().stack_size(crate::REPLAY_STACK).spawn_scoped(s, work).ok()).collect();
                helpers.into_iter().for_each(|h| drop(h.join()));
            });
            self.loaded_files.extend(files.into_inner().unwrap_or_else(|e| e.into_inner()));
        }
        defs.into_iter()
            .zip(slots.drain(..))
            .map(|(mut def, slot)| {
                let sent = slot.into_inner().unwrap_or_else(|e| e.into_inner());
                (
                    def.name.clone(),
                    match sent {
                        None => def.made(self, of(&def)),
                        Some(built) => built.map(|b| {
                            self.source_replay |= b.source_replay;
                            self.openings.extend_from_slice(&b.openings);
                            b.received()
                        }),
                    },
                )
            })
            .collect()
    }

    fn construct(&mut self, target: String, root: Option<String>, record: Record, mut lowered: HashMap<String, Option<EvaluatedBody>>) -> Option<ExportScene> {
        let mut assigned = record.assignments;
        assigned.extend(self.param_overrides.iter().map(|(k, v)| (k.clone(), JsonVal::from(*v))));
        let origin = |key: &str, file: &str| {
            let mut result = origin(file);
            if let Some((ns, _)) = key.rsplit_once('.') {
                let labels: Vec<_> = assigned
                    .iter()
                    .filter_map(|(k, v)| {
                        let (module, param) = k.rsplit_once('.')?;
                        (module == ns).then(|| format!("{param} {}", module::param_text(&json_to_val(v.clone()))))
                    })
                    .collect();
                if !labels.is_empty() {
                    result.push_str(&format!("({})", labels.join(") (")));
                }
            }
            result
        };
        let mut built = HashMap::new();
        let mut threads = Vec::new();
        for b in &record.bodies {
            if !b.material.is_null() {
                self.materials.insert(b.name.clone(), b.material.clone());
            }
            let (key, file) = (b.name.clone(), origin(&b.name, &b.file));
            if let Some(body) = lowered.remove(&key).flatten() {
                threads.extend_from_slice(&body.solid.threads);
                built.insert(key, (file, body));
            }
        }
        if root.is_none() {
            let [item] = record.instances.as_slice() else { return None };
            let (_, mut body) = built.remove(&item.body)?;
            let world = rigid(&item.transform)?;
            if world != IDENTITY {
                let Val::Solid(s) = transform_val(Val::Solid(body.solid), &world).ok()? else { return None };
                body.solid = s;
            }
            let mut scene = self.build_single_body_scene(body).ok()?;
            scene.target = Some(target);
            return Some(scene);
        }
        if record.instances.iter().any(|i| !built.contains_key(&i.body)) {
            return None;
        }
        let mut assemblies = record.assemblies;
        for a in &mut assemblies {
            a.file = origin(&a.name, &a.file);
        }
        let mut tree = Tree { bodies: built, assemblies: assemblies.into_iter().map(|a| (a.name.clone(), a)).collect(), cache: HashMap::new(), products: vec![] };
        let root = root?;
        let reflection = ops::mat_mirror_axis(0).ok()?;
        let (mirrored, root_world) = split_handedness(&record.placement.unwrap_or(IDENTITY), false, &reflection);
        let mut root_idx = tree.product(&root, mirrored)?;
        let mut instance_targets = Vec::new();
        for item in record.instances {
            let suffix = item.path.strip_prefix(&target)?.strip_prefix('/')?;
            let (idx, relative) = tree.occurrence(root_idx, suffix)?;
            let world = rigid(&item.transform)?;
            let product_world = if ops::mat_det3(&relative) < 0. {
                return None;
            } else if tree.cache.get(&(item.body.clone(), true)) == Some(&idx) {
                ops::mat_mul(&reflection, &world)
            } else if tree.cache.get(&(item.body, false)) == Some(&idx) {
                world
            } else {
                return None;
            };
            let expected = ops::mat_mul(&relative, &root_world);
            if expected.iter().flatten().zip(product_world.iter().flatten()).any(|(a, b)| (a - b).abs() > 1e-8) {
                return None;
            }
            instance_targets.push((item.path, idx, product_world));
        }
        if let Some((parent, inst)) = target.rsplit_once('/') {
            let name = format!("{}_{inst}", parent.split('/').next()?);
            tree.products.push(SceneProduct::placed(name, root_idx, root_world, inst.to_string()));
            root_idx = tree.products.len() - 1;
        }
        name_apart(&mut tree.products, root_idx);
        let provenance = tree.products.iter().flat_map(|p| p.provenance.iter().cloned()).collect();
        Some(ExportScene {
            root_name: tree.products[root_idx].name.clone(),
            products: tree.products,
            is_assembly: true,
            root_idx,
            instance_targets,
            provenance,
            threads,
            loaded_files: self.loaded_files.clone(),
            openings: self.opening_calls(),
            target: Some(target),
        })
    }
}

struct Tree {
    bodies: HashMap<String, (String, EvaluatedBody)>,
    assemblies: HashMap<String, Assembly>,
    cache: HashMap<(String, bool), usize>,
    products: Vec<SceneProduct>,
}

impl Tree {
    fn product(&mut self, key: &str, mirrored: bool) -> Option<usize> {
        let id = (key.to_string(), mirrored);
        if let Some(&idx) = self.cache.get(&id) {
            return Some(idx);
        }
        let reflection = ops::mat_mirror_axis(0).ok()?;
        let product = if let Some((origin, b)) = self.bodies.get(key) {
            b.product(origin.clone(), mirrored.then_some(&reflection)).ok()?
        } else {
            let a = self.assemblies.remove(key)?;
            let mut name = label(&a.name, a.of.as_deref());
            if mirrored {
                name.push_str("_mirrored");
            }
            let mut children = vec![];
            for child in &a.children {
                let (left, m) = split_handedness(&rigid(&child.transform)?, mirrored, &reflection);
                children.push((self.product(&child.child, left)?, m, child.name.clone()));
            }
            let origin = a.file.clone();
            self.assemblies.insert(key.to_string(), a);
            SceneProduct { name, origin, bodies: vec![], keep: None, children, pmi: ProductPmi::default(), provenance: vec![] }
        };
        let idx = self.products.len();
        self.cache.insert(id, idx);
        self.products.push(product);
        Some(idx)
    }

    fn occurrence(&self, mut idx: usize, suffix: &str) -> Option<(usize, Mat4)> {
        let mut world = IDENTITY;
        for segment in suffix.split('/') {
            let (next, local, _) = self.products[idx].children.iter().find(|(_, _, name)| name == segment)?;
            idx = *next;
            world = ops::mat_mul(local, &world);
        }
        Some((idx, world))
    }
}
