//! Structural clauses use Ink's authoring rules (ink-lang/src/author.rs).
//! Names interpolate, values substitute, and nested loops capture their outer scope.

use super::*;
use sexpr::Binding;

/// A loop value as Ink writes it into a clause: a number, string or vec of them, and its text
/// for `$name` in names (a whole number without a point, a vec's items joined by '-').
fn loop_literal(v: &Val) -> Result<(SExpr, String), EvalError> {
    Ok(match v {
        Val::Num(x, d) => (SExpr::Num(*x, *d), if x.fract() == 0.0 && x.abs() < 1e15 { format!("{}", *x as i64) } else { format!("{x}") }),
        Val::Str(t) => (SExpr::Str(t.clone()), t.clone()),
        Val::Vec(items) => {
            let mut parts = vec![SExpr::Sym("vec".into())];
            let mut texts = Vec::new();
            for i in items {
                let (s, t) = loop_literal(i)?;
                parts.push(s);
                texts.push(t);
            }
            (SExpr::List(parts), texts.join("-"))
        }
        Val::Opaque(r) => return Err(opaque_error(r.clone())),
        _ => return Err(EvalError::Runtime("for iterates over numbers, strings and vectors".into())),
    })
}

#[derive(Clone)]
struct Scope<'a> {
    bindings: &'a [Binding],
    hidden: Vec<String>,
    // Earlier deferred names can stay as references inside the same lexical let.
    in_binding: bool,
    // Stored right-hand sides already had their names interpolated when bound.
    names_resolved: bool,
}

impl<'a> Scope<'a> {
    fn new(bindings: &'a [Binding]) -> Self {
        Self { bindings, hidden: Vec::new(), in_binding: false, names_resolved: false }
    }

    fn hide(&mut self, e: &SExpr) {
        if let SExpr::Sym(s) = e {
            self.hidden.push(s.clone());
        }
    }

    fn visible(&self) -> impl DoubleEndedIterator<Item = (usize, &Binding)> {
        self.bindings.iter().enumerate().filter(|(_, b)| !b.hidden && !self.hidden.contains(&b.name))
    }

    fn interpolate(&self, s: &str) -> String {
        if self.names_resolved {
            return s.to_owned();
        }
        let mut out = String::new();
        let mut rest = s;
        while let Some((prefix, tail)) = rest.split_once('$') {
            out.push_str(prefix);
            let found = self
                .visible()
                .map(|(_, b)| b)
                .filter(|b| tail.strip_prefix(&b.name).is_some_and(|end| !end.starts_with(|c: char| c.is_alphanumeric() || c == '_')))
                .max_by_key(|b| b.name.len());
            if let Some(b) = found {
                if let Some(text) = &b.text {
                    out.push_str(text);
                } else {
                    out.push('$');
                    out.push_str(&b.name);
                }
                rest = &tail[b.name.len()..];
            } else {
                out.push('$');
                rest = tail;
            }
        }
        out.push_str(rest);
        out
    }

    fn name(&self, e: &SExpr) -> SExpr {
        match e {
            SExpr::Sym(s) => SExpr::Sym(self.interpolate(s)),
            _ => self.sub(e),
        }
    }

    // Component readers need a name or call. Follow aliases only in their defining scope.
    fn target(&self, e: &SExpr) -> SExpr {
        let mut expr = e;
        let mut end = self.bindings.len();
        while let SExpr::Sym(s) = expr {
            let binding = if end == self.bindings.len() {
                self.visible().rev().find(|(_, b)| b.name == *s)
            } else {
                self.bindings[..end].iter().enumerate().rev().find(|(_, b)| b.name == *s)
            };
            let Some((i, b)) = binding else { break };
            if b.text.is_some() {
                break;
            }
            expr = &b.value;
            end = i;
        }
        if end == self.bindings.len() { self.sub(expr) } else { Scope { names_resolved: true, ..Scope::new(&self.bindings[..end]) }.sub(expr) }
    }

    fn sub(&self, e: &SExpr) -> SExpr {
        match e {
            SExpr::Sym(s) => {
                let Some((i, b)) = self.visible().rev().find(|(_, b)| b.name == *s) else {
                    return self.name(e);
                };
                if b.text.is_some() {
                    return b.value.clone();
                }
                if self.in_binding {
                    return e.clone();
                }
                // A frame-of can resolve only after earlier instances are placed. Keep
                // its lexical prefix compact instead of recursively copying dependencies.
                let binds = self.bindings[..=i].iter().map(|b| SExpr::List(vec![SExpr::Sym(b.name.clone()), b.value.clone()])).collect();
                SExpr::List(vec![SExpr::Sym("let".into()), SExpr::List(binds), e.clone()])
            }
            SExpr::Str(s) => SExpr::Str(self.interpolate(s)),
            SExpr::List(items) if !items.is_empty() => SExpr::List(self.list(items)),
            _ => e.clone(),
        }
    }

    fn list(&self, items: &[SExpr]) -> Vec<SExpr> {
        let (head, args) = (&items[0], &items[1..]);
        let op = match head {
            SExpr::Sym(s) => s.as_str(),
            SExpr::For(_) => "for",
            _ => "",
        };
        if op == "for"
            && let [var, seq, body @ ..] = args
        {
            // The sequence sees the outer variable. Delay the body so even
            // overlapping $names and inserted '$' text are matched just once.
            let mut captured = match head {
                SExpr::For(outer) => outer.clone(),
                _ => Vec::new(),
            };
            // Hidden bindings can still be dependencies of a deferred frame.
            captured.extend(self.bindings.iter().cloned().map(|mut b| {
                b.hidden |= self.hidden.contains(&b.name);
                b
            }));
            let mut nested = vec![SExpr::For(captured), var.clone(), self.sub(seq)];
            nested.extend_from_slice(body);
            return nested;
        }
        let mut out = vec![self.name(head)];
        let mut scope = self.clone();
        let mut rest = args;
        match (op, args) {
            ("let", [SExpr::List(binds), body @ ..]) => {
                let mut pairs = Vec::new();
                for pair in binds {
                    if let SExpr::List(p) = pair
                        && let [n, v] = p.as_slice()
                    {
                        pairs.push(SExpr::List(vec![self.name(n), scope.sub(v)]));
                        scope.hide(n);
                    } else {
                        pairs.push(scope.sub(pair));
                    }
                }
                out.push(SExpr::List(pairs));
                rest = body;
            }
            ("lambda", [SExpr::List(ps), body @ ..]) | ("fn", [_, SExpr::List(ps), body @ ..]) => {
                if op == "fn" {
                    out.push(self.name(&args[0]));
                }
                let names: Vec<_> = ps.iter().map(|p| self.name(p)).collect();
                for n in &names {
                    scope.hide(n);
                }
                out.push(SExpr::List(names));
                rest = body;
            }
            ("body" | "assembly", [SExpr::List(sig), body @ ..]) => {
                let mut params = Vec::new();
                for (i, p) in sig.iter().enumerate() {
                    if i > 0
                        && let SExpr::List(pair) = p
                        && let [n, v] = pair.as_slice()
                    {
                        params.push(SExpr::List(vec![self.name(n), self.sub(v)]));
                        scope.hide(n);
                    } else {
                        params.push(self.name(p));
                    }
                }
                out.push(SExpr::List(params));
                rest = body;
            }
            ("instance", [n, target, tail @ ..]) => {
                out.extend([self.name(n), self.target(target)]);
                rest = tail;
            }
            ("bolt" | "nut", [target, tail @ ..]) => {
                out.push(self.target(target));
                rest = tail;
            }
            ("def" | "fn" | "param" | "body" | "assembly" | "frame" | "port" | "attr" | "require" | "mark" | "turn" | "slide", [n, tail @ ..]) => {
                out.push(self.name(n));
                rest = tail;
            }
            ("diff", [f, var, tail @ ..]) => {
                out.extend([self.sub(f), self.name(var)]);
                rest = tail;
            }
            ("within" | "region", _) => {
                for (i, arg) in args.iter().enumerate() {
                    if (op == "region" || i > 0)
                        && let SExpr::List(tuple) = arg
                        && matches!(tuple.as_slice(), [SExpr::Sym(_), _, _])
                    {
                        out.push(SExpr::List(tuple.iter().map(|x| self.sub(x)).collect()));
                    } else {
                        out.push(self.sub(arg));
                    }
                }
                return out;
            }
            _ => {}
        }
        out.extend(rest.iter().map(|a| scope.sub(a)));
        out
    }
}

impl InkEvaluator {
    pub(super) fn expand_structural(&mut self, clauses: &[SExpr], env: &Env, file: &Path) -> Result<Vec<SExpr>, EvalError> {
        self.expand_structural_with_insts(clauses, env, file, &HashMap::new())
    }

    // Joint bindings and loop sequences see the same previously placed siblings as the drive.
    pub(super) fn expand_structural_with_insts(
        &mut self,
        clauses: &[SExpr],
        env: &Env,
        file: &Path,
        inst_frames: &HashMap<String, (Mat4, HashMap<String, Mat4>)>,
    ) -> Result<Vec<SExpr>, EvalError> {
        let mut out = Vec::with_capacity(clauses.len());
        for clause in clauses {
            let SExpr::List(items) = clause else {
                out.push(clause.clone());
                continue;
            };
            let Some((head, args)) = items.split_first() else {
                out.push(clause.clone());
                continue;
            };
            let mut expand = |ev: &mut Self, body: &[SExpr], bindings: &[Binding]| -> Result<(), EvalError> {
                let scope = Scope::new(bindings);
                let made: Vec<_> = body.iter().map(|c| scope.sub(c)).collect();
                out.extend(ev.expand_structural_with_insts(&made, env, file, inst_frames)?);
                Ok(())
            };
            if matches!(head, SExpr::For(_)) || matches!(head, SExpr::Sym(h) if h == "for") {
                let [SExpr::Sym(var), seq, body @ ..] = args else {
                    return Err(EvalError::Runtime("for needs a variable name and sequence".into()));
                };
                let values = match self.eval_expr_with_insts(seq, &Rc::new(env.clone()), file, inst_frames)? {
                    Val::Vec(vs) => vs,
                    Val::Opaque(r) => return Err(opaque_error(r)),
                    v => vec![v],
                };
                let mut bindings = match head {
                    SExpr::For(outer) => outer.clone(),
                    _ => Vec::new(),
                };
                for v in values {
                    let (value, text) = loop_literal(&v)?;
                    bindings.push(Binding { name: var.clone(), value, text: Some(text), hidden: false });
                    expand(self, body, &bindings)?;
                    bindings.pop();
                }
            } else if matches!(head, SExpr::Sym(h) if h == "let") {
                let [SExpr::List(binds), body @ ..] = args else {
                    return Err(EvalError::Runtime("let bindings must be a list".into()));
                };
                if body.is_empty() {
                    return Err(EvalError::Runtime("let needs a body".into()));
                }
                let mut scope = Env::child(&Rc::new(env.clone()));
                let mut bindings = Vec::with_capacity(binds.len());
                for b in binds {
                    let SExpr::List(pair) = b else {
                        return Err(EvalError::Runtime("let binding must be (name expr)".into()));
                    };
                    let [SExpr::Sym(name), e] = pair.as_slice() else {
                        return Err(EvalError::Runtime("let binding must be (name expr)".into()));
                    };
                    let rhs = Scope { in_binding: true, ..Scope::new(&bindings) }.sub(e);
                    let snap = Rc::new(scope.clone());
                    let v = self.eval_expr_with_insts(&rhs, &snap, file, inst_frames).unwrap_or_else(|err| poisoned(name, err));
                    let (value, text) = match loop_literal(&v) {
                        Ok((lit, text)) => (lit, Some(text)),
                        Err(_) => (rhs.clone(), None),
                    };
                    bindings.push(Binding { name: name.clone(), value, text, hidden: false });
                    scope.bind(name, v, &rhs, &snap, file);
                }
                expand(self, body, &bindings)?;
            } else {
                out.push(clause.clone());
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_loops_interpolate_once_and_respect_local_names() {
        let mut ev = InkEvaluator::new("refuse", &[]).unwrap();
        let src = parse_sexp(
            r#"(for i (vec "$j")
          (for i-long (vec 7)
            (for j (vec 3)
              (frame f-$i-$i-long-$j-$idx (at (move i-long j 0)))
              (attr label "$i $i-long $j $j_2")
              (shape (map (lambda (j) (+ j i-long)) (vec j))))))"#,
        )
        .unwrap();
        let expected = parse_sexp(
            r#"(frame f-$j-7-3-$idx (at (move 7 3 0)))
          (attr label "$j 7 3 $j_2")
          (shape (map (lambda (j) (+ j 7)) (vec 3)))"#,
        )
        .unwrap();
        assert_eq!(ev.expand_structural(&src, &Env::default(), Path::new("scope.ink")).unwrap(), expected);
    }

    #[test]
    fn assembly_let_keeps_component_calls_in_pattern_targets() {
        let made: Vec<_> =
            ["w", "p", "alias"].into_iter().zip(parse_sexp("10 (plate w) p").unwrap()).map(|(n, value)| Binding { name: n.into(), value, text: None, hidden: false }).collect();
        let src = parse_sexp("(bolt-pattern row (vec (at)) (bolt p) (nut alias 5))").unwrap();
        let expected = parse_sexp("(bolt-pattern row (vec (at)) (bolt (plate (let ((w 10)) w))) (nut (plate (let ((w 10)) w)) 5))").unwrap();
        assert_eq!(Scope::new(&made).sub(&src[0]), expected[0]);
    }
}
