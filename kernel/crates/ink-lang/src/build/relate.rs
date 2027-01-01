use super::*;

const KERNEL_CLAUSES: &[&str] = &["zone", "claim", "data", "turn", "slide", "limits", "speed-limits"];

const NO_RATE: &str = "the relative screw motion reads a time-dependent solve whose rate is unavailable";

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

    /// A relation may be to the sliding assembly. Only the member carrying both
    /// marks rides the track. Never take its extent from the box of the assembly.
    pub(crate) fn member_frames(&mut self, e: &Sexp, on: &[(usize, String)], names: [String; 2]) -> R<Value> {
        let [(depth, path)] = on else { return Ok(Value::list(vec![])) };
        if self.building.is_none() || *depth != self.asm_depth {
            return Err(self.err(e, "member-frames needs an end of the relation being built"));
        }
        let child = self.end_child(path).map_err(|m| self.err(e, m))?;
        // The kind runs in its own file, but the instance belongs to the caller.
        let local = std::mem::replace(&mut self.local_assembly, self.building.as_ref().map(|b| b.asm.name.clone().into()));
        let placement = self.frame_of(path, None);
        self.local_assembly = local;
        let (at, _) = placement.map_err(|m| self.err(e, m))?;
        let members = if self.body(&child).is_some() {
            vec![(child, at)]
        } else {
            self.flatten(&child, &at, path, &[]).map_err(|m| self.err(e, m))?.into_iter().filter_map(|i| i.instance).collect()
        };
        let mut found = Vec::new();
        for (child, at) in members {
            let b = self.body(&child).unwrap();
            let [Some(a), Some(z)] = names.each_ref().map(|name| b.frames.iter().find(|(n, _)| n == name).map(|(_, xf)| *xf)) else { continue };
            found.push(Value::list([a, z].map(|xf| Value::Frame(self.compose(&xf, &at), Arc::from([]))).to_vec()));
        }
        Ok(Value::list(found))
    }

    fn end_attrs(&mut self, c: &Sexp, path: &str) -> R<Value> {
        let ch = self.end_child(path).map_err(|e| self.err(c, e))?;
        let Some(body) = self.body(&ch) else {
            return Err(self.err(c, format!("'{path}' is an assembly, and a relation reading its ends' attributes relates bodies: relate the one meshing by its path")));
        };
        let mark = self.lists.mark();
        let mut m = serde_json::Map::new();
        for (k, v) in body.attrs.clone().iter() {
            if k == "color" {
                self.load_reads.read_color.set(true);
            }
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
            let why = match me.load_settled(c, f) {
                // Only a kind that reads it goes by it (`Doc::json_scalar`).
                Ok((Some(x), Some(why))) => return Ok(serde_json::Value::String(crate::inexact::either_said(x, &why))),
                Ok((Some(x), None)) => {
                    return serde_json::Number::from_f64(x).map(serde_json::Value::Number).ok_or_else(|| me.err(c, format!("'{path}''s attribute '{k}' is not a finite number")));
                }
                Ok((None, _)) => "a field of x y z or t",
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
                let mut xf = me.named_frame(&child, name).map_err(|m| me.err(&rest[0], m))?;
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
        let args = vec![fa, fb, Value::Field(sa, None), Value::Field(sb, None)];
        let asm = self.building.as_ref().unwrap().asm.name.clone();
        let (r, claims) = self.relation_claims(c, kind, usage, (&asm, &pa, &pb), self.claim_site(c), f, args)?;
        let site = format!("{}:{}", self.file, c.line);
        // Copied out of the kind's value, which goes: its lists stay counted as they are.
        self.env_copied(&r.data, c)?;
        self.text(r.kind.len() + r.zone.as_ref().map_or(0, |z| z.0.len()), c)?;
        let kind = Kind {
            name: r.kind.clone(),
            skipped: r.zone.as_ref().map(|z| z.0.clone()),
            mend: None,
            claims,
            data: r.data.clone(),
            clauses: r.clauses.clone(),
            site,
            unasked: false,
            wiring: false,
        };
        let back = |me: &mut Self, z: NodeId, l: &Option<Xf>| {
            let Some(l) = l else { return z };
            let Value::Field(z, _) = me.to_world(&Value::Field(z, None), l) else { unreachable!("a placed field is a field") };
            z
        };
        let zone = r.zone.as_ref().map(|z| z.1).map(|z| Zone { a: back(self, z.a, &la), b: z.b.map(|zb| back(self, zb, &lb)) });
        self.building.as_mut().unwrap().asm.relations.push(Relation { a: pa, b: pb, zone, kind: Some(Arc::new(kind)) });
        Ok(())
    }

    // A proof can ask an existing kind of two placed parts without adding a
    // relation to the assembly (which would change what drives or touches it).
    pub(super) fn relation_claims(
        &mut self,
        c: &Sexp,
        kind: &Sexp,
        usage: &str,
        (asm, pa, pb): (&str, &str, &str),
        (file, line, scope): (Arc<str>, u32, Scope),
        f: Callable,
        mut args: Vec<Value>,
    ) -> R<(Arc<RelationValue>, Vec<String>)> {
        let before: HashSet<usize> = self.materialized.borrow().keys().copied().collect();
        let (moved, banded) = (self.load_t.len(), self.covered.len());
        let takes = match &f {
            Callable::Closure(c) => c.params.len(),
            Callable::User(_, d) => d.params.len(),
            Callable::Builtin(_) => 4,
        };
        if takes == 6 {
            args.push(self.end_attrs(c, pa)?);
            args.push(self.end_attrs(c, pb)?);
        }
        let ends = match &args[..] {
            [Value::Frame(a, _), Value::Frame(b, _), ..] => Some((*a, *b)),
            _ => None,
        };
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
        if r.kind == "lead-screw" && !r.claims.iter().any(|x| x.0 == "on-thread") {
            self.dropped_limits.entry(asm.into()).or_default().push((
                format!("{pa}~{pb}/on-thread"),
                UncheckedClaim {
                    name: "relate".into(),
                    file: file.clone(),
                    line,
                    reason: "thread travel needs the usable ends of one screw and one nut. Mark screw-start and screw-end on the screw and nut-start and nut-end on the nut",
                    claim: "nut stays on the screw thread",
                    declared_at: None,
                },
            ));
        }
        let mut claims = Vec::new();
        let mut motion = None;
        if r.kind == "lead-screw"
            && let Some((a, b)) = ends
            && let Some((_, Value::Field(lead, _))) = r.data.iter().find(|(k, _)| k == "lead")
        {
            match self.screw_slip(a, b, *lead) {
                Ok((slip, rate)) => {
                    let zero = self.g.constant(0.);
                    motion = Some((("screw-slip".to_string(), slip, zero, zero, (Some(1e-6), false)), rate));
                }
                Err(reason) => self.dropped_limits.entry(asm.into()).or_default().push((
                    format!("{pa}~{pb}/screw-slip"),
                    UncheckedClaim { name: "relate".into(), file: file.clone(), line, reason, claim: "nut travel matches screw rotation", declared_at: None },
                )),
            }
        }
        let declared = r.claims.iter().map(|c| (c, None));
        for ((n, v, lo, hi, (tol, strict)), rate) in declared.chain(motion.as_ref().map(|(c, rate)| (c, *rate))) {
            let name = format!("relate:{asm}/{pa}~{pb}/{n}");
            if self.asserts.iter().any(|x| x.name == name) {
                return Err(self.err(c, format!("'{pa}' and '{pb}' are related twice with a claim '{n}'")));
            }
            let (l, h) = (self.g.bin_real(BinOp::Sub, *v, *lo), self.g.bin_real(BinOp::Sub, *hi, *v));
            let (cmp, lt, gt) = if *strict { (Cmp::Gt, "<", ">") } else { (Cmp::Ge, "<=", ">=") };
            let claim = Claim::Value(self.g.min(l, h), cmp, 0.0);
            let mut text = format!("{} {pa}~{pb}: lo {lt} {n} {lt} hi, as value = min({n} - lo, hi - {n}) {gt} 0", r.kind);
            if r.kind == "lead-screw" && n == "screw-slip" {
                text.push_str(". Slip in mm/s is nut speed minus signed lead times relative turns per second. Name the turning shaft instead of its fixed parent. For a right-hand screw a +z turn draws the nut toward -z, so use a negative lead");
            }
            if let Some(rate) = rate {
                self.simulated_screw_rates.insert(self.asserts.len(), rate);
                text.push_str(". This estimates slip on the simulated trajectory. At rest, zero slip checks neither pitch nor handedness");
            }
            if r.kind == "gear-mesh" && n == "faces-meet" {
                text.push_str(". Positive axial overlap alone establishes neither full face engagement nor torque capacity");
            }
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
        Ok((r, claims))
    }

    // Only a plain relative z turn and slide, each affine in the same
    // integrated coordinate. Subtract per unit of q before applying the
    // rate, since both speeds share the same uncertainty in q'.
    fn simulated_slip(&mut self, rel: Xf, lead: NodeId, q: NodeId) -> Option<(NodeId, NodeId)> {
        use graph::Node;
        let g = &mut self.g;
        let [x, y, _] = rel.r;
        let constant = |g: &Graph, n| g.as_const(n).is_some_and(f64::is_finite);
        let Node::Un(UnOp::Cos, rad) = g.nodes[x[0] as usize] else { return None };
        let Node::Un(UnOp::Rad, deg) = g.nodes[rad as usize] else { return None };
        let sin = g.un_real(UnOp::Sin, rad);
        if x[1] != sin || y[0] != g.neg(sin) || y[1] != x[0] || [x[2], y[2]].iter().any(|&f| g.constant_value(f) != Some(0.0)) || !constant(g, lead) {
            return None;
        }
        let mut slope = |mut f| {
            let mut k = g.constant(1.);
            while f != q {
                f = match g.nodes[f as usize] {
                    Node::Real(a) | Node::Tag(_, a) => a,
                    Node::Bin(BinOp::Add, a, b) if constant(g, a) => b,
                    Node::Bin(BinOp::Add | BinOp::Sub, a, b) if constant(g, b) => a,
                    Node::Bin(BinOp::Mul, a, b) if constant(g, a) => {
                        k = g.bin_real(BinOp::Mul, k, a);
                        b
                    }
                    Node::Bin(op @ (BinOp::Mul | BinOp::Div), a, b) if g.as_const(b).is_some_and(|v| v.is_finite() && v != 0.) => {
                        k = g.bin_real(op, k, b);
                        a
                    }
                    Node::Un(UnOp::Neg, a) => {
                        k = g.neg(k);
                        a
                    }
                    _ => return None,
                };
            }
            Some(k)
        };
        let travel = slope(rel.t[2])?;
        let angle = slope(deg)?;
        let revolution = g.constant(360.);
        let turns = g.bin_real(BinOp::Div, angle, revolution);
        let advance = g.bin_real(BinOp::Mul, lead, turns);
        let slip = g.bin_real(BinOp::Sub, travel, advance);
        // Mark the result even when the two ratios cancel exactly. The
        // simulation and the drives it reads still have to cover the span.
        let rate = g.diff(q, Var::T);
        let value = g.mul(slip, rate);
        let mut checked = g.mark_speed(value, &[q]);
        for f in x.into_iter().chain(y).chain([rel.t[2]]) {
            checked = g.with_reads_of(checked, f);
        }
        Some((checked, rate))
    }

    // Read B in A's frame. Row x differentiated and dotted with row y
    // gives A's spin relative to B about A's z, even over whole turns.
    fn screw_slip(&mut self, a: Xf, b: Xf, lead: NodeId) -> Result<(NodeId, Option<NodeId>), &'static str> {
        let back = self.inverse(&a);
        let rel = self.compose(&b, &back);
        let [x, y, _] = rel.r;
        let fields = [rel.t[2], x[0], x[1], x[2], y[0], y[1], y[2]];
        let mut moving = self.solves_read(&fields).into_iter().filter(|&i| self.solves[i].on_t);
        let coordinate = match (moving.next(), moving.next()) {
            (None, _) => None,
            (Some(i), None) => Some(self.ext[self.solves[i].ext].form.integrated_coordinate().ok_or(NO_RATE)?),
            _ => return Err(NO_RATE),
        };
        // Cancel common motion before asking whether the drive moves.
        // Keep parameters symbolic even when only one pose is selected.
        let timed = |doc: &Doc, nodes: &[NodeId]| nodes.iter().any(|&f| doc.g.depends_on_t(f));
        if !timed(self, &fields) || {
            let mut ctx = Ctx::new(0., self.load_params());
            ctx.p_spans = ink_core::eval::ParamSpans::new(self.params_read(&fields).into_iter().map(|k| (k as u32, (f64::MIN, f64::MAX))));
            ink_kernel::rigid::simplified(&mut self.g, &fields, &ctx).is_some_and(|nodes| !timed(self, &nodes))
        } {
            return Err(
                "no relative screw motion over time. Name the turning shaft instead of its fixed parent, drive the motion with t and declare a t-span to check signed travel per turn",
            );
        }
        if let Some(q) = coordinate {
            return self.simulated_slip(rel, lead, q).map(|(slip, rate)| (slip, Some(rate))).ok_or(NO_RATE);
        }
        let mut spin = self.g.constant(0.);
        for (x, y) in x.into_iter().zip(y) {
            let dx = self.derivative(x, Var::T);
            let term = self.g.mul(dx, y);
            spin = self.g.add(spin, term);
        }
        let turns = self.g.constant(1. / std::f64::consts::TAU);
        let h = self.g.mul(lead, turns);
        let advance = self.g.mul(h, spin);
        let travel = self.derivative(rel.t[2], Var::T);
        Ok((self.g.sub(travel, advance), None))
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
        let usage = "(relation NAME [(zone WHAT ZA [ZB])] (claim NAME VALUE LO HI [(accuracy x) | (strict)]) ... \
                     [(data KEY VALUE ...)] [CLAUSE ...] [(optional CLAUSE)]), the value of a kind for (relate A B KIND): overlap of A and B \
                     inside ZA (in A's coordinates) and ZB (in B's) is intended, WHAT saying what that leaves unchecked; each claim LO <= \
                     VALUE <= HI is a value claim (numbers, params, t, frames), allowing VALUE x past them with (accuracy x), excluding equality with (strict); data is shown with the \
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
                    let strict = matches!(tol.first().and_then(Sexp::head_args), Some(("strict", [])));
                    let tol = if strict { None } else { tol.first().map(|t| self.accuracy_clause(t, None, env)).transpose()? };
                    r.claims.push((name, v, lo, hi, (tol, strict)));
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
