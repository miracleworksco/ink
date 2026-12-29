use super::*;
use load_reads::Read;

mod builtins;
mod forms;

// A belt's stations share its route, and repeated placements share link frames.
// Keys take constants, plus a static obstacle field for routing. Checks are
// recorded once per set of nodes (Doc::state). Node ids distinguish numbers
// with the same float and different exact bounds. Depth preserves call limits.
#[derive(Hash, PartialEq, Eq)]
pub(super) struct PathCall {
    name: &'static str,
    args: Vec<u64>,
    rules: (bool, u32),
    depth: usize,
}

/// What std draws along a path. Its pieces are clipped, its teeth handed from one to the next and its arcs' ends written
/// one way or another as it goes: by numbers that step, through which the shape goes on wherever what it was given does.
const DRAWN_ALONG: [&str; 12] = [
    "path-sweep",
    "path-sweep-at",
    "path-repeat",
    "path-repeat-at",
    "path-repeat-cuts",
    "belt-parts",
    "roller-chain-parts",
    "cable-piece",
    "routed-wire",
    "moving-wire",
    "moving-ribbon",
    "folded-sweep",
];

impl Doc {
    fn path_call(&self, name: &str, args: &[Value]) -> Option<PathCall> {
        let name = ["belt-loop-path", "path-link-at", "routed-paths", "folded-path"].into_iter().find(|&n| n == name)?;
        // A package can intercept a call made by std.
        if self.registry.packages.iter().flat_map(|p| p.values()).any(|n| self.files[0].bindings.contains_key(*n)) || !self.undefined_at_load.borrow().is_empty() {
            return None;
        }
        // Bound both individual keys and the number kept. A vector length
        // carries the high bit so it can never alias a node id.
        fn append(g: &Graph, words: &mut Vec<u64>, v: &Value) -> Option<()> {
            if words.len() >= 256 {
                return None;
            }
            match v {
                Value::Field(n, None) if g.as_const(*n).is_some() => words.push(u64::from(*n)),
                Value::Vec(a) => {
                    words.push(1 << 63 | a.len() as u64);
                    for x in a.iter() {
                        append(g, words, x)?;
                    }
                }
                _ => return None,
            }
            Some(())
        }
        let mut words = Vec::new();
        for (i, v) in args.iter().enumerate() {
            if matches!(name, "routed-paths" | "folded-path")
                && i == 2
                && let Value::Field(n, None) = v
            {
                if self.g.depends_on(*n, |v| v.axis().is_none()) {
                    return None;
                }
                words.push(u64::from(*n));
            } else {
                append(&self.g, &mut words, v)?;
            }
        }
        Some(PathCall { name, args: words, rules: self.g.rules(), depth: self.depth })
    }

    /// The pose at `t`, for one who reads anything of the model but what is measured only when asked for (a published mass's
    /// density, an effort), which has no value here: an error where any other number of it is refused. One who reads part
    /// of it, or what is measured, says so (`Pose`).
    pub fn ctx(&self, overrides: &[(String, Given)], t: f64) -> Result<Ctx, String> {
        let pose = self.pose(overrides, t)?.solved().map_err(|e| e.message)?;
        let estimates = self.solves.iter().filter(|s| estimate::Estimate::of(&self.ext[s.ext]).is_some()).flat_map(|s| &s.owns);
        let every: Vec<NodeId> = estimates.filter_map(|&k| self.g.var_node(Var::Param(k as u32))).collect();
        self.why_none(&every, &pose.ctx).map_or(Ok(pose.ctx), |e| Err(e.message))
    }

    /// The model's numbers at `t`.
    pub fn pose(&self, overrides: &[(String, Given)], t: f64) -> Result<Pose, String> {
        let (ctx, unsolved) = self.ctx_at(overrides, t)?;
        self.check_conditions(&ctx, None, &unsolved.iter().map(|u| u.0).collect::<Vec<_>>(), false, None).map_err(|e| e.message)?;
        Ok(Pose { ctx, unsolved })
    }

    /// The value of `n` in `ctx`; NaN where it reads what has none there (`Pose`).
    pub fn scalar(&self, n: NodeId, ctx: &Ctx) -> f64 {
        self.g.constant_value(n).unwrap_or_else(|| if self.reads_none(n, ctx) { f64::NAN } else { eval_point(&Tape::new(&self.g, n), ctx, [0.0; 3]) })
    }

    fn belt_shape(&self, mut shape: NodeId) -> NodeId {
        use ink_core::graph::Node;
        while let Node::Tag(_, n) | Node::Lipschitz(n, _, _) = self.g.nodes[shape as usize] {
            shape = n;
        }
        shape
    }

    /// Including a belt that has since been cut or distorted.
    pub fn contains_closed_belt(&self, shape: NodeId) -> bool {
        !self.belt_origins.is_empty() && self.g.reachable(&[shape]).iter().any(|n| self.belt_origins.contains_key(n))
    }

    /// A whole belt drawn by std, possibly translated or rotated.
    pub fn closed_belt(&self, shape: NodeId, ctx: &Ctx) -> Option<BeltLoop<'_>> {
        let origin = self.belt_origins.get(&self.belt_shape(shape))?.as_ref()?;
        let drawn = self.drawn.get(origin)?;
        let (profile, width, length, phase) = drawn.belt.as_ref()?;
        Some(BeltLoop {
            profile: profile.value(),
            width: self.scalar(*width, ctx),
            teeth: self.scalar(drawn.row?.round?, ctx),
            length: self.scalar(*length, ctx),
            end_phase: phase.map_or(0., |n| self.scalar(n, ctx)),
        })
    }

    pub fn reduce(&mut self, op: BinOp, ids: &[NodeId]) -> NodeId {
        if ids.is_empty() {
            assert!(matches!(op, BinOp::Min | BinOp::Max), "{op:?} of no fields");
            return self.g.constant(if op == BinOp::Min { 1.0 } else { -1.0 });
        }
        if ids.len() == 1 {
            return ids[0];
        }
        let m = ids.len() / 2;
        let a = self.reduce(op, &ids[..m]);
        let b = self.reduce(op, &ids[m..]);
        self.binary_field(op, a, b)
    }

    pub(super) fn arg_names(&self, ps: &Sexp, what: &str) -> R<(Vec<String>, bool)> {
        let pl = ps.list().ok_or_else(|| {
            self.err_hint(
                ps,
                format!("{what} arguments must be a list of names"),
                Some(match ps.sym().and_then(misread_hint) {
                    Some(_) => "write them in parentheses: (fn f (x y) body), not [x y]".to_string(),
                    None => format!("write them in parentheses, even one: ({ps})"),
                }),
            )
        })?;
        let rest = pl.last().and_then(|p| p.sym()) == Some("...");
        let names = if rest { &pl[..pl.len() - 1] } else { pl };
        if rest && names.is_empty() {
            return Err(self.err(ps, "'...' follows the argument that takes the rest: (a rest ...)"));
        }
        let mut params: Vec<String> = Vec::new();
        for p in names {
            let pn = self.name_of(p)?;
            if pn == "..." {
                return Err(self.err(p, "'...' goes only at the end, after the argument that takes the rest: (a rest ...)"));
            }
            if params.contains(&pn) {
                return Err(self.err(p, format!("duplicate argument '{pn}'")));
            }
            params.push(pn);
        }
        Ok((params, rest))
    }

    pub(super) fn name_of(&self, e: &Sexp) -> R<String> {
        e.sym().map(str::to_string).ok_or_else(|| {
            let word = match &e.k {
                SK::Str(s) => parse(s).ok().and_then(|f| f.iter().map(|w| w.sym()).collect::<Option<Vec<&str>>>().filter(|w| !w.is_empty()).map(|w| w.join("-"))),
                SK::List(l) => l.first().and_then(|w| w.sym()).filter(|_| l.len() == 1).map(str::to_string),
                _ => None,
            };
            self.err_hint(e, format!("expected a name, got {e}"), word.map(|w| format!("a name is a bare word: {w}")))
        })
    }

    pub(super) fn const_v3(&mut self, e: &Sexp) -> R<V3> {
        let mut out = [0.0; 3];
        for (i, (f, at)) in self.point(e)?.into_iter().enumerate() {
            out[i] = self.g.as_const(f).ok_or_else(|| self.err(&at, "expected a constant number"))?;
        }
        Ok(out)
    }

    fn point(&mut self, e: &Sexp) -> R<Vec<(NodeId, Sexp)>> {
        let whole = match &e.k {
            SK::Sym(_) => true,
            SK::List(l) => match l.first() {
                Some(h) if h.sym().is_some_and(is_special) => true,
                Some(h) => matches!(self.eval(h, &mut Vec::new()), Ok(Value::Fn(_))),
                None => false,
            },
            _ => false,
        };
        if whole {
            return match self.eval(e, &mut Vec::new())? {
                Value::Vec(v) if v.len() == 3 => v.iter().map(|c| Ok((self.as_field(c.clone(), e)?, e.clone()))).collect(),
                Value::Vec(v) => Err(self.err(e, format!("expected a point, (x y z) or a vec of three numbers, got a vec of {}", v.len()))),
                other => Err(self.err(e, format!("expected a point, (x y z) or a vec of three numbers, got a {}", other.kind()))),
            };
        }
        let parts = e.list().filter(|p| p.len() == 3).ok_or_else(|| self.err_hint(e, "expected a point (x y z)", Some("or a vec of three numbers, (vec x y z)".into())))?;
        parts.iter().map(|p| Ok((self.field(p, &mut Vec::new())?, p.clone()))).collect()
    }

    pub(super) fn shape_or_point(&mut self, e: &Sexp, env: &mut Env) -> R<Result<NodeId, [NodeId; 3]>> {
        match self.eval_read(e, env)? {
            Value::Field(f, _) => Ok(Ok(f)),
            Value::Point(p) => Ok(Err(p)),
            other => Err(self.err(e, format!("expected a shape (a field) or a point (probe), got a {}: {e}", other.kind()))),
        }
    }

    pub(super) fn corner(&mut self, e: &Sexp) -> R<[NodeId; 3]> {
        let mut out = [0; 3];
        for (i, (f, at)) in self.point(e)?.into_iter().enumerate() {
            if self.g.depends_on_spatial_or_t(f) {
                return Err(self.err(&at, "a corner is a number (constants and params), not a field of x y z or t"));
            }
            out[i] = f;
        }
        Ok(out)
    }

    fn refolded(&mut self, v: Value) -> Value {
        match v {
            Value::Field(f, said) if !self.g.depends_on_spatial(f) => Value::Field(self.g.refolded(f), said),
            Value::Vec(items) => Value::list(items.iter().map(|v| self.refolded(v.clone())).collect()),
            v => v,
        }
    }

    pub(super) fn field(&mut self, e: &Sexp, env: &mut Env) -> R<NodeId> {
        let v = self.eval_read(e, env)?;
        self.as_field(v, e)
    }

    /// `field` of a number the load itself goes by: one with no result is found out even where it is dropped.
    pub(super) fn number(&mut self, e: &Sexp, env: &mut Env) -> R<NodeId> {
        let v = self.eval_named(e, env)?;
        self.as_field(v, e)
    }

    pub(super) fn as_field(&self, v: Value, e: &Sexp) -> R<NodeId> {
        match v {
            Value::Field(f, _) => Ok(f),
            other => Err(self.err(e, format!("expected a field (number expression), got a {}: {e}", other.kind()))),
        }
    }

    fn note_argument(&self, i: usize, name: &str) {
        if self.args.get(i).is_some_and(|(k, _)| k == name) {
            if self.building.is_some() {
                self.load_reads.note([Read::AssemblyInput]);
            }
            self.load_reads.note_set(self.load_reads.args.get(i).and_then(Option::as_ref));
        }
    }

    fn lookup(&mut self, s: &str, at: &Sexp, env: &Env) -> R<Value> {
        if let Some((i, (_, v))) = env.iter().enumerate().rev().find(|(_, (k, _))| k == s) {
            self.note_argument(i, s);
            return Ok(v.clone());
        }
        // Built-in constants cannot be redefined (`check_new_value_name`), so check them
        // directly after local `env` without touching `shadows`, `later`, or scope maps.
        match s {
            "x" => return Ok(Value::Field(self.g.var(Var::X), None)),
            "y" => return Ok(Value::Field(self.g.var(Var::Y), None)),
            "z" => return Ok(Value::Field(self.g.var(Var::Z), None)),
            "t" => {
                let said = units::Said::worked(units::unit("s").expect("the second is a unit"), None, None, &self.file, at.line);
                return Ok(Value::Field(self.g.var(Var::T), Some(Arc::new(said))));
            }
            "pi" => {
                // pi lies between its float and the next.
                let band = ink_core::interval::I::new(std::f64::consts::PI.next_down(), std::f64::consts::PI.next_up());
                let pi = self.g.constant(std::f64::consts::PI);
                return Ok(Value::Field(self.g.real_constant(pi, ink_core::exact::Exact { ratio: None, band }), None));
            }
            "inf" => return Ok(Value::Field(self.g.constant(f64::INFINITY), None)),
            "true" => return Ok(Value::Field(self.g.constant(1.0), None)),
            "false" => return Ok(Value::Field(self.g.constant(0.0), None)),
            _ => {}
        }
        self.shadows(s, at)?;
        if let Some(e) = self.later(s, at) {
            return Err(e);
        }
        if let Some(binding) = self.scoped(s) {
            match &binding.value {
                BoundName::Param(i) => {
                    let i = *i;
                    if self.load_reads.tracking_pose {
                        self.load_reads.note([Read::Param(i)]);
                    }
                    if let Some(given) = self.load_reads.given.get(&Read::Param(i))
                        && let Some(k) = self.load_reads.mass_source(given.iter().copied())
                    {
                        self.load_reads.note([Read::Mass(k)]);
                    }
                    return Ok(Value::Field(self.g.var(Var::Param(i as u32)), self.param_said.get(&i).cloned()));
                }
                BoundName::Def(i) => {
                    self.load_reads.note_set(self.load_reads.defs.get(i));
                    let v = self.defs[*i].1.clone();
                    if self.load_reads.tracking_pose {
                        let mut fields = Vec::new();
                        v.fields_into(&mut fields, true);
                        self.load_reads.note(self.params_read(&fields).into_iter().map(Read::Param));
                    }
                    return Ok(if self.stating { self.refolded(v) } else { v });
                }
                BoundName::Text { param, def } => {
                    self.load_reads.note([Read::Text(*param)]);
                    return Ok(self.defs[*def].1.clone());
                }
                BoundName::Function(f) => {
                    return Ok(Value::Fn(Callable::User(s.to_string(), f.clone())));
                }
            }
        }
        if let Some(hint) = self.hidden_hint(s) {
            return Err(self.err_hint(at, format!("unknown name '{s}'"), Some(hint)));
        }
        let o = self.resolve(s).map_err(|m| self.err(at, m))?;
        if let Some(kind) = self.body(&o).map(|_| "body").or(self.assembly(&o).map(|_| "assembly")) {
            return Err(self.err_hint(at, format!("'{s}' is {} {kind}, not a value", if kind == "body" { "a" } else { "an" }), Some(format!("its field is (shape-of {s})"))));
        }
        if builtin(s).is_some() || is_comparison(s) || FORM_FUNCTIONS.contains(&s) {
            return Ok(Value::Fn(Callable::Builtin(s.to_string())));
        }
        if is_special(s) {
            return Err(self.err_hint(
                at,
                format!("'{s}' is a form, not a function: it cannot be passed as a value"),
                Some(format!("wrap it in a function of its arguments, e.g. (lambda (a b) ({s} a b))")),
            ));
        }
        let mut names: Vec<String> = self.written_params().map(|(_, p)| p.name.clone()).collect();
        names.extend(self.defs.iter().map(|d| d.0.clone()));
        names.extend(self.fns.keys().cloned());
        names.extend(env.iter().map(|(k, _)| k.clone()));
        names.extend(CONSTANTS.iter().map(|c| c.to_string()));
        let instance = self.building.as_ref().is_some_and(|b| b.instance_names.contains_key(s));
        self.asked_ahead(s);
        let undeclared = !s.contains('.') && !instance && !self.files[self.scope.file as usize].declared.contains(s);
        if let Some(h) = misread_hint(s) {
            return Err(self.err_hint(at, format!("unknown name '{s}'"), Some(h.into())));
        }
        let word = CAD_WORDS.iter().any(|w| w.0 == s).then(|| self.unknown_function_hint(s)).flatten();
        let hint = word.or_else(|| closest(s, names.iter().map(|n| n.as_str()))).or_else(|| undeclared.then(|| format!("declare it: (param {s} VALUE) or (def {s} EXPR)")));
        Err(self.err_hint(at, format!("unknown name '{s}'"), hint))
    }

    pub(super) fn callable(&mut self, e: &Sexp, env: &mut Env) -> R<Callable> {
        match self.eval(e, env)? {
            Value::Fn(f) => Ok(f),
            other => Err(self.err(e, format!("expected a function, got a {}", other.kind()))),
        }
    }

    /// Shared, not taken out of its `Arc`: what it holds stays counted (`lists`) while it is read.
    pub(super) fn list(&mut self, e: &Sexp, env: &mut Env) -> R<Arc<Vec<Value>>> {
        match self.eval(e, env)? {
            Value::Vec(v) => Ok(v),
            other => Err(self.err(e, format!("expected a list (vec), got a {}", other.kind()))),
        }
    }

    pub(super) fn const_num(&mut self, e: &Sexp, env: &mut Env) -> R<f64> {
        let f = self.number(e, env)?;
        self.const_of(e, f)
    }

    pub(super) fn const_of(&mut self, e: &Sexp, f: NodeId) -> R<f64> {
        self.load_number(e, f)?.ok_or_else(|| self.err_hint(e, "expected a number known at load time", Some("constants and params work here; x, y, z and t do not".into())))
    }

    /// A place in a record as a value: `e` asked for it.
    pub(super) fn json_value(&mut self, d: &Data, e: &Sexp) -> R<Value> {
        use serde_json::Value as J;
        if d.is_object() {
            return Ok(Value::Data(d.clone()));
        }
        match d.value() {
            J::Array(a) => self.list_from(a.len(), "an array", e, |me, i| match &a[i] {
                J::Array(_) | J::Object(_) => me.json_value(&d.nth(i), e),
                v => me.json_scalar(v, e),
            }),
            v => self.json_scalar(v, e),
        }
    }

    fn json_scalar(&mut self, v: &serde_json::Value, e: &Sexp) -> R<Value> {
        use serde_json::Value as J;
        Ok(match v {
            J::Number(n) => {
                // A record's 3.2 is the decimal a literal 3.2 is, not a double 1e-16 away.
                let plain = self.g.constant(n.as_f64().ok_or_else(|| self.err(e, "number out of range"))?);
                let f = match ink_core::exact::Ratio::of_decimal(&n.to_string()) {
                    Some(r) => self.g.real_constant(plain, ink_core::exact::Exact::of(r)),
                    None => plain,
                };
                Value::Field(f, None)
            }
            J::Bool(b) => Value::Field(self.g.constant(if *b { 1.0 } else { 0.0 }), None),
            J::String(s) => {
                if let Some((x, why)) = crate::inexact::either_read(s) {
                    self.load_reads.note_either(why.to_string());
                    return Ok(Value::Field(self.g.constant(x), None));
                }
                self.text(s.len(), e)?;
                Value::Str(s.clone())
            }
            _ => return Err(self.err(e, "null is not a value")),
        })
    }

    /// A record's value as JSON: constants, strings, vecs of them and records; a record is fixed when written.
    fn record_json(&mut self, e: &Sexp, v: &Value) -> R<serde_json::Value> {
        self.json_copied(v, e)?;
        Ok(match v {
            Value::Field(f, _) => {
                let n = self.g.as_const(*f).ok_or_else(|| self.err(e, "a record's numbers are constants: this one reads a param, t or x y z"))?;
                serde_json::Number::from_f64(n).map(serde_json::Value::Number).ok_or_else(|| self.err(e, format!("a record's number must be finite, not {n}")))?
            }
            Value::Str(s) => serde_json::Value::String(s.clone()),
            Value::Vec(xs) => serde_json::Value::Array(xs.iter().map(|x| self.record_json(e, x)).collect::<R<_>>()?),
            Value::Data(d) => d.value().clone(),
            other => return Err(self.err(e, format!("a record holds numbers, strings, vecs and records, not a {}", other.kind()))),
        })
    }

    fn reads_moving_input(&self, roots: &[NodeId], env: &Env) -> bool {
        let n = self.inputs.last().map_or(0, |&n| n.min(env.len()));
        let mut inputs = Vec::new();
        env[..n].iter().for_each(|(_, v)| v.fields_into(&mut inputs, false));
        inputs.retain(|&i| self.g.as_const(i).is_none() && self.g.depends_on_spatial(i));
        if inputs.is_empty() {
            return false;
        }
        let read = self.g.reachable(roots);
        inputs.iter().any(|&i| read.binary_search(&i).is_ok())
    }

    pub(super) fn call(&mut self, f: &Callable, args: Vec<Value>, at: &Sexp) -> R<Value> {
        self.spend(1, at)?;
        match f {
            Callable::Builtin(name) if FORM_FUNCTIONS.contains(&name.as_str()) => self.call_form(name, args, at),
            Callable::Builtin(name) => self.apply_builtin(name, args, at),
            Callable::User(name, d) => self.call_user_fn(name, d, args, at),
            Callable::Closure(c) => {
                self.env_copied(&c.env, at)?;
                let mut env = Vec::with_capacity(c.env.len() + c.params.len());
                env.extend_from_slice(&c.env);
                self.call_body("lambda", &c.params, c.rest, &c.body, c.file.clone(), c.scope, c.assembly.clone(), env, args, at)
            }
        }
    }

    fn call_user_fn(&mut self, name: &str, d: &FnDef, args: Vec<Value>, at: &Sexp) -> R<Value> {
        if d.scope == Scope::STD && DRAWN_ALONG.contains(&name) {
            return self.call_drawn(name, d, args, at);
        }
        self.call_recorded(name, d, args, at)
    }

    #[inline(always)]
    fn call_recorded(&mut self, name: &str, d: &FnDef, args: Vec<Value>, at: &Sexp) -> R<Value> {
        let capture = self.construction_active() && d.scope == Scope::STD && construction::is_canonical_std_op(name);
        if capture {
            let saved_args = args.clone();
            self.construction_suppress_push();
            let res = self.call_body(name, &d.params, d.rest, &d.body, d.file.clone(), d.scope, None, Vec::with_capacity(d.params.len()), args, at);
            self.construction_suppress_pop();
            if let Ok(val) = &res {
                self.record_std_call(name, &saved_args, val);
            }
            return res;
        }
        self.call_body(name, &d.params, d.rest, &d.body, d.file.clone(), d.scope, None, Vec::with_capacity(d.params.len()), args, at)
    }

    /// How the row a call of `DRAWN_ALONG` draws runs, if it draws one.
    fn row_of(&mut self, name: &str, args: &[Value]) -> Option<crate::model::Row> {
        let list = |v: &Value| if let Value::Vec(v) = v { Some(v.clone()) } else { None };
        let field = |v: &Value| if let Value::Field(n, _) = v { Some(*n) } else { None };
        // What it is drawn from, its path, how far it is on, and its pitch along each piece, or one for all.
        let (path, phase, period, pitches) = match (name, args) {
            ("path-repeat", [_, path, pitch, shift]) => (path, field(shift)?, field(pitch)?, None),
            ("path-repeat-at" | "path-repeat-cuts", [row, path, ..]) => {
                let row = list(row)?;
                (path, field(row.get(2)?)?, field(row.get(1)?)?, None)
            }
            ("belt-parts", [belt, pitches, path, _, _, shift, _]) | ("roller-chain-parts", [belt, pitches, path, shift, _]) => {
                // Its inner and pin links in turn, a chain is the same again two on.
                let same = self.record_number(belt, "pitch")? * if name == "belt-parts" { 1.0 } else { 2.0 };
                (path, field(shift)?, self.g.constant(same), Some((list(pitches)?, if name == "belt-parts" { 1.0 } else { 2.0 })))
            }
            _ => return None,
        };
        let path = list(path)?;
        let closed = self.g.as_const(field(path.get(2)?)?) == Some(1.0);
        let round = match (closed, pitches) {
            (false, _) => None,
            (true, None) => Some(self.g.bin(BinOp::Div, field(path.get(4)?)?, period)),
            (true, Some((pitches, per))) => {
                let mut round = self.g.constant(0.0);
                for (piece, pitch) in list(path.first()?)?.iter().zip(pitches.iter()) {
                    let (long, pitch) = (field(list(piece)?.get(1)?)?, field(pitch)?);
                    let n = self.g.bin(BinOp::Div, long, pitch);
                    round = self.g.add(round, n);
                }
                let per = self.g.constant(per);
                Some(self.g.bin(BinOp::Div, round, per))
            }
        };
        Some(crate::model::Row { phase, period, round })
    }

    /// A call of what draws along a path, kept with what it is given. On its own: every call nested pays for this frame's
    /// size.
    #[inline(never)]
    fn call_drawn(&mut self, name: &str, d: &FnDef, args: Vec<Value>, at: &Sexp) -> R<Value> {
        // What is drawn along it first: a shape, where the rest are numbers and where it is read from.
        let (mut given, mut shape) = (Vec::new(), Vec::new());
        args.iter().for_each(|a| a.fields_into(&mut given, true));
        args.first().into_iter().for_each(|a| a.fields_into(&mut shape, true));
        let row = self.row_of(name, &args);
        let belt = match (name, args.as_slice(), row.and_then(|r| r.round)) {
            ("belt-parts", [Value::Data(profile), _, Value::Vec(path), Value::Field(width, _), _, _, Value::Vec(end)], Some(_)) => match path.get(4) {
                Some(Value::Field(length, _)) => {
                    let phase = end.first().and_then(|v| if let Value::Field(n, _) = v { Some(*n) } else { None });
                    Some((profile.clone(), *width, *length, phase))
                }
                _ => None,
            },
            _ => None,
        };
        let drawn = self.call_recorded(name, d, args, at)?;
        if let Value::Field(n, _) = &drawn {
            if belt.is_some() {
                self.belt_origins.insert(self.belt_shape(*n), Some(*n));
            }
            self.drawn.insert(*n, crate::model::AlongPath { given, shape, row, belt });
        }
        Ok(drawn)
    }

    #[allow(clippy::too_many_arguments)]
    fn call_body(
        &mut self,
        label: &str,
        params: &[String],
        rest: bool,
        body: &Sexp,
        file: Arc<str>,
        scope: Scope,
        assembly: Option<Arc<str>>,
        mut env: Env,
        mut args: Vec<Value>,
        at: &Sexp,
    ) -> R<Value> {
        if rest && args.len() + 1 >= params.len() {
            let more = args.split_off(params.len() - 1);
            args.push(self.counted(Value::list(more), at)?);
        }
        if args.len() != params.len() {
            let (n, ps) = if rest { (format!("{} or more", params.len() - 1), format!("{} ...", params.join(" "))) } else { (params.len().to_string(), params.join(" ")) };
            let shape_arg = matches!(args.first(), Some(Value::Field(f, _)) if self.g.as_const(*f).is_none());
            let hint = (label == "move" && args.len() == 3 && shape_arg).then(|| "move takes (move shape dx dy dz) with dz even in 2D (use 0)".into());
            return Err(self.err_hint(at, format!("'{label}' takes {n} argument(s) ({ps}), got {}", args.len()), hint));
        }
        for (p, a) in params.iter().zip(args) {
            env.push((p.clone(), a));
        }
        if self.depth >= MAX_CALL_DEPTH {
            return Err(self.err(at, format!("call depth exceeded {MAX_CALL_DEPTH} in '{label}' (recursion is not allowed)")));
        }
        self.spend(1, at)?;
        let holds = env.len();
        self.running(holds, at)?;
        self.depth += 1;
        self.inputs.push(env.len());
        // Its names are its own, not the arguments of what is being built.
        let arg_reads = std::mem::take(&mut self.load_reads.args);
        self.calls.push((label.to_string(), self.file.clone(), at.line));
        let saved = (std::mem::replace(&mut self.file, file), std::mem::replace(&mut self.scope, scope));
        let local = std::mem::replace(&mut self.local_assembly, assembly);
        let r = self.eval(body, &mut env);
        self.returned(holds);
        self.load_reads.args = arg_reads;
        self.local_assembly = local;
        (self.file, self.scope) = saved;
        let (label, ..) = self.calls.pop().expect("pushed above");
        self.inputs.pop();
        self.depth -= 1;
        r.map_err(|mut e| {
            e.called_from.push((label, self.file.to_string(), at.line, at.col));
            e
        })
    }

    /// The arguments `args` of the form `at`.
    pub(super) fn eval_all(&mut self, args: &[Sexp], env: &mut Env, at: &Sexp) -> R<Vec<Value>> {
        self.gather(args.len(), at, |d, i| d.eval(&args[i], env))
    }

    pub(super) fn eval(&mut self, e: &Sexp, env: &mut Env) -> R<Value> {
        self.eval_with_properties(e, env, None)
    }

    pub(super) fn eval_with_properties(&mut self, e: &Sexp, env: &mut Env, material_of: Option<&str>) -> R<Value> {
        self.load_reads.note_set(e.reads.as_ref());
        let items = match &e.k {
            SK::Num(v, unit, exact) => {
                if self.scope != Scope::STD && self.wild_written.is_none() && crate::graph::wild(*v) {
                    self.wild_written = Some((*v, format!("{}:{}", self.file, e.line)));
                }
                let plain = if self.scope == Scope::STD { self.g.own(*v) } else { self.g.constant(*v) };
                let f = match exact {
                    Some(sexp::Literal { exact, decimal: Some(d), .. }) => self.g.decimal_constant(plain, *exact, d.clone()),
                    Some(l) => self.g.real_constant(plain, l.exact),
                    None => plain,
                };
                let said = unit.as_ref().map(|w| match w {
                    sexp::Written::Here(unit, written) => {
                        Arc::new(units::Said { explicit_when: None, unit, written: *written, file: Arc::from(&*self.file), line: e.line, powers: None })
                    }
                    sexp::Written::From(s) => Arc::new((**s).clone()),
                });
                return Ok(Value::Field(f, said));
            }
            SK::Str(s) => {
                self.text(s.len(), e)?;
                return Ok(Value::Str(s.clone()));
            }
            SK::Sym(s) => {
                let r = self.lookup(s, e, env);
                if let Ok(Value::Str(text)) = &r {
                    self.text(text.len(), e)?;
                }
                return r;
            }
            SK::For(_) => return Err(self.err(e, "for is a form, not an expression")),
            SK::BuiltIn(s) => return Err(self.err(e, format!("the built-in {s} is written only at the head of a form"))),
            SK::List(items) => items,
        };
        // What it reads is gone once it is worked out (`Lists::back`).
        let held = self.lists.mark();
        let Some(head) = items.first() else { return Err(self.err(e, "empty list () is not an expression")) };
        let args = &items[1..];
        let (name, shadowed) = match &head.k {
            SK::BuiltIn(n) => (n.as_str(), false),
            SK::Sym(n) => (n.as_str(), self.shadows(n, head)?),
            _ => {
                let Value::Fn(f) = self.eval(head, env)? else {
                    return Err(self.err(head, format!("expected a function at the head of {e}")));
                };
                let vals = self.eval_all(args, env, e)?;
                let r = self.call(&f, vals, e);
                self.lists.back(held, &r);
                return r;
            }
        };
        match name {
            _ if shadowed => {}
            "let" => {
                let [binds, body] = args else { return Err(self.err(e, "usage: (let ((name expr) ...) body)")) };
                let bl = binds.list().ok_or_else(|| self.err(binds, "let bindings must be a list of (name expr)"))?;
                let mark = env.len();
                for b in bl {
                    let [n, v] = b.list().unwrap_or(&[]) else { return Err(self.err(b, "let binding must be (name expr)")) };
                    let n = self.name_of(n)?;
                    if is_reserved(&n) {
                        return Err(self.err_hint(b, format!("'{n}' is a built-in name"), Some(reserved_hint())));
                    }
                    let v = self.eval(v, env)?;
                    env.push((n, v));
                }
                let r = self.eval(body, env);
                env.truncate(mark);
                self.lists.back(held, &r);
                return r;
            }
            "vec" => return self.list_from(args.len(), name, e, |d, i| d.eval(&args[i], env)),
            "unit" => {
                let [v] = args else { return Err(self.err(e, "usage: (unit vec): the unit vector along a vec of fields")) };
                let Value::Vec(items) = self.eval(v, env)? else { return Err(self.err(v, "unit expects a vec")) };
                let fs = items.iter().map(|i| if let Value::Field(f, _) = i { Some(*f) } else { None }).collect::<Option<Vec<_>>>();
                let fs = fs.filter(|f| !f.is_empty()).ok_or_else(|| self.err(v, "unit expects a vec of fields (numbers)"))?;
                let hint = "(unit v) is v / |v|, which needs v nonzero (a path's tangent is zero between two equal points, and a sweep's first normal where `up` lies along its first segment); where it reads a param or t, keep it nonzero over their ranges";
                let (u, _) = self.unit(&fs, e, &format!("the vector of {e}"), hint, false)?;
                return self.list_from(u.len(), name, e, |_, i| Ok(Value::Field(u[i], None)));
            }
            "if" | "reduce" | "fold" | "apply" | "len" | "diff" => {
                let r = self.eval_author(name, e, args, env);
                self.lists.back(held, &r);
                return r;
            }
            "lambda" | "map" | "flatten" | "range" | "concat" | "char-codes" | "slice" | "read-json" | "get" => {
                let r = self.eval_author(name, e, args, env);
                self.lists.back(held, &r);
                return self.counted(r?, e);
            }
            "nth" => {
                let [v, i] = args else { return Err(self.err(e, "usage: (nth vec index)")) };
                let Value::Vec(items) = self.eval(v, env)? else { return Err(self.err(v, "nth expects a vec")) };
                let i = self.whole(i, env, "an nth index")?;
                let k = if i < 0.0 { items.len() as f64 + i } else { i };
                let v =
                    (k >= 0.0).then(|| items.get(k as usize).cloned()).flatten().ok_or_else(|| self.err(e, format!("index {i} out of range for vec of length {}", items.len())))?;
                let r = self.text_read(v, e);
                self.lists.back(held, &r);
                return r;
            }
            "data" => {
                // (data KEY VALUE ...), bare-name keys: a record of the values, as a relation's data clause.
                let keyed = !args.is_empty() && args.len() % 2 == 0 && args.iter().step_by(2).all(|k| matches!(k.k, SK::Sym(_)));
                let v = match args {
                    _ if keyed => {
                        let mut m = serde_json::Map::new();
                        for kv in args.chunks(2) {
                            let key = kv[0].sym().unwrap().to_string();
                            let v = if let Some(body) = material_of {
                                let (v, read) = self.reading(|me| me.eval(&kv[1], env));
                                self.load_reads.properties.insert((body.to_string(), key.clone()), read);
                                v?
                            } else {
                                self.eval(&kv[1], env)?
                            };
                            m.insert(key, self.record_json(&kv[1], &v)?);
                        }
                        serde_json::Value::Object(m)
                    }
                    [single] => single.to_json(),
                    _ => serde_json::Value::Array(args.iter().map(|a| a.to_json()).collect()),
                };
                let r = Ok(Value::Data(Data::new(v)));
                self.lists.back(held, &r);
                return self.counted(r?, e);
            }
            "warp" => return self.eval_warp(e, args, env),
            "probe" => {
                let [px, py, pz] = args else {
                    return Err(self.err_hint(e, "wrong arguments", Some("usage: (probe x y z): a point, for claims that it is in a shape or not".into())));
                };
                let mut at = [0; 3];
                for (k, a) in [px, py, pz].into_iter().enumerate() {
                    let f = self.field(a, env)?;
                    if self.g.depends_on_spatial(f) {
                        return Err(self.err(a, "a point's coordinates are numbers (constants and params), not fields of x y z"));
                    }
                    at[k] = f;
                }
                return Ok(Value::Point(at));
            }
            "tag" => return self.eval_tag(e, args, env).and_then(|v| self.counted(v, e)),
            "real" => {
                let [a] = args else { return Err(self.err(e, "usage: (real value) uses the value in real arithmetic")) };
                let Value::Field(n, unit) = self.eval(a, env)? else { return Err(self.err(a, "real expects a scalar field")) };
                let out = self.g.real(n);
                self.record_transparent(n, out);
                return Ok(Value::Field(out, unit));
            }
            "lipschitz" => {
                let [k, f] = args else { return Err(self.err(e, "usage: (lipschitz k field) promises |grad field| <= k in x y z (exact distance: 1); proofs trust it")) };
                let v = self.eval(f, env)?;
                let said = if let Value::Field(_, s) = &v { s.clone() } else { None };
                let (k, f) = (self.field(k, env)?, self.as_field(v, f)?);
                if self.reads_moving_input(&[k, f], env) {
                    return Ok(Value::Field(f, said));
                }
                let out = self.g.lipschitz(f, k);
                self.record_transparent(f, out);
                return Ok(Value::Field(out, said));
            }
            "corner-reach" => {
                let (a, b, r, guard) = match args {
                    [a, b, r] => (self.field(a, env)?, self.field(b, env)?, self.field(r, env)?, self.g.constant(-1.0)),
                    [a, b, r, g] => (self.field(a, env)?, self.field(b, env)?, self.field(r, env)?, self.field(g, env)?),
                    _ => return Err(self.err(e, "usage: (corner-reach a b r [guard])")),
                };
                return Ok(Value::Field(self.g.corner_reach(a, b, r, guard), None));
            }
            "attr-of" => return self.eval_attr_of(e, args).and_then(|v| self.counted(v, e)),
            "attr" => return self.eval_attr(e, args).and_then(|v| self.counted(v, e)),
            "grid-bake" | "import-stl" | "redistance" | "bounds" | "profile-reach" => return self.eval_services(name, e, args, env).and_then(|v| self.counted(v, e)),
            "path-piece" if self.scope == Scope::STD => return self.route_piece(e, args, env).and_then(|v| self.counted(v, e)),
            "route-pieces" if self.scope == Scope::STD => return self.route_pieces(e, args, env).and_then(|v| self.counted(v, e)),
            "fold-radius" if self.scope == Scope::STD => return self.fold_radius(e, args, env).and_then(|v| self.counted(v, e)),
            "route-loose" if self.scope == Scope::STD => return self.route_loose(e, args, env).and_then(|v| self.counted(v, e)),
            "route-folds" if self.scope == Scope::STD => return self.route_folds(e, args, env).and_then(|v| self.counted(v, e)),
            "print-overhang" if self.scope == Scope::STD => return self.eval_print_overhang(e, args, env),
            "print-bridge" if self.scope == Scope::STD => return self.eval_print_bridge(e, args, env),
            "material" | "by-body" => return self.eval_materials(name, e, args, env).and_then(|v| self.counted(v, e)),
            "check" => return self.eval_check(e, args, env),
            "offset-shape" => return self.eval_offset(e, args, env),
            "ranged" => return self.eval_ranged(e, args, env),
            "estimate-when" => return estimate::read(self, env, e, args).and_then(|v| self.counted(v, e)),
            "error" => {
                let usage = "usage: (error \"text\" [VALUE ...]): a load error saying text and the values after it (strings as written, numbers, records), where it is evaluated (a library refusing an input no part has)";
                let [m, rest @ ..] = args else { return Err(self.err_hint(e, "bad error", Some(usage.into()))) };
                let Value::Str(mut m) = self.eval(m, env)? else { return Err(self.err_hint(e, "an error's text is a string", Some(usage.into()))) };
                for x in rest {
                    let v = self.eval(x, env)?;
                    m += &self.said_text(&v, x)?;
                }
                return Err(self.err(e, m));
            }
            "met-by" => return self.eval_met_by(e, args),
            "relation" => {
                let r = self.eval_relation(e, args, env);
                self.lists.back(held, &r);
                return self.counted(r?, e);
            }
            "polygon" => return self.eval_polygon(e, args, env),
            "font" | "glyph-2d" | "glyph-metrics" | "glyph-run" | "glyph-reach" => return self.eval_font(name, e, args, env).and_then(|v| self.counted(v, e)),
            "revolve-z" => return self.eval_revolve(e, args, env),
            "study-field" => {
                self.load_reads.note([Read::Other]);
                return self.eval_result(e, args, env).and_then(|v| self.counted(v, e));
            }
            "at" => {
                let (xf, on) = self.eval_at(args, env)?;
                return Ok(Value::Frame(xf, on));
            }
            "sin-cos-deg" => {
                let [arg] = args else { return Err(self.err(e, "sin-cos-deg takes one angle in degrees")) };
                let deg = self.field(arg, env)?;
                // std's (rotate-z shape deg) given (rotate-z deg shape): its shape a number, its angle a shape.
                if let Some((rot, file, line)) = self.calls.last().filter(|(c, ..)| matches!(c.as_str(), "rotate-x" | "rotate-y" | "rotate-z"))
                    && self.g.depends_on_spatial(deg)
                    && let Some((_, Value::Field(shape, _))) = env.first()
                    && !self.g.depends_on_spatial(*shape)
                {
                    let hint = format!("'{rot}' takes the shape first and the angle in degrees second: ({rot} shape deg), not ({rot} deg shape)");
                    let msg = format!("{rot}'s angle in degrees depends on x, y or z, and its shape does not: did you pass a shape where degrees go?");
                    return Err(InkError { file: file.to_string(), line: *line, col: 0, ..self.err_hint(arg, msg, Some(hint)) });
                }
                return Ok(Value::list(turn_sin_cos(&mut self.g, deg).map(|n| Value::Field(n, None)).to_vec()));
            }
            "axes" => return Ok(Value::Frame(self.eval_axes(e, args, env)?, Arc::from([]))),
            "member-frames" => {
                let [end, first, last] = args else { return Err(self.err(e, "usage: (member-frames END FIRST LAST)")) };
                let Value::Frame(_, on) = self.eval(end, env)? else { return Err(self.err(end, "expected a relation end's frame")) };
                let names = [self.name_of(first)?, self.name_of(last)?];
                self.load_reads.note([Read::Other]);
                return self.member_frames(e, &on, names).and_then(|v| self.counted(v, e));
            }
            "frame-of" => return self.eval_frame_of(e, args, env),
            "place" => {
                let [v, f] = args else { return Err(self.err_hint(e, "wrong arguments", Some("usage: (place SHAPE F): SHAPE, written in F's coordinates, put at F".into()))) };
                let v = self.eval(v, env)?;
                let f = self.frame_value(f, env, "place's second argument")?;
                if let Value::Vec(_) = v {
                    let map = self.inverse_map(&f);
                    return self.mapped(&v, name, e, &mut |d, v| d.placed_value(v, &f, &map));
                }
                return Ok(self.to_world(&v, &f));
            }
            "shape-of" => return self.eval_shape_of(e, args, env),
            _ => {}
        }
        if let Some((i, (_, Value::Fn(f)))) = env.iter().enumerate().rev().find(|(_, (k, _))| k == name) {
            self.note_argument(i, name);
            let f = f.clone();
            let vals = self.eval_all(args, env, e)?;
            let r = self.call(&f, vals, e);
            self.lists.back(held, &r);
            return r;
        }
        if !shadowed {
            if let Some(b) = builtin(name) {
                let r = self.eval_builtin_fast(name, b, args, e, env);
                self.lists.back(held, &r);
                return r;
            }
            if is_comparison(name) {
                let r = self.eval_cmp_fast(name, args, e, env);
                self.lists.back(held, &r);
                return r;
            }
        }
        if let Some((p, h)) = self.registry.value(name) {
            self.load_reads.note([Read::Other]);
            self.env_copied(env, e)?;
            let r = p.value(&mut Reader::in_env(self, env.clone()), e, h, args);
            self.lists.back(held, &r);
            return self.counted(r?, e);
        }
        // Resolve user calls in the writing file: syntax readers above must see their own words even if a module defines one as a fn.
        if let Some(mut err) = self.later(name, head) {
            err.hint = self.top_form_hint(e, "an expression").or(err.hint);
            return Err(err);
        }
        let with_shadow = |d: &Doc, mut err: InkError| {
            if shadowed && err.called_from.is_empty() && (err.line, err.col) == (e.line, e.col) {
                err.hint = Some(d.shadow_hint(name));
            }
            err
        };
        if let Some(d) = self.function(name).cloned() {
            // In the standard difference only the first solid supplies material.
            // Cutters still determine geometry, placement and every parameter read.
            let vals = if d.scope == Scope::STD && name == "subtract" {
                self.gather(args.len(), e, |me, i| {
                    if i == 0 {
                        return me.eval(&args[i], env);
                    }
                    let (value, reads) = me.reading_separately(|me| me.eval(&args[i], env));
                    if let Some(reads) = reads {
                        me.load_reads.note(reads.iter().copied().filter(|r| !matches!(r, Read::Shape(_))));
                    }
                    value
                })
            } else {
                self.eval_all(args, env, e)
            }
            .map_err(|err| by_position(err, &self.file, name, &d.params, d.rest, args))?;
            let path = if d.scope == Scope::STD { self.path_call(name, &vals) } else { None };
            if let Some((value, reads)) = path.as_ref().and_then(|k| self.path_calls.get(k)) {
                self.load_reads.note_set(reads.as_ref());
                return Ok(value.clone());
            }
            let (r, reads) = match path {
                Some(_) => self.reading(|me| me.call_user_fn(name, &d, vals, e)),
                None => (self.call_user_fn(name, &d, vals, e), None),
            };
            self.lists.back(held, &r);
            let value = r.map_err(|err| with_shadow(self, err))?;
            if let Some(key) = path
                && self.path_calls.len() < 1024
                && key.rules == self.g.rules()
                && self.undefined_at_load.borrow().is_empty()
            {
                self.path_calls.insert(key, (value.clone(), reads));
            }
            return Ok(value);
        }
        if let Some(Value::Fn(f)) = self.def(name).cloned() {
            self.load_reads.note_set(self.def_index_of(name).and_then(|i| self.load_reads.defs.get(&i)));
            let vals = self.eval_all(args, env, e)?;
            let r = self.call(&f, vals, e);
            self.lists.back(held, &r);
            return r.map_err(|err| with_shadow(self, err));
        }
        let shadow = shadowed.then(|| self.shadow_hint(name));
        if let Some(v) = self.def(name) {
            return Err(self.err_hint(head, format!("'{name}' is a def holding a {}, not a function", v.kind()), shadow));
        }
        if shadowed && self.param_index(name).is_some() {
            return Err(self.err_hint(head, format!("'{name}' is a param, not a function"), shadow));
        }
        let hint = if let Some(h) = self.hidden_hint(name) {
            Some(h)
        } else if self.registry.top_forms().split(", ").any(|f| f == name) {
            let here = match name {
                "fn" => "; a function value here is (lambda (args) body)",
                "def" | "param" => "; a local name here is (let ((name value)) body)",
                _ => "",
            };
            Some(format!("'{name}' is a top-level form, written only at a file's top level (`ink spec --section \"Top-level forms\"`){here}"))
        } else if matches!(name, "turn" | "slide") {
            Some(format!("'{name}' is an instance motion. Put a placement before it, e.g. (instance p part (at) ({name} z 10))"))
        } else if let Some(axis) = name.strip_prefix("rot-").filter(|a| ["x", "y", "z"].contains(a)) {
            Some(format!("'{name}' is a placement step, written inside (at ...); a shape turns by std's (rotate-{axis} f deg)"))
        } else if !self.std_imported && in_std(name) {
            Some(format!("'{name}' is in the standard library: add (import \"std\")"))
        } else {
            self.unknown_function_hint(name)
        };
        Err(self.err_hint(head, format!("unknown function '{name}'"), hint))
    }

    fn unknown_function_hint(&self, name: &str) -> Option<String> {
        let mut names: Vec<String> = self.fns.keys().cloned().collect();
        names.extend(SPECIAL.iter().map(|s| s.to_string()));
        names.extend(BUILTINS.iter().map(|(n, _)| n.to_string()));
        names.sort();
        unknown_function_hint(name, &names, self.std_imported)
    }
}

/// An argument written by name, `(cylinder-z :r 2 3)` or `r=2`, is said once as `name`'s by position.
fn by_position(mut err: InkError, file: &str, name: &str, params: &[String], rest: bool, args: &[Sexp]) -> InkError {
    let here = err.called_from.is_empty() && err.file == file;
    let named = args.iter().find(|a| here && (a.line, a.col) == (err.line, err.col) && a.sym().is_some_and(|s| misread_hint(s) == Some(BY_NAME)));
    if let Some(s) = named.and_then(Sexp::sym) {
        err.message = format!("'{name}' takes its arguments by position, not by name: '{s}'");
        err.hint = Some(format!("write ({name} {}{}), a value in each place", params.join(" "), if rest { " ..." } else { "" }));
    }
    err
}
