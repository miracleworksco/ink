//! Evaluation for a drawing with no parameter overrides. Keep each namespace and
//! its source reads, sharing graph nodes only within this document. Ordinary loads
//! need independent parameters, claims, and default assemblies for every namespace.
use super::*;

#[derive(Clone)]
pub(super) struct JsonRead {
    pub(super) path: PathBuf,
    pub(super) canon: PathBuf,
    pub(super) files: std::ops::Range<usize>,
    pub(super) source: Option<usize>,
    pub(super) member: bool,
}

#[derive(Default, Clone)]
pub(super) struct Drawing {
    pub(super) imported: HashMap<Key, Evaluated>,
    pub(super) dependencies: HashMap<u32, Vec<u32>>,
    pub(super) original: HashMap<u32, u32>,
    pub(super) deferred: bool,
    pub(super) deferred_relate: bool,
    pub(super) deferred_joint_clause: bool,
    pub(super) deferred_mass: bool,
    pub(super) deferred_limits: bool,
    pub(super) relations_asked: bool,
    pub(super) built_args: Vec<(BuildKey<Env>, String)>,
    pub(super) json_reads: Vec<JsonRead>,
    pub(super) par_cache: Option<Arc<crate::par_import::ParCache>>,
    pub(super) no_par_import: bool,
}

impl Drawing {
    pub(super) fn imported(&mut self, parent: u32, child: u32) {
        self.dependencies.entry(parent).or_default().push(*self.original.get(&child).unwrap_or(&child));
    }
}

#[derive(Clone, Eq, PartialEq, Hash)]
pub(super) struct Key {
    path: PathBuf,
    dir: PathBuf,
    content: u128,
    member: Option<u128>,
    stem: Option<String>,
    given: Vec<(String, u64, Option<Arc<str>>, Option<(u64, u64)>)>,
    imports: Vec<u32>,
    std: bool,
}

#[derive(Clone)]
pub(super) struct Evaluated {
    file: u32,
    bodies: std::ops::Range<usize>,
    assemblies: std::ops::Range<usize>,
}

impl Doc {
    // A wrapper only forwards literals and arguments to other definitions.
    // A bare reference needing its default triggers a normal load instead.
    pub(super) fn defer_wrapper(&mut self, def: &ArgDef) -> bool {
        if self.drawing.is_none() {
            return false;
        }
        let mut seen = HashSet::new();
        let defer = !def.clauses.is_empty()
            && def.params.iter().all(|(_, e)| e.list().is_none())
            && def.clauses.iter().all(|c| {
                let Some(("instance", [_, call])) = c.head_args() else { return false };
                let Some((name, args)) = call.head_args() else { return false };
                let Ok(child) = self.resolve(name) else { return false };
                // Only call definitions already in scope. In particular, never make
                // a recursive definition look callable before it was defined.
                self.arg_defs.get(&child).is_some_and(|d| !d.params.is_empty()) && args.iter().all(|a| a.list().is_none()) && self.no_reads(call, def.scope, &mut seen)
            });
        if let Some(draw) = &mut self.drawing {
            draw.deferred |= defer;
        }
        defer
    }

    // Even an unused default or a claim can contribute to the file watch list
    // and the source fingerprint. Follow calls in the scope of each definition.
    pub(super) fn claim_has_no_reads(&self, e: &Sexp) -> bool {
        self.no_reads(e, self.scope, &mut HashSet::new())
    }

    fn no_reads(&self, e: &Sexp, scope: Scope, seen: &mut HashSet<(Scope, String)>) -> bool {
        // A loop can synthesize a call head. Its declarations cannot be
        // followed statically, unlike an interpolated instance label.
        if e.head_args().is_some_and(|(name, _)| name.contains('$')) {
            return false;
        }
        let file = &self.files[scope.file as usize];
        if let Some(name) = e.sym() {
            if matches!(name, "read-json" | "import-stl" | "font" | "ranged") {
                return false;
            }
            if let Some(binding) = file.bindings.get(name) {
                if let BoundName::Function(f) = &binding.value {
                    if seen.insert((scope, name.to_owned())) && !self.no_reads(&f.body, f.scope, seen) {
                        return false;
                    }
                } else if binding.def().is_some_and(|i| matches!(self.defs[i].1, Value::Fn(_))) {
                    return false;
                }
            }
            if let Some(child) = file.objects.get(name).and_then(|n| self.arg_defs.get(n)).filter(|d| !d.params.is_empty())
                && seen.insert((scope, name.to_owned()))
            {
                return child.params.iter().map(|(_, d)| d).chain(&child.clauses).all(|x| self.no_reads(x, child.scope, seen));
            }
        }
        e.list().is_none_or(|xs| xs.iter().all(|x| self.no_reads(x, scope, seen)))
    }

    pub(super) fn draw_import(&mut self, forms: &[Sexp], base: &Path, content: u128) -> R<()> {
        // Always visit imports: this checks cycles and assignments and records the same
        // source fingerprint (including repeated imports and family indexes) as the CLI.
        let prefix = forms.iter().take_while(|f| matches!(f.head_args(), Some(("import", _)))).count();
        self.run_forms(&forms[..prefix], base)?;
        let rest = &forms[prefix..];
        let id = self.scope.file;
        let f = &self.files[id as usize];
        // Package forms, generated declarations and dimensioned assignments have
        // additional state beyond these bindings. Evaluate those in their own scope.
        if f.given.iter().any(|v| v.said.is_some() || v.requirement.is_some() || v.ends.iter().any(|e| e.said.is_some()))
            || rest.iter().any(|form| !matches!(form.head_args(), Some(("def" | "param" | "members" | "fn" | "body" | "assembly" | "require", _))))
        {
            return self.run_forms(rest, base);
        }
        let mut given: Vec<_> = f.given.iter().map(|v| (v.name.clone(), v.value.to_bits(), v.text.clone(), v.tol.map(|(a, b)| (a.to_bits(), b.to_bits())))).collect();
        given.sort_unstable();
        let drawing = self.drawing.as_mut().unwrap();
        let key = Key {
            path: f.path.clone(),
            dir: base.to_owned(),
            content,
            given,
            member: f.member.as_ref().map(|m| m.content),
            stem: f.stem.clone(),
            imports: drawing.dependencies.remove(&id).unwrap_or_default(),
            std: self.std_imported,
        };
        if let Some(prev) = drawing.imported.get(&key).cloned() {
            drawing.original.insert(id, prev.file);
            return self.alias(&prev, &rest[0]);
        }
        let claims = self.requires.len();
        let (b, a, reads, ranged) = (self.bodies.len(), self.assemblies.len(), self.files_read.len(), self.ranged.len());
        self.run_forms(rest, base)?;
        // read-json already memoizes a second read of the same path. Other file
        // operations (e.g. import-stl) can contribute another source hash per use.
        if !rest.is_empty() && claims == self.requires.len() && ranged == self.ranged.len() && self.files_read[reads..].iter().all(|(p, _)| self.json.contains_key(&canonical(p))) {
            let made = Evaluated { file: id, bodies: b..self.bodies.len(), assemblies: a..self.assemblies.len() };
            self.drawing.as_mut().unwrap().imported.insert(key, made);
        }
        Ok(())
    }

    /// Merge a parallel child's `drawing.imported` entries into `self.drawing.imported`,
    /// returning a map from remapped child file IDs to canonical existing file IDs when an
    /// imported dependency already existed in `self.drawing.imported`.
    pub(super) fn merge_drawing_imports(
        &mut self,
        child_imported: &HashMap<Key, Evaluated>,
        child_original: &HashMap<u32, u32>,
        file_offset: u32,
        bodies_start: usize,
        assemblies_start: usize,
    ) -> HashMap<u32, u32> {
        let remap_file = |f: u32| if f == 0 { 0 } else { f + file_offset };
        let mut orig_map: HashMap<u32, u32> = HashMap::new();
        let Some(drawing) = &mut self.drawing else { return orig_map };
        // Process in descending `eval.file` order (dependencies have larger file IDs than importers).
        let mut entries: Vec<(&Key, &Evaluated)> = child_imported.iter().collect();
        entries.sort_by_key(|b| std::cmp::Reverse(b.1.file));
        for (k, ev) in entries {
            let mut nk = k.clone();
            nk.imports = k
                .imports
                .iter()
                .map(|&d| {
                    let rd = remap_file(d);
                    *orig_map.get(&rd).unwrap_or(&rd)
                })
                .collect();
            let rf = remap_file(ev.file);
            if let Some(prev) = drawing.imported.get(&nk) {
                orig_map.insert(rf, prev.file);
                drawing.original.insert(rf, prev.file);
            } else {
                let ne = Evaluated {
                    file: rf,
                    bodies: (ev.bodies.start + bodies_start)..(ev.bodies.end + bodies_start),
                    assemblies: (ev.assemblies.start + assemblies_start)..(ev.assemblies.end + assemblies_start),
                };
                drawing.imported.insert(nk, ne);
            }
        }
        for (&k, &v) in child_original {
            let rk = remap_file(k);
            let rv = remap_file(v);
            let target = *orig_map.get(&rv).unwrap_or(&rv);
            orig_map.entry(rk).or_insert(target);
            drawing.original.entry(rk).or_insert(target);
        }
        orig_map
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_drawing_import(
        &mut self,
        id: u32,
        forms: &[Sexp],
        base: &Path,
        content: u128,
        bodies: std::ops::Range<usize>,
        assemblies: std::ops::Range<usize>,
        child_deps: &HashMap<u32, Vec<u32>>,
        orig_map: &HashMap<u32, u32>,
        file_offset: u32,
    ) {
        let prefix = forms.iter().take_while(|f| matches!(f.head_args(), Some(("import", _)))).count();
        let rest = &forms[prefix..];
        let f = &self.files[id as usize];
        if rest.is_empty()
            || f.given.iter().any(|v| v.said.is_some() || v.requirement.is_some() || v.ends.iter().any(|e| e.said.is_some()))
            || rest.iter().any(|form| !matches!(form.head_args(), Some(("def" | "param" | "members" | "fn" | "body" | "assembly" | "require", _))))
        {
            return;
        }
        let imports: Vec<u32> = child_deps
            .get(&1)
            .map(|deps| {
                deps.iter()
                    .map(|&d| {
                        let rd = if d == 0 { 0 } else { d + file_offset };
                        *orig_map.get(&rd).unwrap_or(&rd)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut given: Vec<_> = f.given.iter().map(|v| (v.name.clone(), v.value.to_bits(), v.text.clone(), v.tol.map(|(a, b)| (a.to_bits(), b.to_bits())))).collect();
        given.sort_unstable();
        let key =
            Key { path: f.path.clone(), dir: base.to_owned(), content, given, member: f.member.as_ref().map(|m| m.content), stem: f.stem.clone(), imports, std: self.std_imported };
        let made = Evaluated { file: id, bodies, assemblies };
        if let Some(drawing) = &mut self.drawing {
            drawing.imported.entry(key).or_insert(made);
        }
    }

    fn alias(&mut self, prev: &Evaluated, at: &Sexp) -> R<()> {
        let old = self.files[prev.file as usize].clone();
        let file = self.scope.file;
        let from = format!("{}.", old.ns.as_deref().unwrap());
        let to = self.public("");
        let rename = |name: &str| name.strip_prefix(&from).map_or_else(|| name.to_owned(), |local| format!("{to}{local}"));
        for (name, binding) in &old.bindings {
            if binding.file == prev.file {
                self.check_new_value_name(at, name)?;
                let value = match &binding.value {
                    BoundName::Function(f) => {
                        let function = Arc::new(FnDef { scope: self.scope, params: f.params.clone(), rest: f.rest, body: f.body.clone(), file: self.file.clone() });
                        BoundName::Function(function)
                    }
                    value => value.clone(),
                };
                self.defined(name, binding.line, value.clone());
                if let BoundName::Function(f) = value {
                    self.fns.insert(self.public(name), f);
                }
            }
        }
        for (name, object) in &old.objects {
            let new = rename(object);
            // The import prefix already installed its own objects and argument scopes.
            if self.files[file as usize].objects.get(name) == Some(&new) {
                continue;
            }
            self.check_new_object_name(at, &new)?;
            self.file_mut(file).objects.insert(name.clone(), new.clone());
            if let Some(d) = self.arg_defs.get(object) {
                let def = ArgDef { scope: self.scope, params: d.params.clone(), clauses: d.clauses.clone(), file: self.file.clone() };
                self.arg_defs.insert(new, Arc::new(def));
            }
        }
        // A call with default arguments must resolve to the same body as a bare
        // reference. Reuse only builds made by this import, never later callers.
        let builds: Vec<_> = self
            .built
            .iter()
            .filter_map(|((name, env, site, swaps), made)| {
                let local = self.body_index.get(made).is_some_and(|i| prev.bodies.contains(i)) || self.assembly_index.get(made).is_some_and(|i| prev.assemblies.contains(i));
                if !local || !name.starts_with(&from) {
                    return None;
                }
                let site = site.map(|(scope, depth)| (if scope.file == prev.file { self.scope } else { scope }, depth));
                let swaps = swaps.iter().map(|(which, child)| (which.clone(), rename(child))).collect();
                Some(((rename(name), env.clone(), site, swaps), rename(made)))
            })
            .collect();
        self.built.extend(builds);
        for i in prev.bodies.clone() {
            let mut b = self.bodies[i].clone();
            b.name = rename(&b.name);
            b.of = b.of.as_deref().map(rename);
            if b.scope.file == prev.file {
                b.scope = self.scope;
            }
            self.body_index.insert(b.name.clone(), self.bodies.len());
            self.bodies.push(b);
        }
        for i in prev.assemblies.clone() {
            let mut a = self.assemblies[i].clone();
            a.name = rename(&a.name);
            a.of = a.of.as_deref().map(rename);
            if a.scope.file == prev.file {
                a.scope = self.scope;
            }
            for instance in &mut a.instances {
                instance.child = rename(&instance.child);
            }
            self.assembly_index.insert(a.name.clone(), self.assemblies.len());
            self.assemblies.push(a);
        }
        Ok(())
    }
}
