use super::*;
use load_reads::ReadSet;

mod bolt_pattern;
mod drive;
mod harness;
mod port;
mod rail;
mod relate;
pub(crate) mod wiring;

ink_core::saved! {
#[derive(Clone, Default)]
pub(super) struct NativeSheet {
    pub(super) value: Option<Arc<Vec<Value>>>,
    pub(super) folded: bool,
}
}

impl Building {
    pub(super) fn instance(&self, name: &str) -> Option<&Instance> {
        self.instance_names.get(name)?.map(|i| &self.asm.instances[i])
    }

    fn push_instance(&mut self, instance: Instance) {
        self.instance_names.insert(instance.name.clone(), Some(self.asm.instances.len()));
        self.asm.instances.push(instance);
    }
}

impl Doc {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build(
        &mut self,
        n: String,
        of: Option<String>,
        def: &ArgDef,
        env: Env,
        reads: Vec<ReadSet>,
        params: Vec<(String, String)>,
        passed: Option<(Arc<str>, u32, Scope)>,
        body: bool,
        at: &Sexp,
        swaps: Vec<Swap>,
    ) -> R<()> {
        let file = passed.as_ref().map_or(def.file.clone(), |p| p.0.clone());
        let swapped = !swaps.is_empty();
        let name = n.clone();
        if body
            && of.is_some()
            && let Some(rec) = &mut self.construction
        {
            rec.arguments.insert(n.clone(), env.iter().map(|(_, v)| v.clone()).collect());
        }
        let building = if body {
            None
        } else {
            if of.is_none() {
                self.defined.push(n.clone());
            }
            let asm = Assembly {
                name: n.clone(),
                params: params.clone(),
                of: of.clone(),
                instances: Vec::new(),
                coordinate_inputs: Vec::new(),
                frames: Vec::new(),
                ports: Default::default(),
                wirings: Vec::new(),
                free_wires: Vec::new(),
                unlaid: false,
                frame_on: Vec::new(),
                mixed_frames: Vec::new(),
                mixed_placements: HashSet::new(),
                variable_bodies: HashSet::new(),
                relations: Vec::new(),
                clauses: Vec::new(),
                file: file.clone(),
                mass: None,
                scope: def.scope,
                chain: None,
            };
            Some(Building { asm, instance_names: HashMap::new(), passed, mass: Vec::new(), read: Vec::new(), swaps, short: Vec::new(), unsettled: None })
        };
        let local = std::mem::replace(&mut self.local_assembly, building.as_ref().map(|b| Arc::from(b.asm.name.as_str())));
        let parent = std::mem::replace(&mut self.building, building);
        let args = std::mem::replace(&mut self.args, env);
        let arg_reads = std::mem::replace(&mut self.load_reads.args, reads);
        if !body {
            self.asm_depth += 1;
        }
        let (r, read) = self.reading(|me| {
            me.in_def(def, |me| {
                let clauses = me.expand_for(&def.clauses)?;
                if body {
                    return me.body_clauses(n, of, params, &clauses, at).map(Some);
                }
                let names = clauses.iter().filter_map(|c| match c.list() {
                    Some([h, i, ..]) if h.sym() == Some("instance") => i.sym().map(|n| (n.to_string(), None)),
                    _ => None,
                });
                me.building.as_mut().unwrap().instance_names = names.collect();
                me.assembly_clauses(&clauses).map(|_| None)
            })
        });
        self.load_reads.made.extend(read.map(|r| (name.clone(), r)));
        if !body {
            self.asm_depth -= 1;
        }
        let supplied = std::mem::replace(&mut self.args, args);
        self.load_reads.args = arg_reads;
        self.local_assembly = local;
        let b = std::mem::replace(&mut self.building, parent);
        match r? {
            Some(body) => {
                let body = self.weighed_as_defined(body);
                let idx = self.bodies.len();
                self.body_index.insert(body.name.clone(), idx);
                self.bodies.push(Body { file, ..body })
            }
            None => {
                let b = b.unwrap();
                if let Some(s) = b.swaps.first() {
                    let of = b.asm.of.as_deref().unwrap_or(&name);
                    if b.instance(&s.which).is_some() {
                        return Err(self.err(&s.at, format!("'{of}' makes its instance '{}' by a drive or bolt pattern, which a swap cannot replace", s.which)));
                    }
                    let names = b.asm.instances.iter().map(|i| i.name.as_str());
                    return Err(self.err_hint(&s.at, format!("'{of}' has no instance '{}'", s.which), closest(&s.which, names)));
                }
                let idx = self.assemblies.len();
                self.assembly_index.insert(b.asm.name.clone(), idx);
                self.assemblies.push(b.asm);
                let get = |k: &str| b.mass.iter().find(|m| m.0 == k);
                if let Some((_, mass, at)) = get("mass") {
                    let params = get("mass-params").map(|m| &m.1);
                    self.in_def(def, |me| me.assembly_mass(at, &name, mass, params, (!swapped).then_some(&supplied)))?;
                }
            }
        }
        Ok(())
    }

    fn in_def<T>(&mut self, def: &ArgDef, f: impl FnOnce(&mut Self) -> T) -> T {
        let saved = (std::mem::replace(&mut self.file, def.file.clone()), std::mem::replace(&mut self.scope, def.scope));
        let r = f(self);
        (self.file, self.scope) = saved;
        r
    }

    /// `e`, which a def names or a claim reads. A number keeps every operation in it, so that one with no result is
    /// found where it decides something, even times 0. A shape is as it is written in a body, where 0 times such a
    /// number is 0: a row of one copy is spaced by 0 / 0 times a step of 0.
    pub(super) fn eval_named(&mut self, e: &Sexp, env: &mut Env) -> R<Value> {
        fn any_number(g: &Graph, v: &Value) -> bool {
            match v {
                Value::Field(f, _) => !g.depends_on_spatial(*f),
                Value::Vec(items) => items.iter().any(|v| any_number(g, v)),
                _ => false,
            }
        }
        /// The shapes of `as_written`, and `kept` for the rest.
        fn shapes_of(g: &Graph, as_written: Value, kept: Value) -> Value {
            match (as_written, kept) {
                (v @ Value::Field(f, _), _) if g.depends_on_spatial(f) => v,
                (Value::Vec(a), Value::Vec(b)) if a.len() == b.len() => Value::list(a.iter().zip(b.iter()).map(|(a, b)| shapes_of(g, a.clone(), b.clone())).collect()),
                (_, kept) => kept,
            }
        }
        let before = self.g.dropped();
        let v = self.eval(e, env)?;
        if self.g.dropped() == before || !any_number(&self.g, &v) {
            return Ok(v);
        }
        let kept = self.strictly(|me| me.eval(e, env))?;
        Ok(shapes_of(&self.g, v, kept))
    }

    /// `eval`, or for what a claim itself reads, `eval_named`.
    pub(super) fn eval_read(&mut self, e: &Sexp, env: &mut Env) -> R<Value> {
        if !std::mem::take(&mut self.claiming) {
            return self.eval(e, env);
        }
        let v = self.eval_named(e, env);
        self.claiming = true;
        v
    }

    pub(super) fn strictly<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let prior = std::mem::replace(&mut self.g.strict, true);
        let r = f(self);
        self.g.strict = prior;
        r
    }

    fn claim_site(&self, c: &Sexp) -> (Arc<str>, u32, Scope) {
        self.building.as_ref().unwrap().passed.clone().unwrap_or((self.file.clone(), c.line, self.scope))
    }

    pub(super) fn warn_once(&mut self, w: String) {
        if !self.load_warnings.contains(&w) {
            self.load_warnings.push(w);
        }
    }

    fn flip_x180(&mut self) -> Xf {
        let m = self.g.constant(-1.0);
        let mut f = self.identity();
        (f.r[1][1], f.r[2][2]) = (m, m);
        f
    }

    fn check_xf_no_spatial(&self, xf: &Xf, at: &Sexp, msg: &str) -> R<()> {
        let nums: Vec<NodeId> = xf.r.iter().flatten().chain(&xf.t).copied().collect();
        if self.g.reachable(&nums).iter().any(|&n| matches!(self.g.nodes[n as usize], graph::Node::Var(Var::X | Var::Y | Var::Z))) {
            return Err(self.err(at, msg));
        }
        Ok(())
    }

    fn resolve_child(&mut self, expr: &Sexp, sample_name: &str, swaps: Vec<Swap>) -> R<String> {
        let (head, args) = match expr.list() {
            Some([h, args @ ..]) => (h, args),
            _ => (expr, &[][..]),
        };
        let mut child = self.path_of(head)?;
        let deferred_call = self.drawing.is_some() && expr.list().is_some() && self.arg_defs.get(&child).is_some_and(|d| !d.params.is_empty());
        if self.body(&child).is_none() && self.assembly(&child).is_none() && !deferred_call {
            let names = self.bodies.iter().filter(|b| b.of.is_none()).map(|b| b.name.as_str()).chain(self.assemblies.iter().filter(|a| a.of.is_none()).map(|a| a.name.as_str()));
            return Err(self.err_hint(head, format!("no body or assembly named '{child}' (define it before the assembly)"), Some(crate::choices(&child, "Those above it", names))));
        }
        let held = self.building_target() && self.arg_defs.get(&child).is_some_and(|d| !d.params.is_empty());
        if expr.list().is_some() || held || !swaps.is_empty() {
            if !swaps.is_empty() && self.body(&child).is_some() {
                return Err(self.err_hint(&swaps[0].at, format!("'{child}' is a body: a swap replaces an instance of an assembly"), Some(SWAP.into())));
            }
            child = self.instantiate(expr, sample_name, &child, args, swaps)?;
        }
        Ok(child)
    }

    /// Each `(swap INSTANCE CHILD)` of instance `iname`, its CHILD resolved here, where the swap is written.
    fn swaps(&mut self, iname: &str, written: &[Sexp]) -> R<Vec<Swap>> {
        let mut out: Vec<Swap> = Vec::new();
        for s in written {
            let Some(("swap", [which, with])) = s.head_args() else { return Err(self.err_hint(s, "bad swap", Some(SWAP.into()))) };
            let which = self.name_of(which)?;
            if out.iter().any(|o| o.which == which) {
                return Err(self.err(s, format!("'{which}' is swapped twice")));
            }
            let child = self.resolve_child(with, &format!("{iname}/{which}"), Vec::new())?;
            out.push(Swap { which, child, at: s.clone() });
        }
        Ok(out)
    }

    fn body_clauses(&mut self, n: String, of: Option<String>, params: Vec<(String, String)>, clauses: &[Sexp], at: &Sexp) -> R<Body> {
        let what =
            "body clauses are (shape expr), (attr key value), (frame name F), (port name F (pins ...)) and its facts, (hold name F (grip MM) ...) or (mark name (vec g r) ...)";
        let mut shape = None;
        let mut native = None;
        let mut attrs: Vec<(String, Value)> = Vec::new();
        let mut density = None;
        let mut frames = Vec::new();
        let (mut ports, mut holds, mut pending) = (Vec::new(), Vec::new(), Vec::new());
        // Ports taken from a part this body is drawn over, by their number here.
        let mut drawn_over = Vec::new();
        let mut marks = Vec::new();
        let mut threads_line = None;
        for c in clauses {
            self.note_words(c);
            let parts = c.list().ok_or_else(|| self.err(c, what))?;
            match parts.first().and_then(|h| h.sym()) {
                Some("shape") => {
                    let [_, e] = parts else { return Err(self.err(c, "usage: (shape expr)")) };
                    if shape.is_some() {
                        return Err(self.err(c, "body has more than one (shape ...)"));
                    }
                    // Only the shape clause chooses the solid. Ratings, paint and other attributes can
                    // read settings without changing the volume at which the mass was published.
                    let track = !self.args.is_empty() && clauses.iter().any(|c| matches!(c.head_args(), Some(("attr", [k, _])) if k.sym() == Some("mass-params")));
                    let tracking = std::mem::replace(&mut self.load_reads.tracking_pose, track);
                    let (drawn, read) = self.reading(|me| -> R<_> {
                        me.note_words(c);
                        // Keep the evaluated sheet when it is written directly
                        // inside the fold. Evaluating the argument again could
                        // give the planner a different sheet from the solid.
                        if let Some(("sheet-folded", [arg])) = e.head_args()
                            && arg.head_args().is_some_and(|(name, _)| name == "sheet")
                            && let Some(f) = me.function("sheet-folded").filter(|f| f.scope == Scope::STD).cloned()
                            && me.function("sheet").is_some_and(|f| f.scope == Scope::STD)
                            && !me.args.iter().any(|(k, _)| k == "sheet-folded" || k == "sheet")
                        {
                            let sheet = me.eval_read(arg, &mut me.arg_env())?;
                            let value = if let Value::Vec(v) = &sheet { Some(v.clone()) } else { None };
                            let result = me.call(&Callable::User("sheet-folded".into(), f), vec![sheet], e)?;
                            Ok((me.as_field(result, e)?, Some(NativeSheet { value, folded: true })))
                        } else {
                            Ok((me.field(e, &mut me.arg_env())?, me.native_sheet(e)))
                        }
                    });
                    self.load_reads.tracking_pose = tracking;
                    let (field, sheet) = drawn?;
                    shape = Some((field, read));
                    native = sheet;
                }
                Some("attr") => {
                    let [_, k, e] = parts else { return Err(self.err(c, "usage: (attr key value)")) };
                    let k = self.name_of(k)?;
                    if attrs.iter().any(|(a, _)| *a == k) {
                        return Err(self.err(c, format!("duplicate attr '{k}'")));
                    }
                    if let Some(meant) = crate::words::attr_typo(&k) {
                        self.warn_once(format!("{}:{}: body '{}': ink reads no attr '{k}': did you mean '{meant}'?", self.file, c.line, of.as_deref().unwrap_or(&n)));
                    }
                    let mut v = self.attr_read(&n, &k, c, e)?;
                    let q = match k.as_str() {
                        "density" => Some(Quantity::Density),
                        "mass" => Some(Quantity::Mass),
                        "spin-inertia" => Some(Quantity::Inertia),
                        "tolerance" => Some(Quantity::Length),
                        _ => None,
                    };
                    if let Some(q) = q {
                        self.fits(&mut v, e, q, &format!("attr {k}"))?;
                    }
                    if k == "tolerance" {
                        let t = match &v {
                            Value::Field(f, _) => self.g.as_const(*f),
                            _ => None,
                        };
                        if !t.is_some_and(|t| t > 0.0 && t.is_finite()) {
                            return Err(self.err_hint(
                                c,
                                format!("attr tolerance expects a constant length above 0, got {e}"),
                                Some("(attr tolerance 0.2mm): how far the made part may differ from its shape".into()),
                            ));
                        }
                    }
                    // A root body's hex paint can change between loads. Give all its possible
                    // channels the same nodes, so even the numbering of later fields is unchanged.
                    if k == "color" && self.scope.file == warm::ROOT && matches!(e.k, SK::Str(_)) {
                        for i in 0..=255 {
                            self.g.constant(f64::from(i) / 255.);
                        }
                    }
                    let v = look::read(&mut self.g, &k, v).map_err(|e| self.err(c, format!("attr {k}: {e}")))?;
                    match (k.as_str(), &v) {
                        ("density", Value::Field(f, _)) => density = Some((c, *f)),
                        ("density", other) => return Err(self.err(c, format!("attr density expects a number or a field, got a {}", other.kind()))),
                        ("material", Value::Data(d)) => {
                            if let Some(e) = materials::material_density_error(d.value()) {
                                return Err(self.err(c, format!("attr {k}: {e}")));
                            }
                        }
                        _ => {}
                    }
                    if k == "threads" {
                        crate::threads::entry_texts(&v).map_err(|(msg, hint)| self.err_hint(c, format!("body '{}': {msg}", of.as_deref().unwrap_or(&n)), Some(hint)))?;
                        threads_line = Some(c.line);
                    }
                    if let (true, Value::Str(m)) = (k == "material", &v)
                        && materials::lookup(m).is_none()
                    {
                        let w = format!(
                            "{}:{}: body '{}': material '{m}' is not in std/materials.ink: {}. Name one, or give (data ...) with its keys. Free text goes in (attr material-note \"...\")",
                            self.file,
                            c.line,
                            of.as_deref().unwrap_or(&n),
                            materials::which(m)
                        );
                        self.warn_once(w);
                    }
                    attrs.push((k, v));
                }
                Some("frame") => frames.push(self.frame_clause(c, &frames)?.0),
                Some("port") => {
                    let (name, at) = self.frame_clause(&self.port_frame(c)?, &frames)?.0;
                    let passed = self.port_passed_on(c, &at)?;
                    if let Some(from) = passed.as_ref().and_then(|_| self.drawn_from(c)) {
                        drawn_over.push((ports.len(), from));
                    }
                    ports.push(passed.map_or_else(|| self.port_clause(c, at, ports.len(), &mut pending), Ok)?);
                    frames.push((name, at));
                }
                Some(h) if port::is_fact(h) => pending.push((None, c.clone())),
                Some("hold") => {
                    let (name, at) = self.frame_clause(&self.port_frame(c)?, &frames)?.0;
                    holds.push(self.hold_clause(c, at)?);
                    frames.push((name, at));
                }
                Some("mark") => marks.extend(self.mark_clause(c, parts)?),
                head => {
                    let shape = head.filter(|h| self.function(h).is_some()).map(|h| format!("write (shape ({h} ...))"));
                    let near = head.and_then(|h| crate::closest(h, ["shape", "attr", "frame", "port", "hold", "mark"].into_iter()));
                    let attr = head.filter(|_| parts.len() == 2).map(|h| format!("an attribute is (attr {h} {})", parts[1]));
                    let msg = head.map_or(what.to_string(), |h| format!("'{h}' is not a body clause: {what}"));
                    return Err(self.err_hint(c, msg, self.top_form_hint(c, "a body").or(shape).or(near).or(attr)));
                }
            }
        }
        let (shape, shape_reads) = shape.ok_or_else(|| self.err(at, format!("body '{n}' needs a (shape expr) clause")))?;
        let said = self.ports_said(at, &frames, ports, pending)?;
        let ports = Arc::new(Ports { holds, ..self.facts_passed_on(said, &drawn_over) });
        // What the threads say of the body's own frames: each tool reading them refuses this.
        if let (Some(line), Some((_, v))) = (threads_line, attrs.iter().find(|(k, _)| k == "threads")) {
            let names: Vec<&str> = frames.iter().map(|(f, _)| f.as_str()).collect();
            if let Err(e) = crate::threads::parse_entries(v, of.as_deref().unwrap_or(&n), &names) {
                self.warn_once(format!("{}:{line}: {e}", self.file));
            }
        }
        if let Some((at, f)) = density {
            self.guard_magnitude(at, f, Some(shape), materials::DENSITY)?;
        }
        let tagged = self.g.tag(&n, shape);
        self.record_transparent(shape, tagged);
        let shape = tagged;
        self.load_reads.shapes.extend(shape_reads.map(|r| (n.clone(), r)));
        self.published_mass(at, &n, of.as_deref(), shape, &mut attrs)?;
        let NativeSheet { value: sheet, folded } = native.unwrap_or_default();
        let flat_bends = sheet.as_ref().filter(|s| !folded && self.marks_sheet(clauses, s)).and_then(|s| flat_bends(s)).unwrap_or_default();
        // A def names its shape with a tag: an outline given by name is the polygon under the name.
        let sheet_outline = sheet.as_ref().and_then(|s| match s.first()? {
            Value::Field(id, _) => std::iter::successors(Some(*id), |f| match self.g.nodes[*f as usize] {
                graph::Node::Tag(_, named) => Some(named),
                _ => None,
            })
            .find_map(|f| self.sheet_polygons.get(&f).cloned()),
            _ => None,
        });
        Ok(Body {
            name: n,
            params,
            of,
            shape,
            attrs: Attrs::new(attrs),
            frames,
            ports,
            marks,
            flat_bends,
            folded,
            sheet,
            sheet_outline,
            file: self.file.clone(),
            scope: self.scope,
        })
    }

    fn sheet_value(&self, arg: &Sexp) -> Option<Arc<Vec<Value>>> {
        let name = arg.sym()?;
        let Value::Vec(s) = self.args.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v).or_else(|| self.def(name))? else { return None };
        Some(s.clone())
    }

    // Only rigid placements retain a single sheet. Boolean operations may
    // combine sheets or remove bends, so neither operand is authoritative.
    pub(super) fn native_sheet(&self, mut e: &Sexp) -> Option<NativeSheet> {
        while let Some((head, args)) = e.head_args() {
            match (head, args) {
                ("move" | "rotate-x" | "rotate-y" | "rotate-z", [solid, ..]) if self.function(head)?.scope == Scope::STD => e = solid,
                ("sheet-folded" | "sheet-flat", [arg]) if self.function(head)?.scope == Scope::STD => {
                    return Some(NativeSheet { value: self.sheet_value(arg), folded: head == "sheet-folded" });
                }
                _ => return None,
            }
        }
        let name = e.sym()?;
        if self.args.iter().any(|(k, _)| k == name) {
            return None;
        }
        self.sheet_defs.get(&self.def_index_of(name)?).cloned()
    }

    // Signed angles belong to the sheet itself, even when mark fields coincide.
    fn marks_sheet(&self, clauses: &[Sexp], sheet: &Arc<Vec<Value>>) -> bool {
        let mut marks = clauses.iter().filter_map(|c| match c.head_args()? {
            ("mark", [layer, rest @ ..]) if layer.sym()?.eq_ignore_ascii_case("bend") => Some(rest),
            _ => None,
        });
        let (Some([e]), None) = (marks.next(), marks.next()) else { return false };
        let Some(("sheet-bend-lines", [s])) = e.head_args() else { return false };
        self.function("sheet-bend-lines").is_some_and(|f| f.scope == Scope::STD) && self.sheet_value(s).is_some_and(|v| Arc::ptr_eq(sheet, &v))
    }

    fn mark_clause(&mut self, c: &Sexp, parts: &[Sexp]) -> R<Vec<(String, NodeId, NodeId)>> {
        let usage = "usage: (mark NAME CURVE ...): curves drawn on the part (a sheet's bend lines: (mark bend (sheet-bend-lines S))), \
                     each CURVE (vec g r), where field g is 0 inside field r < 0, or a vec of them (none: (vec)); `ink slice --out` writes them on layer NAME";
        let [_, n, curves @ ..] = parts else { return Err(self.err_hint(c, "bad mark", Some(usage.into()))) };
        let name = self.name_of(n)?;
        let mut out = Vec::new();
        fn add(v: &Value, out: &mut Vec<(NodeId, NodeId)>) -> bool {
            let Value::Vec(l) = v else { return false };
            match l.as_slice() {
                [Value::Field(g, _), Value::Field(r, _)] => {
                    out.push((*g, *r));
                    true
                }
                l => l.iter().all(|x| add(x, out)),
            }
        }
        for e in curves {
            let v = self.eval(e, &mut self.arg_env())?;
            let mut got = Vec::new();
            if !add(&v, &mut got) {
                return Err(self.err_hint(e, format!("a mark's curve is (vec g r), two fields, or a vec of them, not a {}", v.kind()), Some(usage.into())));
            }
            out.extend(got.into_iter().map(|(g, r)| (name.clone(), g, r)));
        }
        Ok(out)
    }

    fn instantiate(&mut self, c: &Sexp, iname: &str, child: &str, args: &[Sexp], swaps: Vec<Swap>) -> R<String> {
        let body = self.body(child).is_some();
        let Some(def) = self.arg_defs.get(child).cloned().filter(|d| !d.params.is_empty() || !swaps.is_empty()) else {
            return Err(self.err_hint(
                c,
                format!("'{child}' is {} without arguments: it takes none", if body { "a body" } else { "an assembly" }),
                Some("write the child as a name, or give it arguments: (body (name (p default) ...) ...), (assembly (name (p default) ...) ...)".into()),
            ));
        };
        let mut vals = Vec::new();
        for a in args {
            let mut env = self.arg_env();
            let (v, read) = self.reading(|me| {
                if !swaps.is_empty() {
                    me.load_reads.note([load_reads::Read::SwapInput]);
                }
                me.eval(a, &mut env)
            });
            let v = v?;
            if let Value::Field(f, _) = v
                && self.g.depends_on_spatial(f)
            {
                return Err(self.err(a, "a body's or an assembly's arguments are values of params and t, not fields of x y z"));
            }
            vals.push((v, self.form_text(a)?, read));
        }
        let inputs = &mut self.building.as_mut().unwrap().asm.coordinate_inputs;
        inputs.extend(vals.iter().filter_map(|(v, ..)| if let Value::Field(f, _) = v { Some(*f) } else { None }));
        let coordinates = self.building_target();
        if coordinates && vals.len() < def.params.len() {
            let (env, texts, reads) = self.def_args(&def, child, vals, c)?;
            vals = env.into_iter().zip(texts).zip(reads).map(|(((_, v), (_, text)), read)| (v, text, read)).collect();
        }
        if coordinates {
            for ((v, ..), (p, _)) in vals.iter_mut().zip(&def.params) {
                let Value::Field(f, ref said) = *v else { continue };
                let said = said.clone();
                let name = format!("{iname}.{p}");
                let param = |d: &mut Doc, what: &str| {
                    let k = d.add_param(Param { name: format!("{what}{name}"), default: 0.0, tol: None });
                    (k, d.g.var(Var::Param(k as u32)))
                };
                let own = self.coordinate_params.iter().find(|(x, _)| *x == f).map(|&(_, k)| k);
                let reads_own = self.coordinate_params.iter().any(|&(_, k)| self.g.depends_on(f, |x| x == Var::Param(k as u32)));
                if reads_own && (own.is_none() || self.coords.iter().any(|c| Some(c.param) == own)) {
                    continue;
                }
                let (k, e) = match own {
                    Some(k) => (k, self.g.var(Var::Param(k as u32))),
                    None => param(self, "coordinate "),
                };
                if self.states && self.g.depends_on_t(f) {
                    let ((kr, rate), (ka, acc)) = (param(self, "rate of coordinate "), param(self, "acceleration of coordinate "));
                    let t0 = match self.state_t {
                        Some(k) => self.g.var(Var::Param(k as u32)),
                        None => {
                            let k = self.add_param(Param { name: "moment of the state".into(), default: 0.0, tol: None });
                            self.state_t = Some(k);
                            self.g.var(Var::Param(k as u32))
                        }
                    };
                    let t = self.g.var(Var::T);
                    let dt = self.g.sub(t, t0);
                    let (half, dt2) = (self.g.constant(0.5), self.g.mul(dt, dt));
                    let (r, a) = (self.g.mul(rate, dt), self.g.mul(acc, dt2));
                    let a = self.g.mul(half, a);
                    let ra = self.g.add(r, a);
                    let passed = self.g.add(e, ra);
                    *v = Value::Field(passed, said);
                    self.coords.push(Coord { name, param: k, value: f, jet: Some((kr, ka)), passed });
                } else {
                    let passed = if own.is_some() { f } else { self.g.add(f, e) };
                    *v = Value::Field(passed, said);
                    self.coords.push(Coord { name, param: k, value: f, jet: None, passed });
                }
            }
        }
        let (env, texts, reads) = self.def_args(&def, child, vals, c)?;
        // Keep this at the call site. A literal and a coordinate at zero
        // can share the same built body, including its default instance.
        if body {
            let mut varying = Vec::new();
            for (i, (name, default)) in def.params.iter().enumerate() {
                let from_arg =
                    args.get(i).map_or_else(|| varying.iter().any(|p: &&str| load_reads::mentions(default, p)), |arg| self.args.iter().any(|(p, _)| load_reads::mentions(arg, p)));
                if from_arg
                    || reads[i].iter().flat_map(|r| r.iter()).any(|r| matches!(r, load_reads::Read::Other | load_reads::Read::Placement(_) | load_reads::Read::AssemblyInput))
                {
                    varying.push(name.as_str());
                }
            }
            if !varying.is_empty() && def.clauses.iter().any(|c| !matches!(c.head_args(), Some(("attr", _))) && varying.iter().any(|p| load_reads::mentions(c, p))) {
                self.building.as_mut().unwrap().asm.variable_bodies.insert(iname.to_owned());
            }
        }
        let passed = self.claim_site(c);
        let depth = env.iter().any(|(_, v)| crate::value_carries_depth(v)).then_some(self.asm_depth);
        let site = (!body).then_some((passed.2, depth));
        // A swapped build is its own; an unswapped one is keyed as its definition's (top.rs), which a call with its
        // defaults shares.
        let mut replacements: Vec<(String, String)> = swaps.iter().map(|s| (s.which.clone(), s.child.clone())).collect();
        // Alike here, two whose arguments read a param may differ in the file as published, so there each has its own
        // name to be found by. Where that is the file as it is loaded, they are one. (Something they place may be
        // published for its own `mass-params`, however deep: once any part says some, they are kept apart.)
        let read = load_reads::set(reads.iter().flatten().flat_map(|r| r.iter().copied()));
        if let Some(read) = &read
            && (self.load_reads.mass_params || self.reads_behind(read.iter().copied()).into_iter().any(|r| self.overridden(r)))
        {
            replacements.push((iname.to_string(), self.building.as_ref().unwrap().asm.name.clone()));
        }
        let key = (child.to_string(), self.env_key(&env, &reads, c)?, site, replacements);
        if let Some(n) = self.built.get(&key).cloned() {
            if let Some(all) = load_reads::both(&self.load_reads.made.get(&n).cloned(), &read) {
                self.load_reads.made.insert(n.clone(), all);
            }
            return Ok(n);
        }
        let name = format!("{}/{iname}", self.building.as_ref().unwrap().asm.name);
        self.calls.push((child.to_string(), self.file.clone(), c.line));
        let r = self.build(name.clone(), Some(child.to_string()), &def, env, reads, texts, Some(passed), body, c, swaps);
        self.calls.pop();
        r.map_err(|mut e| {
            e.called_from.push((child.to_string(), self.file.to_string(), c.line, c.col));
            e
        })?;
        self.built.insert(key, name.clone());
        Ok(name)
    }

    /// Building the assembly a load with coordinates holds them for: the only step such a load
    /// takes otherwise, from where its definition is built (`defined`, `warm`).
    fn building_target(&self) -> bool {
        self.building.as_ref().is_some_and(|b| self.coordinates_of.as_deref() == Some(b.asm.name.as_str()) && b.asm.of.is_none())
    }

    /// The attribute `k` of the body or assembly `of`, `e` in the clause `c`, and what it read kept.
    fn attr_read(&mut self, of: &str, k: &str, c: &Sexp, e: &Sexp) -> R<Value> {
        self.load_reads.mass_params |= k == "mass-params";
        let (v, read) = self.reading(|me| {
            me.load_reads.note_set(c.reads.as_ref());
            me.eval_with_properties(e, &mut me.arg_env(), (k == "material").then_some(of))
        });
        // Once a part is made, its density is a physical input, even if derived from another part's stated weight.
        let read = if k == "density" {
            read.and_then(|r| load_reads::set(r.iter().copied().filter(|r| !matches!(r, load_reads::Read::Mass(_) | load_reads::Read::ByBody(_)))))
        } else {
            read
        };
        self.load_reads.attrs.extend(read.map(|r| ((of.to_string(), k.to_string()), r)));
        if k != "material" {
            return v;
        }
        // A material may stand bare, a grade too. Its properties are looked up separately from the stock name.
        match (v, &e.k) {
            (Ok(Value::Field(..)), SK::Num(..)) => Ok(Value::Str(e.to_string())),
            (Err(mut unknown), SK::Sym(m)) if self.def(m).is_none() => match materials::spelled(m) {
                Some(_) => Ok(Value::Str(m.clone())),
                None => {
                    let or = unknown.hint.map(|h| format!(". Or {h}")).unwrap_or_default();
                    unknown.hint = Some(materials::which(m) + &or);
                    Err(unknown)
                }
            },
            (v, _) => v,
        }
        .map(|v| match v {
            Value::Str(m) => Value::Str(materials::own_name(&m).map_or(m, String::from)),
            v => v,
        })
    }

    pub(super) fn arg_env(&self) -> Env {
        self.args.clone()
    }

    fn assembly_clauses(&mut self, clauses: &[Sexp]) -> R<()> {
        let owned: Vec<String> = self.registry.packages.iter().flat_map(|p| p.clauses().iter().map(|h| format!(", ({h} ...)"))).collect();
        let what = format!(
            "assembly clauses are (instance ...), (frame name F), (port name F (pins ...)) and its facts, (hold name F (grip MM) ...), (contact A B ZONE), (relate A B KIND), (bolt-pattern ...), (drive ...), (wiring ...), (harness ...){} or (attr mass M)",
            owned.concat()
        );
        let what = what.as_str();
        let (mut ports, mut holds, mut pending) = (Vec::new(), Vec::new(), Vec::new());
        // Of each hold, the part inside that it is one of, where it passes that on.
        let mut passed: Vec<Option<(String, String, String)>> = Vec::new();
        // What is placed below a wiring is in its wires' way too: they are laid once all is placed.
        let places = |c: &Sexp| matches!(c.head_args(), Some(("instance" | "drive" | "bolt-pattern" | "harness" | "frame" | "port" | "hold", _)));
        let is_wiring = |c: &Sexp| matches!(c.head_args(), Some(("wiring", _)));
        let (before, after) = clauses.split_at(clauses.iter().rposition(places).map_or(0, |k| k + 1));
        let wirings: Vec<&Sexp> = clauses.iter().filter(|c| is_wiring(c)).collect();
        for c in before.iter().filter(|c| !is_wiring(c)).map(Some).chain([None]).chain(after.iter().filter(|c| !is_wiring(c)).map(Some)) {
            let Some(c) = c else {
                if !wirings.is_empty() {
                    self.load_reads.note([load_reads::Read::Other]);
                }
                if !wirings.is_empty() && self.leaves_unlaid() {
                    self.building.as_mut().unwrap().asm.unlaid = true;
                } else {
                    clauses.iter().try_for_each(|c| self.none_placed_inside(c))?;
                    let was = self.load_reads.wiring.replace(true);
                    let made = self.wirings(&wirings, &holds, &passed);
                    self.load_reads.wiring.set(was);
                    made?;
                }
                continue;
            };
            self.note_words(c);
            let parts = c.list().ok_or_else(|| self.err(c, what))?;
            match parts.first().and_then(|h| h.sym()) {
                Some("instance") => {
                    if parts.len() < 3 {
                        return Err(self.err_hint(c, "usage: (instance name child [WHERE [CFRAME] [MOTION] [(limits LO HI)] [(speed-limits LO HI)]])", Some(INSTANCE.into())));
                    }
                    let iname = self.name_of(&parts[1])?;
                    if iname.contains('/') || self.building.as_ref().unwrap().instance(&iname).is_some() {
                        return Err(self.err(&parts[1], format!("instance name '{iname}' is invalid or duplicated")));
                    }
                    let is_swap = |d: &Doc, x: &Sexp| x.head_args().is_some_and(|(h, _)| h == "swap") && d.scoped("swap").is_none();
                    let (swaps, rest): (Vec<Sexp>, Vec<Sexp>) = parts[3..].iter().cloned().partition(|x| is_swap(self, x));
                    let b = self.building.as_mut().unwrap();
                    let child = match b.swaps.iter().position(|s| s.which == iname) {
                        // Swapped where this assembly is placed: its own child is not made.
                        Some(k) => b.swaps.remove(k).child,
                        None => {
                            let swaps = self.swaps(&iname, &swaps)?;
                            self.resolve_child(&parts[2], &iname, swaps)?
                        }
                    };
                    if let Some(chose) = self.form_reads(c, &parts[1]) {
                        let asm = self.building.as_ref().unwrap().asm.name.clone();
                        self.load_reads.placed.insert((asm, iname.clone()), chose);
                    }
                    let mut facts = Vec::new();
                    let (at, joint, (on, reads), met) = self.instance_placement(c, &iname, &child, &rest, &mut facts)?;
                    let seat = rest.first().and_then(|w| self.passed_from(w)).map(|(part, _, there)| (part, there));
                    let b = self.building.as_mut().unwrap();
                    b.push_instance(Instance { name: iname, child, at, joint, on, reads, met, seat, facts });
                }
                Some(head @ ("frame" | "port" | "hold")) => {
                    let framed = if head != "frame" { &self.port_frame(c)? } else { c };
                    let frames = self.building.as_ref().unwrap().asm.frames.clone();
                    self.building.as_mut().unwrap().read.clear();
                    let (f, on) = self.frame_clause(framed, &frames)?;
                    let read = std::mem::take(&mut self.building.as_mut().unwrap().read);
                    let its = match parts[2].head_args() {
                        Some(("frame-of", [_, its])) if self.scoped("frame-of").is_none() && read.len() == 1 => {
                            let mut part = self.building.as_ref().unwrap().asm.name.as_str();
                            for step in read[0].split('/') {
                                part = self
                                    .assembly(part)
                                    .or(self.building.as_ref().map(|b| &b.asm).filter(|a| a.name == part))
                                    .and_then(|a| a.instances.iter().find(|i| i.name == step))
                                    .map_or("", |i| i.child.as_str());
                            }
                            let frames = self.body(part).map(|b| &b.frames).or(self.assembly(part).map(|a| &a.frames));
                            its.sym().and_then(|its| frames?.iter().position(|(m, _)| m == its)).map(|k| k as u32)
                        }
                        _ => None,
                    };
                    let rests: Arc<[Rest]> = self.to_rests(&on).into();
                    let b = self.building.as_mut().unwrap();
                    if on.iter().any(|(_, path)| path.is_empty()) {
                        b.asm.mixed_frames.push(f.0.clone());
                    }
                    b.asm.frame_on.push((f.0.clone(), read, its, rests));
                    let at = f.1;
                    b.asm.frames.push(f);
                    if head == "hold" {
                        holds.push(self.hold_clause(c, at)?);
                        passed.push(self.passed_from(&parts[2]));
                    }
                    if head == "port" {
                        let passed = self.port_passed_on(c, &at)?;
                        ports.push(passed.map_or_else(|| self.port_clause(c, at, ports.len(), &mut pending), Ok)?);
                    }
                }
                Some(h) if port::is_fact(h) => pending.push((None, c.clone())),
                Some("contact") => {
                    let usage = "(contact A B ZONE): instances A and B may overlap inside ZONE, a field in A's own coordinates (a thread in a nut: (shape-of screw-body thread))";
                    let [_, a, b, zone] = parts else { return Err(self.err_hint(c, "bad contact", Some(usage.into()))) };
                    let (pa, pb) = self.relation_ends(a, b, usage)?;
                    let zone = Zone { a: self.field(zone, &mut self.arg_env())?, b: None };
                    self.building.as_mut().unwrap().asm.relations.push(Relation { a: pa, b: pb, zone: Some(zone), kind: None });
                }
                Some("relate") => {
                    if self.drawing.is_some() && self.claim_has_no_reads(c) {
                        if let Some(draw) = &mut self.drawing {
                            draw.deferred_relate = true;
                        }
                    } else {
                        self.relate(c, parts)?;
                    }
                }
                Some("bolt-pattern") => self.bolt_pattern(c, parts)?,
                // What the kernel makes is not evaluated from clauses: what it read may be anything.
                Some("drive") if self.scoped("drive").is_none() => {
                    let made = |me: &mut Self| {
                        me.load_reads.note([load_reads::Read::Other]);
                        let made = me.drive(c, parts);
                        me.building.as_mut().unwrap().unsettled = None;
                        made
                    };
                    self.reading(made).0?
                }
                Some("harness") if self.scoped("harness").is_none() => {
                    self.load_reads.note([load_reads::Read::Other]);
                    self.harness(c, parts)?
                }
                Some(h) if let Some((package, head)) = self.registry.clause(h) => {
                    if self.drawing.is_some() && self.claim_has_no_reads(c) {
                        if let Some(draw) = &mut self.drawing {
                            draw.deferred_joint_clause = true;
                        }
                        continue;
                    }
                    let mut r = Reader::in_env(self, self.arg_env());
                    let kept = package.clause(&mut r, c, head, &parts[1..])?;
                    let reads = r.into_reads();
                    let (file, line, scope) = self.claim_site(c);
                    self.building.as_mut().unwrap().asm.clauses.push(OwnedClause { package: package.name(), head, kept, reads, file, line, scope });
                }
                Some("attr") => {
                    let usage = "an assembly's attrs are its published (attr mass M) and (attr mass-params (read-json FILE)), FILE a JSON object of param values";
                    let [_, k, e] = parts else { return Err(self.err_hint(c, "usage: (attr key value)", Some(usage.into()))) };
                    let k = self.name_of(k)?;
                    if !matches!(k.as_str(), "mass" | "mass-params") {
                        return Err(self.err_hint(c, format!("an assembly has no attr '{k}'"), Some(usage.into())));
                    }
                    if self.building.as_ref().unwrap().mass.iter().any(|m| m.0 == k) {
                        return Err(self.err(c, format!("duplicate attr '{k}'")));
                    }
                    let name = self.building.as_ref().unwrap().asm.name.clone();
                    let mut v = self.attr_read(&name, &k, c, e)?;
                    if k == "mass" {
                        self.fits(&mut v, e, Quantity::Mass, "attr mass")?;
                    }
                    self.building.as_mut().unwrap().mass.push((k, v, c.clone()));
                }
                _ => return Err(self.err_hint(c, what, self.top_form_hint(c, "an assembly"))),
            }
        }
        let frames = self.building.as_ref().unwrap().asm.frames.clone();
        let ports = match clauses {
            [first, ..] => Ports { holds, ..self.ports_said(first, &frames, ports, pending)? },
            [] => Ports::default(),
        };
        let b = self.building.as_mut().unwrap();
        if let Some(p) = ports.ports.iter().find(|p| b.instance(&p.name).is_some()) {
            let c = clauses.iter().find(|c| matches!(c.head_args(), Some(("port", [n, ..])) if n.sym() == Some(&p.name))).unwrap_or(&clauses[0]);
            return Err(self.err(c, format!("a port and an instance are both named '{}', so a wire's end could not say which", p.name)));
        }
        b.asm.ports = Arc::new(ports);
        Ok(())
    }

    pub(super) fn stated(&mut self, c: &Sexp, child: &str) -> R<Stated> {
        let usage = "usage: (fact WHAT [WHERE] VALUE) in an instance: a number the design states about the part placed there; WHERE one of its frames, or a path to a part under it or to one of that part's frames (rotor, rotor/shaft)";
        let (what, place, value) = match &c.list().unwrap()[1..] {
            [what, value] => (what, None, value),
            [what, place, value] => (what, Some(place), value),
            _ => return Err(self.err_hint(c, "wrong arguments", Some(usage.into()))),
        };
        let what = self.name_of(what)?;
        let (mut under, mut frame, mut part) = (Vec::new(), None, child.to_string());
        let written = place.map(|p| self.name_of(p)).transpose()?.unwrap_or_default();
        let segments: Vec<&str> = written.split('/').filter(|s| !s.is_empty()).collect();
        for (k, segment) in segments.iter().enumerate() {
            let frames = self.body(&part).map(|b| &b.frames).or(self.assembly(&part).map(|a| &a.frames)).unwrap();
            let instances = self.assembly(&part).map_or(&[][..], |a| &a.instances[..]);
            let (is_frame, is_instance) = (k + 1 == segments.len() && frames.iter().any(|(m, _)| m == segment), instances.iter().any(|i| i.name == *segment));
            if is_frame && is_instance {
                return Err(self.err(place.unwrap(), format!("'{part}' has a frame and an instance named '{segment}': a fact cannot say which it is on")));
            } else if is_frame {
                frame = Some(segment.to_string());
            } else if let Some(i) = instances.iter().find(|i| i.name == *segment) {
                under.push(segment.to_string());
                part = i.child.clone();
            } else {
                let names = frames.iter().map(|(m, _)| m.as_str()).chain(instances.iter().map(|i| i.name.as_str()));
                return Err(self.err(place.unwrap(), format!("'{part}' has no frame or instance '{segment}'. {}", choices(segment, "Its frames and instances", names))));
            }
        }
        let outer = std::mem::replace(&mut self.stating, true);
        let v = self.strictly(|me| me.eval(value, &mut me.arg_env()));
        self.stating = outer;
        let (field, unit) = self.fact_value(v?, value)?;
        Ok(Stated { what, under, frame, value: field, unit, file: self.file.clone(), line: c.line })
    }

    fn fact_value(&mut self, v: Value, value: &Sexp) -> R<(NodeId, Option<&'static str>)> {
        let (unit, times) = match &v {
            Value::Field(_, Some(said)) if said.explicit_when.is_none() && !std::ptr::eq(said.unit, &units::DIFFERENCE) => {
                said.read().map_or((None, 1.0), |(q, k)| (Some(q.unit()), k))
            }
            _ => (None, 1.0),
        };
        let mut field = self.as_field(v, value)?;
        if times != 1.0 {
            field = self.strictly(|me| {
                let k = me.g.constant(times);
                me.g.mul(field, k)
            });
        }
        if self.g.depends_on_spatial_or_t(field) {
            return Err(self.err(value, "a fact is a number or params, not a field of x y z or t"));
        }
        Ok((field, unit))
    }

    pub fn derived_reads(entry: &Value) -> Option<(String, Vec<String>)> {
        let Value::Vec(entry) = entry else { return None };
        let [Value::Str(what), Value::Fn(f), ..] = &entry[..] else { return None };
        let params = match f {
            Callable::User(_, d) => d.params.clone(),
            Callable::Closure(k) => k.params.clone(),
            _ => return None,
        };
        Some((what.to_string(), params.iter().map(|p| p.to_string()).collect()))
    }

    pub fn formula(&mut self, entry: &Value, place: &str) -> Result<Formula, String> {
        let bad = || format!("{place}: (attr derives ...) is a vec of (vec NAME FN UNIT ...), FN a function of the facts its parameters name, with a unit for each");
        let Value::Vec(entry) = entry else { return Err(bad()) };
        let [Value::Str(what), Value::Fn(f), units @ ..] = &entry[..] else { return Err(bad()) };
        let (params, file, at) = match f {
            Callable::User(_, d) if !d.rest => (d.params.clone(), d.file.clone(), d.body.clone()),
            Callable::Closure(k) if !k.rest => (k.params.clone(), k.file.clone(), k.body.clone()),
            _ => return Err(bad()),
        };
        if params.len() != units.len() {
            return Err(bad());
        }
        let (mut reads, mut args) = (Vec::new(), Vec::new());
        for (param, unit) in params.iter().zip(units) {
            let said = match unit {
                Value::Field(_, Some(s)) if s.unit.quantity != Quantity::Other && !s.is_point() => {
                    Some(Arc::new(units::Said::worked(units::unit(s.unit.quantity.unit()).expect("a quantity's unit is a unit"), None, None, &file, at.line)))
                }
                Value::Field(_, None) => None,
                _ => return Err(bad()),
            };
            let k = self.add_param(Param { name: format!("{place}: {what} reads {param}"), default: 0.0, tol: None });
            reads.push((param.clone(), k, said.as_ref().map_or("", |s| s.unit.name)));
            args.push(Value::Field(self.g.var(Var::Param(k as u32)), said));
        }
        let said = |e: InkError| format!("{place}: '{what}' ({}:{}): {}", file, at.line, e.message);
        self.load_reads.take_undefined();
        let v = self.strictly(|me| me.call(f, args, &at));
        let (v, only) = match v.map_err(said)? {
            Value::Vec(parts) => match &parts[..] {
                [v, ok, Value::Str(why)] => (v.clone(), Some((self.as_field(ok.clone(), &at).map_err(said)?, why.to_string()))),
                _ => return Err(bad()),
            },
            v => (v, None),
        };
        let (value, unit) = self.fact_value(v, &at).map_err(said)?;
        if let Some((param, _, _)) = reads.iter().find(|r| self.materialized(r.1).is_some()) {
            return Err(format!("{place}: '{what}' ({file}:{}) decides on '{param}' at load, before any fact is stated: use select, or (vec VALUE OK WHY)", at.line));
        }
        Ok(Formula { what: what.to_string(), reads, value, unit, only, unfounded: self.load_reads.take_undefined(), file, line: at.line })
    }
}

fn flat_bends(s: &[Value]) -> Option<Vec<FlatBend>> {
    // std's sheet stores its sheet-geom rows in the same order as sheet-bend-lines.
    let Value::Vec(rows) = s.get(4)? else { return None };
    rows.iter()
        .map(|row| {
            let Value::Vec(g) = row else { return None };
            let [_, _, Value::Field(angle, _), Value::Field(radius, _), ..] = g.as_slice() else { return None };
            Some(FlatBend { angle_deg: *angle, inside_radius: *radius })
        })
        .collect()
}

/// Stock and flat pattern of the same evaluated sheet used by the brake planner.
#[derive(Clone)]
pub struct FoldedSheet {
    pub thickness_mm: f64,
    pub bend_count: usize,
    /// Of each bend, how far it turns in degrees and its inside radius in mm. Empty when one of them is not a fixed number.
    pub bends: Vec<[f64; 2]>,
    pub flat_outline: NodeId,
}

impl Body {
    pub fn folded_sheet(&self, g: &Graph, ctx: &Ctx) -> Option<FoldedSheet> {
        if !self.folded {
            return None;
        }
        let [Value::Field(..), Value::Vec(_), Value::Field(th, _), Value::Field(k, _), Value::Vec(rows), Value::Vec(chains), Value::Field(flat, _), Value::Vec(depths)] =
            self.sheet.as_ref()?.as_slice()
        else {
            return None;
        };
        let scalar = |n| g.fixed_scalar(n).then(|| g.as_const(n).unwrap_or_else(|| eval_point(&Tape::new(g, n), ctx, [0.; 3])));
        let thickness_mm = scalar(*th)?;
        (rows.len() == chains.len() && rows.len() == depths.len() && thickness_mm.is_finite() && thickness_mm > 0. && (0.0..=1.0).contains(&scalar(*k)?)).then_some(FoldedSheet {
            thickness_mm,
            bend_count: rows.len(),
            bends: flat_bends(self.sheet.as_ref()?).and_then(|all| all.iter().map(|b| Some([scalar(b.angle_deg)?.abs(), scalar(b.inside_radius)?])).collect()).unwrap_or_default(),
            flat_outline: *flat,
        })
    }
}
