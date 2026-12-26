//! Evaluation for a drawing. Keep each namespace and its source reads, sharing
//! graph nodes only within this document. Ordinary loads
//! need independent parameters, claims, and default assemblies for every namespace.
use super::*;

ink_core::saved! {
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
    /// Stretches drawn provisionally, including moving wires at the load pose.
    pub(super) guessed: usize,
    /// By node: whether one of those is in it (`Doc::is_guess`).
    pub(super) guesses: Vec<bool>,
}
}

impl Drawing {
    pub(super) fn imported(&mut self, parent: u32, child: u32) {
        self.dependencies.entry(parent).or_default().push(*self.original.get(&child).unwrap_or(&child));
    }
}

ink_core::saved! {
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
}

ink_core::saved! {
#[derive(Clone)]
pub(super) struct Evaluated {
    file: u32,
    bodies: std::ops::Range<usize>,
    assemblies: std::ops::Range<usize>,
}
}

fn rename_mates(ports: &mut Arc<Ports>, rename: &impl Fn(&str) -> String) {
    if ports.ports.iter().any(|p| p.mates.is_some() || p.crimp.is_some()) {
        for p in &mut Arc::make_mut(ports).ports {
            let mates = p.mates.iter_mut().flat_map(|m| std::iter::once(&mut m.part).chain(m.crimp.iter_mut().flat_map(|c| &mut c.parts)));
            mates.chain(p.crimp.iter_mut().flat_map(|c| &mut c.parts)).for_each(|part| *part = rename(part));
        }
    }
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
        // A copy whose param this load is given a value for, or swept over, is its own: no other's moves with it.
        let own = self.public("");
        let told = self.overrides.iter().map(|(n, _)| n).chain(self.sweeping().map(|s| &s.name)).any(|n| n.starts_with(&own));
        // Package forms, generated declarations and dimensioned assignments have
        // additional state beyond these bindings. Evaluate those in their own scope.
        if told
            || f.given.iter().any(|v| v.said.is_some() || v.requirement.is_some() || v.ends.iter().any(|e| e.said.is_some()))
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
        // operations (e.g. import-stl, or a direct family's `members` index read)
        // contribute another source hash per use.
        let direct_family_read = self.files[id as usize].member.is_none() && self.files[id as usize].members_read;
        if !rest.is_empty()
            && !direct_family_read
            && claims == self.requires.len()
            && ranged == self.ranged.len()
            && self.files_read[reads..].iter().all(|(p, _)| crate::old_names::is_of_table(p) || self.json.contains_key(&canonical(p)))
        {
            let made = Evaluated { file: id, bodies: b..self.bodies.len(), assemblies: a..self.assemblies.len() };
            self.drawing.as_mut().unwrap().imported.insert(key, made);
        }
        Ok(())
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
                Some(((rename(name), *env, site, swaps), rename(made)))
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
            rename_mates(&mut b.ports, &rename);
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
            rename_mates(&mut a.ports, &rename);
            self.assembly_index.insert(a.name.clone(), self.assemblies.len());
            self.assemblies.push(a);
        }
        Ok(())
    }
}
