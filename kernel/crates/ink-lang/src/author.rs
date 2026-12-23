use super::*;

use sexp::LoopBinding;

fn interpolate(s: &str, bindings: &[LoopBinding], hidden: &[String]) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some((prefix, tail)) = rest.split_once('$') {
        out.push_str(prefix);
        if let Some(b) = bindings
            .iter()
            .filter(|b| !hidden.contains(&b.name))
            .filter(|b| tail.strip_prefix(&b.name).is_some_and(|end| !end.starts_with(|c: char| c.is_alphanumeric() || c == '_')))
            .max_by_key(|b| b.name.len())
        {
            out.push_str(&b.text);
            rest = &tail[b.name.len()..];
        } else {
            out.push('$');
            rest = tail;
        }
    }
    out.push_str(rest);
    out
}

/// Bounds structural `(for ...)` / `(let ...)` expansion against accidental or adversarial blowup.
const MAX_EXPAND_FORMS: usize = 100_000;
const MAX_SUBST_NODES: usize = 2_000_000;

/// What a loop puts into a form: `$var` in every word and string, and the loop's value where `var` stands as a value.
/// A name bound inside the form hides the loop's in both.
/// A word that names rather than computes keeps its spelling: a form's head or a clause's keyword ((z 0 1 0) in axes),
/// a name being defined, an axis ((turn z deg)), diff's variable, and a let, lambda, fn or argument list's names, which
/// shadow the loop's in what they scope. A corner tuple ((x 0 0) in within) is all values, its first word too.
struct Loop<'a> {
    bindings: &'a [LoopBinding],
    hidden: Vec<String>,
}

struct SubstBudget<'a> {
    nodes: &'a mut usize,
}

impl SubstBudget<'_> {
    fn take(&mut self, depth: usize) -> Result<(), String> {
        if depth > sexp::MAX_NESTING {
            return Err(format!("for/let expansion nested more than {} deep", sexp::MAX_NESTING));
        }
        *self.nodes += 1;
        if *self.nodes > MAX_SUBST_NODES {
            return Err(format!("for/let expansion exceeded {MAX_SUBST_NODES} AST nodes"));
        }
        Ok(())
    }

    fn count_tree(&mut self, e: &Sexp, depth: usize) -> Result<(), String> {
        self.take(depth)?;
        if let SK::List(items) = &e.k {
            for it in items.iter() {
                self.count_tree(it, depth + 1)?;
            }
        }
        Ok(())
    }
}

/// The heads whose first argument is a name, or a keyword, when a bare word.
const NAMED: &[&str] = &["def", "fn", "param", "body", "assembly", "frame", "attr", "instance", "require", "mark", "turn", "slide"];

impl Loop<'_> {
    fn value(&self, s: &str) -> Option<&LoopBinding> {
        self.bindings.iter().rev().find(|b| b.name == s).filter(|_| !self.hidden.iter().any(|h| h == s))
    }

    fn with(&self, names: impl IntoIterator<Item = String>) -> Self {
        Loop { bindings: self.bindings, hidden: self.hidden.iter().cloned().chain(names).collect() }
    }

    fn at(e: &Sexp, k: SK) -> Sexp {
        Sexp { k, line: e.line, col: e.col }
    }

    /// A word that names: only its `$var` are replaced.
    fn name(&self, e: &Sexp, budget: &mut SubstBudget<'_>, depth: usize) -> Result<Sexp, String> {
        match &e.k {
            SK::Sym(s) if s.contains('$') => {
                budget.take(depth)?;
                Ok(Self::at(e, SK::Sym(interpolate(s, self.bindings, &self.hidden))))
            }
            SK::Sym(_) => {
                budget.take(depth)?;
                Ok(e.clone())
            }
            _ => self.sub(e, budget, depth),
        }
    }

    /// A list of names, as (x y) of a lambda.
    fn names(&self, e: &Sexp, budget: &mut SubstBudget<'_>, depth: usize) -> Result<(Sexp, Vec<String>), String> {
        match e.list() {
            Some(l) => {
                budget.take(depth)?;
                let mut out = Vec::with_capacity(l.len());
                for n in l {
                    out.push(self.name(n, budget, depth + 1)?);
                }
                let names = out.iter().filter_map(|n| n.sym().map(str::to_string)).collect();
                Ok((Self::at(e, SK::List(out.into())), names))
            }
            None => Ok((self.name(e, budget, depth)?, Vec::new())),
        }
    }

    fn sub(&self, e: &Sexp, budget: &mut SubstBudget<'_>, depth: usize) -> Result<Sexp, String> {
        budget.take(depth)?;
        let k = match &e.k {
            SK::Sym(s) => match self.value(s) {
                Some(b) => {
                    budget.count_tree(&b.value, depth)?;
                    b.value.k.clone()
                }
                None if s.contains('$') => SK::Sym(interpolate(s, self.bindings, &self.hidden)),
                None => return Ok(e.clone()),
            },
            SK::Str(s) if s.contains('$') => SK::Str(interpolate(s, self.bindings, &self.hidden)),
            SK::List(items) if for_parts(e).is_some() => {
                let mut items = items.to_vec();
                // A loop already given an enclosing one's bindings (a structural let's body) keeps them, under ours.
                let mut visible: Vec<LoopBinding> = match &items[0].k {
                    SK::For(outer) => outer.to_vec(),
                    _ => Vec::new(),
                };
                visible.extend(self.bindings.iter().filter(|b| !self.hidden.iter().any(|h| h == &b.name)).cloned());
                items[0].k = SK::For(visible.into());
                items[2] = self.sub(&items[2], budget, depth + 1)?;
                SK::List(items.into())
            }
            SK::List(items) => SK::List(self.list(items, budget, depth + 1)?.into()),
            _ => return Ok(e.clone()),
        };
        Ok(Self::at(e, k))
    }

    /// A corner tuple, whose every word is a value.
    fn tuple(&self, e: &Sexp, budget: &mut SubstBudget<'_>, depth: usize) -> Result<Sexp, String> {
        match e.list() {
            Some(l) if l.len() == 3 && l.first().is_some_and(|h| h.sym().is_some()) => {
                budget.take(depth)?;
                let mut out = Vec::with_capacity(l.len());
                for x in l {
                    out.push(self.sub(x, budget, depth + 1)?);
                }
                Ok(Self::at(e, SK::List(out.into())))
            }
            _ => self.sub(e, budget, depth),
        }
    }

    fn list(&self, items: &[Sexp], budget: &mut SubstBudget<'_>, depth: usize) -> Result<Vec<Sexp>, String> {
        let Some((head, args)) = items.split_first() else { return Ok(Vec::new()) };
        let mut out = vec![self.name(head, budget, depth)?];
        let rest = |out: &mut Vec<Sexp>, scope: &Self, from: usize, budget: &mut SubstBudget<'_>| -> Result<(), String> {
            for a in &args[from..] {
                out.push(scope.sub(a, budget, depth)?);
            }
            Ok(())
        };
        match (head.sym(), args) {
            (Some("lambda"), [ps, ..]) => {
                let (ps, names) = self.names(ps, budget, depth)?;
                out.push(ps);
                rest(&mut out, &self.with(names), 1, budget)?;
            }
            (Some("fn"), [n, ps, ..]) => {
                let (ps, names) = self.names(ps, budget, depth)?;
                out.extend([self.name(n, budget, depth)?, ps]);
                rest(&mut out, &self.with(names), 2, budget)?;
            }
            (Some("let"), [binds, ..]) => {
                let mut scope = self.with([]);
                let binds = match binds.list() {
                    Some(bl) => {
                        budget.take(depth)?;
                        let mut made_bl = Vec::with_capacity(bl.len());
                        for b in bl {
                            made_bl.push(match b.list() {
                                Some([n, v]) => {
                                    budget.take(depth + 1)?;
                                    let made = Self::at(b, SK::List([self.name(n, budget, depth + 2)?, scope.sub(v, budget, depth + 2)?].into()));
                                    scope.hidden.extend(n.sym().map(str::to_string));
                                    made
                                }
                                _ => scope.sub(b, budget, depth + 1)?,
                            });
                        }
                        Self::at(binds, SK::List(made_bl.into()))
                    }
                    None => self.sub(binds, budget, depth)?,
                };
                out.push(binds);
                rest(&mut out, &scope, 1, budget)?;
            }
            (Some("body" | "assembly"), [made, ..]) if made.list().is_some() => {
                // (body (name (p default) ...) clause ...): its arguments shadow the loop's in its clauses.
                let l = made.list().unwrap();
                budget.take(depth)?;
                let mut names = Vec::new();
                let mut sig = Vec::with_capacity(l.len());
                for (i, p) in l.iter().enumerate() {
                    sig.push(match p.list() {
                        Some([n, d]) if i > 0 => {
                            budget.take(depth + 1)?;
                            names.extend(n.sym().map(str::to_string));
                            Self::at(p, SK::List([self.name(n, budget, depth + 2)?, self.sub(d, budget, depth + 2)?].into()))
                        }
                        _ if i == 0 => self.name(p, budget, depth + 1)?,
                        _ => self.sub(p, budget, depth + 1)?,
                    });
                }
                out.push(Self::at(made, SK::List(sig.into())));
                rest(&mut out, &self.with(names), 1, budget)?;
            }
            (Some(h), [n, ..]) if NAMED.contains(&h) => {
                out.push(self.name(n, budget, depth)?);
                rest(&mut out, self, 1, budget)?;
            }
            (Some("diff"), [f, v, ..]) => {
                out.extend([self.sub(f, budget, depth)?, self.name(v, budget, depth)?]);
                rest(&mut out, self, 2, budget)?;
            }
            (Some("within"), [f, corners @ ..]) => {
                out.push(self.sub(f, budget, depth)?);
                for c in corners {
                    out.push(self.tuple(c, budget, depth)?);
                }
            }
            (Some("region"), corners) => {
                for c in corners {
                    out.push(self.tuple(c, budget, depth)?);
                }
            }
            _ => rest(&mut out, self, 0, budget)?,
        }
        Ok(out)
    }
}

fn substitute(e: &Sexp, bindings: &[LoopBinding], nodes: &mut usize) -> Result<Sexp, String> {
    let mut budget = SubstBudget { nodes };
    Loop { bindings, hidden: Vec::new() }.sub(e, &mut budget, 0)
}

pub(super) fn for_parts(it: &Sexp) -> Option<(&[LoopBinding], &Sexp, &Sexp, &[Sexp])> {
    match it.list()? {
        [head, var, list, body @ ..] if head.sym() == Some("for") => {
            let outer = match &head.k {
                SK::For(b) => &b[..],
                _ => &[],
            };
            Some((outer, var, list, body))
        }
        _ => None,
    }
}

/// A structural (let ((name expr) ...) clause ...), at top level or among clauses.
pub(super) fn is_let(it: &Sexp) -> bool {
    it.list().and_then(|l| l.first()).and_then(Sexp::sym) == Some("let")
}

impl Doc {
    pub(super) fn for_made(&mut self, at: &Sexp, body: &[Sexp], outer: &[LoopBinding], var: &str, value: Sexp, text: String) -> R<Vec<Sexp>> {
        self.charge_expand(at, body.len().max(1))?;
        let mut bindings = outer.to_vec();
        bindings.push(LoopBinding { name: var.to_string(), value, text });
        let mut out = Vec::with_capacity(body.len());
        for b in body {
            let mut nodes = self.subst_nodes;
            let made = substitute(b, &bindings, &mut nodes).map_err(|m| self.err(at, m))?;
            self.subst_nodes = nodes;
            out.push(made);
        }
        Ok(out)
    }

    pub(super) fn charge_expand(&mut self, at: &Sexp, count: usize) -> R<()> {
        self.expand_forms = self.expand_forms.saturating_add(count);
        if self.expand_forms > MAX_EXPAND_FORMS {
            return Err(self.err(at, format!("for/let expansion exceeded {MAX_EXPAND_FORMS} forms (nested loops or huge repeat count)")));
        }
        Ok(())
    }

    pub(super) fn expand_for(&mut self, items: &[Sexp]) -> R<Vec<Sexp>> {
        self.expand_for_in(items, &mut self.arg_env())
    }

    pub(super) fn expand_for_in(&mut self, items: &[Sexp], env: &mut Env) -> R<Vec<Sexp>> {
        let mut out = Vec::with_capacity(items.len());
        for it in items {
            if is_let(it) {
                let mark = env.len();
                let made = self.let_made(it, env).and_then(|made| self.expand_for_in(&made, env));
                env.truncate(mark);
                out.extend(made?);
                continue;
            }
            let Some((outer, var, list, body)) = for_parts(it) else {
                out.push(it.clone());
                continue;
            };
            let (var, values) = self.for_values_in(var, list, env)?;
            for (val, text) in values {
                let made = self.for_made(it, body, outer, &var, val, text)?;
                out.extend(self.expand_for_in(&made, env)?);
            }
        }
        Ok(out)
    }

    pub(super) fn for_values_in(&mut self, var: &Sexp, list: &Sexp, env: &mut Env) -> R<(String, Vec<(Sexp, String)>)> {
        let usage = "usage: (for var list form ...): repeats the forms for each element, with var and $var in names replaced";
        let var = var.sym().ok_or_else(|| self.err_hint(var, "for needs a variable name", Some(usage.into())))?.to_string();
        let values = match self.eval(list, env)? {
            Value::Vec(v) => Arc::unwrap_or_clone(v),
            v => vec![v],
        };
        let literals = values.iter().map(|v| self.literal(v, list)).collect::<R<Vec<_>>>()?;
        Ok((var, literals))
    }

    /// A structural let's clauses, each name standing for its value as a loop's variable does: a load-time
    /// number, string or vec of them by its value, `$name` by its text; any other value (a frame, a param's
    /// field) by its expression, without text. Each binding sees those before it; `env` keeps those it could evaluate.
    pub(super) fn let_made(&mut self, it: &Sexp, env: &mut Env) -> R<Vec<Sexp>> {
        let usage =
            || Some("usage: (let ((name expr) ...) clause ...): the clauses, with each name standing for its value and $name in names for its text, as in (for ...)".to_string());
        let Some([_, binds, body @ ..]) = it.list().filter(|l| l.len() > 2) else { return Err(self.err_hint(it, "a let among forms needs bindings and a form", usage())) };
        let bl = binds.list().ok_or_else(|| {
            let def = (binds.sym().is_some() && body.len() == 1)
                .then(|| format!("a name for the whole file is (def {binds} {}); a let binds for its clauses: (let (({binds} {}) ...) clause ...)", body[0], body[0]));
            self.err_hint(binds, "let bindings must be a list of (name expr)", def.or_else(usage))
        })?;
        let mut bindings: Vec<LoopBinding> = Vec::with_capacity(bl.len());
        for b in bl {
            let (n, v) = match b.list() {
                Some([n, v]) => (n.sym().ok_or_else(|| self.err_hint(n, "a let name is a bare word", usage()))?, v),
                _ => return Err(self.err_hint(b, "let binding must be (name expr)", usage())),
            };
            if is_reserved(n) {
                return Err(self.err_hint(b, format!("'{n}' is a built-in name"), Some(reserved_hint())));
            }
            let mut nodes = self.subst_nodes;
            let v = substitute(v, &bindings, &mut nodes).map_err(|m| self.err(b, m))?;
            self.subst_nodes = nodes;
            // A value not known until its clause runs (a frame-of an instance these clauses place) stands as its
            // expression too, any error it makes raised where it is used.
            let val = self.eval(&v, env);
            let (value, text) = match &val {
                Ok(x) if self.load_literal(x) => self.literal(x, &v)?,
                _ => (v, format!("${n}")),
            };
            if let Ok(x) = val {
                env.push((n.to_string(), x));
            }
            bindings.push(LoopBinding { name: n.to_string(), value, text });
        }
        self.charge_expand(it, body.len().max(1))?;
        let mut out = Vec::with_capacity(body.len());
        for c in body {
            let mut nodes = self.subst_nodes;
            let made = substitute(c, &bindings, &mut nodes).map_err(|m| self.err(it, m))?;
            self.subst_nodes = nodes;
            out.push(made);
        }
        Ok(out)
    }

    fn load_literal(&self, v: &Value) -> bool {
        match v {
            Value::Field(f, _) => self.g.as_const(*f).is_some(),
            Value::Str(_) => true,
            Value::Vec(items) => items.iter().all(|i| self.load_literal(i)),
            _ => false,
        }
    }

    fn literal(&mut self, v: &Value, at: &Sexp) -> R<(Sexp, String)> {
        self.spend(1, at)?;
        let mk = |k: SK| Sexp { k, line: at.line, col: at.col };
        Ok(match v {
            Value::Field(f, said) => {
                let x = match self.g.as_const(*f) {
                    Some(x) => x,
                    None => self.load_number(at, *f)?.ok_or_else(|| self.err(at, "for values must be known at load time"))?,
                };
                let text = if x.fract() == 0.0 && x.abs() < 1e15 { format!("{}", x as i64) } else { format!("{x}") };
                (mk(SK::Num(x, said.as_ref().map(|s| crate::sexp::Written::From(Box::new((**s).clone()))), None)), text)
            }
            Value::Str(t) => (mk(SK::Str(t.clone())), t.clone()),
            Value::Vec(items) => {
                let mut parts = vec![mk(SK::BuiltIn("vec".into()))];
                let mut texts = Vec::new();
                for i in items.iter() {
                    let (s, t) = self.literal(i, at)?;
                    parts.push(s);
                    texts.push(t);
                }
                (mk(SK::List(parts.into())), texts.join("-"))
            }
            _ => return Err(self.err(at, "for iterates over numbers, strings and vectors")),
        })
    }

    fn reduce_values(&mut self, f: &Callable, items: &[Value], at: &Sexp) -> R<Value> {
        if items.len() == 1 {
            return Ok(items[0].clone());
        }
        if let Callable::Builtin(name) = f
            && let Some(Builtin::Variadic(_)) = builtin(name)
        {
            let ids: Option<Vec<NodeId>> = items.iter().map(|v| if let Value::Field(n, _) = v { Some(*n) } else { None }).collect();
            if ids.is_some() {
                return self.apply_builtin(name, items.to_vec(), at);
            }
        }
        let m = items.len() / 2;
        let a = self.reduce_values(f, &items[..m], at)?;
        let b = self.reduce_values(f, &items[m..], at)?;
        self.call(f, vec![a, b], at)
    }

    pub(super) fn eval_author(&mut self, name: &str, e: &Sexp, args: &[Sexp], env: &mut Env) -> R<Value> {
        match name {
            "lambda" => {
                let [ps, body] = args else { return Err(self.err(e, "usage: (lambda (arg ...) body)")) };
                let (params, rest) = self.arg_names(ps, "lambda")?;
                return Ok(Value::Fn(Callable::Closure(Arc::new(Closure {
                    params,
                    rest,
                    body: body.clone(),
                    env: env.clone(),
                    file: self.file.clone(),
                    scope: self.scope,
                    assembly: self.local_assembly.clone(),
                }))));
            }
            "map" => {
                let usage = "usage: (map f list ...) applies f element-wise (lists of equal length)";
                let Some((f, lists)) = args.split_first() else { return Err(self.err(e, usage)) };
                let f = self.callable(f, env)?;
                let lists = lists.iter().map(|l| self.list(l, env)).collect::<R<Vec<_>>>()?;
                let Some(n) = lists.first().map(|l| l.len()) else { return Err(self.err(e, usage)) };
                if lists.iter().any(|l| l.len() != n) {
                    let lens: Vec<usize> = lists.iter().map(|l| l.len()).collect();
                    return Err(self.err(e, format!("map over lists of different lengths {lens:?}")));
                }
                let mut out = Vec::with_capacity(n);
                for i in 0..n {
                    out.push(self.call(&f, lists.iter().map(|l| l[i].clone()).collect(), e)?);
                }
                return Ok(Value::list(out));
            }
            "reduce" => {
                let [f, l] = args else { return Err(self.err(e, "usage: (reduce f list); f must be associative (reduced as a balanced tree)")) };
                let f = self.callable(f, env)?;
                let items = self.list(l, env)?;
                if items.is_empty() {
                    return Err(self.err(e, "reduce of an empty list"));
                }
                return self.reduce_values(&f, &items, e);
            }
            "fold" => {
                let [f, init, l] = args else { return Err(self.err(e, "usage: (fold f init list) left fold: (f (f init a) b) ...")) };
                let f = self.callable(f, env)?;
                let mut acc = self.eval(init, env)?;
                for item in self.list(l, env)? {
                    acc = self.call(&f, vec![acc, item], e)?;
                }
                return Ok(acc);
            }
            "flatten" => {
                let [l] = args else { return Err(self.err(e, "usage: (flatten list-of-lists)")) };
                let items = self.list(l, env)?;
                self.room(items.iter().map(|i| if let Value::Vec(v) = i { v.len() } else { 1 }).sum(), name, e)?;
                let mut out = Vec::new();
                for item in items {
                    match item {
                        Value::Vec(v) => out.extend(v.iter().cloned()),
                        other => out.push(other),
                    }
                }
                return Ok(Value::list(out));
            }
            "apply" => {
                let [f, l] = args else { return Err(self.err(e, "usage: (apply f list)")) };
                let f = self.callable(f, env)?;
                let items = self.list(l, env)?;
                return self.call(&f, items, e);
            }
            "range" => {
                let nums = args.iter().map(|a| self.const_num(a, env)).collect::<R<Vec<_>>>()?;
                if nums.iter().any(|v| !v.is_finite()) {
                    return Err(self.err(e, format!("{name} needs finite arguments")));
                }
                let usage = "usage: (range n) (range a b) (range a b step), constant arguments";
                if let Some(&v) = match (name, nums.as_slice()) {
                    ("range", [_] | [_, _]) => nums.iter().find(|v| v.fract() != 0.0),
                    _ => None,
                } {
                    return Err(self.err_hint(e, format!("{name} counts in whole numbers, got {v}"), Some(usage.into())));
                }
                let (start, step, count) = match (name, nums.as_slice()) {
                    ("range", [n]) => (0.0, 1.0, n.max(0.0)),
                    ("range", [a, b]) => (*a, 1.0, (b - a).max(0.0)),
                    ("range", [a, b, st]) if *st != 0.0 => (*a, *st, ((b - a) / st).ceil().max(0.0)),
                    _ => return Err(self.err(e, usage)),
                };
                if !count.is_finite() || !step.is_finite() {
                    return Err(self.err(e, format!("{name} needs a finite count and spacing")));
                }
                if count > 1e6 {
                    return Err(self.err(e, format!("{name} would produce {} elements (limit 1e6)", if count < 1e12 { count.to_string() } else { format!("{count:e}") })));
                }
                self.spend(count as usize, e)?;
                let vals: Vec<f64> = (0..count as usize).map(|i| start + step * i as f64).collect();
                return Ok(Value::list(vals.into_iter().map(|v| Value::Field(self.g.constant(v), None)).collect()));
            }
            "len" => {
                let [l] = args else { return Err(self.err(e, "usage: (len list)")) };
                let n = self.list(l, env)?.len();
                return Ok(Value::Field(self.g.constant(n as f64), None));
            }
            "concat" => {
                let vals = args.iter().map(|a| self.eval(a, env)).collect::<R<Vec<_>>>()?;
                if !vals.is_empty() && vals.iter().all(|v| matches!(v, Value::Str(_))) {
                    self.room(vals.iter().map(|v| if let Value::Str(s) = v { s.len() } else { 0 }).sum(), name, e)?;
                    return Ok(Value::Str(vals.iter().map(|v| if let Value::Str(s) = v { s.as_str() } else { "" }).collect()));
                }
                self.room(vals.iter().map(|v| if let Value::Vec(v) = v { v.len() } else { 0 }).sum(), name, e)?;
                let mut out = Vec::new();
                for (v, a) in vals.into_iter().zip(args) {
                    match v {
                        Value::Vec(v) => out.extend(v.iter().cloned()),
                        other => return Err(self.err(a, format!("concat takes lists, or strings: got a {}", other.kind()))),
                    }
                }
                return Ok(Value::list(out));
            }
            "char-codes" => {
                let [a] = args else { return Err(self.err(e, "usage: (char-codes \"text\")")) };
                let Value::Str(s) = self.eval(a, env)? else { return Err(self.err(a, "char-codes takes a string")) };
                return Ok(Value::list(s.chars().map(|c| Value::Field(self.g.constant(c as u32 as f64), None)).collect()));
            }
            "slice" => {
                let usage = "usage: (slice list start [end]); negative indices count from the end";
                let (l, rest) = args.split_first().ok_or_else(|| self.err(e, usage))?;
                let items = self.list(l, env)?;
                let n = items.len() as i64;
                let idx = |d: &mut Doc, a: &Sexp, env: &mut Env| -> R<usize> {
                    let v = d.whole(a, env, "a slice index")? as i64;
                    Ok((if v < 0 { n + v } else { v }).clamp(0, n) as usize)
                };
                let (a, b) = match rest {
                    [a] => (idx(self, a, env)?, n as usize),
                    [a, b] => (idx(self, a, env)?, idx(self, b, env)?),
                    _ => return Err(self.err(e, usage)),
                };
                return Ok(Value::list(if a < b { items[a..b].to_vec() } else { Vec::new() }));
            }
            "if" => {
                let [c, a, b] = args else { return Err(self.err(e, "usage: (if constant-condition then else)")) };
                let cf = self.field(c, env)?;
                let Some(cv) = self.load_number(c, cf)? else {
                    return Err(self.err_hint(
                        c,
                        "if needs a condition known at load time",
                        Some(
                            "for a condition that varies over space or with t, use (select c a b): a where c < 0, else b ((select (- t 1s) UP DOWN) is UP for the first \
                             second). A motion with no branch is smoother: (* 45deg (- 1 (cos (* 180deg/s t)))) out and back, or std's (trapezoid-position t ACC TOP DIST)"
                                .into(),
                        ),
                    ));
                };
                return self.eval(if cv != 0.0 { a } else { b }, env);
            }
            "read-json" => {
                let [p] = args else { return Err(self.err(e, "usage: (read-json \"file.json\")")) };
                let SK::Str(rel) = &p.k else { return Err(self.err(p, "read-json path must be a string")) };
                let path = self.find(p, rel)?;
                let key = canonical(&path);
                let data = match self.json.get(&key).cloned() {
                    Some(d) => {
                        let f_start = self.files_read.len();
                        let s_start = self.sources_read.len();
                        self.read_json_again(&path);
                        if self.files_read.len() > f_start
                            && let Some(par) = self.par.as_mut().filter(|p| p.track)
                        {
                            par.json_reads.push(drawing::JsonRead {
                                path: path.clone(),
                                canon: key.clone(),
                                files: f_start..self.files_read.len(),
                                source: (self.sources_read.len() > s_start).then_some(s_start),
                                member: false,
                            });
                        }
                        d
                    }
                    None => {
                        let f_start = self.files_read.len();
                        let s_start = self.sources_read.len();
                        if let Some(record) = self.member_record(&path).map_err(|m| self.err(p, m))? {
                            if let Some(par) = self.par.as_mut().filter(|p| p.track) {
                                par.json_reads.push(drawing::JsonRead {
                                    path: path.clone(),
                                    canon: key.clone(),
                                    files: f_start..self.files_read.len(),
                                    source: (self.sources_read.len() > s_start).then_some(s_start),
                                    member: true,
                                });
                            }
                            let d = crate::Data::new(record);
                            self.json.insert(key, d.clone());
                            d
                        } else {
                            let (bytes, d, content_key, source_fp) = read_json_cached(&path).map_err(|er| match er {
                                JsonReadErr::Io(e) => {
                                    self.files_read.push((path.clone(), None));
                                    self.err(p, format!("cannot read {}: {e}", shown(&path)))
                                }
                                JsonReadErr::Parse(bytes, e) => {
                                    self.read(&shown(&path), Some(&path), &bytes);
                                    self.err(p, format!("invalid JSON in {}: {e}", shown(&path)))
                                }
                            })?;
                            let _ = bytes;
                            let f_idx = self.files_read.len();
                            let s_idx = self.sources_read.len();
                            self.files_read.push((path.clone(), Some(content_key)));
                            self.sources_read.push(source_fp);
                            if let Some(par) = self.par.as_mut().filter(|p| p.track) {
                                par.json_reads.push(drawing::JsonRead {
                                    path: path.clone(),
                                    canon: key.clone(),
                                    files: f_idx..self.files_read.len(),
                                    source: (self.sources_read.len() > s_idx).then_some(s_idx),
                                    member: false,
                                });
                            }
                            self.json.insert(key, d.clone());
                            d
                        }
                    }
                };
                if let Some(loc) = path.file_name().map(|n| {
                    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
                    crate::load::real_dir(dir).unwrap_or_else(|| dir.to_path_buf()).join(n)
                }) {
                    self.json_by_loc.entry(loc).or_insert_with(|| data.clone());
                }
                return self.json_value(&data).map_err(|m| self.err(p, m));
            }
            "get" => {
                let (d, k, default) = match args {
                    [d, k] => (d, k, None),
                    [d, k, x] => (d, k, Some(x)),
                    _ => return Err(self.err(e, "usage: (get data \"key\" [default])")),
                };
                let obj = match self.eval(d, env)? {
                    Value::Data(obj) => obj,
                    Value::Frame(xf, _) => {
                        let Value::Str(key) = self.eval(k, env)? else { return Err(self.err(k, "get key must be a string")) };
                        let v = match key.as_str() {
                            "origin" => xf.t,
                            "x" | "y" | "z" => {
                                let j = (key.as_bytes()[0] - b'x') as usize;
                                [xf.r[0][j], xf.r[1][j], xf.r[2][j]]
                            }
                            _ => return Err(self.err_hint(k, format!("a frame has no '{key}'"), Some("its keys: \"origin\", \"x\", \"y\", \"z\"".into()))),
                        };
                        return Ok(Value::list(v.map(|f| Value::Field(f, None)).to_vec()));
                    }
                    _ => return Err(self.err(d, "get expects data (a JSON object) or a frame")),
                };
                let Value::Str(key) = self.eval(k, env)? else { return Err(self.err(k, "get key must be a string")) };
                let Some(v) = obj.get(&key) else {
                    if let Some(x) = default {
                        return self.eval(x, env);
                    }
                    let keys = obj.keys();
                    return Err(self.err_hint(k, format!("no key '{key}'"), Some(format!("its keys: {}", keys.join(", ")))));
                };
                let v = self.json_value(&v).map_err(|m| self.err(e, m))?;
                return Ok(self.typical_strength(&obj, &key, v));
            }
            "diff" => {
                let usage = "usage: (diff f var): the derivative of a field with respect to x, y, z, t or a param";
                let [f, v] = args else { return Err(self.err_hint(e, "bad diff", Some(usage.into()))) };
                let of = self.eval(f, env)?;
                let lost = match &of {
                    Value::Field(g, Some(_)) if v.sym() == Some("t") => {
                        let second =
                            Value::Field(*g, Some(Arc::new(crate::units::Said::worked(crate::units::unit("s").expect("the second is a unit"), None, None, &self.file, e.line))));
                        let (said, times) = self.product_said("/", &[of.clone(), second], e)?;
                        Some((said, times))
                    }
                    Value::Field(_, Some(_)) => Some((Some(Arc::new(crate::units::Said::worked(&crate::units::OTHER, None, None, &self.file, e.line))), 1.0)),
                    _ => None,
                };
                let f = self.as_field(of, f)?;
                let name = self.name_of(v)?;
                let var = match name.as_str() {
                    "x" => Var::X,
                    "y" => Var::Y,
                    "z" => Var::Z,
                    "t" => Var::T,
                    p => match self.param_index(p).map(|k| k as u32).or_else(|| match self.eval(v, env) {
                        Ok(Value::Field(g, _)) => match self.g.nodes[g as usize] {
                            crate::graph::Node::Var(Var::Param(k)) => Some(k),
                            _ => None,
                        },
                        _ => None,
                    }) {
                        Some(k) => Var::Param(k),
                        None => return Err(self.err_hint(v, format!("'{p}' is not x, y, z, t or a param"), Some(usage.into()))),
                    },
                };
                let rate = self.derivative(f, var);
                let rate = if matches!(var, Var::Param(_)) { self.g.along_param(rate, f) } else { rate };
                return Ok(match lost {
                    Some((said, times)) if times != 1.0 => Value::Field(self.scaled(rate, times), said),
                    Some((said, _)) => Value::Field(rate, said),
                    None => Value::Field(rate, None),
                });
            }
            _ => {}
        }
        unreachable!()
    }
}

impl Doc {
    pub(super) fn whole(&mut self, e: &Sexp, env: &mut Env, what: &str) -> R<f64> {
        let v = self.const_num(e, env)?;
        if v.fract() != 0.0 {
            return Err(self.err(e, format!("{what} must be a whole number, got {v}")));
        }
        Ok(v)
    }
}

enum JsonReadErr {
    Io(std::io::Error),
    Parse(Vec<u8>, serde_json::Error),
}

impl Doc {
    fn read_json_again(&mut self, path: &Path) {
        if !self.files_read.iter().any(|(f, _)| f == path) {
            match read_json_cached(path) {
                Ok((_, _, content_key, source_fp)) => {
                    self.files_read.push((path.to_path_buf(), Some(content_key)));
                    self.sources_read.push(source_fp);
                }
                Err(_) => self.read_again(path),
            }
        }
    }
}

fn json_hashes(path: &Path, bytes: &[u8]) -> (u128, u128) {
    let label = crate::load::source_name(path);
    let mut fp = graph::Fingerprint::default();
    fp.str(&label).word(bytes.len() as u64);
    let mut content = graph::Fingerprint::default();
    fp.raw_with(content.word(bytes.len() as u64), bytes);
    (content.value(), fp.value())
}

fn read_json_cached(path: &Path) -> Result<(Arc<[u8]>, crate::Data, u128, u128), JsonReadErr> {
    use std::sync::Mutex;
    #[cfg(unix)]
    type Stamp = (u64, std::time::SystemTime, i64, i64);
    #[cfg(not(unix))]
    type Stamp = (u64, std::time::SystemTime);
    #[cfg(unix)]
    type Id = (u64, u64);
    #[cfg(not(unix))]
    type Id = PathBuf;
    type Entry = (Stamp, Arc<[u8]>, crate::Data, u128, HashMap<String, u128>);
    const MAX_KEPT: usize = 4096;
    static KEPT: Mutex<Option<HashMap<Id, Entry>>> = Mutex::new(None);

    let meta = std::fs::metadata(path).map_err(JsonReadErr::Io)?;
    #[cfg(unix)]
    let (id, stamp): (Id, Stamp) = {
        use std::os::unix::fs::MetadataExt;
        ((meta.dev(), meta.ino()), (meta.len(), meta.modified().unwrap_or(std::time::UNIX_EPOCH), meta.ctime(), meta.ctime_nsec()))
    };
    #[cfg(not(unix))]
    let (id, stamp): (Id, Stamp) = (canonical(path), (meta.len(), meta.modified().unwrap_or(std::time::UNIX_EPOCH)));
    let label = crate::load::source_name(path);
    {
        let mut guard = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((s, bytes, data, ck, fps)) = guard.as_mut().and_then(|m| m.get_mut(&id))
            && *s == stamp
        {
            let sf = *fps.entry(label.clone()).or_insert_with(|| {
                let mut fp = graph::Fingerprint::default();
                fp.str(&label).word(bytes.len() as u64).raw(bytes);
                fp.value()
            });
            return Ok((bytes.clone(), data.clone(), *ck, sf));
        }
    }
    let raw = load::read_file(path).map_err(JsonReadErr::Io)?;
    let bytes: Arc<[u8]> = Arc::from(raw);
    let data = crate::Data::from_json_bytes(bytes.clone()).map_err(|e| JsonReadErr::Parse(bytes.to_vec(), e))?;
    let (ck, sf) = json_hashes(path, &bytes);
    let mut guard = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let map = guard.get_or_insert_with(HashMap::new);
    if let Some((s, kept_bytes, kept_data, kept_ck, fps)) = map.get_mut(&id)
        && *s == stamp
    {
        let sf = *fps.entry(label).or_insert(sf);
        return Ok((kept_bytes.clone(), kept_data.clone(), *kept_ck, sf));
    }
    if map.len() >= MAX_KEPT {
        map.clear();
    }
    let mut fps = HashMap::new();
    fps.insert(label, sf);
    map.insert(id, (stamp, bytes.clone(), data.clone(), ck, fps));
    Ok((bytes, data, ck, sf))
}
