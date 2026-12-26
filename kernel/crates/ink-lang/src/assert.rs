use super::*;

impl Doc {
    pub(super) fn state_claim(&mut self, form: &Sexp, name: &Sexp, claim: &Sexp, options: &[Sexp]) -> R<()> {
        let n = self.public(&self.name_of(name)?);
        if self.asserts.iter().any(|a| a.name == n) {
            return Err(self.err(name, format!("requirement '{n}' already exists")));
        }
        let (made, reads) = self.reading(|me| me.claim_and_mass(claim));
        let ((c, bound), of) = made?;
        if let Some(reads) = reads {
            let paths: Vec<_> = self
                .reads_behind(reads.iter().copied())
                .into_iter()
                .filter_map(|r| match r {
                    load_reads::Read::Placement(i) => Some(self.load_reads.paths[i].clone()),
                    _ => None,
                })
                .collect();
            if !paths.is_empty() {
                self.claim_placements.insert(n.clone(), (paths, relative_claim(self, claim)));
            }
        }
        let (res, tol) = self.assert_options(&c, options)?;
        let quantity = self.accuracy_quantity(&c);
        let text = self.form_text(claim)?;
        let (c, bound) = match of {
            Some(of) => self.no_claim_of_mass(claim, &of)?,
            None => (c, bound),
        };
        self.asserts.push(AssertDef {
            name: n,
            claim: c,
            text,
            bound,
            res,
            accuracy: tol,
            quantity,
            file: self.file.clone(),
            scope: self.scope,
            line: form.line,
            terms: Vec::new(),
            fixed: Vec::new(),
        });
        Ok(())
    }

    /// The claim `e` writes, and the body whose stated mass it reads as a number, itself or through what it reads.
    pub(super) fn claim_and_mass(&mut self, e: &Sexp) -> R<((Claim, Option<NodeId>), Option<String>)> {
        let (made, read) = self.reading(|me| me.claim(e));
        let (c, bound) = made?;
        // An integral reads what its author asks for, including the bound. A parameter that only
        // helped make the part's shape or density is not a read of that number by the claim.
        let mut fields = match c {
            Claim::Integral { .. } | Claim::Mean { .. } => Vec::new(),
            _ => self.claim_roots(&c),
        };
        fields.extend(bound);
        let of = self.mass_behind(&read, &fields).map(str::to_string);
        Ok(((c, bound), of))
    }

    /// In place of a claim that reads the mass `of` states, one with no answer, that says what to ask. A stated mass is
    /// the part's as it was published: at another size, or beside others, `ink mass` has another weight.
    pub(super) fn no_claim_of_mass(&mut self, at: &Sexp, of: &str) -> R<(Claim, Option<NodeId>)> {
        let why = format!(
            "it reads the mass that '{of}' states, a number that need not be what it weighs here, so no claim is decided on it. Ask for the weight, as `ink mass` has it: \
             (integral {of} (attr density) OP LIMIT), e.g. (integral {of} (attr density) < 5g)"
        );
        let zero = self.g.constant(0.0);
        Ok((Claim::Value(crate::estimate::marker(self, at, zero, why)?, Cmp::Gt, 0.0), None))
    }

    fn assert_options(&mut self, c: &Claim, options: &[Sexp]) -> R<(Option<f64>, Option<f64>)> {
        const USAGE: &str = "a claim's options: (res r), the cell size the claim needs; (accuracy x), the accuracy it is checked to";
        let mut res = None;
        let mut accuracy = None;
        for o in options {
            match o.list() {
                Some([head, _]) if head.sym() == Some("accuracy") => {
                    if accuracy.is_some() {
                        return Err(self.err(o, "a requirement has more than one (accuracy ...)"));
                    }
                    if c.accuracy() == Accuracy::Exact {
                        return Err(self.err_hint(
                            o,
                            "this claim is decided exactly, and has no accuracy to state",
                            Some("a point claim is decided by its sign there, and a range compares values exactly. Write any slack into its bounds".into()),
                        ));
                    }
                    let q = self.accuracy_quantity(c);
                    accuracy = Some(self.accuracy_clause(o, q, &mut Vec::new())?);
                }
                Some([head, r]) if head.sym() == Some("res") => {
                    if res.is_some() {
                        return Err(self.err(o, "a requirement has more than one (res ...)"));
                    }
                    if matches!(c, Claim::Metric { metric, .. } if metric.shape.is_none()) {
                        return Err(self.err_hint(
                            o,
                            "(res r) is the cell size of a geometry claim, and this claim is not checked on cells",
                            Some("a package form's metric is solved at its form's own (res ...)".into()),
                        ));
                    }
                    let f = self.field_of(r, Quantity::Length, "res", &mut Vec::new())?;
                    let h = self.g.as_const(f).ok_or_else(|| self.err(r, "expected a constant number"))?;
                    res = Some(self.check_cell(r, h)?);
                }
                Some([head, _]) if head.sym() == Some("tol") => {
                    return Err(self.err_hint(o, "(tol ...) is a param's tolerance. A claim states its accuracy: (accuracy x)", Some(USAGE.into())));
                }
                _ => return Err(self.err_hint(o, format!("unknown requirement option {o}"), Some(USAGE.into()))),
            }
        }
        Ok((res, accuracy))
    }

    pub fn shape_accuracy(&self, c: &Claim) -> bool {
        matches!(c, Claim::Metric { metric, .. } if metric.shape.is_some() && self.registry.shape_accuracy(metric.metric))
    }

    pub fn accuracy_quantity(&self, c: &Claim) -> Option<Quantity> {
        match c {
            _ if c.accuracy_is_length() || self.shape_accuracy(c) => Some(Quantity::Length),
            Claim::Metric { metric, .. } => self.registry.metric_quantity(metric.metric),
            _ => None,
        }
    }

    pub(super) fn accuracy_clause(&mut self, o: &Sexp, q: Option<Quantity>, env: &mut Env) -> R<f64> {
        const HINT: &str = "(accuracy x): how far the claim's answer may be off, in its units";
        let x = match o.list() {
            Some([head, x]) if head.sym() == Some("accuracy") => x,
            Some([head, _]) if head.sym() == Some("tol") => {
                return Err(self.err_hint(o, "(tol ...) is a param's tolerance. A claim states its accuracy instead", Some(HINT.into())));
            }
            _ => return Err(self.err_hint(o, format!("expected (accuracy x), not {o}"), Some(HINT.into()))),
        };
        let mut v = self.eval(x, env)?;
        if let Some(q) = q {
            self.fits(&mut v, x, q, "accuracy")?;
        }
        self.fits_change(&v, x, "an accuracy")?;
        let f = self.as_field(v, x)?;
        let t = self.g.as_const(f).ok_or_else(|| self.err(x, "expected a constant number"))?;
        if !(t > 0.0 && t.is_finite()) {
            return Err(self.err(x, format!("(accuracy x) expects an accuracy above 0 and finite, got {t}")));
        }
        Ok(t)
    }

    pub(super) fn claim(&mut self, c: &Sexp) -> R<(Claim, Option<NodeId>)> {
        let outer = std::mem::replace(&mut self.claiming, true);
        let claim = self.claim_parse(c);
        self.claiming = outer;
        let bound = self.bound.take();
        Ok((claim?, bound))
    }

    fn claim_parse(&mut self, c: &Sexp) -> R<Claim> {
        let usage = format!(
            "claims: (empty f) (disjoint a b) (subset a b) (within f (x0 y0 z0) (x1 y1 z1)) \
             (clearance a b d) (touches a b) (range f lo hi region) (volume f <|<=|>|>= v) \
             (value expr < v) (overlaps a b) (integral target g <|<=|>|>= v) \
             (mean target h [(weight w)] <|<=|>|>= v), and a package's metric of a form or a shape, (metric form <|<=|>|>= v [(of NAME)] [(excluding KEY ...)]): {}",
            self.registry.metrics()
        );
        let (head, a) = c.head_args().ok_or_else(|| self.err_hint(c, "a claim must be a list", Some(usage.clone())))?;
        let env = &mut Vec::new();
        let bad = |d: &Doc| {
            // The hint writes the author's own expressions into a claim: one calling what is no function here is named, not offered back.
            let uncalled = a.iter().find(|e| e.head_args().is_some_and(|(h, _)| !d.calls(h)));
            d.err_hint(c, format!("malformed claim '{head}'"), Some(claim_hint(head, a, uncalled, &usage, &d.registry.metrics())))
        };
        const BOUND: &str = "a claim's bound must be a number (constants and params), not a field of x y z or t";
        Ok(match (head, a) {
            ("empty", [f]) => match self.eval_read(f, env)? {
                Value::Print(p) => Claim::Print(p),
                value => Claim::Empty(self.as_field(value, f)?),
            },
            ("overlaps", [p, q]) => match (self.shape_or_point(p, env)?, self.shape_or_point(q, env)?) {
                (Ok(p), Ok(q)) => Claim::Overlaps(p, q),
                (Err(at), Ok(f)) | (Ok(f), Err(at)) => Claim::Point { f, at, inside: true },
                (Err(_), Err(_)) => return Err(self.err(c, "overlaps takes a shape and a shape or a point, not two points")),
            },
            ("touches", [p, q]) => {
                let (p, q) = (self.field(p, env)?, self.field(q, env)?);
                Claim::Touches(p, q)
            }
            ("value", [f, op, v]) => {
                let (value, bound) = (self.eval_read(f, env)?, self.eval_read(v, env)?);
                if matches!((&value, &bound), (Value::Field(..), Value::Field(..))) {
                    self.compared("value", [&value, &bound], c)?;
                }
                let f = self.as_field(value, f)?;
                if self.g.depends_on_spatial(f) {
                    return Err(self.err(c, "value claims take numbers (params, t), not fields of x y z"));
                }
                let cmp = self.cmp_of(op)?;
                let b = self.as_field(bound, v)?;
                let bound_node = b;
                let b = self.claim_bound(b).ok_or_else(|| self.err(c, BOUND))?;
                // Another claim on this value may have a limit with the same float, 8 beside 8.00000000000000008: each keeps its own.
                let mut f = f;
                while let Some(&other) = self.value_bounds.get(&(f, b.to_bits()))
                    && other != bound_node
                    && let params = self.load_params()
                    && self.exact_value(other, &params).zip(self.exact_value(bound_node, &params)).is_none_or(|(a, b)| a != b)
                {
                    f = self.g.again(f);
                }
                self.value_bounds.insert((f, b.to_bits()), bound_node);
                Claim::Value(f, cmp, b)
            }
            ("disjoint", [p, q]) => match (self.eval_read(p, env)?, self.eval_read(q, env)?) {
                (Value::Print(pr), Value::Field(r, _)) | (Value::Field(r, _), Value::Print(pr)) if pr.bridge.is_none() => Claim::Print(pr.clipped(&mut self.g, r)),
                (Value::Point(at), Value::Field(f, _)) | (Value::Field(f, _), Value::Point(at)) => Claim::Point { f, at, inside: false },
                (Value::Point(_), Value::Point(_)) => return Err(self.err(c, "disjoint takes a shape and a shape or a point, not two points")),
                (vp, vq) => Claim::Disjoint(self.as_field(vp, p)?, self.as_field(vq, q)?),
            },
            ("subset", [p, q]) => match (self.eval_read(p, env)?, self.field(q, env)?) {
                (Value::Print(pr), r) if pr.bridge.is_none() => Claim::Print(pr.excluded(&mut self.g, r)),
                (Value::Point(at), f) => Claim::Point { f, at, inside: true },
                (vp, r) => Claim::Subset(self.as_field(vp, p)?, r),
            },
            ("within", [f, lo, hi]) => {
                let f = self.field(f, env)?;
                let (lo, hi) = (self.corner(lo)?, self.corner(hi)?);
                let b = self.box_nodes(lo, hi);
                Claim::Subset(f, b)
            }
            ("clearance", [p, q, d]) => {
                let (p, q) = (self.field(p, env)?, self.field(q, env)?);
                let d = self.field_of(d, Quantity::Length, "clearance", env)?;
                let d = self.claim_bound(d).ok_or_else(|| self.err(c, "clearance distance must be a number (constants and params), not a field"))?;
                Claim::Clearance(p, q, d)
            }
            ("range", [f, lo, hi, region]) => {
                let (f, lo, hi, region) = (self.field(f, env)?, self.field(lo, env)?, self.field(hi, env)?, self.field(region, env)?);
                let below = self.g.bin_real(BinOp::Sub, f, lo);
                let above = self.g.bin_real(BinOp::Sub, hi, f);
                let violation = self.g.min(below, above);
                // The region is kept: the claim reads its violation only inside it.
                Claim::Range(self.g.max(region, violation), region)
            }
            ("volume", [f, op, v]) => {
                let f = self.field(f, env)?;
                let cmp = self.cmp_of(op)?;
                let v = self.field_of(v, Quantity::Volume, "volume", env)?;
                let bound = self.claim_bound(v).ok_or_else(|| self.err(c, BOUND))?;
                let one = self.g.constant(1.0);
                Claim::Integral { parts: vec![(f, vec![one])], frames: vec![None], cmp, bound }
            }
            ("integral", [target, g, op, v]) => {
                let (parts, frames) = self.integrands(target, &[g], env)?;
                let cmp = self.cmp_of(op)?;
                let v = self.field(v, env)?;
                let bound = self.claim_bound(v).ok_or_else(|| self.err(c, BOUND))?;
                Claim::Integral { parts: parts.into_iter().map(|(s, mut g)| (s, g.remove(0))).collect(), frames, cmp, bound }
            }
            ("mean", [target, h, rest @ ..]) if matches!(rest.len(), 2 | 3) => {
                let (w, op, v) = match rest {
                    [op, v] => (None, op, v),
                    [w, op, v] => match w.list() {
                        Some([head, w]) if head.sym() == Some("weight") => (Some(w), op, v),
                        _ => {
                            return Err(self.err_hint(
                                w,
                                "expected (weight w)",
                                Some("(mean target h (weight w) < v): the mean of h weighted by w, e.g. (weight (attr density)) for the centre of mass".into()),
                            ));
                        }
                    },
                    _ => unreachable!(),
                };
                let one = Sexp { k: SK::Num(1.0, None, None), ..h.clone() };
                let (parts, frames) = self.integrands(target, &[w.unwrap_or(&one), h], env)?;
                if parts.iter().any(|(_, f)| f[0].len() != 1) {
                    return Err(self.err(c, "a mean's weight is one field"));
                }
                let cmp = self.cmp_of(op)?;
                let v = self.field(v, env)?;
                let bound = self.claim_bound(v).ok_or_else(|| self.err(c, BOUND))?;
                Claim::Mean { parts: parts.into_iter().map(|(s, mut f)| (s, f[0][0], f.remove(1))).collect(), frames, cmp, bound }
            }
            (m, [of, op, v, rest @ ..]) if self.registry.metric(m).is_some() => {
                let mut excluding = Vec::new();
                let mut part: Option<&Sexp> = None;
                let known = self.registry.exclusions(m);
                let usage = || {
                    let list: Vec<String> = known.iter().map(|(k, about)| format!("{k}: {about}")).collect();
                    let leaves = if list.is_empty() { format!("'{m}' leaves nothing out") } else { format!("'{m}' may leave out {}", list.join("; ")) };
                    format!("after its bound, a claim on '{m}' takes (of NAME), the part of its form it is of, and (excluding KEY ...): {leaves}")
                };
                for x in rest {
                    match x.list() {
                        Some([head, name]) if head.sym() == Some("of") => {
                            if part.is_some() {
                                return Err(self.err(x, "a claim has more than one (of ...)"));
                            }
                            part = Some(name);
                        }
                        Some([head, ..]) if head.sym() == Some("of") => return Err(self.err_hint(x, "expected (of NAME), one name", Some(usage()))),
                        Some([head, keys @ ..]) if head.sym() == Some("excluding") && !keys.is_empty() => {
                            for k in keys {
                                match known.iter().find(|e| Some(e.0) == k.sym()) {
                                    Some(e) => excluding.push(e.0),
                                    None => return Err(self.err_hint(k, format!("'{m}' leaves out nothing called {}", k.sym().unwrap_or("that")), Some(usage()))),
                                }
                            }
                        }
                        _ => return Err(self.err_hint(x, format!("expected (of NAME) or (excluding KEY ...), not {x}"), Some(usage()))),
                    }
                }
                let metric = self.form_metric(m, of, part, env, "require")?;
                let cmp = self.cmp_of(op)?;
                let v = match self.registry.metric_quantity(m) {
                    Some(q) => self.field_of(v, q, m, env)?,
                    None => self.field(v, env)?,
                };
                let value = self.claim_bound(v).ok_or_else(|| self.err(c, BOUND))?;
                Claim::Metric { metric, cmp, value, excluding }
            }
            _ => return Err(bad(self)),
        })
    }

    fn claim_bound(&mut self, f: NodeId) -> Option<f64> {
        self.bound = Some(f);
        if let Some(v) = self.g.as_const(f) {
            return Some(v);
        }
        if self.g.depends_on_spatial_or_t(f) {
            return None;
        }
        // Asked again where the claim is judged (`claim_at`), at the params it is judged at.
        Some(self.eval_at_load(f, &self.ctx_for(&[f])))
    }

    fn integrands(&mut self, target: &Sexp, exprs: &[&Sexp], env: &mut Env) -> R<(Vec<(NodeId, Vec<Vec<NodeId>>)>, Vec<Option<Placed>>)> {
        let path = target
            .sym()
            .filter(|s| s.contains('/') || self.files[self.scope.file as usize].objects.contains_key(*s))
            .map(|s| self.resolve(s))
            .transpose()
            .map_err(|m| self.err(target, m))?;
        let items = match &path {
            Some(path) => {
                let items = self.items(path).map_err(|m| self.err(target, m))?;
                self.read_placement(path.clone());
                items
            }
            None => Vec::new(),
        };
        let mut out: Vec<(NodeId, Vec<Vec<NodeId>>)> = Vec::new();
        let mut frames = Vec::new();
        let mut first = String::new();
        for item in items.iter().map(Some).chain(items.is_empty().then_some(None)) {
            let mut shape_reads = None;
            let (shape, label, who, attrs, frame) = if let Some(it) = item {
                let (body, frame) = match &it.instance {
                    Some((body, at)) => (body.clone(), Some(Placed { shape: it.shape, at: *at })),
                    None => (it.label.clone(), None),
                };
                (self.placed_field(it), it.label.clone(), self.named(it), Ok((body, self.placed_attrs(it))), frame)
            } else {
                let (f, why) = match path {
                    Some(_) => (self.g.constant(1.0), "has no bodies, so no attributes"),
                    None => {
                        let (field, reads) = self.reading(|me| me.field(target, env));
                        shape_reads = reads;
                        (field?, "is a field, with no attributes")
                    }
                };
                (f, target.to_string(), format!("'{target}'"), Err(why), None)
            };
            let outer = self.integrand_of.replace((who, attrs, target.to_string()));
            let (fields, read) = self.reading_separately(|me| exprs.iter().map(|e| me.fields(e, env)).collect::<R<Vec<_>>>());
            self.integrand_of = outer;
            let mut fields = fields?;
            let given = read.iter().flat_map(|r| r.iter().copied());
            let params = fields.iter().flat_map(|f| self.params_read(f)).map(load_reads::Read::Param);
            let density = self.reads_behind(given.chain(params)).contains(&load_reads::Read::Density);
            self.load_reads.note_integrand(read, &label);
            // Within one body `by-body` is that body's own, in what another body overlaps too: each is integrated whole.
            let own: HashMap<NodeId, NodeId> = self.by_body.iter().filter_map(|(&f, each)| Some((f, *each.get(&label)?))).collect();
            if !own.is_empty() {
                fields.iter_mut().flatten().for_each(|f| *f = self.g.replace(*f, &own));
            }
            if density {
                let notes = match (item, path.as_deref()) {
                    (Some(it), Some(path)) => self.model_mass_note(it, &items)?.into_iter().chain(self.unused_mass_note(it, path)).collect(),
                    _ => self.field_mass_notes(shape_reads)?,
                };
                for why in notes {
                    fields.iter_mut().flatten().for_each(|f| *f = self.estimated(&why, *f));
                }
            }
            match out.first() {
                None => first = label,
                Some((_, those)) => {
                    let count = |n: usize| if n == 1 { "1 field".to_string() } else { format!("{n} fields") };
                    if let Some(((e, f), f0)) = exprs.iter().zip(&fields).zip(those).find(|((_, f), f0)| f.len() != f0.len()) {
                        return Err(self.err_hint(
                            e,
                            format!("{e} is {} for '{first}' but {} for '{label}'", count(f0.len()), count(f.len())),
                            Some("each field is one integral, summed over the bodies: every body must give the same number".into()),
                        ));
                    }
                }
            }
            out.push((shape, fields));
            frames.push(frame);
        }
        Ok((out, frames))
    }

    pub(super) fn fields(&mut self, e: &Sexp, env: &mut Env) -> R<Vec<NodeId>> {
        match self.eval_read(e, env)? {
            Value::Field(f, _) => Ok(vec![f]),
            Value::Vec(v) if !v.is_empty() => v
                .iter()
                .map(|x| match x {
                    Value::Field(f, _) => Ok(*f),
                    other => Err(self.err(e, format!("expected fields, got a {} in the vec: {e}", other.kind()))),
                })
                .collect(),
            other => Err(self.err(e, format!("expected a field or a vec of fields, got a {}: {e}", other.kind()))),
        }
    }

    /// The claim with its limit as it is in `ctx`: NaN where that has no value, being refused there, or undefined (0/0, which
    /// is evaluated as 0). `claims::decide` answers neither yes nor no of a limit that is no number.
    pub fn claim_at(&self, c: &Claim, bound: Option<NodeId>, ctx: &Ctx) -> Claim {
        let mut claim = c.clone();
        if let (Some(node), Some(limit)) = (bound, claim.limit_mut()) {
            let on = [ink_core::interval::I::point(0.0); 3];
            let undefined = self.g.as_const(node).is_none() && crate::eval::eval_interval(&Tape::new(&self.g, node), &ctx.point(), on, None) == ink_core::interval::I::ENTIRE;
            *limit = if undefined { f64::NAN } else { self.scalar(node, ctx) };
        }
        claim
    }

    pub(super) fn construction_names(&self, name: &str) -> Vec<String> {
        let mut v = vec![name.to_string()];
        if let Some(ns) = &self.files[self.scope.file as usize].ns {
            match name.strip_prefix(&format!("{ns}.")) {
                Some(plain) => v.push(plain.to_string()),
                None => v.push(format!("{ns}.{name}")),
            }
        }
        v
    }

    pub(super) fn cmp_of(&self, op: &Sexp) -> R<Cmp> {
        Ok(match op.sym() {
            Some("<") => Cmp::Lt,
            Some("<=") => Cmp::Le,
            Some(">") => Cmp::Gt,
            Some(">=") => Cmp::Ge,
            Some("==" | "=") => {
                return Err(self.err_hint(op, "comparison must be one of < <= > >=", Some("for equality, bound the difference: (value (abs (- a b)) <= tol)".into())));
            }
            _ => return Err(self.err(op, "comparison must be one of < <= > >=")),
        })
    }
}

/// What a malformed claim headed `head` should have been: the comparison inside its claim,
/// that claim's own usage, or the nearest claim, before every claim.
fn claim_hint(head: &str, a: &[Sexp], uncalled: Option<&Sexp>, usage: &str, metrics: &str) -> String {
    const CLAIMS: [&str; 12] = ["empty", "disjoint", "subset", "within", "clearance", "touches", "range", "volume", "value", "overlaps", "integral", "mean"];
    fn compared<'e>(e: &'e Sexp, metrics: &str) -> Option<(&'e str, &'e [Sexp])> {
        e.head_args().filter(|(h, _)| ["volume", "integral", "mean"].contains(h) || metrics.split(' ').any(|m| m == *h))
    }
    let compared = |e| compared(e, metrics);
    if let Some(i) = ["<", "<=", ">", ">="].iter().position(|op| *op == head) {
        let [lhs, rhs] = a else { return usage.to_string() };
        // (> 10 (volume b)) is (volume b < 10).
        let (lhs, rhs, op) = if compared(lhs).is_none() && compared(rhs).is_some() { (rhs, lhs, [">", ">=", "<", "<="][i]) } else { (lhs, rhs, head) };
        return match compared(lhs) {
            Some((h, args)) => {
                let args: Vec<String> = args.iter().map(|x| x.to_string()).collect();
                format!("the comparison goes inside the claim: ({h} {} {op} {rhs})", args.join(" "))
            }
            None => match uncalled {
                Some(e) => {
                    // (< 400g (mass strut)) bounds the mass from below: its comparison is read from the mass's side.
                    let (op, bound) = if std::ptr::eq(e, rhs) { ([">", ">=", "<", "<="][i], lhs) } else { (op, rhs) };
                    let (called, of) = e.head_args().expect("a call");
                    let mass = match of {
                        [of] if called == "mass" => format!(". A mass is density's integral, in g: (integral {of} (attr density) {op} {bound})"),
                        _ => String::new(),
                    };
                    format!("a number's claim is (value EXPR {op} v), but '{called}' in {e} is no function here{mass}")
                }
                None => format!("a number's claim is (value EXPR {op} v): (value {lhs} {op} {rhs})"),
            },
        };
    }
    let own = |head: &str| {
        let (i, _) = usage.match_indices(&format!("({head} ")).next()?;
        let rest = &usage[i..];
        let mut depth = 0;
        let end = rest.char_indices().find(|&(_, ch)| {
            depth += match ch {
                '(' => 1,
                ')' => -1,
                _ => 0,
            };
            depth == 0
        });
        Some(format!("usage: {}", &rest[..end.map_or(rest.len(), |(j, _)| j + 1)]))
    };
    if CLAIMS.contains(&head) {
        return own(head).unwrap_or_else(|| usage.to_string());
    }
    let near = crate::words::near(head, CLAIMS.into_iter().chain(metrics.split(' ').filter(|m| !m.is_empty()))).into_iter().next();
    match near {
        Some(n) => format!("did you mean '{n}'? {}", own(n).unwrap_or_else(|| format!("its metrics: {metrics}"))),
        None => usage.to_string(),
    }
}

// Only these direct comparisons survive a common rigid motion. Even the
// sum of two origins on one carriage is measured against the world.
fn relative_claim(doc: &Doc, c: &Sexp) -> bool {
    // These are syntax forms. Only distance is dispatched as a function.
    let placed = |p: &Sexp| p.sym().is_some_and(|name| name.contains('/'));
    let shape = |e: &Sexp| matches!(e.head_args(), Some(("shape-of", [p])) if placed(p));
    let literal = |e: &Sexp| matches!(e.k, SK::Num(..));
    let origin = |e: &Sexp| matches!(e.head_args(), Some(("get", [f, k])) if matches!(&k.k, SK::Str(s) if s == "origin") && matches!(f.head_args(), Some(("frame-of", [p] | [p, _])) if placed(p)));
    match c.head_args() {
        Some(("disjoint" | "touches" | "overlaps" | "subset", [a, b])) => shape(a) && shape(b),
        Some(("clearance", [a, b, d])) => shape(a) && shape(b) && literal(d),
        Some(("range", [a, lo, hi, b])) => shape(a) && shape(b) && literal(lo) && literal(hi),
        Some(("value", [d, _, limit])) if literal(limit) && doc.function("distance").is_some_and(|f| f.scope == Scope::STD) => {
            matches!(d.head_args(), Some(("distance", [a,b])) if origin(a) && origin(b))
        }
        _ => false,
    }
}
