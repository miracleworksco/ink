//! Loading Ink files: imports, catalog family members, top-level forms, and `(body ...)` defs.

use super::*;

type Member = (String, JsonVal);

/// Arguments on the first import, and the values actually set after CLI overrides.
#[derive(Default)]
struct Loading {
    member: Option<Member>,
    pending: BTreeMap<String, Val>,
    given: BTreeMap<String, Val>,
}

pub(super) fn param_text(v: &Val) -> String {
    match v {
        Val::Num(x, _) => x.to_string(),
        Val::Str(t) => format!("{t:?}"),
        other => format!("{other:?}"),
    }
}

/// Which of the entry file's own parameterless bodies a bare `ink step export|verify` means:
/// its only one, else `root` (as Ink picks it), else none of several — never a guess. Bodies its
/// imports bring are not candidates, so a helper part never makes a one-body file ambiguous.
fn pick_local_body(file: &Path, names: &[String]) -> Result<Option<String>, String> {
    match names {
        [] => Ok(None),
        [one] => Ok(Some(one.clone())),
        _ if names.iter().any(|n| n == "root") => Ok(Some("root".into())),
        _ => Err(format!(
            "{} defines {} bodies ({}); specify one with --target",
            file.file_name().map_or_else(|| file.display().to_string(), |f| f.to_string_lossy().into_owned()),
            names.len(),
            names.join(", ")
        )),
    }
}

/// Ask Ink for the graph after imports, loops, patterns and parameterized calls have
/// been expanded. Counting literal instance clauses can silently certify a subassembly.
fn kernel_default(path: &Path, params: &[String]) -> Result<Option<String>, String> {
    let mut args = crate::ink_cli::common_args(None, params);
    args.push("--load".into());
    let check = crate::ink_cli::run_ink(&crate::ink_cli::InkCtx::default(), "check", path, &args)?;
    match check["default_target"].as_str() {
        Some("all bodies") => Ok(None),
        Some(name) => Ok(Some(name.to_owned())),
        None => Err("ink check did not report a default target. Specify --target".into()),
    }
}

/// Resolve once before the parallel export walks. For a body-only file, export still
/// evaluates its local bodies before picking one. Standalone verify needs that name here.
pub fn implicit_target(ink_path: &Path, params: &[String], asked: Option<&str>, verify: bool) -> Result<Option<String>, String> {
    if asked.is_some_and(|name| name.contains('/') || name.contains('.')) {
        return Ok(None);
    }
    let Some(forms) = fs::read_to_string(ink_path).ok().and_then(|src| parse_sexp(&src).ok()) else {
        return Ok(None);
    };
    let mut bodies = Vec::new();
    let mut need_graph = false;
    for form in &forms {
        let SExpr::List(items) = form else { continue };
        let (Some(SExpr::Sym(head)), Some(hdr)) = (items.first(), items.get(1)) else { continue };
        match head.as_str() {
            "body" | "assembly" => {
                let Ok((name, args)) = parse_def_header(hdr) else { continue };
                // An explicit definition needs no default. A parameter with the
                // same name as an instance still needs the instance lookup.
                if asked == Some(name.as_str()) {
                    return Ok(None);
                }
                if name == "root" {
                    return Ok(Some(name));
                }
                if head == "assembly" {
                    need_graph = true;
                } else if args.is_empty() {
                    bodies.push(name);
                }
            }
            // An unaliased import may expose a root even in a file with only local bodies.
            "import" if !matches!(hdr, SExpr::Str(s) if s == "std") && !matches!(items.get(2), Some(SExpr::Sym(s)) if s == "as") => need_graph = true,
            _ => {}
        }
    }
    if need_graph {
        if let Some(name) = kernel_default(ink_path, params)? {
            return Ok(Some(name));
        }
    }
    if verify { pick_local_body(ink_path, &bodies) } else { Ok(None) }
}

/// Validate the whole directory before choosing a file, even for a name absent
/// from the index. A bad index shadows later roots just as a member does.
pub(super) type FamilyIndex = HashMap<String, (String, JsonVal)>;

fn family_index(index: &JsonVal) -> Result<FamilyIndex, String> {
    fn valid(name: &str) -> bool {
        !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\'])
    }
    fn merge(outer: &JsonVal, inner: &JsonVal) -> JsonVal {
        match (outer, inner) {
            (JsonVal::Object(o), JsonVal::Object(i)) => {
                let mut m = o.clone();
                for (k, v) in i {
                    let merged = o.get(k).map_or_else(|| v.clone(), |ov| merge(ov, v));
                    m.insert(k.clone(), merged);
                }
                JsonVal::Object(m)
            }
            _ => inner.clone(),
        }
    }
    fn group(stem: &str, g: &JsonVal, outer: &JsonVal, out: &mut FamilyIndex) -> Result<(), String> {
        let m = g.as_object().ok_or_else(|| format!("{stem}: expected a group object"))?;
        if let Some(k) = m.keys().find(|k| !matches!(k.as_str(), "record" | "members" | "groups")) {
            return Err(format!("{stem}: unknown group key {k}"));
        }
        let record = match m.get("record") {
            None => outer.clone(),
            Some(r) if r.is_object() => merge(outer, r),
            Some(_) => return Err(format!("{stem}: expected a record object")),
        };
        if let Some(ms) = m.get("members") {
            for (name, own) in ms.as_object().ok_or_else(|| format!("{stem}: expected a members object"))? {
                if !valid(name) || !own.is_object() {
                    return Err(format!("{stem}: invalid member {name:?} or record"));
                }
                if let Some((other, _)) = out.insert(name.clone(), (stem.into(), merge(&record, own))) {
                    return Err(format!("member {name} declared twice ({other}, {stem})"));
                }
            }
        }
        if let Some(gs) = m.get("groups") {
            for child in gs.as_array().ok_or_else(|| format!("{stem}: expected a list of groups"))? {
                group(stem, child, &record, out)?;
            }
        }
        Ok(())
    }
    let tables = index.as_object().ok_or("expected a family index object")?;
    let mut out = FamilyIndex::new();
    for (stem, table) in tables {
        if !valid(stem) {
            return Err(format!("invalid family name {stem:?}"));
        }
        group(stem, table, &JsonVal::Object(Default::default()), &mut out)?;
    }
    if let Some(name) = tables.keys().find(|n| out.contains_key(*n)) {
        return Err(format!("member {name} has a family's name"));
    }
    Ok(out)
}

#[test]
fn family_index_matches_ink_cases() {
    // STEP is standalone. Share Ink's conformance cases without linking its loader.
    let cases: JsonVal = serde_json::from_str(include_str!("../../../../../kernel/crates/ink-lang/src/family_cases.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let result = family_index(&case["index"]);
        if case["error"] == true {
            assert!(result.is_err(), "{}", case["why"]);
        } else {
            let members = result.unwrap();
            let expected = case["members"].as_array().unwrap();
            assert_eq!(members.len(), expected.len(), "{}", case["why"]);
            for row in expected {
                let (stem, record) = &members[row[0].as_str().unwrap()];
                assert_eq!(row[1], *stem, "{}", case["why"]);
                assert_eq!(row[2], *record, "{}", case["why"]);
            }
        }
    }
}

fn read_families(read: &crate::sources::Sources, dir: &Path) -> Result<FamilyIndex, EvalError> {
    let path = dir.join("families.json");
    let error = |msg: String| EvalError::Runtime(format!("{}: {msg}", path.display()));
    match fs::metadata(&path) {
        Ok(meta) if !meta.is_file() => return Ok(FamilyIndex::new()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(FamilyIndex::new()),
        Err(e) => return Err(error(e.to_string())),
        Ok(_) => {}
    }
    let raw = read.text(&path).map_err(|e| error(e.to_string()))?;
    let index = serde_json::from_str(&raw).map_err(|e| error(e.to_string()))?;
    family_index(&index).map_err(error)
}

fn resolve_member(read: &crate::sources::Sources, cache: &mut HashMap<PathBuf, FamilyIndex>, path: &Path) -> Result<Option<(PathBuf, Member)>, EvalError> {
    if path.extension().is_none_or(|ext| ext != "ink") {
        return Ok(None);
    }
    let (Some(dir), Some(name)) = (path.parent(), path.file_stem().and_then(|s| s.to_str())) else { return Ok(None) };
    let index = match cache.entry(dir.to_owned()) {
        std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
        std::collections::hash_map::Entry::Vacant(e) => e.insert(read_families(read, dir)?),
    };
    let Some((stem, record)) = index.get(name) else { return Ok(None) };
    if let Some(conflict) = [path, &path.with_extension("json")].into_iter().find(|p| p.exists()) {
        return Err(EvalError::Runtime(format!("{} exists and families.json also names member {name} of {stem}.ink", conflict.display())));
    }
    Ok(Some((dir.join(format!("{stem}.ink")), (name.to_owned(), record.clone()))))
}

impl InkEvaluator {
    pub fn new(thread_mode: &str, params: &[String]) -> Result<Self, String> {
        let mut param_overrides = HashMap::new();
        for p in params {
            let Some((k, v)) = p.split_once('=') else {
                return Err(format!("invalid --param '{p}' (expected KEY=VALUE)"));
            };
            let f: f64 = v.trim().parse().map_err(|_| format!("invalid numeric --param '{p}'"))?;
            let name = k.trim();
            // Ink labels inline ranges "form N" in evaluation order. Lazy STEP replay
            // can visit forms in a different order, so only named overrides are safe.
            if name.contains(char::is_whitespace) {
                return Err(format!("cannot select inline range '{name}' in STEP: bind it to a named def and override that name"));
            }
            if param_overrides.insert(name.to_string(), f).is_some() {
                return Err(format!("--param {name} is given twice: give each param one value"));
            }
        }
        let mut ink_paths = Vec::new();
        if let Ok(ip) = env::var("INK_PATH") {
            for p in env::split_paths(&ip) {
                if !p.as_os_str().is_empty() {
                    ink_paths.push(p);
                }
            }
        }
        Ok(Self {
            probing: false,
            source_replay: false,
            revision: None,
            certified: false,
            reuse: true,
            keeping: None,
            read: Arc::default(),
            sources: HashMap::new(),
            materials: BTreeMap::new(),
            polygon_reads: PolygonReads::default(),
            offset_maps: Vec::new(),
            thread_mode: thread_mode.to_string(),
            freeform: false,
            entry_default: None,
            param_overrides,
            entry_file: PathBuf::new(),
            polygon_input_checked: false,
            ranges: Arc::default(),
            routed_cache: Arc::default(),
            loaded_files: BTreeSet::new(),
            module_cache: HashMap::new(),
            body_cache: HashMap::new(),
            imports: Arc::default(),
            frame_index: Arc::default(),
            ink_paths,
            std_values: HashMap::new(),
            openings: Vec::new(),
            file_scope: HashMap::new(),
            families: HashMap::new(),
            json_objects: HashMap::new(),
            frames_reading: Vec::new(),
        })
    }

    /// Numeric replay erases the distinction between a load-time constant
    /// and a time-dependent vertex evaluated at the current pose.
    pub(super) fn check_polygon_input(&mut self) -> Result<(), String> {
        if !self.polygon_input_checked {
            self.load_entry()?;
            self.polygon_input_checked = true;
        }
        Ok(())
    }

    fn load_entry(&self) -> Result<JsonVal, String> {
        let params = self.param_overrides.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>();
        let mut args = crate::ink_cli::common_args(None, &params);
        args.extend(["--load".into(), "--imports".into()]);
        crate::ink_cli::run_ink(&crate::ink_cli::InkCtx::default(), "check", &self.entry_file, &args)
    }

    /// Check the original entry file even for --no-verify. Never take coordinates from
    /// the rounded JSON report. Its names identify which defs accept a pose override.
    pub(super) fn check_ranges(&self) -> Result<(), EvalError> {
        self.ranges
            .get_or_init(|| {
                let check = self.load_entry()?;
                let names = check["params"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|p| p["ranged"].is_array())
                    .filter_map(|p| p["name"].as_str().map(str::to_owned))
                    .collect::<BTreeSet<_>>();
                if names.is_empty() {
                    return Err("ink check found no ranged parameter for this pose".into());
                }
                Ok(names)
            })
            .as_ref()
            .map(|_| ())
            .map_err(|e| EvalError::Runtime(e.clone()))
    }

    /// The moment `t` reads (s): `--t`, carried as the param `t`, else 0 as in the kernel.
    pub(super) fn moment(&self) -> f64 {
        self.param_overrides.get("t").copied().unwrap_or(0.0)
    }

    /// Search beside the importer, then in INK_PATH order. Only an absent
    /// candidate with no member in a valid index lets the search continue.
    pub(super) fn resolve_import(&mut self, spec: &str, cur_file: &Path) -> Result<Option<(PathBuf, Option<Member>)>, EvalError> {
        if let Some(path) = cur_file.parent().and_then(|d| self.imports.get(&d.join(spec))) {
            return Ok(Some(match resolve_member(&self.read, &mut self.families, path)? {
                Some((template, member)) => (template, Some(member)),
                None => (path.clone(), None),
            }));
        }
        for root in cur_file.parent().into_iter().chain(self.ink_paths.iter().map(PathBuf::as_path)) {
            let path = root.join(spec);
            if let Some((template, member)) = resolve_member(&self.read, &mut self.families, &path)? {
                return Ok(Some((template, Some(member))));
            }
            if path.exists() {
                return Ok(Some((path, None)));
            }
        }
        Ok(None)
    }

    /// The record of member `name` of the family drawn in `template`, as text.
    pub(super) fn member_record(&mut self, template: &Path, name: &str) -> Option<String> {
        let (at, (_, record)) = resolve_member(&self.read, &mut self.families, &template.with_file_name(format!("{name}.ink"))).ok()??;
        (fs::canonicalize(&at).unwrap_or(at) == template).then(|| record.to_string())
    }

    /// `(read-json REL)` in `cur_file`: the file it names and what that says. An object is read once.
    pub(super) fn read_json(&mut self, rel: &str, cur_file: &Path) -> Result<(PathBuf, Val), EvalError> {
        // Found as an import is (`resolve_import`): beside the file, else in INK_PATH's directories.
        let mut places = cur_file.parent().into_iter().chain(self.ink_paths.iter().map(PathBuf::as_path)).map(|d| d.join(rel));
        let beside = places.next().unwrap_or_else(|| PathBuf::from(rel));
        let p = if let Some(path) = self.imports.get(&beside) {
            path.clone()
        } else if beside.exists() {
            beside
        } else {
            places.find(|p| p.exists()).unwrap_or(beside)
        };
        let p = p.canonicalize().unwrap_or(p);
        if let Some(object) = self.json_objects.get(&p) {
            return Ok((p, Val::Map(Rc::clone(object))));
        }
        let raw = self.read.text(&p).map_err(|e| EvalError::Runtime(format!("read-json {}: {e}", p.display())))?;
        let jv: JsonVal = serde_json::from_str(&raw).map_err(|e| EvalError::Runtime(format!("parse json {}: {e}", p.display())))?;
        let value = json_to_val(jv);
        if let Val::Map(object) = &value {
            self.json_objects.insert(p.clone(), Rc::clone(object));
        }
        self.loaded_files.insert(p.clone());
        Ok((p, value))
    }

    pub(super) fn scope(&mut self, ink_path: &Path) -> Result<(Rc<Env>, Vec<String>, Option<Val>), EvalError> {
        let abs = fs::canonicalize(ink_path).unwrap_or_else(|_| ink_path.to_path_buf());
        self.entry_file = abs.clone();
        self.polygon_input_checked = false;
        self.loaded_files.insert(abs.clone());
        let src = self.read.text(&abs).map_err(|e| EvalError::Runtime(format!("read {}: {e}", abs.display())))?;
        let forms = self.read_source(&abs, &src)?;
        let forms = &forms.forms;

        let mut env = default_env()?;
        env.module = Arc::new(ModuleKey { file: abs.clone(), ..Default::default() });
        self.file_scope.remove(&env.module);
        let mut loading = Loading::default();
        let mut body_order: Vec<String> = Vec::new();
        let mut last_expr_val: Option<Val> = None;

        for form in forms {
            let v = self.eval_top_form(form, &mut env, &mut loading, &abs, &mut body_order)?;
            if !matches!(v, Val::Nil) {
                last_expr_val = Some(v);
            }
        }

        Ok((Rc::new(env), body_order, last_expr_val))
    }

    pub fn evaluate_file(&mut self, ink_path: &Path, target: Option<&str>) -> Result<ExportScene, EvalError> {
        let params = self.params();
        self.replay(&crate::ink_cli::InkCtx::default(), ink_path, target, &params, 1, true)
    }

    pub(super) fn local_body(&mut self, ink_path: &Path, target: Option<&str>) -> Result<ExportScene, EvalError> {
        let (env_rc, body_order, last_expr_val) = self.scope(ink_path)?;
        let abs = self.entry_file.clone();
        // Select target: explicit --target > Ink's default assembly > single/root body > bare
        // root expression. The default is named, so certification reads the same one.
        let default_asm = self.entry_default.clone().or_else(|| matches!(env_rc.get("root"), Some(Val::AssemblyDef(_))).then(|| "root".to_owned()));
        if let Some(asked) = target.or(default_asm.as_deref()) {
            let tname = resolve_target(self, &env_rc, default_asm.as_deref(), asked)?;
            let Some(Val::BodyDef(bd)) = self.lookup(&env_rc, &tname) else {
                if asked != tname {
                    let params = self.params();
                    return self.replay(&crate::ink_cli::InkCtx::default(), ink_path, Some(&tname), &params, 1, true);
                }
                // A load error can precede the construction record. Locate a bad
                // direct body for the diagnostic only, without placing anything.
                if let Some(Val::AssemblyDef(asm)) = env_rc.get(&tname) {
                    for clause in &asm.clauses {
                        let SExpr::List(items) = clause else { continue };
                        if let [SExpr::Sym(op), SExpr::Sym(inst), SExpr::Sym(name), ..] = items.as_slice()
                            && op == "instance"
                            && let Some(Val::BodyDef(bd)) = self.lookup(&asm.env_snapshot, name)
                            && let Err(e) = self.eval_body_def(&bd, &[])
                        {
                            return Err(e.at_part(Some(&format!("{tname}/{inst}")), || Site::of("body", &bd.name, &bd.source_file)));
                        }
                    }
                }
                return Err(EvalError::Runtime(format!("Ink did not supply construction for '{tname}'")));
            };
            let eb = self.eval_body_def(&bd, &[]).map_err(|e| e.at_part(None, || Site::of("body", &bd.name, &bd.source_file)))?;
            let mut scene = self.build_single_body_scene(eb)?;
            scene.target = Some(tname);
            return Ok(scene);
        }

        if !body_order.is_empty() {
            // Evaluate all bodies if multiple exist so a Class-3 sibling refuses honestly (Blocker 2!)
            let mut evaled = Vec::new();
            for bname in &body_order {
                if let Some(Val::BodyDef(bd)) = env_rc.get(bname) {
                    if bd.params.is_empty() {
                        evaled.push(self.eval_body_def(&bd, &[]).map_err(|e| e.at_part(None, || Site::of("body", &bd.name, &bd.source_file)))?);
                    }
                }
            }
            let names: Vec<String> = evaled.iter().map(|b| b.name.clone()).collect();
            if let Some(name) = pick_local_body(&abs, &names).map_err(EvalError::Runtime)? {
                // The picked body is named, so certification reads it, not the bodies its
                // imports bring (Ink's default would take them all).
                let eb = evaled.into_iter().find(|b| b.name == name).expect("picked from evaled");
                let mut scene = self.build_single_body_scene(eb)?;
                scene.target = Some(name);
                return Ok(scene);
            }
        }
        if let Some(v) = last_expr_val {
            match v {
                Val::Opaque(r) => return Err(opaque_error(r)),
                Val::Solid(s) => {
                    return self.build_single_body_scene(EvaluatedBody {
                        name: abs.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "part".into()),
                        solid: s,
                        color: None,
                        frames: HashMap::new(),
                        pmi: ProductPmi::default(),
                        keep: None,
                    });
                }
                _ => {}
            }
        }
        Err(EvalError::Runtime("no exportable body or assembly found in .ink file".into()))
    }

    pub(super) fn probe_body(&mut self, bd: &BodyDef, args: &[Val]) -> bool {
        let Ok(env) = self.body_env(bd, args) else { return true };
        let mut shape = None;
        let result = self.eval_body_clauses(&bd.name, &bd.clauses, &env, &bd.source_file, Some(&mut shape), &mut None, &mut HashMap::new(), Some(&mut ProductPmi::default()));
        match (result, shape) {
            (Err(EvalError::Refused(r)), _) | (Ok(()), Some(Val::Opaque(r))) => r.category != builtins::DEFERRED,
            (Ok(()), Some(Val::Solid(_) | Val::Region(_) | Val::Field(_))) => false,
            _ => true,
        }
    }

    pub(super) fn eval_body_def(&mut self, bd: &Rc<BodyDef>, args: &[Val]) -> Result<EvaluatedBody, EvalError> {
        // A walk counting bodies builds none, not even one exported directly.
        if self.counting() {
            return Err(EvalError::Runtime(format!("body '{}' is not built while counting bodies", bd.name)));
        }
        let cache_key = encode_cacheable_args(args).map(|sig| (Rc::as_ptr(bd) as usize, sig));
        if let Some(key) = &cache_key {
            if let Some((_, cached)) = self.body_cache.get(key) {
                return Ok(cached.clone());
            }
        }
        let local_env = self.body_env(bd, args)?;
        let mut shape_val: Option<Val> = None;
        let mut color: Option<[f32; 3]> = None;
        let mut frames: HashMap<String, Mat4> = HashMap::new();
        let mut pmi = ProductPmi::default();

        self.eval_body_clauses(&bd.name, &bd.clauses, &local_env, &bd.source_file, Some(&mut shape_val), &mut color, &mut frames, Some(&mut pmi))?;

        let sv = shape_val.ok_or_else(|| EvalError::Runtime(format!("body '{}' has no (shape ...) clause", bd.name)))?;
        let eb = EvaluatedBody::finish(bd.name.clone(), sv, color, frames, pmi)?;
        if let Some(key) = cache_key {
            self.body_cache.insert(key, (Rc::clone(bd), eb.clone()));
        }
        Ok(eb)
    }

    /// A body's frames alone, its shape not built: what an instance off the exported path lends
    /// (`frame-of`, a bolt pattern's seat), even when its shape could not be exported.
    pub(super) fn eval_body_frames(&mut self, bd: &Rc<BodyDef>, args: &[Val]) -> Result<HashMap<String, Mat4>, EvalError> {
        if let Some(key) = encode_cacheable_args(args).map(|sig| (Rc::as_ptr(bd) as usize, sig))
            && let Some((_, cached)) = self.body_cache.get(&key)
        {
            return Ok(cached.frames.clone());
        }
        let local_env = self.body_env(bd, args)?;
        let mut frames = HashMap::new();
        self.eval_body_clauses(&bd.name, &bd.clauses, &local_env, &bd.source_file, None, &mut None, &mut frames, None)?;
        Ok(frames)
    }

    /// The scope a body's clauses read: its definition's, with its parameters bound to `args`
    /// (defaults for those not given).
    fn body_env(&mut self, bd: &BodyDef, args: &[Val]) -> Result<Env, EvalError> {
        let mut local_env = Env::child(&bd.env_snapshot);
        for (idx, (pname, default_expr)) in bd.params.iter().enumerate() {
            let v = if let Some(av) = args.get(idx) {
                av.clone()
            } else {
                let snap = Rc::new(local_env.clone());
                self.eval_expr(default_expr, &snap, &bd.source_file)?
            };
            local_env.bindings.insert(pname.clone(), v);
        }
        Ok(local_env)
    }

    /// Evaluates a body's clauses: its shape (unless `shape_val` is `None`: frames only), color
    /// and frames.
    fn eval_body_clauses(
        &mut self,
        body: &str,
        clauses: &[SExpr],
        local_env: &Env,
        cur_file: &Path,
        mut shape_val: Option<&mut Option<Val>>,
        color: &mut Option<[f32; 3]>,
        frames: &mut HashMap<String, Mat4>,
        mut pmi: Option<&mut ProductPmi>,
    ) -> Result<(), EvalError> {
        let env_rc = Rc::new(local_env.clone());
        // The threads named, read once every frame is known; the frames in the order stated.
        let (mut threads, mut order) = (None, Vec::new());
        for clause in &self.expand_structural(clauses, local_env, cur_file)? {
            let SExpr::List(items) = clause else { continue };
            let Some(SExpr::Sym(head)) = items.first() else {
                continue;
            };
            match head.as_str() {
                "shape" if items.len() >= 2 => {
                    if let Some(sv) = shape_val.as_deref_mut() {
                        *sv = Some(self.eval_expr(&items[1], &env_rc, cur_file)?);
                    }
                }
                "attr" if items.len() >= 3 && shape_val.is_some() => {
                    if let SExpr::Sym(k) = &items[1] {
                        match k.as_str() {
                            "color" => {
                                if let Ok(v) = self.eval_expr(&items[2], &env_rc, cur_file) {
                                    *color = parse_color(&v);
                                }
                            }
                            "material" | "tolerance" | "gdt" | "datum" | "datums" => {
                                if let Some(p) = pmi.as_deref_mut()
                                    && let Ok(v) = self.eval_expr(&items[2], &env_rc, cur_file)
                                {
                                    pmi_attribute(p, k, &v);
                                }
                            }
                            // Read once its frames are known, as the kernel reads them.
                            "threads" if pmi.is_some() => threads = Some(self.eval_expr(&items[2], &env_rc, cur_file)?),
                            _ => {}
                        }
                    }
                }
                "frame" if items.len() >= 3 => {
                    if let SExpr::Sym(fname) = &items[1] {
                        if let Ok(Val::Frame(m)) = self.eval_expr(&items[2], &env_rc, cur_file) {
                            if frames.insert(fname.clone(), m).is_none() {
                                order.push(fname.clone());
                            }
                        }
                    }
                }
                "port" | "hold" if items.len() >= 3 => {
                    let name = match &items[1] {
                        SExpr::Sym(s) | SExpr::Str(s) => s.clone(),
                        _ => continue,
                    };
                    if let Ok(Val::Frame(at)) = self.eval_expr(&items[2], &env_rc, cur_file) {
                        for (pin, m) in self.port_pins(&items[3..], &at, &env_rc, cur_file, &HashMap::new())? {
                            frames.insert(format!("{name}/{pin}"), m);
                        }
                        frames.insert(name, at);
                    }
                }
                _ => {}
            }
        }
        if let (Some(p), Some(v)) = (pmi, threads) {
            p.threads.extend(model_threads(&v, body, &order)?);
        }
        Ok(())
    }

    fn eval_top_form(&mut self, form: &SExpr, env: &mut Env, loading: &mut Loading, cur_file: &Path, body_order: &mut Vec<String>) -> Result<Val, EvalError> {
        let SExpr::List(items) = form else {
            let env_rc = Rc::new(env.clone());
            return self.eval_expr(form, &env_rc, cur_file);
        };
        if matches!(items.first(), Some(SExpr::For(_))) || matches!(items.first(), Some(SExpr::Sym(h)) if h == "for") {
            let expanded = self.expand_structural(std::slice::from_ref(form), env, cur_file)?;
            let mut last = Val::Nil;
            for sub in &expanded {
                let v = self.eval_top_form(sub, env, loading, cur_file, body_order)?;
                if !matches!(v, Val::Nil) {
                    last = v;
                }
            }
            return Ok(last);
        }
        let Some(SExpr::Sym(head)) = items.first() else {
            return Ok(Val::Nil);
        };
        match head.as_str() {
            "import" => {
                if let Some(SExpr::Str(spec)) = items.get(1) {
                    if spec == "std" {
                        return Ok(Val::Nil);
                    }
                    let (alias, values) = match items.get(2..4) {
                        Some([SExpr::Sym(kw), SExpr::Sym(al)]) if kw == "as" => (Some(al.clone()), &items[4..]),
                        _ => (None, &items[2..]),
                    };
                    // As in Ink, an aliased import's params are named under its alias, and one
                    // without takes its importer's namespace.
                    let ns = match (&alias, env.module.ns.as_deref()) {
                        (Some(al), Some(outer)) => Some(format!("{outer}.{al}")),
                        (Some(al), None) => Some(al.clone()),
                        (None, outer) => outer.map(str::to_string),
                    };
                    let given = self.import_values(values, env, cur_file)?;
                    let mod_val = if let Some((path, member)) = self.resolve_import(spec, cur_file)? {
                        self.load_module(&path, member, ns, given)?
                    } else {
                        // A catalog part this exporter cannot find fails only what reads it.
                        if let Some(al) = alias {
                            let e = EvalError::Runtime(format!("cannot resolve import \"{spec}\" from {}", cur_file.display()));
                            env.bindings.insert(al.clone(), poisoned(&al, e));
                        }
                        return Ok(Val::Nil);
                    };
                    if let Some(al) = alias {
                        env.bindings.insert(al, Val::Module(mod_val));
                    } else {
                        env.bindings.0.extend(mod_val.bindings.0.iter().map(|(k, v)| (Rc::clone(k), Rc::clone(v))));
                    }
                }
                Ok(Val::Nil)
            }
            "param" if items.len() >= 3 => {
                if let SExpr::Sym(name) = &items[1] {
                    let public = env.module.ns.as_ref().map_or_else(|| name.clone(), |ns| format!("{ns}.{name}"));
                    let env_rc = Rc::new(env.clone());
                    let default = self.eval_expr(&items[2], &env_rc, cur_file).unwrap_or_else(|e| poisoned(name, e));
                    let supplied = loading.pending.remove(name);
                    // A later import may repeat the first argument, or a text param's default.
                    if let Some(initial) = supplied.as_ref().or_else(|| matches!(default, Val::Str(_)).then_some(&default)) {
                        loading.given.insert(name.clone(), initial.clone());
                    }
                    // Bare numbers inherit the unit, first from the declaration, then
                    // from the import when a command-line value replaces it.
                    let initial = supplied.as_ref().unwrap_or(&default);
                    let assigned = self.param_overrides.get(&public).map(|&ov| Val::Num(ov, matches!(initial, Val::Num(_, true)))).or(supplied);
                    let v = if let Some(mut v) = assigned {
                        if matches!(default, Val::Num(_, true))
                            && let Val::Num(_, deg) = &mut v
                        {
                            *deg = true;
                        }
                        v
                    } else {
                        default
                    };
                    env.bindings.insert(name.clone(), v);
                }
                Ok(Val::Nil)
            }
            "def" if items.len() >= 3 => {
                if let SExpr::Sym(name) = &items[1] {
                    let env_rc = Rc::new(env.clone());
                    let v = self.eval_def(name, &items[2], &env_rc, cur_file);
                    self.file_scope.entry(Arc::clone(&env.module)).or_default().insert(name.clone(), v.clone());
                    env.bind(name, v, &items[2], &env_rc, cur_file);
                }
                Ok(Val::Nil)
            }
            "fn" if items.len() >= 4 => {
                if let (SExpr::Sym(name), SExpr::List(ps)) = (&items[1], &items[2]) {
                    let cl =
                        Rc::new(Closure { name: name.clone(), params: param_names(ps), body: items[3..].to_vec(), env: Rc::new(env.clone()), source_file: cur_file.to_path_buf() });
                    env.bindings.insert(name.clone(), Val::Closure(cl.clone()));
                    self.file_scope.entry(Arc::clone(&env.module)).or_default().insert(name.clone(), Val::Closure(cl));
                }
                Ok(Val::Nil)
            }
            "body" if items.len() >= 3 => {
                let (name, params) = parse_def_header(&items[1])?;
                let bd = Rc::new(BodyDef { name: name.clone(), params, clauses: items[2..].to_vec(), env_snapshot: Rc::new(env.clone()), source_file: cur_file.to_path_buf() });
                env.bindings.insert(name.clone(), Val::BodyDef(bd));
                body_order.push(name);
                Ok(Val::Nil)
            }
            "assembly" if items.len() >= 3 => {
                let (name, _) = parse_def_header(&items[1])?;
                let ad = Rc::new(AssemblyDef { name: name.clone(), clauses: items[2..].to_vec(), env_snapshot: Rc::new(env.clone()) });
                env.bindings.insert(name.clone(), Val::AssemblyDef(ad));
                Ok(Val::Nil)
            }
            "members" => {
                // (members NAME [ITS-NAME]): the record (and name) of the member this file is drawn as.
                if let Some(SExpr::Sym(n)) = items.get(1) {
                    let v = match &loading.member {
                        Some((_, rec)) => json_to_val(rec.clone()),
                        None => poisoned(n, EvalError::Runtime("a family template is exported as one of its members (import the member's file name)".into())),
                    };
                    env.bindings.insert(n.clone(), v.clone());
                    self.file_scope.entry(Arc::clone(&env.module)).or_default().insert(n.clone(), v);
                }
                if let (Some(SExpr::Sym(n)), Some((name, _))) = (items.get(2), &loading.member) {
                    env.bindings.insert(n.clone(), Val::Str(name.clone()));
                }
                Ok(Val::Nil)
            }
            "require" | "attr" => Ok(Val::Nil),
            _ => {
                let env_rc = Rc::new(env.clone());
                Ok(self.eval_expr(form, &env_rc, cur_file).unwrap_or_else(|e| poisoned(head, e)))
            }
        }
    }

    /// The `(name value)` pairs after an import's path (and `as`), each value read in the
    /// importer's scope.
    fn import_values(&mut self, values: &[SExpr], env: &Env, cur_file: &Path) -> Result<BTreeMap<String, Val>, EvalError> {
        let mut given = BTreeMap::new();
        if values.is_empty() {
            return Ok(given);
        }
        let env_rc = Rc::new(env.clone());
        for c in values {
            let pair = match c {
                SExpr::List(l) if (2..=3).contains(&l.len()) => match &l[0] {
                    SExpr::Sym(n) => Some((n, &l[1])),
                    _ => None,
                },
                _ => None,
            };
            let Some((n, value)) = pair else {
                return Err(EvalError::Runtime(format!("import: expected (name value [(tol lo hi)]), got {c:?}")));
            };
            if given.contains_key(n) {
                return Err(EvalError::Runtime(format!("import: '{n}' is given twice")));
            }
            let v = self.eval_expr(value, &env_rc, cur_file)?;
            if let Val::Opaque(r) = v {
                return Err(opaque_error(r));
            }
            given.insert(n.clone(), v);
        }
        Ok(given)
    }

    /// Unaliased imports, even through another file, share their namespace's first load.
    fn load_module(&mut self, path: &Path, member: Option<Member>, ns: Option<String>, given: BTreeMap<String, Val>) -> Result<Rc<ModuleVal>, EvalError> {
        let abs = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.loaded_files.insert(abs.clone());
        let key = Arc::new(ModuleKey { file: abs.clone(), member: member.as_ref().map(|(n, _)| n.clone()), ns });
        if let Some(cached) = self.module_cache.get(&key) {
            for (name, asked) in &given {
                // Compare the two import arguments, even when a CLI value overrides both.
                let reason = match (cached.given.get(name), asked) {
                    (Some(Val::Num(a, _)), Val::Num(b, _)) if a == b => continue,
                    (Some(Val::Str(a)), Val::Str(b)) if a == b => continue,
                    (Some(first), _) => format!("'{name}' is already {}, this import asks {}", param_text(first), param_text(asked)),
                    (None, _) => format!("give '{name}' at the first import"),
                };
                return Err(EvalError::Runtime(format!("{}: {reason}, or import another copy under a namespace", path.display())));
            }
            return Ok(Rc::clone(cached));
        }
        let src = self.read.text(&abs).map_err(|e| EvalError::Runtime(format!("read {}: {e}", abs.display())))?;
        let forms = self.read_source(&abs, &src)?;
        let mut env = default_env()?;
        env.module = Arc::clone(&key);
        let mut loading = Loading { member, pending: given, ..Default::default() };
        let mut bo = Vec::new();
        for f in &forms.forms {
            self.eval_top_form(f, &mut env, &mut loading, &abs, &mut bo)?;
        }
        // As in Ink, an import gives values only to its file's own params.
        if let Some(n) = loading.pending.keys().next() {
            return Err(EvalError::Runtime(format!(
                "{} has no param '{n}' (an import gives values to its file's params)",
                abs.file_name().map_or_else(|| abs.display().to_string(), |f| f.to_string_lossy().into_owned())
            )));
        }
        let m = Rc::new(ModuleVal { bindings: env.bindings, given: loading.given });
        self.module_cache.insert(key, Rc::clone(&m));
        Ok(m)
    }
}

/// A body's `(attr threads ...)` as thread PMI, one entry per frame it names (`frames`, in the
/// order the body states them), read by the kernel's own reader (`crate::threads`), so what Ink
/// warns of at load is refused here, never exported mangled: several entries in one string, an
/// entry that is not `FRAMES=SPEC`, a metric spec that does not parse, a pattern that names no
/// frame, a frame named twice.
fn model_threads(v: &Val, body: &str, frames: &[String]) -> Result<Vec<ThreadPmi>, EvalError> {
    fn value(v: &Val) -> crate::Value {
        match v {
            Val::Str(s) => crate::Value::Str(s.clone()),
            Val::Vec(vs) => crate::Value::Vec(Arc::new(vs.iter().map(value).collect())),
            Val::Num(..) => crate::Value::Other("number"),
            Val::Bool(_) => crate::Value::Other("bool"),
            Val::Frame(_) => crate::Value::Other("frame"),
            _ => crate::Value::Other("shape or function"),
        }
    }
    let names: Vec<&str> = frames.iter().map(String::as_str).collect();
    let refuse = |e: String| EvalError::Refused(Refusal::new("attr threads", "invalid-attr-threads", format!("body '{body}': {e}"), crate::threads::USAGE));
    let entries = crate::threads::parse_entries(&value(v), body, &names).map_err(refuse)?;
    Ok(entries
        .into_iter()
        .map(|(frame, e)| ThreadPmi {
            feature: frame,
            designation: e.spec,
            nominal_diameter_mm: e.metric.map(|m| m.major_mm),
            pitch_mm: e.metric.map(|m| m.pitch_mm),
            product: None,
        })
        .collect())
}

fn val_strings(v: &Val) -> Vec<String> {
    match v {
        Val::Str(s) => vec![s.clone()],
        Val::Vec(vs) => vs
            .iter()
            .filter_map(|x| match x {
                Val::Str(s) => Some(s.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn fmt_dim(v: f64) -> String {
    let s = format!("{v:.4}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

impl EvaluatedBody {
    pub(super) fn finish(name: String, sv: Val, color: Option<[f32; 3]>, frames: HashMap<String, Mat4>, mut pmi: ProductPmi) -> Result<Self, EvalError> {
        // A shape that is a field or region is built here, once bounded.
        let sv = match sv {
            v @ (Val::Field(_) | Val::Region(_)) => match Region::of(v) {
                Ok(r) => match r.into_val()? {
                    Val::Region(_) => {
                        Val::Opaque(Refusal::new("shape", "class-2-unbounded-region", format!("body '{}' shape is unbounded", name), "Bound the shape with a slab or a solid."))
                    }
                    v => v,
                },
                Err(v) => v,
            },
            v => v,
        };
        match sv {
            Val::Wire(p) => Err(opaque_error(p.refusal())),
            Val::Opaque(r) => Err(opaque_error(r)),
            Val::Solid(s) => {
                // Collect datum-* frames and evaluated helical thread records into semantic PMI.
                datum_frames(&frames, &mut pmi);
                for tr in &s.threads {
                    let desig = match (tr.op.as_str(), tr.lead_mm) {
                        ("pipe-profile", _) => format!("Whitworth 55° {}x{}", fmt_dim(tr.nominal_diameter_mm), fmt_dim(tr.pitch_mm)),
                        // ISO 2904: a multistart trapezoidal thread is Tr d x lead (P pitch).
                        (op, Some(lead)) if op == super::primitives::TRAPEZOID.0 && (lead - tr.pitch_mm).abs() > 1e-9 => {
                            format!("Tr{}x{}(P{})", fmt_dim(tr.nominal_diameter_mm), fmt_dim(lead), fmt_dim(tr.pitch_mm))
                        }
                        (op, _) if op == super::primitives::TRAPEZOID.0 => format!("Tr{}x{}", fmt_dim(tr.nominal_diameter_mm), fmt_dim(tr.pitch_mm)),
                        _ => format!("M{}x{}", fmt_dim(tr.nominal_diameter_mm), fmt_dim(tr.pitch_mm)),
                    };
                    let dup = pmi.threads.iter().any(|t| {
                        t.designation == desig
                            && t.nominal_diameter_mm.is_some_and(|d| (d - tr.nominal_diameter_mm).abs() < 1e-6)
                            && t.pitch_mm.is_some_and(|p| (p - tr.pitch_mm).abs() < 1e-6)
                    });
                    if !dup {
                        pmi.threads.push(ThreadPmi {
                            feature: tr.op.clone(),
                            designation: desig,
                            nominal_diameter_mm: Some(tr.nominal_diameter_mm),
                            pitch_mm: Some(tr.pitch_mm),
                            product: None,
                        });
                    }
                }
                Ok(Self { name, solid: s, color, frames, pmi, keep: None })
            }
            other => Err(EvalError::Refused(Refusal::new(
                "shape",
                "class-2-unsupported-shape",
                format!("body '{}' shape is {}, not a solid STEP export can build", name, minmax::kinds(&[other])),
                "Draw it from boxes, cylinders, cones, extrusions, revolves, cuts and chamfers, or export a mesh with `ink mesh`.",
            ))),
        }
    }
}

fn datum_frames(frames: &HashMap<String, Mat4>, pmi: &mut ProductPmi) {
    let mut datum_frames: Vec<&String> = frames.keys().collect();
    datum_frames.sort();
    for fname in datum_frames {
        if let Some(rest) = fname.strip_prefix("datum-").or_else(|| fname.strip_prefix("DATUM-")) {
            let label = rest.trim().to_ascii_uppercase();
            if !label.is_empty() && !pmi.datums.iter().any(|d| d.label == label) {
                pmi.datums.push(DatumPmi { label, feature: fname.clone(), product: None });
            }
        }
    }
}

pub(super) fn pmi_attribute(p: &mut ProductPmi, key: &str, value: &Val) {
    match key {
        "material" => {
            if let Val::Str(name) = value {
                p.material = Some(name.clone());
            }
        }
        "tolerance" => {
            let tol = match value {
                Val::Num(n, _) if n.is_finite() && *n > 0.0 => Some(*n),
                Val::Str(s) => s.trim().trim_start_matches(['±', '+', '-']).trim().parse::<f64>().ok().filter(|n| n.is_finite() && *n > 0.0),
                _ => None,
            };
            if let Some(t) = tol {
                p.tolerance_mm = Some(t);
            }
        }
        "gdt" => p.gdt.extend(val_strings(value).iter().filter_map(|s| crate::step_io::pmi::parse_gdt_spec(s))),
        "datum" | "datums" => {
            for s in val_strings(value) {
                let label = s.trim().to_ascii_uppercase();
                if !label.is_empty() && !p.datums.iter().any(|d| d.label == label) {
                    p.datums.push(DatumPmi { feature: format!("datum-{label}"), label, product: None });
                }
            }
        }
        _ => {}
    }
}
