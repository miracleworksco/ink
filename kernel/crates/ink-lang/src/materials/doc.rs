use super::measure::{KeptShare, KnownBody};
use super::published::PublishedMass;
use super::*;
use std::sync::Arc;

impl Doc {
    /// A body's own `(attr mass M)` at the configuration it is published for, when `rho` is its
    /// derived `{body}.mass-density` and neither `mass` nor the shape's unfixed params vary or are ranged.
    pub fn own_published_mass(&self, ctx: &ink_core::eval::Ctx, it: &Item, attrs: &[(String, Value)], rho: NodeId) -> Option<f64> {
        let ink_core::graph::Node::Var(Var::Param(k)) = self.g.nodes[rho as usize] else { return None };
        let (name, _) = it.instance.as_ref()?;
        let mass = attrs.iter().find_map(|(a, x)| match x {
            Value::Field(f, _) if a == "mass" => Some(*f),
            _ => None,
        })?;
        if self.body(name)?.shape != it.shape || self.params[k as usize].name != format!("{name}.mass-density") || self.g.depends_on(mass, |x| x == Var::T) {
            return None;
        }
        let given: Vec<(usize, f64)> = match attrs.iter().find(|(a, _)| a == "mass-params") {
            None => Vec::new(),
            Some((_, Value::Data(g))) => {
                let pairs = g.value().as_object()?.iter().map(|(n, x)| Some((self.params.iter().position(|p| p.name == *n).or_else(|| self.param_index(n))?, x.as_f64()?)));
                pairs.collect::<Option<_>>()?
            }
            Some(_) => return None,
        };
        let follows = self.params_read(&[mass]);
        let ranged = |p: usize| ctx.p_spans.get(p as u32).is_some();
        if follows.iter().any(|&p| ranged(p)) {
            return None;
        }
        for p in self.params_read(&[it.shape]).into_iter().filter(|p| !follows.contains(p) && !self.solves.iter().any(|s| s.owns.contains(p))) {
            let published = given.iter().rev().find(|g| g.0 == p).map_or(self.params[p].default, |g| g.1);
            if ctx.params[p] != published || ranged(p) {
                return None;
            }
        }
        let m = self.scalar(mass, ctx);
        (m.is_finite() && m > 0.0).then_some(m)
    }

    pub fn named(&self, it: &Item) -> String {
        match it.instance.as_ref().and_then(|(b, _)| self.body(b)) {
            Some(b) if *b.file != *self.file => format!("'{}' (body '{}' in {})", it.label, b.name, b.file),
            Some(b) if b.name != it.label => format!("'{}' (body '{}')", it.label, b.name),
            _ => format!("'{}'", it.label),
        }
    }

    pub(crate) fn published_mass(&mut self, at: &Sexp, name: &str, of: Option<&str>, shape: NodeId, attrs: &mut Vec<(String, Value)>) -> R<()> {
        let Some((_, mass)) = attrs.iter().find(|(k, _)| k == "mass") else { return Ok(()) };
        if let Some(draw) = &mut self.drawing {
            draw.deferred_mass = true;
            return Ok(());
        }
        let mass = self.total_mass(at, mass)?;
        if has_density(attrs) {
            return Err(self.err_hint(
                at,
                "attr mass defines density, so it cannot accompany a density or a material with density",
                Some("for a solid with a known material, keep material density and compare its measured mass with the published mass".into()),
            ));
        }
        let defined = of.and_then(|d| self.body(d)).map(|b| {
            let get = |k: &str| b.attrs.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone());
            (get("mass"), get("density"))
        });
        if let Some((Some(Value::Field(m, _)), Some(density))) = defined
            && m == mass
        {
            attrs.push(("density".into(), density));
            return Ok(());
        }
        let config = self.published_config(at, attrs.iter().find(|(k, _)| k == "mass-params").map(|(_, v)| v))?;
        let k = self.publish(at, name, format!("published mass of '{name}' over its volume"), mass, vec![(shape, 1.0)], Vec::new(), config, None)?;
        attrs.push(("density".into(), Value::Field(self.g.var(Var::Param(k as u32)), Some(self.worked_density(at)))));
        Ok(())
    }

    pub(crate) fn weighed_as_defined(&self, mut body: Body) -> Body {
        let Some(def) = body.of.as_deref().and_then(|d| self.body(d)) else { return body };
        if has_density(&body.attrs) || body.attrs.iter().any(|(k, _)| k == "mass") {
            return body;
        }
        if let Some((_, rho)) = def.attrs.iter().find(|(k, _)| k == "density") {
            give_density(&mut body, rho.clone());
        }
        body
    }

    pub(crate) fn assembly_mass(&mut self, at: &Sexp, asm: &str, mass: &Value, params: Option<&Value>) -> R<()> {
        if let Some(draw) = &mut self.drawing {
            draw.deferred_mass = true;
            return Ok(());
        }
        let mass = self.total_mass(at, mass)?;
        let mut placed: Vec<(String, f64)> = Vec::new();
        self.count_placed(at, asm, &mut placed)?;
        let (mut shared, mut own, mut names) = (Vec::new(), Vec::new(), Vec::new());
        for (b, n) in placed {
            let (shape, attrs) = self.body(&b).map(|x| (x.shape, x.attrs.clone())).unwrap();
            match attr(&mut self.g, &format!("'{b}'"), &attrs, "density").map_err(|e| self.err(at, e.message))? {
                Some(rho) => own.push((shape, rho, n)),
                None => {
                    shared.push((shape, n));
                    names.push(b);
                }
            }
        }
        if shared.is_empty() {
            let w = format!("{}:{}: the (attr mass ...) of assembly '{asm}' {UNUSED_MASS}. Remove it, or the density of the bodies it should weigh", self.file, at.line);
            self.warn_once(w);
            self.keep_mass(asm, AssemblyMass { mass, density: None });
            return Ok(());
        }
        let config = self.published_config(at, params)?;
        let what = match own.is_empty() {
            true => format!("published mass of '{asm}' over its bodies' volume"),
            false => format!("published mass of '{asm}', less what its bodies with a density of their own weigh, over the others' volume"),
        };
        let deforms: Vec<bool> = shared.iter().map(|&(s, _)| self.g.depends_on_t(s)).collect();
        let moment = (deforms.contains(&true) && !self.g.depends_on_t(mass)).then_some(0.0);
        let k = self.publish(at, asm, what, mass, shared.clone(), own, config, moment)?;
        let f = self.g.var(Var::Param(k as u32));
        let said = self.worked_density(at);
        for (b, (&(shape, _), deforming)) in names.into_iter().zip(shared.iter().zip(deforms)) {
            let rho = match (deforming, moment) {
                (true, Some(t0)) => {
                    let kept = self.params.len();
                    let name = format!("{asm}.{b}.kept-density");
                    self.add_param(Param { name: name.clone(), default: f64::NAN, tol: None });
                    let share = KeptShare { name, shape: Arc::new(Tape::new(&self.g, shape)), of: k, moment: t0, owns: [kept] };
                    let fields = vec![shape, f];
                    self.keep_form("mass", "mass", at, Arc::new(share), Reads { fields, ..Reads::default() })?;
                    self.published.push((kept, format!("the mass '{b}' has of '{asm}'s published mass at t = {t0}, over its volume at each moment")));
                    self.g.var(Var::Param(kept as u32))
                }
                _ => f,
            };
            let idx = self.body_index[&b];
            give_density(&mut self.bodies[idx], Value::Field(rho, Some(said.clone())));
        }
        self.keep_mass(asm, AssemblyMass { mass, density: Some(f) });
        Ok(())
    }

    fn worked_density(&self, at: &Sexp) -> Arc<units::Said> {
        Arc::new(units::Said::worked(units::unit(Quantity::Density.unit()).expect("a quantity's unit is a unit"), None, None, &self.file, at.line))
    }

    fn keep_mass(&mut self, asm: &str, mass: AssemblyMass) {
        let idx = self.assembly_index[asm];
        self.assemblies[idx].mass = Some(mass);
    }

    fn count_placed(&self, at: &Sexp, asm: &str, out: &mut Vec<(String, f64)>) -> R<()> {
        for i in &self.assembly(asm).unwrap().instances {
            if self.body(&i.child).is_some() {
                match out.iter_mut().find(|(b, _)| *b == i.child) {
                    Some((_, n)) => *n = graph::exact_bin(BinOp::Add, *n, 1.0).ok_or_else(|| self.err(at, "body count exceeds exact measurement range"))?,
                    None => out.push((i.child.clone(), 1.0)),
                }
            } else {
                self.count_placed(at, &i.child, out)?;
            }
        }
        Ok(())
    }

    fn total_mass(&self, at: &Sexp, mass: &Value) -> R<NodeId> {
        let Value::Field(mass, _) = *mass else { return Err(self.err(at, "attr mass must be a number in grams")) };
        if self.g.depends_on_spatial(mass) {
            return Err(self.err(at, "attr mass is a total mass, so it cannot vary with x, y or z"));
        }
        if !self.g.depends_on_t(mass) {
            let m = self.load_eval(mass);
            if !m.is_finite() || m < 0.0 {
                return Err(self.err(at, format!("attr mass must be finite and nonnegative (grams), not {m}")));
            }
        }
        Ok(mass)
    }

    fn published_config(&self, at: &Sexp, given: Option<&Value>) -> R<Vec<(usize, f64)>> {
        let solved: HashSet<usize> = self.solves.iter().flat_map(|s| s.owns.iter().copied()).collect();
        let mut config: Vec<(usize, f64)> = (0..self.params.len()).filter(|k| !solved.contains(k)).map(|k| (k, self.params[k].default)).collect();
        let usage = "attr mass-params is the configuration the mass is published for: (read-json FILE), FILE a JSON object of param values, e.g. {\"length\": 1193.8}";
        let Some(given) = given else { return Ok(config) };
        let Some(given) = (match given {
            Value::Data(d) => d.value().as_object().cloned(),
            _ => None,
        }) else {
            return Err(self.err_hint(at, "bad attr mass-params", Some(usage.into())));
        };
        for (name, v) in given {
            let (Some(k), Some(v)) = (self.param_index(&name), v.as_f64()) else {
                return Err(self.err_hint(at, format!("attr mass-params: '{name}' is not a param with a number"), Some(usage.into())));
            };
            config.retain(|(j, _)| *j != k);
            config.push((k, v));
        }
        Ok(config)
    }

    fn publish(
        &mut self,
        at: &Sexp,
        name: &str,
        what: String,
        mass: NodeId,
        shared: Vec<(NodeId, f64)>,
        own: Vec<(NodeId, NodeId, f64)>,
        config: Vec<(usize, f64)>,
        moment: Option<f64>,
    ) -> R<usize> {
        let k = self.params.len();
        let derived = format!("{name}.mass-density");
        self.add_param(Param { name: derived.clone(), default: f64::NAN, tol: None });
        let reads: Vec<NodeId> = std::iter::once(mass).chain(shared.iter().map(|s| s.0)).chain(own.iter().flat_map(|o| [o.0, o.1])).collect();
        let uses_t = moment.is_none() && reads.iter().any(|&r| self.g.depends_on_t(r));
        let tape = |g: &Graph, n: NodeId| Arc::new(Tape::new(g, n));
        let follows = self.params_read(&[mass]);
        let mut shared_counts = std::collections::BTreeMap::<NodeId, f64>::new();
        for &(shape, n) in &shared {
            let count = shared_counts.entry(shape).or_default();
            *count = graph::exact_bin(BinOp::Add, *count, n).ok_or_else(|| self.err(at, "body count exceeds exact measurement range"))?;
        }
        let p = PublishedMass {
            name: derived,
            shared_shapes: shared_counts.into_iter().collect(),
            shared: shared.iter().map(|&(s, n)| (tape(&self.g, s), n)).collect(),
            own: own.iter().map(|&(s, rho, n)| KnownBody::new(&mut self.g, s, rho, n)).collect(),
            mass: Tape::new(&self.g, mass),
            at: config.into_iter().filter(|(k, _)| !follows.contains(k)).collect(),
            moment,
            owns: [k],
            uses_t,
        };
        self.keep_form("mass", "mass", at, Arc::new(p), Reads { fields: reads, ..Reads::default() })?;
        self.published.push((k, what));
        Ok(k)
    }

    pub(crate) fn material_of(&mut self, m: &Sexp, env: &mut Env) -> R<serde_json::Value> {
        let name = match &m.k {
            SK::Sym(s) | SK::Str(s) => Some(s.clone()),
            _ => None,
        };
        if let Some(n) = &name
            && let Some(v) = lookup(n)
        {
            return Ok(v);
        }
        let refuse = |d: &Self, n: &str| {
            let (what, hint) = refused(n);
            d.err_hint(m, what, Some(hint))
        };
        if let Some(n) = name.as_deref().filter(|n| self.def(n).is_none() && env.iter().all(|(k, _)| k != n)) {
            return Err(refuse(self, n));
        }
        match self.eval(m, env)? {
            Value::Data(d) if d.value().is_object() => match material_density_error(d.value()) {
                Some(e) => Err(self.err(m, e)),
                None => Ok(d.value().clone()),
            },
            Value::Str(s) => lookup(&s).ok_or_else(|| refuse(self, &s)),
            _ => Err(self.err_hint(m, "a material is a library name or (material name)", Some(which("")))),
        }
    }

    pub(crate) fn eval_materials(&mut self, name: &str, e: &Sexp, args: &[Sexp], env: &mut Env) -> R<Value> {
        match name {
            "material" => {
                let [m] = args else { return Err(self.err_hint(e, "bad material", Some(format!("usage: (material name); {}", which(""))))) };
                Ok(Value::Data(crate::Data::new(self.material_of(m, env)?)))
            }
            "by-body" => {
                let usage = "usage: (by-body target key [default]): a field with each body's property where it is (attr key, else its material's key)";
                let (target, key, default) = match args {
                    [t, k] => (t, k, None),
                    [t, k, d] => {
                        let v = self.eval(d, env)?;
                        let Value::Field(f, said) = v else { return Err(self.err(d, "by-body's default must be a number or a field")) };
                        (t, k, Some((f, said)))
                    }
                    _ => return Err(self.err_hint(e, "bad by-body", Some(usage.into()))),
                };
                let target = self.name_of(target)?;
                let key = self.name_of(key)?;
                let (_, items) = self.scoped_items(&target).map_err(|m| self.err(e, m))?;
                // Nearest body wins inside and out: solvers sample properties slightly past surfaces.
                let mut acc: Option<(Value, NodeId)> = None;
                for it in items {
                    let who = self.named(&it);
                    let (shape, attrs) = (self.placed_field(&it), self.placed_attrs(&it));
                    let attr = attr_value(&mut self.g, &who, &attrs, &key).map_err(|m| self.err_hint(e, m.message, m.hint.or(Some(usage.into()))))?;
                    if let (Some((_, None)), Some((d, Some(said)))) = (&attr, &default)
                        && said.unit.quantity != Quantity::Other
                    {
                        let n = self.g.as_const(*d).map_or("DEFAULT".to_string(), |v| v.to_string());
                        let whole = said.unit.quantity.say(&format!("(by-body {target} {key} {n})"));
                        return Err(self.err_hint(
                            e,
                            format!("by-body gives {who}'s '{key}' as a bare number, its own attr's or its material's in ink's unit, so its default is bare too, and the field takes its unit whole: {whole}"),
                            Some(usage.into()),
                        ));
                    }
                    let (value, said) = attr.or_else(|| default.clone()).ok_or_else(|| {
                        let m = missing(&who, &attrs, &key);
                        let message = format!("{}, nor a material that gives one: give it one, or by-body a default for such bodies, (by-body {target} {key} DEFAULT)", m.message);
                        self.err_hint(e, message, m.hint.or(Some(usage.into())))
                    })?;
                    let v = Value::Field(value, said);
                    acc = Some(match acc {
                        None => (v, shape),
                        Some((a, near)) => {
                            let c = self.g.sub(shape, near);
                            (self.apply_builtin("select", vec![Value::Field(c, None), v, a], e)?, self.g.min(near, shape))
                        }
                    });
                }
                let Some((v, _)) = acc else { return Err(self.err(e, format!("'{target}' has no bodies"))) };
                if let Value::Field(f, _) = v {
                    self.want(&[f]);
                }
                Ok(v)
            }
            _ => unreachable!(),
        }
    }
}
