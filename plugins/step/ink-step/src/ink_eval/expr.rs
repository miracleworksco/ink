//! Expression evaluation: special forms, closures, the root environment, and the small
//! value helpers (numbers, colours, comparisons) they share.

use super::*;

fn element(list: &SExpr, index: usize) -> SExpr {
    SExpr::List(vec![SExpr::Sym("nth".into()), list.clone(), SExpr::Num(index as f64, false)])
}

impl InkEvaluator {
    /// Resolve a lexical or forward binding before falling back to a builtin.
    pub(super) fn binding(&mut self, env: &Env, name: &str) -> Option<Val> {
        self.lookup(env, name).or_else(|| {
            let v = self.file_scope.get(&env.module)?.get(name)?.clone();
            Some(self.force(v))
        })
    }

    pub(super) fn eval_expr(&mut self, expr: &SExpr, env: &Rc<Env>, cur_file: &Path) -> Result<Val, EvalError> {
        let empty = HashMap::new();
        self.eval_expr_with_insts(expr, env, cur_file, &empty)
    }

    pub(super) fn eval_expr_with_insts(
        &mut self,
        expr: &SExpr,
        env: &Rc<Env>,
        cur_file: &Path,
        inst_frames: &HashMap<String, (Mat4, HashMap<String, Mat4>)>,
    ) -> Result<Val, EvalError> {
        match expr {
            SExpr::For(_) => Err(EvalError::Runtime("for outside structural clauses".into())),
            SExpr::Num(v, deg) => Ok(Val::Num(*v, *deg)),
            SExpr::Str(s) => Ok(Val::Str(s.clone())),
            SExpr::Sym(s) => {
                // A forward reference resolved through file_scope is also cached
                // at level zero. Apply the same replay check as for local bindings.
                if let Some(v) = self.binding(env, s) {
                    if level() != 0.0 && level_dependent(&v) && env.made_of(s) != Some(made_in()) {
                        // Offset mode: a shape made at another level is re-derived at this one.
                        return match env.recipe(s).filter(|rc| rc.map_level.is_none_or(|at| at == level())) {
                            Some(rc) => self.eval_expr_with_insts(&rc.expr, &rc.env, &rc.file, inst_frames),
                            None => Ok(offset_refusal(s, format!("cannot offset `{s}`: its defining expression is unavailable at this level"))),
                        };
                    }
                    Ok(v)
                } else if let Some(v) = self.std_value(s) {
                    if level() != 0.0 && is_geometry(&v) {
                        return Ok(offset_refusal(s, format!("offsetting std's `{s}` is not replayed")));
                    }
                    Ok(v)
                } else if s == "t" {
                    // Time, as the kernel reads it: the moment `--t` names, else 0.
                    Ok(Val::Num(self.moment(), false))
                } else {
                    Ok(Val::Opaque(Refusal::new(s.clone(), "class-2-unknown-symbol", format!("unknown symbol '{s}'"), "Define the symbol or export mesh via `ink mesh`.")))
                }
            }
            SExpr::List(items) => {
                if items.is_empty() {
                    return Ok(Val::Nil);
                }
                let head_sym = match &items[0] {
                    SExpr::Sym(s) => s.as_str(),
                    _ => return Err(EvalError::Runtime("list head must be a symbol".into())),
                };

                if head_sym == "-"
                    && self.certified
                    && !self.freeform
                    && level() == 0.
                    && let Some(p) = self.ribs(items, env, cur_file, inst_frames)
                {
                    return Ok(p);
                }
                // Special forms first
                match head_sym {
                    // `(check TEST VALUE)` is VALUE (ink check reports the test); `(lipschitz k f)`
                    // is f (a slope promise for proofs). Neither changes the shape.
                    "check" | "lipschitz" if items.len() == 3 && !self.has_closure(env, head_sym) => {
                        return self.eval_expr_with_insts(&items[2], env, cur_file, inst_frames);
                    }
                    // `(paint components i)` is a field of colours (or metallic, roughness) that
                    // no B-rep holds: nil here, as the builtin returns, without building the
                    // components it reads (a NEMA stator's colour attrs read its whole motor).
                    "paint" if !self.has_closure(env, head_sym) => return Ok(Val::Nil),
                    "data" => {
                        // `(data key value ...)`: a record with bare-symbol keys (std's belt
                        // profiles), read by `get` like a JSON object.
                        let mut m = BTreeMap::new();
                        for kv in items[1..].chunks(2) {
                            let [SExpr::Sym(k), e] = kv else {
                                return Err(EvalError::Runtime("data takes (data key value ...) with symbol keys".into()));
                            };
                            m.insert(k.clone(), self.eval_expr_with_insts(e, env, cur_file, inst_frames)?);
                        }
                        return Ok(Val::Map(Rc::new(m)));
                    }
                    "ranged" => {
                        // Replay has already reduced t, parameters and earlier ranges to numbers.
                        // Only Ink's load can check constancy and quantities through those bindings.
                        if !(2..=3).contains(&(items.len() - 1)) {
                            return Err(EvalError::Runtime("usage: (ranged lo hi [at])".into()));
                        }
                        self.check_ranges()?;
                        let mut deg = false;
                        let mut end = |e| {
                            let (n, angle) = as_num_deg(&self.eval_expr_with_insts(e, env, cur_file, inst_frames)?)?;
                            deg |= angle;
                            if !n.is_finite() {
                                return Err(EvalError::Runtime("a range's ends are constant finite numbers".into()));
                            }
                            Ok(n)
                        };
                        let (lo, hi) = (end(&items[1])?, end(&items[2])?);
                        let at = items.get(3).map(end).transpose()?.unwrap_or(lo);
                        if !(lo <= at && at <= hi) {
                            return Err(EvalError::Runtime(format!("(ranged {lo} {hi} {at}) needs lo <= at <= hi")));
                        }
                        return Ok(Val::Num(at, deg));
                    }
                    "let" => {
                        if items.len() < 3 {
                            return Err(EvalError::Runtime("let requires bindings and body".into()));
                        }
                        let SExpr::List(binds) = &items[1] else {
                            return Err(EvalError::Runtime("let bindings must be a list".into()));
                        };
                        let mut child = Env::child(env);
                        for b in binds {
                            let SExpr::List(pair) = b else {
                                return Err(EvalError::Runtime("let binding must be (name expr)".into()));
                            };
                            if pair.len() != 2 {
                                return Err(EvalError::Runtime("let binding must be (name expr)".into()));
                            }
                            let SExpr::Sym(k) = &pair[0] else {
                                return Err(EvalError::Runtime("let binding key must be symbol".into()));
                            };
                            let snap = Rc::new(child.clone());
                            // A binding that fails fails only what reads it (a fastener's paint
                            // shading reads its shape through fields no B-rep holds).
                            let val = self.eval_expr_with_insts(&pair[1], &snap, cur_file, inst_frames).unwrap_or_else(|e| poisoned(k, e));
                            child.bind(k, val, &pair[1], &snap, cur_file);
                        }
                        let child_rc = Rc::new(child);
                        let mut last = Val::Nil;
                        for b in &items[2..] {
                            last = self.eval_expr_with_insts(b, &child_rc, cur_file, inst_frames)?;
                        }
                        return Ok(last);
                    }
                    "if" => {
                        if items.len() < 4 {
                            return Err(EvalError::Runtime("if requires cond, then, else".into()));
                        }
                        let cond = self.eval_expr_with_insts(&items[1], env, cur_file, inst_frames)?;
                        // Ink's `if` reads a load-time number: any but 0 is true.
                        let cond = match cond {
                            Val::Num(c, _) => Val::Bool(c != 0.0),
                            other => other,
                        };
                        match cond {
                            Val::Bool(true) => {
                                return self.eval_expr_with_insts(&items[2], env, cur_file, inst_frames);
                            }
                            Val::Bool(false) => {
                                return self.eval_expr_with_insts(&items[3], env, cur_file, inst_frames);
                            }
                            Val::Opaque(r) => return Ok(bounds::strip(Val::Opaque(r))),
                            _ => {
                                return Ok(Val::Opaque(Refusal::new(
                                    "if",
                                    "class-2-field-branch",
                                    "Conditional depends on non-constant spatial field value",
                                    "Export mesh via `ink mesh`.",
                                )));
                            }
                        }
                    }
                    "tag" => {
                        // (tag NAME f [opaque]) names f's faces for provenance: f itself.
                        let Some(f) = items.get(2) else {
                            return Err(EvalError::Runtime("tag expects (tag name field [opaque])".into()));
                        };
                        return self.eval_expr_with_insts(f, env, cur_file, inst_frames);
                    }
                    "lambda" => {
                        if items.len() < 3 {
                            return Err(EvalError::Runtime("lambda requires params and body".into()));
                        }
                        let SExpr::List(ps) = &items[1] else {
                            return Err(EvalError::Runtime("lambda params must be a list".into()));
                        };
                        return Ok(Val::Closure(Rc::new(Closure {
                            name: String::new(),
                            params: param_names(ps),
                            body: items[2..].to_vec(),
                            env: Rc::clone(env),
                            source_file: cur_file.to_path_buf(),
                        })));
                    }
                    "frame-of" => {
                        // (frame-of PATH [NAME] [STEP ...]): NAME of the instance PATH (`inst`
                        // or `sub/inst`) placed in this assembly, or PATH's own placement when
                        // NAME is omitted, with STEPs applied first in that frame's coordinates.
                        let Some(SExpr::Sym(path)) = items.get(1) else {
                            return Err(EvalError::Runtime("frame-of requires (frame-of PATH [NAME] [STEP ...])".into()));
                        };
                        let (fname, steps) = match items.get(2) {
                            Some(SExpr::Sym(f)) => (Some(f.as_str()), &items[3..]),
                            _ => (None, &items[2..]),
                        };
                        let (iname, rest) = match path.split_once('/') {
                            Some((head, tail)) => (head, Some(tail)),
                            None => (path.as_str(), None),
                        };
                        // An instance of this assembly, else (as Ink resolves it) the body or
                        // assembly of that name, unplaced: its frames in its own coordinates.
                        let owned;
                        let (imat, fdict) = match inst_frames.get(iname) {
                            Some((m, d)) => (m, d),
                            None => match self.lookup(env, iname) {
                                Some(Val::BodyDef(_) | Val::AssemblyDef(_)) => {
                                    if self.frames_reading.iter().any(|n| n == iname) {
                                        return Err(EvalError::Runtime(format!("frame-of: the frames of '{iname}' read themselves")));
                                    }
                                    self.frames_reading.push(iname.to_string());
                                    let read = self.target_frames(iname, env);
                                    self.frames_reading.pop();
                                    owned = read?;
                                    (&IDENTITY, &owned)
                                }
                                _ => {
                                    return Err(EvalError::Runtime(format!("frame-of: no instance, body or assembly named '{iname}'")));
                                }
                            },
                        };
                        let key = match (rest, fname) {
                            (None, None) => None,
                            (None, Some(f)) => Some(f.to_string()),
                            (Some(r), Some(f)) => Some(format!("{r}/{f}")),
                            (Some(r), None) => Some(format!("{r}/")),
                        };
                        let base = match key {
                            None => *imat,
                            Some(k) => {
                                let fm = fdict
                                    .get(&k)
                                    .ok_or_else(|| EvalError::Runtime(format!("frame-of: unknown frame {path}{}", fname.map(|f| format!(" {f}")).unwrap_or_default())))?;
                                ops::mat_mul(fm, imat)
                            }
                        };
                        let mut step_m = IDENTITY;
                        for st in steps {
                            let m = self.eval_at_step(st, env, cur_file, inst_frames)?;
                            step_m = ops::mat_mul(&step_m, &m);
                        }
                        return Ok(Val::Frame(ops::mat_mul(&step_m, &base)));
                    }
                    "shape-of" => {
                        if level() != 0.0 {
                            return Ok(offset_refusal("shape-of", "offsetting `shape-of` a body is not replayed"));
                        }
                        if let Some(SExpr::Sym(bname)) = items.get(1) {
                            if let Some(Val::BodyDef(bd)) = self.lookup(env, bname) {
                                // A refused shape with bounds stays a value: a cut may still settle it.
                                return match self.eval_body_def(&bd, &[]) {
                                    Ok(eb) => Ok(Val::Solid(eb.solid)),
                                    Err(EvalError::Refused(r)) if r.bounds.is_some() => Ok(Val::Opaque(r)),
                                    Err(e) => Err(e),
                                };
                            }
                        }
                        return Ok(Val::Opaque(Refusal::new("shape-of", "class-2-shape-of", "Unsupported shape-of reference", "Export mesh via `ink mesh`.")));
                    }
                    "axes" => {
                        // (axes (origin o) (x X) (z Z)), each clause 3 numbers or a vec of 3, as
                        // Ink makes it: z keeps its direction, y = z × x, x = y × z, all unit.
                        let mut got: [Option<[f64; 3]>; 3] = [None; 3];
                        for a in &items[1..] {
                            let SExpr::List(cl) = a else { return Err(EvalError::Runtime(format!("bad clause {a:?} of (axes ...)"))) };
                            let Some(SExpr::Sym(k)) = cl.first() else { return Err(EvalError::Runtime(format!("bad clause {a:?} of (axes ...)"))) };
                            let Some(slot) = ["origin", "x", "z"].iter().position(|n| n == k) else {
                                return Err(EvalError::Runtime(format!("(axes ...) takes origin, x and z, not {k}")));
                            };
                            let mut nums = Vec::new();
                            for e in &cl[1..] {
                                match self.eval_expr_with_insts(e, env, cur_file, inst_frames)? {
                                    Val::Vec(vs) if cl.len() == 2 => nums.extend(vs),
                                    Val::Opaque(r) => return Ok(Val::Opaque(r)),
                                    v => nums.push(v),
                                }
                            }
                            let nums = nums.iter().map(as_num).collect::<Result<Vec<f64>, _>>()?;
                            let [a0, a1, a2] = nums.as_slice() else {
                                return Err(EvalError::Runtime(format!("({k} ...) of (axes ...) takes 3 numbers or a vec of 3")));
                            };
                            if got[slot].replace([*a0, *a1, *a2]).is_some() {
                                return Err(EvalError::Runtime(format!("({k} ...) of (axes ...) is given twice")));
                            }
                        }
                        let [Some(o), Some(x), Some(z)] = got else {
                            return Err(EvalError::Runtime("(axes ...) needs origin, x and z".into()));
                        };
                        let cross = |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
                        let unit = |v: [f64; 3], what: &str| {
                            let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
                            if n > 0.0 && n.is_finite() { Ok([v[0] / n, v[1] / n, v[2] / n]) } else { Err(EvalError::Runtime(format!("(axes ...): {what}"))) }
                        };
                        let y = unit(cross(z, x), "x must not be parallel to z")?;
                        let z = unit(z, "z needs a nonzero length")?;
                        let x = cross(y, z);
                        return Ok(Val::Frame([[x[0], x[1], x[2], 0.0], [y[0], y[1], y[2], 0.0], [z[0], z[1], z[2], 0.0], [o[0], o[1], o[2], 1.0]]));
                    }
                    "at" => {
                        let mut m = IDENTITY;
                        for step in &items[1..] {
                            let step_m = self.eval_at_step(step, env, cur_file, inst_frames)?;
                            m = ops::mat_mul(&m, &step_m);
                        }
                        return Ok(Val::Frame(m));
                    }
                    // Forms that read a shape other than as a set drop its bounds (see `bounds`).
                    "warp" => {
                        return self.eval_warp(&items[1..], env, cur_file, inst_frames).map(bounds::strip);
                    }
                    // Explicit Class 2 / Class 3 refusals!
                    "gyroid" | "schwarz-p" | "diamond-tpms" | "smooth-union" | "smooth-intersect" | "smooth-subtract" | "wrap-cylinder-z" | "import-stl" | "sweep-varying"
                    | "redistance" | "opening" => {
                        return Ok(Val::Opaque(Refusal::new(
                            head_sym,
                            if head_sym == "sweep-varying" { "class-2-field-op" } else { "class-3-field-only" },
                            format!("`{head_sym}` makes a surface that is no plane, cylinder, cone, sphere or torus, so STEP has no exact form for it"),
                            "Print or view it as a mesh (`ink mesh MODEL.ink --out model.3mf`), or draw the feature from plain shapes.",
                        )));
                    }
                    "twist-z" if !self.freeform || level() != 0.0 => {
                        return Ok(Val::Opaque(Refusal::new(
                            head_sym,
                            "class-3-field-only",
                            format!("`{head_sym}` winds a shape round its axis into a surface that is no plane, cylinder, cone, sphere or torus, so STEP has no exact form for it"),
                            "Pass `--freeform` for helical screw-sweep export, or route to `ink mesh MODEL.ink --out model.stl`.",
                        )));
                    }
                    _ => {}
                }
                // Never replay an alias such as `(def max min)` by its spelling.
                // The bare symbol is callable by `apply`, so the result of a
                // refused call must be a distinct, non-callable refusal.
                let callee = self.binding(env, head_sym);
                if let Some(Val::Opaque(_)) = callee {
                    return Ok(Val::Opaque(Refusal::new(
                        head_sym,
                        "class-2-function-call",
                        format!("Cannot replay a call to the binding `{head_sym}`."),
                        "Call the underlying operation directly.",
                    )));
                }
                if callee.is_none() {
                    if head_sym == "select"
                        && level() == 0.0
                        && let Some(v) = self.arc_distance(&items[1..], env, cur_file)
                    {
                        return Ok(bounds::strip(v));
                    }
                    if !self.counting()
                        && let Some(v) = self.eval_class2_form(head_sym, items, env, cur_file, inst_frames)?
                    {
                        return Ok(bounds::strip(v));
                    }
                    if !self.counting() && matches!(head_sym, "+" | "-") && items.len() == 3 {
                        return self.eval_shift(head_sym, items, env, cur_file, inst_frames).map(bounds::strip);
                    }
                    if head_sym == "opening-2d" {
                        let mut args = Vec::with_capacity(items.len() - 1);
                        for a in &items[1..] {
                            args.push(self.eval_expr_with_insts(a, env, cur_file, inst_frames)?);
                        }
                        if level() != 0.0 {
                            return Ok(offset_refusal(head_sym, "offsetting an `opening-2d` is not replayed"));
                        }
                        if self.counting() {
                            return Ok(builtins::deferred());
                        }
                        return Ok(bounds::strip(self.opening_2d(expr, &args, cur_file)));
                    }
                }

                // Evaluate arguments eagerly for regular calls: all but `get`'s default, which Ink
                // reads only for a map without the key (a table's fallback to a second table
                // that lacks the name must not fail a lookup the first table answers).
                let lazy_default = head_sym == "get" && items.len() == 4 && callee.is_none();
                let mut args = Vec::with_capacity(items.len() - 1);
                for a in &items[1..] {
                    if lazy_default && args.len() == 2 && !matches!((&args[0], &args[1]), (Val::Map(m), Val::Str(k)) if !m.contains_key(k)) {
                        break;
                    }
                    args.push(self.eval_expr_with_insts(a, env, cur_file, inst_frames)?);
                    // Only a spatial select needs both values. A numeric
                    // guard can protect the other arm from a domain error.
                    if head_sym == "select"
                        && callee.is_none()
                        && items.len() == 4
                        && let [Val::Num(c, _)] = args.as_slice()
                    {
                        return self.eval_expr_with_insts(&items[if *c < 0. { 2 } else { 3 }], env, cur_file, inst_frames);
                    }
                }

                if let Some(Val::Closure(cl)) = callee {
                    return self.apply_closure_from(&cl, &args, Some((&items[1..], env, cur_file, None)));
                }

                if head_sym == "map" && level() != 0.0 && items.len() >= 3 {
                    return self.eval_map(&args, cur_file, Some((&items[2..], env)));
                }

                // Like a direct call, apply must retain the source of each argument.
                // Its numeric value alone cannot tell whether Ink folded an offset.
                if head_sym == "apply"
                    && let [Val::Closure(cl), Val::Vec(values)] = args.as_slice()
                {
                    let exprs = (0..values.len().min(cl.params.len())).map(|i| element(&items[2], i)).collect::<Vec<_>>();
                    return self.apply_closure_from(cl, values, Some((&exprs, env, cur_file, None)));
                }

                self.eval_builtin(head_sym, args, cur_file)
            }
        }
    }

    pub(super) fn eval_map(&mut self, args: &[Val], cur_file: &Path, from: Option<(&[SExpr], &Rc<Env>)>) -> Result<Val, EvalError> {
        // (map f list ...): f applied element-wise over lists of one length.
        if args.len() < 2 {
            return Err(EvalError::Runtime("map expects (map fn vec ...)".into()));
        }
        let mut lists = Vec::with_capacity(args.len() - 1);
        for a in &args[1..] {
            match a {
                Val::Vec(vs) => lists.push(vs),
                Val::Opaque(r) => return Ok(Val::Opaque(r.clone())),
                _ => return Err(EvalError::Runtime("map expects vecs".into())),
            }
        }
        let n = lists[0].len();
        if lists.iter().any(|l| l.len() != n) {
            return Err(EvalError::Runtime("map over lists of different lengths".into()));
        }
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let values = lists.iter().map(|l| l[i].clone()).collect::<Vec<_>>();
            let value = match (&args[0], from) {
                (Val::Closure(cl), Some((exprs, env))) if values.iter().any(level_dependent) => {
                    let args = exprs.iter().map(|e| element(e, i)).collect::<Vec<_>>();
                    self.apply_closure_from(cl, &values, Some((&args, env, cur_file, Some(level()))))?
                }
                _ => self.call_value(&args[0], values, cur_file)?,
            };
            out.push(value);
        }
        Ok(Val::Vec(out))
    }

    pub(super) fn apply_closure(&mut self, cl: &Closure, args: &[Val]) -> Result<Val, EvalError> {
        self.apply_closure_from(cl, args, None)
    }

    /// Applies `cl`; `from` (the argument expressions and their scope) lets offset mode re-derive
    /// a shape argument at another level.
    fn apply_closure_from(&mut self, cl: &Closure, args: &[Val], from: Option<(&[SExpr], &Rc<Env>, &Path, Option<f64>)>) -> Result<Val, EvalError> {
        if self.freeform && self.certified && level() == 0.0 && cl.name == "radial-station-section" && Rc::ptr_eq(&cl.env, &std_lib().env) {
            return freeform::blade(args).map_err(|why| {
                EvalError::Refused(cl.arose_in(Refusal::new("radial-station-section", "freeform-blade", why, "Check blade stations and trim radii, or export a mesh."), args))
            });
        }
        if self.freeform && cl.name == "involute-external-2d" && Rc::ptr_eq(&cl.env, &std_lib().env) {
            return match involute::external(args, level()) {
                Err(EvalError::Refused(r)) => Err(EvalError::Refused(cl.arose_in(r, args))),
                result => result,
            };
        }
        if cl.name == "corner-fillet"
            && level() == 0.0
            && Rc::ptr_eq(&cl.env, &std_lib().env)
            && let Some(v) = subtract::corner_fillet(args)
        {
            return v;
        }
        if cl.name == "polyline-distance-2d" && Rc::ptr_eq(&cl.env, &std_lib().env) && args.len() == 1 {
            let pts = match paths::parse_polyline_2d(&args[0]) {
                Ok(p) => p,
                Err(refusal) => return Ok(bounds::strip(refusal)),
            };
            let lvl = level();
            return if lvl > 0.0 { paths::polylines_2d_offset(&[pts], lvl) } else { Ok(Val::DistPolyline2D { paths: vec![pts], cap: f64::INFINITY }) };
        }
        if let Some(v) = self.named_thread(cl, args) {
            return v;
        }
        let mut child = Env::child(&cl.env);
        // `(fn f (a b more ...) ...)`: `more` is the vec of the arguments after `b`.
        let (fixed, rest) = match cl.params.as_slice() {
            [head @ .., name, dots] if dots == "..." => (head, Some(name)),
            all => (all, None),
        };
        for (i, (p, a)) in fixed.iter().zip(args.iter()).enumerate() {
            child.bind_made(p, a.clone());
            if let Some((exprs, env, file, map_level)) = from
                && let Some(expr) = exprs.get(i)
            {
                child.recipes.insert(p.clone(), Rc::new(Recipe { expr: expr.clone(), env: Rc::clone(env), file: file.to_owned(), map_level }));
            }
        }
        if let Some(name) = rest {
            child.bind_made(name, Val::Vec(args.get(fixed.len()..).unwrap_or_default().to_vec()));
        }
        let child_rc = Rc::new(child);
        let mut last = Val::Nil;
        let involute = cl.name == "involute-external-2d" && Rc::ptr_eq(&cl.env, &std_lib().env);
        for expr in &cl.body {
            last = match self.eval_expr(expr, &child_rc, &cl.source_file) {
                Ok(v) => v,
                Err(EvalError::Refused(r)) if involute => {
                    return match self.involute_bounds(args, Val::Opaque(cl.arose_in(r, args)), &cl.source_file) {
                        Val::Opaque(r) if r.bounds.is_none() => Err(EvalError::Refused(r)),
                        v => Ok(v),
                    };
                }
                Err(EvalError::Refused(r)) => return Err(EvalError::Refused(cl.arose_in(r, args))),
                Err(e) => return Err(e),
            };
        }
        let v = cl.locate_refusals(last, args);
        Ok(if involute { self.involute_bounds(args, v, &cl.source_file) } else { v })
    }

    /// std's `name` (a fn as a closure, a def evaluated once), when std defines it.
    pub(super) fn std_value(&mut self, name: &str) -> Option<Val> {
        if let Some(v) = self.std_values.get(name) {
            return Some(v.clone());
        }
        let lib = std_lib();
        let v = if let Some(cl) = lib.fns.get(name) {
            Val::Closure(cl.clone())
        } else {
            let expr = lib.defs.get(name)?;
            self.eval_expr(expr, &lib.env, Path::new("std.ink")).unwrap_or_else(|e| poisoned(name, e))
        };
        self.std_values.insert(name.to_string(), v.clone());
        Some(v)
    }

    /// Calls a function value: a closure, or a builtin named by a bare symbol (`(map abs v)`).
    pub(super) fn call_value(&mut self, f: &Val, args: Vec<Val>, cur_file: &Path) -> Result<Val, EvalError> {
        match f {
            Val::Closure(cl) => self.apply_closure(cl, &args),
            Val::Opaque(r) if r.category == "class-2-unknown-symbol" => self.eval_builtin(&r.op, args, cur_file),
            Val::Opaque(r) => Ok(Val::Opaque(r.clone())),
            other => Err(EvalError::Runtime(format!("expected a function, got {other:?}"))),
        }
    }
}

/// The root environment: coordinate symbols, constants, and std's cardinal face frames
/// (`+x = rot-y 90`, `-x = rot-y -90`, `+y = rot-x -90`, `-y = rot-x 90`, `+z` identity,
/// `-z = rot-x 180`), each frame's local +z pointing outward along that world axis.
pub(super) fn default_env() -> Result<Env, EvalError> {
    let mut env = Env::default();
    let b = &mut env.bindings;
    b.insert("x".into(), Val::Linear(LinearExpr { a: [1.0, 0.0, 0.0], c: 0.0 }));
    b.insert("y".into(), Val::Linear(LinearExpr { a: [0.0, 1.0, 0.0], c: 0.0 }));
    b.insert("z".into(), Val::Linear(LinearExpr { a: [0.0, 0.0, 1.0], c: 0.0 }));
    b.insert("pi".into(), Val::Num(PI, false));
    b.insert("true".into(), Val::Bool(true));
    b.insert("false".into(), Val::Bool(false));
    for (name, axis, deg) in [
        ("+x", [0.0, 1.0, 0.0], 90.0),
        ("-x", [0.0, 1.0, 0.0], -90.0),
        ("+y", [1.0, 0.0, 0.0], -90.0),
        ("-y", [1.0, 0.0, 0.0], 90.0),
        ("+z", [0.0, 0.0, 1.0], 0.0),
        ("-z", [1.0, 0.0, 0.0], 180.0),
    ] {
        let m = ops::mat_rotate_axis(axis, deg).map_err(EvalError::Runtime)?;
        b.insert(name.into(), Val::Frame(m));
    }
    Ok(env)
}

pub(super) fn parse_def_header(hdr: &SExpr) -> Result<(String, Vec<(String, SExpr)>), EvalError> {
    match hdr {
        SExpr::Sym(s) => Ok((s.clone(), vec![])),
        SExpr::List(items) if !items.is_empty() => {
            let SExpr::Sym(name) = &items[0] else {
                return Err(EvalError::Runtime("body/assembly header must start with symbol".into()));
            };
            let mut params = Vec::new();
            for p in &items[1..] {
                match p {
                    SExpr::List(pair) if pair.len() == 2 => {
                        if let SExpr::Sym(pn) = &pair[0] {
                            params.push((pn.clone(), pair[1].clone()));
                        }
                    }
                    SExpr::Sym(pn) => {
                        params.push((pn.clone(), SExpr::Num(0.0, false)));
                    }
                    _ => {}
                }
            }
            Ok((name.clone(), params))
        }
        _ => Err(EvalError::Runtime("invalid body/assembly header".into())),
    }
}

pub(super) fn json_to_val(jv: JsonVal) -> Val {
    match jv {
        JsonVal::Null => Val::Nil,
        JsonVal::Bool(b) => Val::Bool(b),
        JsonVal::Number(n) => Val::Num(n.as_f64().unwrap_or(0.0), false),
        JsonVal::String(s) => Val::Str(s),
        JsonVal::Array(arr) => Val::Vec(arr.into_iter().map(json_to_val).collect()),
        JsonVal::Object(obj) => Val::Map(Rc::new(obj.into_iter().map(|(k, v)| (k, json_to_val(v))).collect())),
    }
}

pub(super) fn parse_color(val: &Val) -> Option<[f32; 3]> {
    match val {
        Val::Str(s) => {
            let hex = s.trim().strip_prefix('#')?;
            if hex.len() == 6 {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()? as f32 / 255.0;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()? as f32 / 255.0;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()? as f32 / 255.0;
                Some([r, g, b])
            } else {
                None
            }
        }
        Val::Vec(v) if v.len() >= 3 => {
            let r = as_num(&v[0]).ok()? as f32;
            let g = as_num(&v[1]).ok()? as f32;
            let b = as_num(&v[2]).ok()? as f32;
            Some([r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0)])
        }
        _ => None,
    }
}

pub(super) fn as_num(v: &Val) -> Result<f64, EvalError> {
    match v {
        Val::Num(f, _) => Ok(*f),
        Val::Opaque(r) => Err(opaque_error(r.clone())),
        other => Err(EvalError::Runtime(format!("expected number, got {other:?}"))),
    }
}

pub(super) fn as_num_deg(v: &Val) -> Result<(f64, bool), EvalError> {
    match v {
        Val::Num(f, d) => Ok((*f, *d)),
        Val::Opaque(r) => Err(EvalError::Refused(r.clone())),
        other => Err(EvalError::Runtime(format!("expected number, got {other:?}"))),
    }
}

pub(super) fn eval_cmp(op: &str, args: &[Val]) -> Result<Val, EvalError> {
    if args.len() != 2 {
        return Err(EvalError::Runtime(format!("{op} expects 2 args")));
    }
    compare(op, &args[0], &args[1])
}

// Ink compares element by element, broadcasting a scalar across a vector.
// The caller (e.g. reduce *) decides how to combine the resulting numbers.
fn compare(op: &str, a: &Val, b: &Val) -> Result<Val, EvalError> {
    match (a, b) {
        (Val::Vec(xs), Val::Vec(ys)) => {
            if xs.len() != ys.len() {
                return Err(EvalError::Runtime(format!("'{op}' on vecs of lengths {} and {}", xs.len(), ys.len())));
            }
            xs.iter().zip(ys).map(|(x, y)| compare(op, x, y)).collect::<Result<_, _>>().map(Val::Vec)
        }
        (Val::Vec(xs), _) => xs.iter().map(|x| compare(op, x, b)).collect::<Result<_, _>>().map(Val::Vec),
        (_, Val::Vec(ys)) => ys.iter().map(|y| compare(op, a, y)).collect::<Result<_, _>>().map(Val::Vec),
        (Val::Num(a, _), Val::Num(b, _)) => {
            let res = match op {
                "==" => a == b,
                "!=" => a != b,
                "<" => a < b,
                "<=" => a <= b,
                ">" => a > b,
                ">=" => a >= b,
                _ => false,
            };
            // Ink's comparisons are numbers: 1 true, 0 false (so `(* open (== i 0))` reads).
            Ok(Val::Num(if res { 1.0 } else { 0.0 }, false))
        }
        // `(== "a" "b")` compares strings (a record's kind, a finish name).
        (Val::Str(a), Val::Str(b)) if op == "==" => Ok(Val::Num(if a == b { 1.0 } else { 0.0 }, false)),
        (Val::Opaque(r), _) | (_, Val::Opaque(r)) => Ok(Val::Opaque(r.clone())),
        _ => Ok(Val::Opaque(Refusal::new(
            op,
            "class-2-field-comparison",
            format!("`{op}` here compares numbers that vary over the shape, which STEP export does not follow"),
            "Export mesh via `ink mesh`.",
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn components_accept_density_after_the_finish() {
        let mut ev = InkEvaluator::new("refuse", &[]).unwrap();
        let env = Rc::new(default_env().unwrap());
        let src = "(concat (component (box 4 3 2) (vec 1 0 0) 1 0.3) (vec 8.96g/cm3))";
        let part = ev.eval_expr(&parse_sexp(src).unwrap()[0], &env, Path::new("lug.ink")).unwrap();
        assert!(matches!(part, Val::Vec(v) if matches!(v.as_slice(), [Val::Solid(_), Val::Vec(_), Val::Num(..), Val::Num(..), Val::Num(..)])));
    }

    #[test]
    fn comparisons_follow_ink_vector_shape_and_keep_spatial_refusals() {
        let mut ev = InkEvaluator::new("refuse", &[]).unwrap();
        let env = Rc::new(default_env().unwrap());
        let mut eval = |src: &str| ev.eval_expr(&parse_sexp(src).unwrap()[0], &env, Path::new("t.ink"));
        for (b, expected) in [("xy", 2.0), ("xz", 4.0)] {
            let src = format!(r#"(if (reduce * (== (char-codes "xy") (char-codes "{b}"))) 2 4)"#);
            assert!(matches!(eval(&src), Ok(Val::Num(n, _)) if n == expected), "{src}");
        }
        assert!(matches!(eval("(reduce * (== (vec 1) (vec 1.0000000000005)))"), Ok(Val::Num(0.0, _))));
        assert!(matches!(eval("(reduce + (< 1 (vec 0 1 2)))"), Ok(Val::Num(1.0, _))));
        assert!(matches!(eval("(== (vec 1) (vec 1 2))"), Err(EvalError::Runtime(_))));
        assert!(matches!(eval("(reduce * (== (vec 1 x) (vec 1 2)))"), Ok(Val::Opaque(r)) if r.category == "class-2-field-comparison"));
    }

    #[test]
    fn get_reads_its_default_only_for_a_missing_key() {
        let mut ev = InkEvaluator::new("refuse", &[]).unwrap();
        let env = Rc::new(default_env().unwrap());
        let mut eval = |body: &str| {
            let src = format!("(let ((a (data brass 1 zinc 2)) (b (data zinc 20 steel 30)) (f (at (move 1 2 3)))) {body})");
            ev.eval_expr(&parse_sexp(&src).unwrap()[0], &env, Path::new("t.ink"))
        };
        let num = |v: Result<Val, EvalError>, what: &str| match v {
            Ok(Val::Num(n, _)) => n,
            other => panic!("{what}: {other:?}"),
        };
        let fails = |v: Result<Val, EvalError>, what: &str| match v {
            Err(EvalError::Runtime(msg)) => assert!(msg.contains("key 'gold' not found"), "{what}: {msg}"),
            other => panic!("{what}: {other:?}"),
        };
        let refused = |v: Result<Val, EvalError>, what: &str| match v {
            Ok(Val::Opaque(r)) => assert_eq!(r.op, "gyroid", "{what}"),
            other => panic!("{what}: {other:?}"),
        };
        // A key the map has: its default is not read, whether it would fail or refuse.
        assert_eq!(num(eval(r#"(get a "brass" (get b "brass"))"#), "failing default"), 1.0);
        assert_eq!(num(eval(r#"(get a "brass" (gyroid 8 1))"#), "refused default"), 1.0);
        assert_eq!(num(eval(r#"(get a "zinc" (get b "zinc"))"#), "both have it"), 2.0);
        // A key it lacks: the default, and the default's own failure or refusal.
        assert_eq!(num(eval(r#"(get a "steel" (get b "steel"))"#), "fallback"), 30.0);
        assert_eq!(num(eval(r#"(get a "steel" 7)"#), "constant default"), 7.0);
        fails(eval(r#"(get a "gold" (get b "gold"))"#), "missing in both");
        fails(eval(r#"(get a "gold")"#), "missing, no default");
        refused(eval(r#"(get a "gold" (gyroid 8 1))"#), "refused fallback");
        // A refused map or key refuses the read, and its default is not read.
        refused(eval(r#"(get (gyroid 8 1) "brass" 7)"#), "refused map");
        refused(eval(r#"(get (gyroid 8 1) "brass" (get b "brass"))"#), "refused map, failing default");
        refused(eval(r#"(get a (gyroid 8 1) 7)"#), "refused key");
        // A frame's reads take no default.
        for body in [r#"(get f "origin")"#, r#"(get f "origin" 7)"#, r#"(get f "origin" (get b "brass"))"#] {
            match eval(body) {
                Ok(Val::Vec(v)) => assert!(matches!(v.as_slice(), [Val::Num(x, _), Val::Num(y, _), Val::Num(z, _)] if (*x, *y, *z) == (1.0, 2.0, 3.0)), "{body}: {v:?}"),
                other => panic!("{body}: {other:?}"),
            }
        }
        assert!(matches!(eval(r#"(get f "w" 7)"#), Err(EvalError::Runtime(m)) if m.contains("cannot index")));
    }
}
