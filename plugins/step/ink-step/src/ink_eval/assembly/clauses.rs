//! Port pin frames and frame lookup for an unplaced definition.

use super::super::*;

pub(in crate::ink_eval) type InstFrames = HashMap<String, (Mat4, HashMap<String, Mat4>)>;

impl InkEvaluator {
    /// Where the pins of `(port NAME FRAME OPTION ...)` are, each as PIN, its FRAME read as `at` (the kernel's
    /// `port_pins`). A port without `(pins ...)` has none of its own.
    pub(in crate::ink_eval) fn port_pins(&mut self, options: &[SExpr], at: &Mat4, env: &Rc<Env>, file: &Path, insts: &InstFrames) -> Result<Vec<(String, Mat4)>, EvalError> {
        let option = |head: &str| {
            options.iter().find_map(|o| match o {
                SExpr::List(l) => match l.split_first() {
                    Some((SExpr::Sym(h), args)) if h == head => Some(args),
                    _ => None,
                },
                _ => None,
            })
        };
        let name = |e: &SExpr| match e {
            SExpr::Sym(s) | SExpr::Str(s) => Ok(s.clone()),
            SExpr::Num(v, false) => Ok(format!("{v}")),
            _ => Err(EvalError::Runtime(format!("a pin's name is a word, not {e:?}"))),
        };
        let (mut row, mut pins) = (Vec::new(), Vec::new());
        for p in self.expand_structural_with_insts(option("pins").unwrap_or(&[]), env, file, insts)? {
            match &p {
                SExpr::List(own) => {
                    let [_, n, f] = own.as_slice() else { return Err(EvalError::Runtime("a pin off the row is (pin NAME FRAME)".into())) };
                    let Val::Frame(m) = self.eval_expr_with_insts(f, env, file, insts)? else { return Err(EvalError::Runtime("a pin's FRAME must be a frame".into())) };
                    pins.push((name(n)?, m));
                }
                p => row.push(name(p)?),
            }
        }
        let mut number = |e: Option<&SExpr>| e.map_or(Ok(0.0), |e| self.eval_expr_with_insts(e, env, file, insts).and_then(|v| as_num(&v)));
        let pitch = number(option("pitch").and_then(|p| p.first()))?;
        let rows = option("rows").unwrap_or(&[]);
        let n = number(rows.first())?.max(1.0) as usize;
        let apart = number(rows.get(1))?;
        let by_row = !matches!(rows.get(2), Some(SExpr::Sym(o)) if o == "column-major");
        let long = (row.len() / n).max(1);
        for (k, name) in row.into_iter().enumerate() {
            let (i, j) = if by_row { (k % long, k / long) } else { (k / n, k % n) };
            let from_middle = |step: usize, count: usize, mm: f64| (step as f64 - (count - 1) as f64 / 2.0) * mm;
            pins.push((name, ops::mat_mul(&ops::mat_translate(from_middle(i, long, pitch), from_middle(j, n, apart), 0.0), at)));
        }
        Ok(pins)
    }

    pub(in crate::ink_eval) fn target_frames(&mut self, name: &str, env: &Env) -> Result<HashMap<String, Mat4>, EvalError> {
        match self.lookup(env, name) {
            Some(Val::BodyDef(bd)) => self.eval_body_frames(&bd, &[]),
            Some(Val::AssemblyDef(ad)) => {
                let key = ad.env_snapshot.module.ns.as_ref().map_or_else(|| ad.name.clone(), |ns| format!("{ns}.{}", ad.name));
                self.recorded_frames(&key)
            }
            _ => Err(EvalError::Runtime(format!("unknown frame source '{name}'"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assembly_let_keeps_deferred_bindings_compact_and_inserted_text_literal() {
        let mut ev = InkEvaluator::new("refuse", &[]).unwrap();
        // Read the literal "$a" from a value. In source, "$a" in b's RHS interpolates to "2".
        let mut env = Env::default();
        env.bindings.insert("label".into(), Val::Str("$a".into()));
        let src = r#"(let ((a 2) (b label) (u (unknown-op)) (v (+ u u)) (w (+ v v)))
          (instance part-$b plate (at (move w 0 0))))"#;
        let clauses = parse_sexp(src).unwrap();
        let made = ev.expand_structural(&clauses, &env, Path::new("let.ink")).unwrap();
        let expected = parse_sexp(
            r#"(instance part-$a plate (at (move
          (let ((a 2) (b "$a") (u (unknown-op)) (v (+ u u)) (w (+ v v))) w) 0 0)))"#,
        )
        .unwrap();
        assert_eq!(made, expected);
    }
}
