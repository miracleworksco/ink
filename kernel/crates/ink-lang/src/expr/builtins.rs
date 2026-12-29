use super::*;

impl Doc {
    // A written root of a negative keeps its operation: 0 in a field, it is no
    // number to place or compare by. For a construction, so does a finite-input
    // literal overflow/pole (e.g. `(exp 1000)`, `(ln 0)`, `(pow 0 -1)`), which
    // folds to the very same `±inf` node as a written `inf`, until the pose
    // decides which select arms are live.
    #[inline]
    fn unary_field(&mut self, op: UnOp, arg: NodeId) -> NodeId {
        if op == UnOp::Floor {
            self.jumps(arg, true);
        }
        if op == UnOp::Sqrt {
            return self.strictly(|me| me.g.un(op, arg));
        }
        if self.construction_active()
            && let Some(v) = self.g.constant_value(arg)
            && v.is_finite()
            && !ink_core::graph::un_f64(op, v).is_finite()
        {
            return self.g.un_real(op, arg);
        }
        self.g.un(op, arg)
    }

    #[inline]
    fn unfolded_fixed(&self, id: NodeId) -> bool {
        self.g.constant_value(id).is_none() && !self.g.depends_on_spatial_or_t(id) && !self.g.depends_on(id, |v| matches!(v, Var::Param(_)))
    }

    #[inline]
    pub(super) fn binary_field(&mut self, op: BinOp, a: NodeId, b: NodeId) -> NodeId {
        if self.construction_active() {
            if let (Some(x), Some(y)) = (self.g.constant_value(a), self.g.constant_value(b))
                && x.is_finite()
                && y.is_finite()
                && !ink_core::graph::bin_f64(op, x, y).is_finite()
            {
                return self.g.bin_real(op, a, b);
            }
            // Keep `0 * x` and `x - x` from discarding an unfolded literal pole/overflow.
            match op {
                BinOp::Mul if self.g.constant_value(a) == Some(0.0) && self.unfolded_fixed(b) => {
                    let a = self.g.real(a);
                    return self.g.bin(op, a, b);
                }
                BinOp::Mul if self.g.constant_value(b) == Some(0.0) && self.unfolded_fixed(a) => {
                    let b = self.g.real(b);
                    return self.g.bin(op, a, b);
                }
                BinOp::Sub if a == b && self.unfolded_fixed(a) => {
                    let neg_b = self.g.neg(b);
                    return self.g.bin(BinOp::Add, a, neg_b);
                }
                _ => {}
            }
        }
        self.g.bin(op, a, b)
    }

    fn cmp_node(&mut self, name: &str, a: NodeId, b: NodeId) -> NodeId {
        let (one, zero) = (self.g.constant(1.0), self.g.constant(0.0));
        let (ab, ba) = (self.g.sub(a, b), self.g.sub(b, a));
        // Two numbers are compared as they are written, not as their floats round: 3.3H over 1s, by 1A, is 3.3V.
        if let Some(apart) = self.g.real_value(ab).and_then(|e| e.ratio).map(|r| r.n.cmp(&0)) {
            let holds = match name {
                "<" => apart.is_lt(),
                ">=" => apart.is_ge(),
                ">" => apart.is_gt(),
                "<=" => apart.is_le(),
                _ => apart.is_eq(),
            };
            return self.g.with_reads_of(if holds { one } else { zero }, ab);
        }
        [ab, ba].into_iter().for_each(|side| self.jumps(side, false));
        match name {
            "<" => self.g.select(ab, one, zero),
            ">=" => self.g.select(ab, zero, one),
            ">" => self.g.select(ba, one, zero),
            "<=" => self.g.select(ba, zero, one),
            _ => {
                let ne = self.g.select(ba, zero, one);
                self.g.select(ab, zero, ne)
            }
        }
    }

    pub(super) fn eval_builtin_fast(&mut self, name: &str, b: Builtin, args: &[Sexp], at: &Sexp, env: &mut Env) -> R<Value> {
        match (b, args) {
            (Builtin::Un(op), [a]) => {
                let v0 = self.eval(a, env)?;
                if let Value::Field(f0, None) = v0 {
                    let out = self.unary_field(op, f0);
                    if op == UnOp::Neg && self.construction.is_some() {
                        self.record_builtin_neg(f0, out);
                    }
                    return Ok(Value::Field(out, None));
                }
                self.apply_builtin(name, vec![v0], at)
            }
            (Builtin::Minus, [a]) => {
                let v0 = self.eval(a, env)?;
                if let Value::Field(f0, None) = v0 {
                    let out = self.g.neg(f0);
                    if self.construction.is_some() {
                        self.record_builtin_neg(f0, out);
                    }
                    return Ok(Value::Field(out, None));
                }
                self.apply_builtin(name, vec![v0], at)
            }
            (Builtin::Minus, [a, b_arg]) => {
                let (v0, v1) = (self.eval(a, env)?, self.eval(b_arg, env)?);
                if let (Value::Field(f0, None), Value::Field(f1, None)) = (&v0, &v1) {
                    let out = self.binary_field(BinOp::Sub, *f0, *f1);
                    if self.construction.is_some() {
                        self.record_builtin_sub(*f0, *f1, out);
                    }
                    return Ok(Value::Field(out, None));
                }
                self.apply_builtin(name, vec![v0, v1], at)
            }
            (Builtin::Bin(op) | Builtin::Variadic(op), [a, b_arg]) => {
                let (v0, v1) = (self.eval(a, env)?, self.eval(b_arg, env)?);
                if let (Value::Field(f0, None), Value::Field(f1, None)) = (&v0, &v1) {
                    let out = self.binary_field(op, *f0, *f1);
                    if self.construction.is_some() {
                        match op {
                            BinOp::Min | BinOp::Max | BinOp::Emax => self.record_builtin_min_max(op, &[*f0, *f1], out),
                            BinOp::Add => self.record_builtin_add(*f0, *f1, out),
                            _ => {}
                        }
                    }
                    return Ok(Value::Field(out, None));
                }
                self.apply_builtin(name, vec![v0, v1], at)
            }
            (Builtin::Variadic(op), [a, b_arg, c]) => {
                let (v0, v1, v2) = (self.eval(a, env)?, self.eval(b_arg, env)?, self.eval(c, env)?);
                if let (Value::Field(f0, None), Value::Field(f1, None), Value::Field(f2, None)) = (&v0, &v1, &v2) {
                    // Matches `reduce(op, &[f0, f1, f2])`: m = 3 / 2 = 1 => bin(op, f0, bin(op, f1, f2)).
                    let r12 = self.binary_field(op, *f1, *f2);
                    let out = self.binary_field(op, *f0, r12);
                    if self.construction.is_some() && matches!(op, BinOp::Min | BinOp::Max | BinOp::Emax) {
                        self.record_builtin_min_max(op, &[*f0, *f1, *f2], out);
                    }
                    return Ok(Value::Field(out, None));
                }
                self.apply_builtin(name, vec![v0, v1, v2], at)
            }
            (Builtin::Select, [c, a, b_arg]) => {
                if let Some((op, _)) = c.head_args().filter(|(h, _)| is_comparison(h) && self.scoped(h).is_none()) {
                    let hint = format!(
                        "(if {c} {a} {b_arg}) chooses as the model loads; to follow a field, a param or t, give select a number that goes below 0: (select (- p 5) A B) is A where p < 5"
                    );
                    return Err(self.err_hint(c, format!("select takes its first value where its condition is below 0, and ({op} ...) is 1 or 0, never below"), Some(hint)));
                }
                let (v0, v1, v2) = (self.eval(c, env)?, self.eval(a, env)?, self.eval(b_arg, env)?);
                if let (Value::Field(f0, None), Value::Field(f1, None), Value::Field(f2, None)) = (&v0, &v1, &v2) {
                    self.jumps(*f0, false);
                    return Ok(Value::Field(self.g.select(*f0, *f1, *f2), None));
                }
                self.apply_builtin(name, vec![v0, v1, v2], at)
            }
            _ => {
                let vals = self.eval_all(args, env, at)?;
                self.apply_builtin(name, vals, at)
            }
        }
    }

    pub(super) fn eval_cmp_fast(&mut self, name: &str, args: &[Sexp], at: &Sexp, env: &mut Env) -> R<Value> {
        if let [a, b_arg] = args {
            let (v0, v1) = (self.eval(a, env)?, self.eval(b_arg, env)?);
            if let (Value::Field(f0, None), Value::Field(f1, None)) = (&v0, &v1) {
                return Ok(Value::Field(self.cmp_node(name, *f0, *f1), None));
            }
            return self.apply_builtin(name, vec![v0, v1], at);
        }
        let vals = self.eval_all(args, env, at)?;
        self.apply_builtin(name, vals, at)
    }

    pub(super) fn call_form(&mut self, name: &str, args: Vec<Value>, at: &Sexp) -> R<Value> {
        let sx = |k| Sexp::new(k, at.line, at.col);
        let mut items = vec![sx(SK::BuiltIn(name.to_string()))];
        let mut env: Env = Vec::with_capacity(args.len());
        for (i, v) in args.into_iter().enumerate() {
            let a = format!("arg-{}", i + 1);
            items.push(sx(SK::Sym(a.clone())));
            env.push((a, v));
        }
        let holds = 2 * env.len();
        self.running(holds, at)?;
        self.inputs.push(env.len());
        let r = self.eval(&sx(SK::List(items.into())), &mut env);
        self.inputs.pop();
        self.returned(holds);
        r
    }

    pub(crate) fn apply_builtin(&mut self, name: &str, args: Vec<Value>, at: &Sexp) -> R<Value> {
        if let Some(n) = args.iter().find_map(|v| if let Value::Vec(v) = v { Some(v.len()) } else { None }) {
            let takes = match builtin(name) {
                Some(Builtin::Un(_)) => Some(1),
                Some(Builtin::Bin(_)) => Some(2),
                Some(Builtin::Select) => Some(3),
                Some(Builtin::Minus) if !(1..=2).contains(&args.len()) => Some(2),
                _ if COMPARISONS.contains(&name) => Some(2),
                _ => None,
            };
            if let Some(k) = takes.filter(|&k| k != args.len()) {
                return Err(self.err(at, format!("'{name}' takes {k} argument(s), got {}", args.len())));
            }
            if let Some(m) = args.iter().find_map(|v| if let Value::Vec(v) = v { Some(v.len()).filter(|&m| m != n) } else { None }) {
                return Err(self.err(at, format!("'{name}' on vecs of lengths {n} and {m}")));
            }
            return self.list_from(n, name, at, |d, i| {
                let row = args
                    .iter()
                    .map(|v| match v {
                        Value::Vec(v) => v[i].clone(),
                        other => other.clone(),
                    })
                    .collect();
                d.apply_builtin(name, row, at)
            });
        }
        if let ("==", [Value::Str(a), Value::Str(b)]) = (name, args.as_slice()) {
            return Ok(Value::Field(self.g.constant(if a == b { 1.0 } else { 0.0 }), None));
        }
        if let (Some(Builtin::Select), [Value::Field(c, _), Value::Frame(a, on_a), Value::Frame(b, on_b)]) = (builtin(name), args.as_slice()) {
            let on = match self.g.constant_value(*c) {
                Some(v) if v < 0.0 => on_a.clone(),
                Some(_) => on_b.clone(),
                None if on_a.is_empty() != on_b.is_empty() => crate::value::with_outer(&rests_both(on_a, on_b), self.asm_depth),
                None => rests_both(on_a, on_b),
            };
            self.jumps(*c, false);
            let mut pick = |p: NodeId, q: NodeId| self.g.select(*c, p, q);
            let r = std::array::from_fn(|i| std::array::from_fn(|k| pick(a.r[i][k], b.r[i][k])));
            return Ok(Value::Frame(Xf { r, t: std::array::from_fn(|i| pick(a.t[i], b.t[i])) }, on));
        }
        if matches!(builtin(name), Some(Builtin::Variadic(BinOp::Max))) && args.iter().any(|v| matches!(v, Value::Print(p) if p.bridge.is_none())) {
            let mut print: Option<PrintRegion> = None;
            let mut clips = Vec::new();
            for v in &args {
                match v {
                    Value::Print(p) if p.bridge.is_none() && print.is_none() => print = Some(p.clone()),
                    Value::Field(f, _) => clips.push(*f),
                    other => {
                        return Err(self.err(at, format!("'{name}' expects numbers or vecs, got a {}", other.kind())));
                    }
                }
            }
            if let Some(mut p) = print {
                for r in clips {
                    p = p.clipped(&mut self.g, r);
                }
                return Ok(Value::Print(p));
            }
        }
        let mut fs = Vec::with_capacity(args.len());
        for v in &args {
            match v {
                Value::Field(f, _) => fs.push(*f),
                other => {
                    let frames = if name == "select" { ", or a number and two frames" } else { "" };
                    let got = match other {
                        Value::Str(s) => format!("the string \"{s}\""),
                        o => format!("a {}", o.kind()),
                    };
                    return Err(self.err(at, format!("'{name}' expects numbers or vecs{frames}, got {got}")));
                }
            }
        }
        let arity = |n: usize, d: &Doc| {
            if fs.len() != n { Err(d.err(at, format!("'{name}' takes {n} argument(s), got {}", fs.len()))) } else { Ok(()) }
        };
        if COMPARISONS.contains(&name) {
            arity(2, self)?;
            // A bare number beside a quantity is in the language's unit of it, as `(> m 1)` over a param given in any.
            if let [a @ Value::Field(_, Some(_)), b @ Value::Field(_, Some(_))] = args.as_slice() {
                self.compared(name, [a, b], at)?;
            }
            return Ok(Value::Field(self.cmp_node(name, fs[0], fs[1]), None));
        }
        let bkind = builtin(name).expect("builtin");
        let id = match bkind {
            Builtin::Un(op) => {
                arity(1, self)?;
                // An angle said with its unit is in degrees; sin, cos and tan take radians.
                let angle = matches!(&args[0], Value::Field(_, Some(s)) if s.dims().is_some_and(|d| d.0 == units::dimension(Quantity::Angle).0));
                match op {
                    UnOp::Deg if angle => fs[0],
                    UnOp::Sin | UnOp::Cos | UnOp::Tan if angle => {
                        let radians = self.radians(fs[0]).unwrap_or_else(|| self.g.un(UnOp::Rad, fs[0]));
                        self.g.un(op, radians)
                    }
                    _ => self.unary_field(op, fs[0]),
                }
            }
            Builtin::Bin(op) => {
                arity(2, self)?;
                self.binary_field(op, fs[0], fs[1])
            }
            Builtin::Variadic(op) => {
                if fs.is_empty() {
                    return Err(self.err(at, format!("'{name}' needs at least one argument")));
                }
                self.reduce(op, &fs)
            }
            Builtin::Minus => match fs.as_slice() {
                [] => return Err(self.err(at, "'-' needs at least one argument")),
                [a] => self.g.neg(*a),
                [a, rest @ ..] => rest.iter().fold(*a, |acc, b| self.binary_field(BinOp::Sub, acc, *b)),
            },
            Builtin::Select => {
                arity(3, self)?;
                self.jumps(fs[0], false);
                self.g.select(fs[0], fs[1], fs[2])
            }
        };
        let (said, ten) = self.said_of(name, &args, at)?;
        let id = self.scaled(id, ten);
        if self.construction.is_some() && ten == 0 {
            match bkind {
                Builtin::Un(UnOp::Neg) => self.record_builtin_neg(fs[0], id),
                Builtin::Minus => match fs.as_slice() {
                    [a] => self.record_builtin_neg(*a, id),
                    [a, b] => self.record_builtin_sub(*a, *b, id),
                    _ => {}
                },
                Builtin::Variadic(op @ (BinOp::Min | BinOp::Max | BinOp::Emax)) => self.record_builtin_min_max(op, &fs, id),
                Builtin::Variadic(BinOp::Add) if fs.len() == 2 => self.record_builtin_add(fs[0], fs[1], id),
                _ => {}
            }
        }
        Ok(Value::Field(id, said))
    }

    fn radians(&mut self, mut f: NodeId) -> Option<NodeId> {
        use crate::graph::Node;
        enum Step {
            Mul(NodeId),
            Div(NodeId),
        }
        let mut steps = Vec::new();
        loop {
            match self.g.nodes[f as usize] {
                Node::Bin(BinOp::Mul, a, b) => {
                    let (k, y) = match (self.g.as_const(a), self.g.as_const(b)) {
                        (Some(_), None) => (a, b),
                        (None, Some(_)) => (b, a),
                        _ => break,
                    };
                    steps.push(Step::Mul(k));
                    f = y;
                }
                Node::Bin(BinOp::Div, a, b) => {
                    steps.push(Step::Div(b));
                    f = a;
                }
                _ => break,
            }
        }
        let mul_idx = steps.iter().rposition(|s| matches!(s, Step::Mul(_)))?;
        let Step::Mul(k) = steps[mul_idx] else { unreachable!() };
        let kv = self.g.as_const(k).expect("a constant");
        let pi = ink_core::interval::I::new(std::f64::consts::PI.next_down(), std::f64::consts::PI.next_up());
        let kr = self.g.real_value(k).map_or(ink_core::interval::I::point(kv), |e| e.band);
        let band = ink_core::interval::bin(BinOp::Mul, kr, ink_core::interval::bin(BinOp::Div, pi, ink_core::interval::I::point(180.0)).0).0;
        let turned = self.g.constant(kv * (std::f64::consts::PI / 180.0));
        let turned = self.g.real_constant(turned, ink_core::exact::Exact { ratio: None, band });
        let mut y = f;
        for step in steps[mul_idx + 1..].iter().rev() {
            let Step::Div(b) = *step else { unreachable!() };
            y = self.g.bin(BinOp::Div, y, b);
        }
        let mut out = self.g.mul(turned, y);
        for step in steps[..mul_idx].iter().rev() {
            out = match *step {
                Step::Mul(k) => self.g.mul(k, out),
                Step::Div(b) => self.g.bin(BinOp::Div, out, b),
            };
        }
        Some(out)
    }

    /// `id` times 10^`ten`: by whole powers of ten, multiplied or divided, which a proof reads exactly where 1e-9 is a
    /// float a little off. Each step is a number in ink's range, so 1e-280 by 10^315 is 1e35, and what leaves a double's
    /// range on the way is an overflow or an underflow like any other: no claim is decided on it.
    pub(crate) fn scaled(&mut self, id: NodeId, ten: i32) -> NodeId {
        use ink_core::{exact, interval::I};
        const STEP: u32 = 100;
        let (mut out, mut left) = (id, ten.unsigned_abs());
        while left > 0 {
            let step = left.min(STEP);
            left -= step;
            let written = format!("1e{step}");
            let v: f64 = written.parse().expect("a number");
            let plain = self.g.constant(v);
            let real = exact::Ratio::of_decimal(&written).map_or(exact::Exact { ratio: None, band: I::new(v.next_down(), v.next_up()) }, exact::Exact::of);
            let by = self.g.real_constant(plain, real);
            out = if ten < 0 { self.g.bin(BinOp::Div, out, by) } else { self.g.mul(out, by) };
        }
        out
    }
}
