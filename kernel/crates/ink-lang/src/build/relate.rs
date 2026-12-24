use super::*;

const KERNEL_CLAUSES: &[&str] = &["zone", "claim", "data", "turn", "slide", "limits", "speed-limits"];

impl Doc {
    /// The body or assembly an instance path ends on.
    pub(super) fn end_child(&self, path: &str) -> Result<String, String> {
        let mut segs = path.split('/');
        let first = segs.next().unwrap_or_default();
        let b = self.building.as_ref().unwrap();
        let mut child = b.asm.instances.iter().find(|i| i.name == first).map(|i| i.child.clone()).ok_or_else(|| format!("no instance '{first}'"))?;
        for seg in segs {
            child = self
                .assembly(&child)
                .and_then(|a| a.instances.iter().find(|i| i.name == seg))
                .map(|i| i.child.clone())
                .ok_or_else(|| format!("no instance '{seg}' in '{child}'"))?;
        }
        Ok(child)
    }

    fn end_attrs(&mut self, c: &Sexp, path: &str) -> R<Value> {
        let ch = self.end_child(path).map_err(|e| self.err(c, e))?;
        let Some(body) = self.body(&ch) else {
            return Err(self.err(c, format!("'{path}' is an assembly, and a relation reading its ends' attributes relates bodies: relate the one meshing by its path")));
        };
        let mark = self.lists.mark();
        let mut m = serde_json::Map::new();
        for (k, v) in body.attrs.clone().iter() {
            let x = self.attr_json(c, path, k, v)?;
            m.insert(k.clone(), x);
        }
        let made = Ok(Value::Data(Data::new(serde_json::Value::Object(m))));
        self.lists.back(mark, &made);
        self.counted(made?, c)
    }

    fn attr_json(&mut self, c: &Sexp, path: &str, k: &str, v: &Value) -> R<serde_json::Value> {
        self.json_copied(v, c)?;
        let number = |me: &mut Self, f: NodeId| -> R<serde_json::Value> {
            let why = match me.load_number(c, f) {
                Ok(Some(x)) => {
                    return serde_json::Number::from_f64(x).map(serde_json::Value::Number).ok_or_else(|| me.err(c, format!("'{path}''s attribute '{k}' is not a finite number")));
                }
                Ok(None) => "a field of x y z or t",
                Err(_) => "it reads a solved value or sampled data",
            };
            let said = format!("'{path}''s attribute '{k}' is no number a relation's kind can read: {why}");
            me.text(said.len(), c)?;
            Ok(serde_json::Value::String(said))
        };
        Ok(match v {
            Value::Field(f, _) => number(self, *f)?,
            Value::Point(p) => serde_json::Value::Array(p.iter().map(|&f| number(self, f)).collect::<R<_>>()?),
            Value::Str(t) => serde_json::Value::String(t.clone()),
            Value::Vec(xs) => serde_json::Value::Array(xs.iter().map(|x| self.attr_json(c, path, k, x)).collect::<R<_>>()?),
            Value::Data(d) => d.value().clone(),
            other => return Err(self.err(c, format!("'{path}''s attribute '{k}' is a {}, which a relation's kind cannot read as a record", other.kind()))),
        })
    }

    /// The shape of the instance at `path`, in its own coordinates: a body's, or all an assembly places.
    pub(super) fn end_shape(&mut self, path: &str) -> Result<NodeId, String> {
        let child = self.end_child(path)?;
        if let Some(b) = self.body(&child) {
            return Ok(b.shape);
        }
        let id = self.identity();
        let items = self.flatten(&child, &id, &child, &[])?;
        let shapes: Vec<NodeId> = items.iter().map(|i| self.placed_field(i)).collect();
        Ok(self.reduce(BinOp::Min, &shapes))
    }

    pub(super) fn relation_ends(&self, a: &Sexp, b: &Sexp, usage: &str) -> R<(String, String)> {
        let (pa, pb) = (self.name_of(a)?, self.name_of(b)?);
        let asm = &self.building.as_ref().unwrap().asm;
        for (who, s) in [(&pa, a), (&pb, b)] {
            self.check_contact_path(asm, who).map_err(|m| self.err_hint(s, m, Some(usage.into())))?;
        }
        Ok((pa, pb))
    }

    pub(super) fn relate(&mut self, c: &Sexp, parts: &[Sexp]) -> R<()> {
        let usage = "(relate A B KIND): KIND a function of A's and B's frames (in this assembly's coordinates) and their shapes (each in \
                     its own coordinates) giving a (relation ...), as std's kinds do, e.g. (relate pinion wheel (gear-mesh 15 45 1)); an \
                     end (PATH FRAME [STEP ...]) is read at FRAME (a named frame on PATH, or an inline frame/steps in PATH's coordinates)";
        let [_, a, b, kind] = parts else { return Err(self.err_hint(c, "bad relate", Some(usage.into()))) };
        let end = |me: &mut Self, s: &Sexp| -> R<(Sexp, Option<Xf>)> {
            let Some(l) = s.list() else { return Ok((s.clone(), None)) };
            let Some((p, rest)) = l.split_first() else {
                return Err(me.err_hint(s, "a relation's end is a path or (PATH FRAME [STEP ...])", Some(usage.into())));
            };
            if rest.is_empty() {
                return Err(me.err_hint(s, "a relation's end is a path or (PATH FRAME [STEP ...])", Some(usage.into())));
            }
            if let Some(name) = rest[0].sym() {
                let child = me.end_child(&me.name_of(p)?).map_err(|m| me.err(p, m))?;
                let frames = me.frames_of(&child);
                let Some((_, xf)) = frames.iter().find(|(n, _)| n == name) else { return Err(me.err(&rest[0], Self::no_frame(&child, name, &frames))) };
                let mut xf = *xf;
                if rest.len() > 1 {
                    me.own_frame = true;
                    let step = me.eval_at(&rest[1..], &mut me.arg_env());
                    me.own_frame = false;
                    let (step_xf, _) = step?;
                    me.check_xf_no_spatial(&step_xf, s, "placements cannot depend on x, y or z")?;
                    xf = me.compose(&step_xf, &xf);
                }
                return Ok((p.clone(), Some(xf)));
            }
            let is_step = |x: &Sexp| matches!(x.head_args().map(|(h, _)| h), Some("move" | "rot-x" | "rot-y" | "rot-z" | "rot" | "mirror-x" | "mirror-y" | "mirror-z"));
            me.own_frame = true;
            let xf = if rest.len() == 1 && !is_step(&rest[0]) {
                me.frame_value(&rest[0], &mut me.arg_env(), "a relation end's frame")
            } else if rest.iter().all(is_step) {
                me.eval_at(rest, &mut me.arg_env()).map(|(xf, _)| xf)
            } else {
                me.own_frame = false;
                return Err(me.err_hint(s, "a relation's end is a path or (PATH FRAME)", Some(usage.into())));
            };
            me.own_frame = false;
            let xf = xf?;
            me.check_xf_no_spatial(&xf, s, "placements cannot depend on x, y or z")?;
            Ok((p.clone(), Some(xf)))
        };
        let ((a, la), (b, lb)) = (end(self, a)?, end(self, b)?);
        let (pa, pb) = self.relation_ends(&a, &b, usage)?;
        let f = match self.eval(kind, &mut self.arg_env())? {
            Value::Fn(f) => f,
            other => return Err(self.err_hint(kind, format!("KIND must be a function of two frames and two shapes, not a {}", other.kind()), Some(usage.into()))),
        };
        self.relate_kind(c, kind, usage, (pa, la), (pb, lb), f)
    }

    /// Relates the instances at two paths (each read at its frame, or at one given in its own coordinates) by a kind already made.
    pub(super) fn relate_kind(&mut self, c: &Sexp, kind: &Sexp, usage: &str, (pa, la): (String, Option<Xf>), (pb, lb): (String, Option<Xf>), f: Callable) -> R<()> {
        fn uses_param(f: &Callable, idx: usize) -> bool {
            fn uses(e: &Sexp, name: &str) -> bool {
                match &e.k {
                    SK::Sym(s) => s == name,
                    SK::List(xs) => xs.iter().any(|x| uses(x, name)),
                    _ => false,
                }
            }
            match f {
                Callable::Closure(c) => c.params.get(idx).is_some_and(|p| uses(&c.body, p)),
                Callable::User(_, d) => d.params.get(idx).is_some_and(|p| uses(&d.body, p)),
                Callable::Builtin(_) => true,
            }
        }
        let read = |me: &mut Self, p: &str, l: &Option<Xf>, need_shape: bool| -> R<(Value, NodeId)> {
            let (f, on) = me.frame_of(p, None).map_err(|m| me.err(c, m))?;
            if !need_shape {
                let at = match l {
                    Some(l) => me.compose(l, &f),
                    None => f,
                };
                return Ok((Value::Frame(at, on), me.g.constant(0.0)));
            }
            let s = me.end_shape(p).map_err(|m| me.err(c, m))?;
            let Some(l) = l else { return Ok((Value::Frame(f, on), s)) };
            let (inv, at) = (me.inverse(l), me.compose(l, &f));
            let Value::Field(s, _) = me.to_world(&Value::Field(s, None), &inv) else { unreachable!("a placed field is a field") };
            Ok((Value::Frame(at, on), s))
        };
        let (need_a, need_b) = (uses_param(&f, 2), uses_param(&f, 3));
        let ((fa, sa), (fb, sb)) = (read(self, &pa, &la, need_a)?, read(self, &pb, &lb, need_b)?);
        let before: HashSet<usize> = self.materialized.borrow().keys().copied().collect();
        let (moved, banded) = (self.load_t.len(), self.covered.len());
        let takes = match &f {
            Callable::Closure(c) => c.params.len(),
            Callable::User(_, d) => d.params.len(),
            Callable::Builtin(_) => 4,
        };
        let mut args = vec![fa, fb, Value::Field(sa, None), Value::Field(sb, None)];
        if takes == 6 {
            args.push(self.end_attrs(c, &pa)?);
            args.push(self.end_attrs(c, &pb)?);
        }
        let r = match self.call(&f, args, kind)? {
            Value::Relation(r) => r,
            other => return Err(self.err_hint(kind, format!("KIND gave a {}, not a (relation ...)", other.kind()), Some(usage.into()))),
        };
        if self.load_t.len() > moved {
            return Err(self.err_hint(
                kind,
                "KIND read a box of a part that moves (reads t): a box found at load holds over the whole motion, so it would relate the parts over all of it at once, not at each moment",
                Some("relate the parts where neither moves, or claim what the relation means directly".into()),
            ));
        }
        let fixed: Vec<usize> = {
            let mut m = self.materialized.borrow_mut();
            let mut new: Vec<usize> = m.keys().copied().filter(|k| !before.contains(k) && self.has_range(*k)).collect();
            new.iter().for_each(|k| _ = m.remove(k));
            new.extend(self.covered.drain(banded..).map(|c| c.0));
            new.sort_unstable();
            new.dedup();
            new
        };
        let asm = self.building.as_ref().unwrap().asm.name.clone();
        let (file, line, scope) = self.claim_site(c);
        let mut claims = Vec::new();
        for (n, v, lo, hi, tol) in &r.claims {
            let name = format!("relate:{asm}/{pa}~{pb}/{n}");
            if self.asserts.iter().any(|x| x.name == name) {
                return Err(self.err(c, format!("'{pa}' and '{pb}' are related twice with a claim '{n}'")));
            }
            let (l, h) = (self.g.bin_real(BinOp::Sub, *v, *lo), self.g.bin_real(BinOp::Sub, *hi, *v));
            let claim = Claim::Value(self.g.min(l, h), Cmp::Ge, 0.0);
            let text = format!("{} {pa}~{pb}: lo <= {n} <= hi, as value = min({n} - lo, hi - {n}) >= 0", r.kind);
            let terms = vec![(n.clone(), *v), ("lo".into(), *lo), ("hi".into(), *hi)];
            self.asserts.push(AssertDef {
                name: name.clone(),
                claim,
                text,
                bound: None,
                res: None,
                accuracy: *tol,
                quantity: None,
                file: file.clone(),
                scope,
                line,
                terms,
                fixed: fixed.clone(),
            });
            claims.push(name);
        }
        let site = format!("{}:{}", self.file, c.line);
        // Copied out of the kind's value, which goes: its lists stay counted as they are.
        self.env_copied(&r.data, c)?;
        self.text(r.kind.len() + r.zone.as_ref().map_or(0, |z| z.0.len()), c)?;
        let kind = Kind { name: r.kind.clone(), skipped: r.zone.as_ref().map(|z| z.0.clone()), claims, data: r.data.clone(), clauses: r.clauses.clone(), site };
        let back = |me: &mut Self, z: NodeId, l: &Option<Xf>| {
            let Some(l) = l else { return z };
            let Value::Field(z, _) = me.to_world(&Value::Field(z, None), l) else { unreachable!("a placed field is a field") };
            z
        };
        let zone = r.zone.as_ref().map(|z| z.1).map(|z| Zone { a: back(self, z.a, &la), b: z.b.map(|zb| back(self, zb, &lb)) });
        self.building.as_mut().unwrap().asm.relations.push(Relation { a: pa, b: pb, zone, kind: Some(Arc::new(kind)) });
        Ok(())
    }

    pub(crate) fn optional_clauses(
        &mut self,
        clauses: &[Sexp],
        env: &mut Env,
        heads: fn(&dyn ext::Package) -> &'static [&'static str],
        usage: &str,
        instance: Option<&str>,
    ) -> R<Vec<Sexp>> {
        let mut out = Vec::with_capacity(clauses.len());
        for c in clauses {
            let inner = match c.list().unwrap_or(&[]) {
                [h, inner] if h.sym() == Some("optional") => inner,
                _ => {
                    out.push(c.clone());
                    continue;
                }
            };
            for x in self.expand_for_in(std::slice::from_ref(inner), env)? {
                let head = x.list().and_then(|l| l.first()).and_then(|h| h.sym());
                match head {
                    Some(h) if self.registry.packages.iter().any(|p| heads(*p).contains(&h)) => out.push(x.clone()),
                    Some(h) if !KERNEL_CLAUSES.contains(&h) && h != "optional" => {
                        if let Some(instance) = instance
                            && h.ends_with("-limits")
                        {
                            let assembly = &self.building.as_ref().expect("an instance belongs to an assembly").asm.name;
                            self.dropped_limits.entry(assembly.clone()).or_default().push((
                                instance.to_owned(),
                                UncheckedClaim {
                                    name: h.to_owned(),
                                    file: self.file.clone(),
                                    line: x.line,
                                    reason: "this build has no package for the optional joint limit",
                                    claim: "optional joint limit",
                                    declared_at: None,
                                },
                            ));
                        }
                        let loaded: Vec<&str> = self.registry.packages.iter().filter(|p| !heads(**p).is_empty()).map(|p| p.name()).collect();
                        if !loaded.is_empty() {
                            let w = format!(
                                "{}:{}: (optional ({h} ...)) is left out: no package this ink loads ({}) reads '{h}'. Check its spelling",
                                self.file,
                                x.line,
                                loaded.join(", ")
                            );
                            self.warn_once(w);
                        }
                    }
                    _ => return Err(self.err_hint(&x, "(optional CLAUSE) is for a package's clause, not the kernel's", Some(usage.into()))),
                }
            }
        }
        Ok(out)
    }

    pub(crate) fn eval_relation(&mut self, e: &Sexp, args: &[Sexp], env: &mut Env) -> R<Value> {
        let usage = "(relation NAME [(zone WHAT ZA [ZB])] (claim NAME VALUE LO HI [(accuracy x)]) ... \
                     [(data KEY VALUE ...)] [CLAUSE ...] [(optional CLAUSE)]), the value of a kind for (relate A B KIND): overlap of A and B \
                     inside ZA (in A's coordinates) and ZB (in B's) is intended, WHAT saying what that leaves unchecked; each claim LO <= \
                     VALUE <= HI is a value claim (numbers, params, t, frames), allowing VALUE x past them with (accuracy x); data is shown with the \
                     pair; CLAUSE a package's, refused where no package this ink loads owns it, (optional CLAUSE) left out there";
        let Some((n, clauses)) = args.split_first() else { return Err(self.err_hint(e, "bad relation", Some(usage.into()))) };
        let kind = match &n.k {
            SK::Sym(s) | SK::Str(s) => s.clone(),
            _ => return Err(self.err_hint(n, "a relation's name is a name or a string", Some(usage.into()))),
        };
        let mut r = RelationValue { kind, zone: None, claims: Vec::new(), data: Vec::new(), clauses: Vec::new() };
        let mut data = false;
        let clauses = self.expand_for_in(clauses, env)?;
        let clauses = &self.optional_clauses(&clauses, env, |p| p.relation_clauses(), usage, None)?;
        for c in clauses {
            let parts = c.list().unwrap_or(&[]);
            let head = parts.first().and_then(|h| h.sym());
            if let Some((package, h)) = head.and_then(|h| self.registry.relation_clause(h)) {
                if r.clauses.iter().any(|x| x.head == h) {
                    return Err(self.err(c, format!("one ({h} ...) per relation")));
                }
                let mut rd = Reader::in_env(self, env.clone());
                let kept = package.clause(&mut rd, c, h, &parts[1..])?;
                let reads = rd.into_reads();
                r.clauses.push(OwnedClause { package: package.name(), head: h, kept, reads, scope: self.scope, file: self.file.clone(), line: c.line });
                continue;
            }
            match (head, &parts[1.min(parts.len())..]) {
                (Some("zone"), [what, za, zb @ ..]) if zb.len() <= 1 && r.zone.is_none() => {
                    let Value::Str(what) = self.eval(what, env)? else { return Err(self.err_hint(what, "a zone's WHAT is a string", Some(usage.into()))) };
                    let a = self.field(za, env)?;
                    let b = zb.first().map(|zb| self.field(zb, env)).transpose()?;
                    r.zone = Some((what, Zone { a, b }));
                }
                (Some("claim"), [name, v, lo, hi, tol @ ..]) if tol.len() <= 1 => {
                    let name = self.name_of(name)?;
                    if r.claims.iter().any(|x| x.0 == name) {
                        return Err(self.err(c, format!("two claims named '{name}'")));
                    }
                    let mut f = |x: &Sexp| -> R<NodeId> {
                        let f = self.field(x, env)?;
                        if self.g.depends_on_spatial(f) {
                            return Err(self.err(x, "a relation's claims are about numbers (constants, params, t, frames), not fields of x y z"));
                        }
                        Ok(f)
                    };
                    let (v, lo, hi) = (f(v)?, f(lo)?, f(hi)?);
                    let tol = tol.first().map(|t| self.accuracy_clause(t, None, env)).transpose()?;
                    r.claims.push((name, v, lo, hi, tol));
                }
                (Some("data"), kvs) if kvs.len() % 2 == 0 && !data => {
                    data = true;
                    for kv in kvs.chunks(2) {
                        let k = self.name_of(&kv[0])?;
                        let v = self.eval(&kv[1], env)?;
                        r.data.push((k, v));
                    }
                }
                (Some(h), _) if !["zone", "claim", "data"].contains(&h) => {
                    return Err(self.err_hint(
                        c,
                        format!("bad relation clause: '{h}' is not the kernel's, nor from a package this ink loads. Check its name; a package's clause needs an ink that loads that package"),
                        Some(usage.into()),
                    ));
                }
                _ => return Err(self.err_hint(c, "bad relation clause (one zone, one data)", Some(usage.into()))),
            }
        }
        Ok(Value::Relation(Arc::new(r)))
    }
}
