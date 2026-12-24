use super::*;

fn print_slope(g: &mut Graph, angle: NodeId) -> NodeId {
    let one = g.constant(1.0);
    let angle = g.real(angle);
    let degrees = g.constant(45.0);
    let offset = g.sub(angle, degrees);
    let offset = g.un(UnOp::Abs, offset);
    let other = g.neg(offset);
    let radians = g.un(UnOp::Rad, angle);
    let tangent = g.un(UnOp::Tan, radians);
    g.select(other, tangent, one)
}

impl Doc {
    pub(super) fn eval_warp(&mut self, e: &Sexp, args: &[Sexp], env: &mut Env) -> R<Value> {
        if args.len() != 4 && args.len() != 5 {
            return Err(self.err(e, "usage: (warp expr fx fy fz [ft])"));
        }
        let v = self.eval(&args[0], env)?;
        let mut map = Vec::new();
        for (var, a) in [Var::X, Var::Y, Var::Z, Var::T].into_iter().zip(&args[1..]) {
            map.push((var, self.field(a, env)?));
        }
        // A warp gives where points are read from; its inverse is unsound under rounding (singular, yet a nonzero rounded determinant).
        if has_point(&v) {
            return Err(self.err_hint(
                e,
                "a warp moves a shape, not a point (probe): it says where the shape is read from, and a point would need its inverse",
                Some("put a point at a frame, which moves it forward: (place (probe x y z) (at (move dx dy dz) (rot-z deg)))".into()),
            ));
        }
        if args.len() == 5 && !self.ext.is_empty() {
            estimate::retime(self, e, &v, &mut map)?;
        }
        let warped = self.mapped(&v, "warp", e, &mut |d, v| d.warp_value(v, &map))?;
        if let (Value::Field(f, _), Value::Field(w, _)) = (&v, &warped)
            && f != w
        {
            self.warped.push((*f, *w));
            if let [(_, fx), (_, fy), (_, fz)] = map[..] {
                self.warps.entry(*w).or_insert((*f, [fx, fy, fz]));
            }
            self.record_warp(*f, &map, *w);
        }
        Ok(warped)
    }

    pub(super) fn eval_tag(&mut self, e: &Sexp, args: &[Sexp], env: &mut Env) -> R<Value> {
        let usage = "usage: (tag name field [opaque]) names a construction for provenance (faces); the name is a symbol, a string, \
                     or an expression giving a string; opaque: points under it report this name only, not the names inside";
        let (n, f, opaque) = match args {
            [n, f] => (n, f, false),
            [n, f, o] if o.sym() == Some("opaque") => (n, f, true),
            _ => return Err(self.err_hint(e, "bad tag", Some(usage.into()))),
        };
        let name = match &n.k {
            SK::Sym(s) | SK::Str(s) => s.clone(),
            SK::List(_) => match self.eval(n, env)? {
                Value::Str(s) => s,
                other => return Err(self.err_hint(n, format!("a tag name must be a string, not a {}", other.kind()), Some(usage.into()))),
            },
            _ => return Err(self.err_hint(n, "tag name must be a name or string", Some(usage.into()))),
        };
        let v = self.eval(f, env)?;
        let said = if let Value::Field(_, s) = &v { s.clone() } else { None };
        let f = self.as_field(v, f)?;
        let out = if opaque { self.g.tag_opaque(&name, f) } else { self.g.tag(&name, f) };
        self.record_tag(&name, opaque, f, out);
        Ok(Value::Field(out, said))
    }

    pub(super) fn eval_attr_of(&mut self, e: &Sexp, args: &[Sexp]) -> R<Value> {
        let usage = "usage: (attr-of PATH NAME): the attribute NAME of the body placed at PATH (or the body PATH), as the body writes it: a record, string or number";
        let [p, k] = args else { return Err(self.err_hint(e, "wrong arguments", Some(usage.into()))) };
        let k = self.name_of(k)?;
        let (path, items) = self.scoped_items(&self.name_of(p)?).map_err(|m| self.err(p, m))?;
        let [it] = items.as_slice() else {
            return Err(self.err_hint(p, format!("'{path}' places {} bodies; (attr-of PATH NAME) reads one", items.len()), Some(usage.into())));
        };
        let body = it.instance.as_ref().map_or(path.clone(), |(b, _)| b.clone());
        let attrs = self.placed_attrs(it);
        match attrs.iter().find(|(n, _)| *n == k) {
            Some((_, v)) => Ok(v.clone()),
            None => {
                let names: Vec<&str> = attrs.iter().map(|(n, _)| n.as_str()).collect();
                Err(self.err_hint(p, format!("body '{body}' (at '{path}') has no attribute '{k}'"), Some(format!("its attributes: {}", names.join(", ")))))
            }
        }
    }

    pub(super) fn eval_attr(&mut self, e: &Sexp, args: &[Sexp]) -> R<Value> {
        let usage = "(attr NAME) is an attribute of the body being integrated (its own, else its material's), placed with it: it is read in the fields of an \
                     integral or mean claim over a body, an assembly or an instance path, e.g. (mean root z (weight (attr density)) < 80)";
        let [k] = args else { return Err(self.err_hint(e, "usage: (attr NAME)", Some(usage.into()))) };
        let k = self.name_of(k)?;
        let Some((label, attrs)) = self.integrand_of.clone() else { return Err(self.err_hint(e, "(attr NAME) outside an integrand", Some(usage.into()))) };
        let attrs = match attrs {
            Ok(attrs) => attrs,
            Err(why) => return Err(self.err_hint(e, format!("the target {label} {why}"), Some(usage.into()))),
        };
        match materials::required(&mut self.g, &label, &attrs, &k) {
            Ok(f) => {
                self.want(&[f]);
                Ok(Value::Field(f, None))
            }
            Err(m) => Err(self.err_hint(e, m.message, m.hint)),
        }
    }

    fn eval_print_base(&mut self, f: &Sexp, bed_arg: &Sexp, angle: &Sexp, h: &Sexp, env: &mut Env) -> R<(NodeId, NodeId, NodeId, NodeId)> {
        let (shape, bed, angle, height) = (self.field(f, env)?, self.field(bed_arg, env)?, self.field(angle, env)?, self.field(h, env)?);
        if self.g.depends_on_spatial(bed) {
            return Err(self.err(bed_arg, "bed height must not depend on position (x, y, z)"));
        }
        let slope = print_slope(&mut self.g, angle);
        Ok((shape, bed, slope, height))
    }

    pub(super) fn eval_print_overhang(&mut self, e: &Sexp, args: &[Sexp], env: &mut Env) -> R<Value> {
        let [f, bed_arg, angle, h] = args else { return Err(self.err(e, "usage: (print-overhang FIELD BED ANGLE HEIGHT)")) };
        let (shape, bed, slope, height) = self.eval_print_base(f, bed_arg, angle, h, env)?;
        Ok(Value::Print(PrintRegion { shape, region: None, exclude: None, bed, slope, height, bridge: None }))
    }

    pub(super) fn eval_print_bridge(&mut self, e: &Sexp, args: &[Sexp], env: &mut Env) -> R<Value> {
        let usage = "usage: (print-bridge FIELD BED ANGLE HEIGHT LIMIT STEP DIRS SURE), DIRS a vec of (vec dx dy)";
        let [f, bed_arg, angle, height, span, step, dirs, sure] = args else { return Err(self.err(e, usage)) };
        let (shape, bed, slope, height) = self.eval_print_base(f, bed_arg, angle, height, env)?;
        let (span, step) = (self.field(span, env)?, self.field(step, env)?);
        let sure_n = self.field(sure, env)?;
        let fail_on_unbridged = self.g.as_const(sure_n).ok_or_else(|| self.err(sure, usage))? > 0.0;
        let Value::Vec(list) = self.eval(dirs, env)? else { return Err(self.err(dirs, usage)) };
        let mut along = Vec::new();
        for d in list.iter() {
            let Value::Vec(xy) = d else { return Err(self.err(dirs, usage)) };
            let [x, y] = &xy[..] else { return Err(self.err(dirs, usage)) };
            along.push([self.as_field(x.clone(), dirs)?, self.as_field(y.clone(), dirs)?]);
        }
        Ok(Value::Print(PrintRegion { shape, region: None, exclude: None, bed, slope, height, bridge: Some(BridgeRegion { dirs: along, span, step, fail_on_unbridged }) }))
    }

    pub(super) fn eval_ranged(&mut self, e: &Sexp, args: &[Sexp], env: &mut Env) -> R<Value> {
        let usage = "usage: (ranged lo hi [at]): a new variable, which every claim reading it ranges over [lo, hi] (a range of the question: \
                     how far a tool is withdrawn, how far a view looks), and no run pins (--nominal, --param); at (lo if not given) where nothing ranges (eval, mesh, view)";
        if !(2..=3).contains(&args.len()) {
            return Err(self.err_hint(e, "bad ranged", Some(usage.into())));
        }
        let ends = args.iter().map(|x| self.eval(x, env)).collect::<R<Vec<_>>>()?;
        let said = self.one_said("ranged", &ends, e)?;
        let end = |i: usize| -> R<f64> {
            let f = self.as_field(ends[i].clone(), &args[i])?;
            self.g.as_const(f).filter(|v| v.is_finite()).ok_or_else(|| self.err_hint(&args[i], "a range's ends are constant finite numbers", Some(usage.into())))
        };
        let (lo, hi) = (end(0)?, end(1)?);
        let at = if args.len() == 3 { end(2)? } else { lo };
        if !(lo <= at && at <= hi) {
            return Err(self.err_hint(e, format!("(ranged {lo} {hi} {at}) needs lo <= at <= hi"), Some(usage.into())));
        }
        let base = &self.form_name;
        let name = (0..).map(|i| format!("{base} {i}")).find(|n| !self.ranged.iter().any(|r| self.params[r.0].name == *n)).unwrap();
        let said = self.param_given(&name, at, said, e)?;
        self.add_param(Param { name, default: at, tol: None });
        self.ranged.push((self.params.len() - 1, (lo, hi)));
        if let Some(s) = said.clone() {
            self.param_said.insert(self.params.len() - 1, s);
        }
        Ok(Value::Field(self.g.var(Var::Param(self.params.len() as u32 - 1)), said))
    }

    pub(super) fn eval_met_by(&mut self, e: &Sexp, args: &[Sexp]) -> R<Value> {
        let usage = "usage: (met-by PATH): the name of the frame the instance PATH was placed by (its CFRAME, met face to face with WHERE)";
        let [p] = args else { return Err(self.err_hint(e, "wrong arguments", Some(usage.into()))) };
        let path = self.path_of(p)?;
        self.items(&path).map_err(|m| self.err(p, m))?;
        let (parent, name) = path.rsplit_once('/').ok_or_else(|| self.err_hint(p, format!("'{path}' is no instance path"), Some(usage.into())))?;
        let parent = self.placement(parent).map(|(_, child)| child);
        let met = parent.as_deref().and_then(|a| self.assembly(a)).and_then(|a| a.instances.iter().find(|i| i.name == name)).map(|i| i.met.clone());
        match met {
            Some(Some(n)) => Ok(Value::Str(n)),
            Some(None) => Err(self.err_hint(p, format!("'{path}' is placed by no frame of its own (no CFRAME)"), Some(usage.into()))),
            None => Err(self.err_hint(p, format!("'{path}' is no instance path"), Some(usage.into()))),
        }
    }

    pub(super) fn eval_frame_of(&mut self, e: &Sexp, args: &[Sexp], env: &mut Env) -> R<Value> {
        let usage = "usage: (frame-of PATH [NAME] [STEP ...]): the frame NAME declared by the body or assembly PATH ends at, placed (NAME omitted: PATH's placement), with optional local (at ...) steps applied in that frame";
        let Some((p, rest)) = args.split_first() else {
            return Err(self.err_hint(e, "wrong arguments", Some(usage.into())));
        };
        let (n, steps) = match rest.split_first() {
            Some((first, tail)) if first.sym().is_some() => (Some(self.name_of(first)?), tail),
            _ => (None, rest),
        };
        let path = self.name_of(p)?;
        let (base, base_on) = self.frame_of(&path, n.as_deref()).map_err(|m| self.err(e, m))?;
        if steps.is_empty() {
            return Ok(Value::Frame(base, base_on));
        }
        let (step_xf, step_on) = self.eval_at(steps, env)?;
        let xf = self.compose(&step_xf, &base);
        let on = rests_both(&base_on, &step_on);
        let on = if step_on.is_empty() { on } else { crate::value::with_outer(&on, self.asm_depth) };
        Ok(Value::Frame(xf, on))
    }

    pub(super) fn eval_shape_of(&mut self, e: &Sexp, args: &[Sexp], env: &mut Env) -> R<Value> {
        let usage = "usage: (shape-of name-or-path [construction | (except PATH ...)]): an instance's world field, that of a named construction inside it, or its parts but those under each PATH; a (for var list PATH ...) among them repeats its paths";
        let except = match args {
            [_, n] => n.list().filter(|l| l.first().and_then(|w| w.sym()) == Some("except")).map(|l| l[1..].to_vec()),
            _ => None,
        };
        let except = match except {
            Some(left) => Some(self.expand_for_in(&left, env)?),
            None => None,
        };
        let (p, part) = match args {
            [p] => (p, None),
            [p, _] if except.is_some() => (p, None),
            [p, n] => (p, Some(self.name_of(n)?)),
            _ => return Err(self.err_hint(e, "wrong arguments", Some(usage.into()))),
        };
        let key = (self.scope, self.name_of(p)?);
        if part.is_none()
            && except.is_none()
            && let Some(&f) = self.shape_of.get(&key)
        {
            return Ok(Value::Field(f, None));
        }
        let (path, mut items) = self.scoped_items(&key.1).map_err(|m| self.err(p, m))?;
        if let Some(left) = &except {
            if left.is_empty() {
                return Err(self.err_hint(e, "(except) names no path", Some(usage.into())));
            }
            let under = |label: &str, out: &str| label == out || label.strip_prefix(out).is_some_and(|r| r.starts_with('/'));
            let mut outs: Vec<String> = Vec::new();
            for x in left {
                let out = self.path_of(x)?;
                if let Some(o) = outs.iter().find(|o| under(&out, o) || under(o, &out)) {
                    let what = if *o == out {
                        "is named twice".to_string()
                    } else if under(&out, o) {
                        format!("is under '{o}', already left out")
                    } else {
                        format!("holds '{o}', named too")
                    };
                    return Err(self.err_hint(x, format!("(except ...): '{out}' {what}"), Some("name each part, or the assembly holding it, once".into())));
                }
                if !items.iter().any(|it| under(&it.label, &out)) {
                    let hint = format!("a path from '{path}' down to a part it places, as {}", items.first().map_or("root/part", |it| it.label.as_str()));
                    return Err(self.err_hint(x, format!("'{out}' names no part of '{path}'"), Some(hint)));
                }
                outs.push(out);
            }
            items.retain(|it| !outs.iter().any(|o| under(&it.label, o)));
            if items.is_empty() {
                return Err(self.err_hint(e, format!("(except ...) leaves no part of '{path}'"), Some("a claim against nothing holds whatever it asks: leave out less".into())));
            }
        }
        let mut shapes = Vec::new();
        for it in &items {
            let Some(part) = &part else {
                shapes.push(self.placed_field(it));
                continue;
            };
            let Some((body, xf)) = it.instance.clone() else { return Err(self.err(p, format!("'{path}' is not a body or an instance"))) };
            let local = self.body(&body).unwrap().shape;
            let found = self.construction_names(part).iter().map(|n| self.named_in(local, n)).find(|f| !f.is_empty()).unwrap_or_default();
            if found.is_empty() {
                let names = self.named_in_all(local);
                return Err(self.err_hint(p, format!("body '{body}' has no piece built as (tag {part} ...)"), Some(format!("its pieces: {}", names.join(", ")))));
            }
            let f = self.reduce(BinOp::Min, &found);
            self.record_union_nodes(&found, f);
            let f = match self.g.nodes[local as usize] {
                crate::graph::Node::Tag(t, _) => {
                    let name = self.g.tag_names[t as usize].clone();
                    let tagged = self.g.tag(&name, f);
                    self.record_transparent(f, tagged);
                    tagged
                }
                _ => f,
            };
            let map = self.inverse_map(&xf);
            let world = self.g.subst(f, &map);
            self.record_placed(world, f, &xf);
            self.placed_labels.entry(world).or_insert_with(|| it.label.clone());
            shapes.push(world);
        }
        let f = self.reduce(BinOp::Min, &shapes);
        self.record_union_nodes(&shapes, f);
        if part.is_none() && except.is_none() {
            self.shape_of.insert(key, f);
        }
        Ok(Value::Field(f, None))
    }
}
