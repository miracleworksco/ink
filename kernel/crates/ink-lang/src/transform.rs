use super::*;

impl Xf {
    /// A change of coordinates for distance and containment needs R^T R = I.
    /// Either handedness works, but it must be fixed over the entire scope.
    /// Keep Isometry::over for operations that require a proper rotation.
    pub(crate) fn preserves_distances(&self, g: &Graph, scope: &Ctx) -> bool {
        let entries = self.r.iter().flatten().chain(&self.t);
        !entries.clone().any(|&n| g.depends_on_spatial(n))
            && ink_kernel::rigid::finite_over(g, entries, scope)
            && ink_kernel::rigid::turn_bounds(g, &self.r, scope).is_some_and(|b| b.skew == 0.0 && b.det.lo == b.det.hi && b.det.lo.abs() == 1.0)
    }
}

pub(crate) fn frame_dot(g: &mut Graph, mut acc: NodeId, row: [NodeId; 3], col: [NodeId; 3]) -> NodeId {
    for (a, b) in row.into_iter().zip(col) {
        let p = g.frame_bin(BinOp::Mul, a, b);
        acc = g.frame_bin(BinOp::Add, acc, p);
    }
    acc
}

impl Doc {
    pub fn identity(&mut self) -> Xf {
        let (o, z) = (self.g.constant(1.0), self.g.constant(0.0));
        Xf { r: [[o, z, z], [z, o, z], [z, z, o]], t: [z, z, z] }
    }

    pub fn compose(&mut self, a: &Xf, b: &Xf) -> Xf {
        let identity = self.identity();
        if *a == identity {
            return *b;
        }
        if *b == identity {
            return *a;
        }
        let mut r = a.r;
        let mut t = a.t;
        for i in 0..3 {
            for j in 0..3 {
                let zero = self.g.constant(0.0);
                r[i][j] = frame_dot(&mut self.g, zero, b.r[i], a.r.map(|row| row[j]));
            }
            t[i] = frame_dot(&mut self.g, b.t[i], b.r[i], a.t);
        }
        let result = Xf { r, t };
        // Keep candidate offsets while building assemblies. Inverting the composed
        // placement later need not recover the original time-independent expression.
        let timed = |x: &Xf| x.r.iter().flatten().chain(&x.t).any(|&n| self.g.depends_on_t(n));
        if self.building.is_some() && timed(b) && !timed(a) {
            self.frame_offsets.insert((*b, result), *a);
            self.frame_steps.entry(result).or_insert((*b, *a));
        }
        result
    }

    /// Candidate static offset taking `base` to `target` (direct or chained through static steps).
    /// Only a hint: callers verify recomposition against the actual world placement.
    pub(crate) fn frame_offset(&mut self, base: &Xf, target: &Xf) -> Option<Xf> {
        if base == target {
            return Some(self.identity());
        }
        if let Some(&o) = self.frame_offsets.get(&(*base, *target)) {
            return Some(o);
        }
        let mut cur = *target;
        let mut chain = Vec::new();
        for _ in 0..16 {
            let &(parent, step) = self.frame_steps.get(&cur)?;
            chain.push(step);
            if parent == *base {
                let id = self.identity();
                let total = chain.into_iter().rev().fold(id, |acc, s| self.compose(&s, &acc));
                self.frame_offsets.insert((*base, *target), total);
                return Some(total);
            }
            cur = parent;
        }
        None
    }

    /// `placed` is `rest` carried by `drive` along `axis`. Two parts slid by one drive along one axis then name one
    /// moving frame, wherever each rests.
    pub(super) fn slid(&mut self, placed: &Xf, drive: NodeId, axis: [NodeId; 3], rest: &Xf) {
        let still = |g: &Graph, x: &Xf| !x.r.iter().flatten().chain(&x.t).any(|&n| g.depends_on_t(n));
        if self.g.depends_on_t(drive) && still(&self.g, rest) {
            let mut moving = self.identity();
            moving.t = axis.map(|a| self.g.frame_bin(BinOp::Mul, a, drive));
            if moving != *placed {
                self.frame_steps.entry(*placed).or_insert((moving, *rest));
            }
        }
    }

    /// The nearest moving frame both placements are fixed steps from: a hint, as [`Self::frame_offset`] is.
    pub(crate) fn common_drive(&self, a: &Xf, b: &Xf) -> Option<Xf> {
        let up = |x: &Xf| std::iter::successors(Some(*x), |x| self.frame_steps.get(x).map(|s| s.0)).take(16);
        up(a).find(|x| up(b).any(|y| y == *x))
    }

    pub(super) fn unit(&mut self, v: &[NodeId], at: &Sexp, what: &str, hint: &str, constructed: bool) -> R<(Vec<NodeId>, NodeId)> {
        if v.is_empty() {
            return Err(self.err_hint(at, format!("{what} is empty: it has no direction"), Some(hint.into())));
        }
        let g = &mut self.g;
        // Axis-aligned, the norm is the absolute component, even where its square underflows.
        let un = if constructed { Graph::un_real } else { Graph::un };
        let bin = if constructed { Graph::bin_real } else { Graph::bin };
        let mut nonzero = v.iter().copied().filter(|&a| g.constant_value(a) != Some(0.0));
        let single = nonzero.next().filter(|_| constructed && nonzero.next().is_none());
        let n2 = if let Some(a) = single {
            let length = un(g, UnOp::Abs, a);
            v.iter().fold(length, |n, &input| g.with_reads_of(n, input))
        } else {
            let sq: Vec<_> = v.iter().map(|&a| un(g, UnOp::Square, a)).collect();
            sq[1..].iter().fold(sq[0], |acc, &s| bin(g, BinOp::Add, acc, s))
        };
        if !self.g.depends_on_spatial(n2) {
            match self.g.as_const(n2) {
                Some(c) if c > 0.0 && c.is_finite() => {}
                Some(c) => {
                    let why = if c > 0.0 { "is too long to square in doubles" } else { "has zero length" };
                    return Err(self.err_hint(at, format!("{what} {why}: it has no direction"), Some(hint.into())));
                }
                None if self.conditions.iter().any(|c| c.len2 == n2) => {}
                None => {
                    let c = Condition { len2: n2, what: what.to_string(), site: self.form_at.clone(), at: self.err_hint(at, "", Some(hint.into())) };
                    self.conditions.push(c);
                }
            }
        }
        let g = &mut self.g;
        let n = if single.is_some() { n2 } else { un(g, UnOp::Sqrt, n2) };
        Ok((v.iter().map(|&a| bin(g, BinOp::Div, a, n)).collect(), n))
    }

    pub fn check_conditions(&self, ctx: &Ctx, motion: Option<(f64, f64)>, failed: &[usize], at_load: bool, of: Option<&[u32]>) -> R<()> {
        use ink_kernel::ranged::{Cmp, Comparison, ProofOptions, Status, value_span};
        if of.is_some() || (!self.claim_materials && motion.is_none() && ctx.p_spans.is_empty()) {
            self.check_magnitudes(ctx, motion, failed, at_load, of)?;
        }
        if self.conditions.is_empty() {
            return Ok(());
        }
        let read: Option<HashSet<u32>> = of.map(|r| self.g.reachable(r).into_iter().collect());
        for c in &self.conditions {
            let solves = self.solves_read(&[c.len2]);
            let on_t: Vec<usize> = solves.iter().copied().filter(|&i| self.solves[i].on_t).collect();
            let solved_on_t = !on_t.is_empty();
            let derived = solved_on_t && on_t.iter().all(|&i| self.solves[i].owns.iter().all(|&k| ctx.p_spans.is_derived(k as u32)));
            if read.as_ref().is_some_and(|r| !solved_on_t || !r.contains(&c.len2)) {
                continue;
            }
            let reads_t = solved_on_t || self.g.depends_on_t(c.len2);
            if solves.iter().any(|i| failed.contains(i)) || (at_load && reads_t) || (motion.is_some() && solved_on_t && !derived) {
                continue;
            }
            let ranged = self.g.depends_on(c.len2, |v| matches!(v, Var::Param(k) if ctx.p_spans.get(k).is_some()));
            let tape = Tape::new(&self.g, c.len2);
            let err = |message: String| InkError { message, ..c.at.clone() };
            let named = |t: f64, values: &[(usize, f64)]| -> String {
                let mut at: Vec<String> = values.iter().map(|&(k, v)| format!("{} = {v}", self.params[k].name)).collect();
                if reads_t && !values.iter().any(|&(k, _)| self.params[k].name == "t") {
                    at.insert(0, format!("t = {t}"));
                }
                if at.is_empty() { String::new() } else { format!(" at {}", at.join(", ")) }
            };
            let over = motion.filter(|_| reads_t);
            if let Some(span) = over {
                let opts = ProofOptions { res: None, finest: 0.0, depth: ink_kernel::scope::PARAM_SPLITS, tol: 0.0, boxes: ink_kernel::query::BOXES };
                let over = Ctx { t: ink_core::eval::span_mid(span), t_span: Some(span), ..ctx.clone() };
                let v = value_span(&tape, &over, [0.0; 3], Comparison::exact(Cmp::Gt, 0.0), &opts);
                let bounded = || {
                    v.range.1.is_finite()
                        || (0..256).all(|i| {
                            let piece = (span.0 + (span.1 - span.0) * i as f64 / 256.0, span.0 + (span.1 - span.0) * (i + 1) as f64 / 256.0);
                            let at = Ctx { t: ink_core::eval::span_mid(piece), t_span: Some(piece), ..over.clone() };
                            eval::eval_interval_scope(&tape, &at, [ink_core::interval::I::point(0.0); 3], None).hi.is_finite()
                        })
                };
                match (v.status, v.witness) {
                    (Status::Proven, _) if bounded() => {}
                    (Status::Disproven, Some((at, len2))) => {
                        let values: Vec<(usize, f64)> = at.params.iter().map(|&(k, x)| (k as usize, x)).collect();
                        return Err(err(format!(
                            "{} at {} has zero length{} (squared length {len2}), within t in [{}, {}]: it has no direction there",
                            c.what,
                            c.site,
                            named(at.t, &values),
                            span.0,
                            span.1
                        )));
                    }
                    _ => {
                        return Err(err(format!(
                            "{} at {} is not proven to have a length at every moment of t in [{}, {}]: a direction must have one at every moment",
                            c.what, c.site, span.0, span.1
                        )));
                    }
                }
            } else if ranged {
                let opts = ProofOptions { res: None, finest: 0.0, depth: ink_kernel::scope::PARAM_SPLITS, tol: 0.0, boxes: ink_kernel::query::BOXES };
                let v = value_span(&tape, ctx, [0.0; 3], Comparison::exact(Cmp::Gt, 0.0), &opts);
                let scope: Vec<String> = ctx
                    .p_spans
                    .iter()
                    .filter(|s| self.params_read(&[c.len2]).contains(&(s.k as usize)))
                    .map(|s| format!("{} in [{}, {}]", self.params[s.k as usize].name, s.span.0, s.span.1))
                    .collect();
                let scope = scope.join(", ");
                match (v.status, v.witness) {
                    (Status::Proven, _) if v.range.1.is_finite() => {}
                    (Status::Disproven, Some((at, len2))) => {
                        let values: Vec<(usize, f64)> = at.params.iter().map(|&(k, x)| (k as usize, x)).collect();
                        return Err(err(format!(
                            "{} at {} has zero length{} (squared length {len2}), within {scope}: it has no direction there",
                            c.what,
                            c.site,
                            named(at.t, &values)
                        )));
                    }
                    _ => {
                        return Err(err(format!(
                            "{} at {} is not proven to have a length over {scope} (its positive-length check is bounded within [{}, {}] there): a direction must have one at every value",
                            c.what, c.site, v.range.0, v.range.1
                        )));
                    }
                }
            } else {
                let len2 = ink_core::eval::eval_interval(&tape, ctx, [ink_core::interval::I::point(0.0); 3], None);
                if !(len2.lo > 0.0 && len2.hi.is_finite()) {
                    let values: Vec<(usize, f64)> = self.params_read(&[c.len2]).into_iter().map(|k| (k, ctx.params[k])).collect();
                    let why = if len2.hi == 0.0 {
                        "has zero length"
                    } else if !len2.hi.is_finite() {
                        "is too long to square in doubles"
                    } else {
                        "is not proven to have a nonzero length"
                    };
                    return Err(err(format!("{} at {} {why}{}: it has no direction", c.what, c.site, named(ctx.t, &values))));
                }
            }
        }
        Ok(())
    }

    pub(super) fn rotation(&mut self, axis: [NodeId; 3], deg: NodeId, at: &Sexp) -> R<Xf> {
        if let Some(m) = axis_swap(axis.map(|a| self.g.as_const(a)), self.g.as_const(deg)) {
            let r = m.map(|row| row.map(|e| self.g.constant(e)));
            let z = self.g.constant(0.0);
            return Ok(Xf { r, t: [z, z, z] });
        }
        let hint = "(rot ax ay az deg) turns about the axis (ax, ay, az), which needs a nonzero length. If it reads a param or t, keep it nonzero over their ranges";
        let (u, _) = self.unit(&axis, at, &format!("the axis of {at}"), hint, true)?;
        let g = &mut self.g;
        let [s, c] = turn_sin_cos(g, deg);
        let one = g.constant(1.0);
        let omc = g.frame_bin(BinOp::Sub, one, c);
        // Rodrigues, diagonal as u_i^2 + c (1 - u_i^2): exactly 1 along a constant axis, reading no angle.
        let mut r = [[0; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                let uu = g.frame_bin(BinOp::Mul, u[i], u[j]);
                let mut e;
                if i == j {
                    let rest = g.frame_bin(BinOp::Sub, one, uu);
                    let cr = g.frame_bin(BinOp::Mul, c, rest);
                    e = g.frame_bin(BinOp::Add, uu, cr);
                } else {
                    e = g.frame_bin(BinOp::Mul, omc, uu);
                    let kk = 3 - i - j;
                    let sign = if (i + 1) % 3 == j { -1.0 } else { 1.0 };
                    let sgn = g.constant(sign);
                    let su = g.frame_bin(BinOp::Mul, s, u[kk]);
                    let term = g.frame_bin(BinOp::Mul, sgn, su);
                    e = g.frame_bin(BinOp::Add, e, term);
                }
                r[i][j] = e;
            }
        }
        let z = g.constant(0.0);
        Ok(Xf { r, t: [z, z, z] })
    }

    pub(super) fn eval_at(&mut self, steps: &[Sexp], env: &mut Env) -> R<(Xf, Arc<[(usize, String)]>)> {
        let usage =
            "usage: (at step ...) with steps (move dx dy dz) (rot-x deg) (rot-y deg) (rot-z deg) (rot ax ay az deg) (mirror-x) (mirror-y) (mirror-z) or a frame, applied in order";
        let (mut xf, mut on): (Xf, Arc<[(usize, String)]>) = (self.identity(), Arc::from([]));
        for step in steps {
            // Steps after a frame act in the outer coordinates, unlike its local offsets.
            if !on.is_empty() {
                on = crate::value::with_outer(&on, self.asm_depth);
            }
            let head = step.list().and_then(|l| l.first()).and_then(|h| h.sym()).unwrap_or("");
            let s = if matches!(head, "mirror-x" | "mirror-y" | "mirror-z") {
                let sp = step.list().unwrap();
                if sp.len() != 1 {
                    return Err(self.err_hint(step, format!("the step '{head}' takes no arguments, got {}", sp.len() - 1), Some(usage.into())));
                }
                let mut m = self.identity();
                let axis = match head {
                    "mirror-x" => 0,
                    "mirror-y" => 1,
                    _ => 2,
                };
                m.r[axis][axis] = self.g.constant(-1.0);
                m
            } else if matches!(head, "move" | "rot-x" | "rot-y" | "rot-z" | "rot") {
                let sp = step.list().unwrap();
                let ps = match head {
                    "move" => "dx dy dz",
                    "rot" => "ax ay az deg",
                    _ => "deg",
                };
                if sp.len() - 1 != ps.split(' ').count() {
                    let hint =
                        if head == "move" && sp.len() - 1 == 2 { format!("(move dx dy dz) needs dz even in 2D (use 0), e.g. (at (move dx dy 0)); {usage}") } else { usage.into() };
                    return Err(self.err_hint(step, format!("the step '{head}' takes {} number(s) ({ps}), got {}", ps.split(' ').count(), sp.len() - 1), Some(hint)));
                }
                let mut nums = Vec::new();
                let since = self.g.nodes.len();
                for (k, a) in sp[1..].iter().enumerate() {
                    let mut v = self.strictly(|me| me.eval(a, env))?;
                    match head {
                        "move" => self.fits(&mut v, a, Quantity::Length, "move")?,
                        "rot" if k < 3 => {}
                        _ => self.fits(&mut v, a, Quantity::Angle, head)?,
                    }
                    nums.push(self.as_field(v, a)?);
                }
                self.g.read_as_numbers(&nums, since);
                let (z, o) = (self.g.constant(0.0), self.g.constant(1.0));
                match (head, nums.as_slice()) {
                    ("move", [dx, dy, dz]) => {
                        let mut m = self.identity();
                        m.t = [*dx, *dy, *dz];
                        m
                    }
                    ("rot-x", [d]) => self.rotation([o, z, z], *d, step)?,
                    ("rot-y", [d]) => self.rotation([z, o, z], *d, step)?,
                    ("rot-z", [d]) => self.rotation([z, z, o], *d, step)?,
                    ("rot", [ax, ay, az, d]) => self.rotation([*ax, *ay, *az], *d, step)?,
                    _ => unreachable!("counted above"),
                }
            } else {
                match self.eval(step, env).map_err(|err| self.misplaced(err, step, usage))? {
                    Value::Frame(f, rests) => {
                        on = rests_both(&on, &rests);
                        f
                    }
                    other => return Err(self.err_hint(step, format!("bad placement step: a {}, not a step or a frame", other.kind()), Some(usage.into()))),
                }
            };
            xf = self.compose(&xf, &s);
        }
        Ok((xf, on))
    }

    pub(super) fn eval_axes(&mut self, e: &Sexp, args: &[Sexp], env: &mut Env) -> R<Xf> {
        let usage = "usage: (axes (origin ox oy oz) (x xx xy xz) (z zx zy zz)): the frame at origin with those directions, as ink check prints one \
                     (each clause 3 numbers or a vec of 3); z keeps its direction, x is made square to it, y is z cross x";
        let mut got: [Option<[NodeId; 3]>; 3] = [None; 3];
        let since = self.g.nodes.len();
        for a in args {
            let (k, nums) = match a.list() {
                Some([k, nums @ ..]) => (k.sym().unwrap_or(""), nums),
                _ => ("", &[][..]),
            };
            let Some(slot) = ["origin", "x", "z"].iter().position(|&n| n == k) else {
                let why = if k == "y" { "(axes ...) takes no y: it is z cross x".to_string() } else { format!("bad clause {a} of (axes ...)") };
                return Err(self.err_hint(a, why, Some(usage.into())));
            };
            let v = match nums {
                [v] => self.strictly(|me| me.fields(v, env))?,
                _ => self.strictly(|me| nums.iter().map(|n| me.field(n, env)).collect::<R<Vec<_>>>())?,
            };
            self.g.read_as_numbers(&v, since);
            if got[slot].is_some() || v.len() != 3 {
                let why = if v.len() != 3 { format!("({k} ...) takes 3 numbers or a vec of 3") } else { format!("({k} ...) is given twice") };
                return Err(self.err_hint(a, why, Some(usage.into())));
            }
            got[slot] = Some([v[0], v[1], v[2]]);
        }
        let [Some(o), Some(x), Some(z)] = got else { return Err(self.err_hint(e, "(axes ...) needs origin, x and z", Some(usage.into()))) };
        // Cross before normalizing z: a rounded projection along z can swamp a thin perpendicular component.
        let cross = |g: &mut Graph, a: &[NodeId], b: &[NodeId]| -> [NodeId; 3] {
            std::array::from_fn(|i| {
                let (j, k) = ((i + 1) % 3, (i + 2) % 3);
                let (p, q) = (g.bin_real(BinOp::Mul, a[j], b[k]), g.bin_real(BinOp::Mul, a[k], b[j]));
                g.bin_real(BinOp::Sub, p, q)
            })
        };
        let axial = |g: &mut Graph, v: [NodeId; 3]| {
            let mut components = v.iter().filter(|&&a| g.as_const(a) != Some(0.0));
            match components.next().and_then(|&a| g.as_const(a)) {
                Some(c) if c.is_finite() && components.next().is_none() => v.map(|a| if g.as_const(a) == Some(0.0) { a } else { g.constant(c.signum()) }),
                _ => v,
            }
        };
        let x = axial(&mut self.g, x);
        let z = axial(&mut self.g, z);
        let normal = cross(&mut self.g, &z, &x);
        let (z, nz) =
            self.unit(&z, e, &format!("the z of {e}"), "z is the frame's normal, which needs a nonzero length. If it reads a param or t, keep it nonzero over their ranges", true)?;
        let (y, ny) =
            self.unit(&normal, e, &format!("the x of {e}, square to its z,"), "x must not be parallel to z: x is made square to z, and of an x along z nothing is left", true)?;
        let x = cross(&mut self.g, &y, &z);
        let r = std::array::from_fn(|i| [x[i], y[i], z[i]]);
        self.axes_lengths.insert(r, [nz, ny]);
        Ok(Xf { r, t: o })
    }

    pub(crate) fn isometry_over(&self, xf: &Xf, scope: &Ctx) -> bool {
        use ink_kernel::rigid::finite_over;
        // axes constructs Y = unit(Z cross X), Z' = unit(Z), X' = Y cross Z'
        // in real arithmetic. The cross products give a proper orthonormal basis
        // wherever both divisors are positive and finite, even when they vary.
        if let Some(lengths) = self.axes_lengths.get(&xf.r) {
            return finite_over(&self.g, xf.r.iter().flatten().chain(&xf.t), scope)
                && lengths.iter().all(|&n| {
                    let len = eval::eval_interval_scope(&Tape::new(&self.g, n), scope, [ink_core::interval::I::ENTIRE; 3], None);
                    len.lo > 0.0 && len.hi.is_finite()
                });
        }
        xf.preserves_distances(&self.g, scope)
    }

    pub fn to_world(&mut self, v: &Value, xf: &Xf) -> Value {
        let map = self.inverse_map(xf);
        let w = self.placed_value(v, xf, &map);
        if let (Value::Field(local, _), Value::Field(world, _)) = (v, &w) {
            self.record_placed(*world, *local, xf);
        }
        w
    }

    pub(super) fn record_placed(&mut self, world: NodeId, local: NodeId, at: &Xf) {
        if world != local {
            self.placed.insert(world, Placed { shape: local, at: *at });
            self.record_placed_xf(local, at, world);
        }
    }

    pub(super) fn placed_value(&mut self, v: &Value, xf: &Xf, map: &[(Var, NodeId)]) -> Value {
        match v {
            Value::Point(p) => Value::Point(std::array::from_fn(|i| frame_dot(&mut self.g, xf.t[i], xf.r[i], *p))),
            Value::Vec(items) => Value::list(items.iter().map(|i| self.placed_value(i, xf, map)).collect()),
            other => self.warp_value(other, map),
        }
    }

    pub(crate) fn inverse_map(&mut self, xf: &Xf) -> Vec<(Var, NodeId)> {
        let p = [self.g.var(Var::X), self.g.var(Var::Y), self.g.var(Var::Z)];
        let d: Vec<NodeId> = (0..3).map(|j| self.g.sub(p[j], xf.t[j])).collect();
        let mut out = Vec::new();
        for (i, var) in [Var::X, Var::Y, Var::Z].into_iter().enumerate() {
            let mut acc = self.g.constant(0.0);
            for j in 0..3 {
                let m = self.g.mul(xf.r[j][i], d[j]);
                acc = self.g.add(acc, m);
            }
            out.push((var, acc));
        }
        out
    }

    pub(super) fn named_in(&mut self, f: NodeId, name: &str) -> Vec<NodeId> {
        self.g
            .pieces(&[f])
            .into_iter()
            .filter_map(|n| match self.g.nodes[n as usize] {
                crate::graph::Node::Tag(t, a) if self.g.tag_names[t as usize] == name => Some(self.g.with_reads_of(a, f)),
                _ => None,
            })
            .collect()
    }

    pub(super) fn named_in_all(&self, f: NodeId) -> Vec<&str> {
        let mut names: Vec<&str> = self
            .g
            .pieces(&[f])
            .into_iter()
            .filter_map(|n| match self.g.nodes[n as usize] {
                crate::graph::Node::Tag(t, _) => Some(self.g.tag_names[t as usize].as_str()),
                _ => None,
            })
            .collect();
        names.sort_unstable();
        names.dedup();
        names
    }

    pub(super) fn warp_value(&mut self, v: &Value, map: &[(Var, NodeId)]) -> Value {
        match v {
            Value::Field(f, said) => Value::Field(self.g.subst(*f, map), said.clone()),
            Value::Vec(items) => Value::list(items.iter().map(|i| self.warp_value(i, map)).collect()),
            other => other.clone(),
        }
    }
}

pub(crate) fn axis_swap(axis: [Option<f64>; 3], deg: Option<f64>) -> Option<[[f64; 3]; 3]> {
    let (axis, deg) = (axis.map(|a| a.filter(|a| a.is_finite())), deg.filter(|d| d.is_finite())?);
    let a = [axis[0]?, axis[1]?, axis[2]?];
    let magnitude = a.iter().map(|c| c.abs()).find(|&c| c > 0.0)?;
    if a.iter().any(|c| c.abs() != 0.0 && c.abs() != magnitude) {
        return None;
    }
    let s = a.map(|c| if c == 0.0 { 0.0 } else { c.signum() });
    let n = s.iter().filter(|&&c| c != 0.0).count();
    let step = [90.0, 180.0, 120.0][n - 1];
    let r = deg % 360.0;
    if r % step != 0.0 {
        return None;
    }
    let k = ((r / step) as i64).rem_euclid((360.0 / step) as i64);
    let (c, sn) = match (n, k) {
        (_, 0) => (1.0, 0.0),
        (1, 1) => (0.0, 1.0),
        (1, 2) | (2, 1) => (-1.0, 0.0),
        (1, 3) => (0.0, -1.0),
        (3, 1) => (-0.5, 1.5),
        (3, 2) => (-0.5, -1.5),
        _ => unreachable!("k is below 360 / step"),
    };
    let nf = n as f64;
    let (along, across) = ((1.0 - c) / nf, sn / nf);
    let cross = |i: usize, j: usize| {
        if i == j {
            0.0
        } else if (i + 1) % 3 == j {
            -s[3 - i - j]
        } else {
            s[3 - i - j]
        }
    };
    let m: [[f64; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|j| if i == j { c } else { 0.0 } + along * s[i] * s[j] + across * cross(i, j)));
    m.iter().flatten().all(|e| [0.0, 1.0, -1.0].contains(e)).then_some(m.map(|row| row.map(|e| if e == 0.0 { 0.0 } else { e })))
}
