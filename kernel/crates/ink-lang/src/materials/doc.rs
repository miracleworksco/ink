use super::measure::{KeptShare, KnownIds};
use super::published::PublishedMass;
use super::*;
use crate::load_reads::{self, Read, ReadSet};
use std::collections::BTreeSet;
use std::sync::Arc;

const MASS_BASIS: &str = "Assumption for the published mass of";

fn same_material(a: &[(String, Value)], b: &[(String, Value)]) -> bool {
    fn material(attrs: &[(String, Value)]) -> Option<&Value> {
        attrs.iter().find(|(k, _)| k == "material").map(|(_, v)| v)
    }
    match (material(a), material(b)) {
        (None, None) => true,
        (Some(Value::Str(a)), Some(Value::Str(b))) => a == b,
        (Some(Value::Data(a)), Some(Value::Data(b))) => a.value() == b.value(),
        _ => false,
    }
}

impl Doc {
    /// A body's own `(attr mass M)` at the configuration it is published for, when `rho` is its
    /// derived `{body}.mass-density` and neither `mass` nor the shape's published params vary or are ranged.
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
        let published = self.solves.iter().find(|s| s.owns.contains(&(k as usize))).and_then(|s| self.ext[s.ext].downcast::<PublishedMass>())?.found_in(self);
        let ranged = |p: usize| ctx.p_spans.get(p as u32).is_some();
        // (It is that of another size where the mass is its definition's.)
        if published.shared != [(it.shape, 1.0)] || !published.weighed_here() || self.params_read(&[mass]).into_iter().any(ranged) {
            return None;
        }
        let shape = self.params_read(&[it.shape]);
        if published.at.iter().any(|&(p, v)| shape.contains(&p) && (ctx.params[p] != v || ranged(p))) {
            return None;
        }
        let m = self.scalar(mass, ctx);
        (m.is_finite() && m > 0.0).then_some(m)
    }

    /// The derived density field of an item whose weight comes from a published `(attr mass ...)`.
    pub fn density_by_mass(&self, attrs: &[(String, Value)]) -> Option<NodeId> {
        let (_, Value::Field(rho, _)) = attrs.iter().find(|(k, _)| k == "density")? else { return None };
        let graph::Node::Var(Var::Param(k)) = self.g.nodes[*rho as usize] else { return None };
        self.published.iter().any(|&(p, _)| p == k as usize).then_some(*rho)
    }

    /// Warnings about unused weights and the assumptions behind a change of size.
    pub fn mass_warnings(&self) -> Vec<String> {
        self.load_warnings.iter().filter(|w| w.contains(UNUSED_MASS) || w.contains(MASS_BASIS)).cloned().collect()
    }

    pub fn named(&self, it: &Item) -> String {
        match it.instance.as_ref().and_then(|(b, _)| self.body(b)) {
            Some(b) if *b.file != *self.file => format!("'{}' (body '{}' in {})", it.label, b.name, b.file),
            Some(b) if b.name != it.label => format!("'{}' (body '{}')", it.label, b.name),
            _ => format!("'{}'", it.label),
        }
    }

    /// A catalog's cited whole-product weight, used unchanged. A mass formula is still a formula.
    fn cited_mass(&self, name: &str, mass: NodeId) -> bool {
        if let graph::Node::Var(Var::Param(k)) = self.g.nodes[mass as usize] {
            // A parameter can pass the same citation through several imports.
            let Some(given) = self.load_reads.given.get(&Read::Param(k as usize)) else { return false };
            return self.reads_behind(given.iter().copied()).contains(&Read::ProductMass(self.quiet_eval(mass).to_bits()));
        }
        let Some(m) = self.g.as_const(mass) else { return false };
        self.load_reads.attrs.get(&(name.to_string(), "mass".into())).is_some_and(|r| r.contains(&Read::ProductMass(m.to_bits())))
    }

    /// A rating or a frame alone cannot change a solid's mass. The material and the drawing can.
    fn body_mass_reads(&self, name: &str) -> impl Iterator<Item = Read> + '_ {
        let material = self.load_reads.attrs.get(&(name.to_owned(), "material".into()));
        self.load_reads.shapes.get(name).into_iter().chain(material).flat_map(|r| r.iter().copied())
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
        let params = attrs.iter().find(|(k, _)| k == "mass-params").map(|(_, v)| v);
        let (given, pose) = self.mass_params(at, params, Some((name, of)))?;
        let original = of.and_then(|d| self.body(d));
        let cited = self.cited_mass(name, mass);
        let changed_product = cited && original.is_some_and(|b| !same_material(&b.attrs, attrs) || !pose && !self.same_solid(b.shape, shape));
        let defined = original.map(|b| {
            let get = |k: &str| b.attrs.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone());
            (get("mass"), get("density"), b.name.clone(), b.shape)
        });
        // An independent weight replacing a catalog citation is for this build, even at the same number of grams.
        let mut like = None;
        if let Some((Some(Value::Field(m, _)), Some(density), of, shape)) = defined
            && m == mass
            && (cited || !self.cited_mass(&of, m))
            && !pose
            && !changed_product
        {
            if !self.chosen_by_override((name, mass), (&of, m)) {
                attrs.push(("density".into(), density));
                return Ok(());
            }
            like = Some((of, shape));
        }
        let reads = self.load_reads.attrs.get(&(name.to_string(), "mass".into())).cloned();
        let def = of.unwrap_or(name);
        let form = self.load_reads.forms.get(def).cloned();
        let (source, shape) = like.as_ref().map_or((name, shape), |(of, shape)| (of.as_str(), *shape));
        let built = self.body_mass_reads(source).chain(form.iter().flat_map(|r| r.iter().copied())).collect();
        let reads = load_reads::both(&reads, &form);
        let k = self.publish(
            at,
            (name, def),
            format!("published mass of '{name}' over its volume"),
            (mass, reads),
            vec![(shape, 1.0)],
            Vec::new(),
            built,
            given,
            None,
            changed_product,
        )?;
        attrs.push(("density".into(), Value::Field(self.g.var(Var::Param(k as u32)), Some(self.worked_density(at)))));
        Ok(())
    }

    /// Whether an overridden param chose the mass of `ours`, and not that of `theirs`, its definition: at its value here
    /// the definition's is found too, as if the file said it, though the definition does not read it.
    fn chosen_by_override(&self, ours: (&str, NodeId), theirs: (&str, NodeId)) -> bool {
        let behind = |(name, mass): (&str, NodeId)| {
            let read = self.load_reads.attrs.get(&(name.to_string(), "mass".into()));
            self.reads_behind(read.into_iter().flat_map(|r| r.iter().copied()).chain(self.params_read(&[mass]).into_iter().map(Read::Param)))
        };
        behind(ours).difference(&behind(theirs)).any(|&r| self.overridden(r))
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

    /// The attributes reported for a standalone body, including any unambiguous share.
    pub fn body_attrs(&self, b: &Body) -> Attrs {
        self.weighed_attrs(b, None)
    }

    /// A body placed through a weighed assembly gets that assembly's share. A part placed alone can
    /// also use a unique weight published in its own file, e.g. a catalog motor taken out of its root.
    /// Two different allocations give no unambiguous answer for the bare body.
    pub(crate) fn weighed_attrs(&self, b: &Body, owner: Option<&str>) -> Attrs {
        // A drive may specialize just a rating or a frame. When the solid is unchanged, its
        // definition's unambiguous share follows it unless this placement has its own weight.
        let shares = self.shares.get(&b.name).or_else(|| {
            let def = self.body(b.of.as_deref()?)?;
            if has_density(&b.attrs) || !same_material(&def.attrs, &b.attrs) || !self.same_solid(def.shape, b.shape) {
                return None;
            }
            self.shares.get(&def.name)
        });
        let Some(shares) = shares else { return b.attrs.clone() };
        let assigned = owner.and_then(|name| shares.iter().find(|(a, _)| a == name));
        let fallback = || {
            let mut own = shares.iter().filter(|(a, _)| self.assembly(a).is_some_and(|a| a.scope == b.scope && a.of.is_none()));
            let first = own.next()?;
            own.next().is_none().then_some(first)
        };
        let Some((_, rho)) = assigned.or_else(fallback) else { return b.attrs.clone() };
        let mut attrs = b.attrs.clone();
        Arc::make_mut(&mut attrs).push(("density".into(), rho.clone()));
        attrs
    }

    /// Whether two shapes are one solid built twice: each building of a polygon has an allowance of its own, of one width.
    fn same_solid(&self, a: NodeId, b: NodeId) -> bool {
        let width = |k: u32| self.allowances.iter().find(|a| a.0 == k as usize).map(|a| a.1);
        self.g.same_but_params(a, b, |j, k| j == k || width(j).is_some_and(|w| width(k) == Some(w)))
    }

    // A literal stock length can fold a drawing differently from the param
    // it replaces. Only substitute exact, plain defaults in the comparison.
    fn stock_arguments(&self, of: &str, args: &Env) -> Option<Vec<(Var, NodeId)>> {
        let def = self.arg_defs.get(of)?;
        let mut stock = Vec::new();
        for (i, ((_, default), (_, v))) in def.params.iter().zip(args).enumerate() {
            let (Some(s), Value::Field(f, said)) = (default.sym(), v) else { return None };
            if args[..i].iter().any(|(n, _)| n == s) {
                return None;
            }
            let k = self.param_index(s)?;
            let p = &self.params[k];
            let units = |s: &Arc<units::Said>| (s.dims(), s.is_point());
            if p.tol.is_some()
                || self.solved_params.contains(&k)
                || self.set_at.contains_key(&k)
                || self.load_reads.given.contains_key(&Read::Param(k))
                || self.overrides.iter().any(|(n, _)| *n == p.name)
                || self.param_said.get(&k).map(units) != said.as_ref().map(units)
                || self.g.as_const(*f) != Some(p.default)
                || self.written(k, p.default)? != self.g.stands_for(*f)?.ratio?
            {
                return None;
            }
            stock.push((Var::Param(k as u32), *f));
        }
        (!stock.is_empty()).then_some(stock)
    }

    pub(crate) fn assembly_mass(&mut self, at: &Sexp, asm: &str, mass: &Value, params: Option<&Value>, supplied: Option<&Env>) -> R<()> {
        if let Some(draw) = &mut self.drawing {
            draw.deferred_mass = true;
            return Ok(());
        }
        let mass = self.total_mass(at, mass)?;
        let mut placed = Vec::new();
        self.count_placed(at, asm, None, &mut placed)?;
        let names: Vec<String> = placed.iter().filter(|(_, rho, _)| rho.is_none()).map(|(b, _, _)| b.clone()).collect();
        // A size built again at the definition's stated mass uses the definition's density.
        let definition = self.assembly(asm).and_then(|a| a.of.clone());
        let cited = self.cited_mass(asm, mass);
        let stated = definition.as_deref().and_then(|of| {
            let d = self.assembly(of)?.mass.as_ref()?;
            // Only the inherited weight can reuse stock shares. A new total must subtract
            // the known weights of the parts actually placed, including replacements.
            let explicit = supplied.is_none() && self.load_reads.attrs.get(&(asm.to_string(), "mass".into())).is_some_and(|r| r.contains(&Read::SwapInput));
            if !cited && (explicit || self.cited_mass(of, d.mass)) {
                return None;
            }
            let same = mass == d.mass || (cited || self.g.as_const(mass).is_some()) && self.quiet_eval(mass) == self.quiet_eval(d.mass);
            same.then_some(d)
        });
        let like = stated.and_then(|d| d.density).and(definition.as_deref());
        // If every original part had its own density, any bare part here is a replacement.
        let mut changed_product = cited && stated.is_some_and(|d| d.density.is_none()) && !names.is_empty();
        if let Some(of) = like.filter(|_| !names.is_empty()) {
            let mut defined = Vec::new();
            self.count_placed(at, of, None, &mut defined)?;
            // A drive rebuilt for a voltage or a rigid turn may give its rotor a new instance
            // name. Compare the part definitions, actual solids, densities and counts instead.
            // Two alike may be one part placed twice here and two there.
            struct Part {
                of: String,
                shape: NodeId,
                attrs: Attrs,
                density: Option<NodeId>,
                count: f64,
            }
            let parts = |rows: &[(String, Option<NodeId>, f64)]| {
                let mut all: Vec<Part> = Vec::new();
                for (name, rho, n) in rows {
                    let b = self.body(name).unwrap();
                    let of = b.of.as_ref().unwrap_or(&b.name);
                    match all.iter_mut().find(|p| p.of == *of && p.density == *rho && same_material(&p.attrs, &b.attrs) && self.same_solid(p.shape, b.shape)) {
                        Some(p) => p.count += n,
                        None => all.push(Part { of: of.clone(), shape: b.shape, attrs: b.attrs.clone(), density: *rho, count: *n }),
                    }
                }
                all
            };
            if cited {
                let (here, there) = (parts(&placed), parts(&defined));
                let stock = supplied.filter(|_| params.is_none()).and_then(|args| self.stock_arguments(of, args));
                changed_product = here.len() != there.len()
                    || !here.iter().zip(&there).all(|(a, b)| {
                        if a.of != b.of || a.density != b.density || a.count != b.count || !same_material(&a.attrs, &b.attrs) {
                            return false;
                        }
                        self.same_solid(a.shape, b.shape)
                            || stock.as_ref().is_some_and(|map| {
                                let nominal = self.g.subst(b.shape, map);
                                self.same_solid(a.shape, nominal)
                            })
                    });
            }
            if !changed_product {
                placed = defined;
            }
        }
        let (mut shared, mut own) = (Vec::new(), Vec::new());
        for (b, rho, n) in placed {
            let shape = self.body(&b).unwrap().shape;
            match rho {
                Some(rho) => own.push((shape, rho, n)),
                None => shared.push((shape, n)),
            }
        }
        if shared.is_empty() {
            let w = format!("{}:{}: the (attr mass ...) of assembly '{asm}' {UNUSED_MASS}. Remove it, or the density of the bodies it should weigh", self.file, at.line);
            self.warn_once(w);
            self.keep_mass(asm, AssemblyMass { mass, density: None });
            return Ok(());
        }
        let (given, _) = self.mass_params(at, params, None)?;
        let what = match own.is_empty() {
            true => format!("published mass of '{asm}' over its bodies' volume"),
            false => format!("published mass of '{asm}', less what its bodies with a density of their own weigh, over the others' volume"),
        };
        let deforms = shared.iter().any(|&(s, _)| self.g.depends_on_t(s));
        let moment = (deforms && !self.g.depends_on_t(mass)).then_some(0.0);
        let form = definition.as_deref().unwrap_or(asm);
        let reads = load_reads::both(&self.load_reads.attrs.get(&(asm.to_string(), "mass".into())).cloned(), &self.load_reads.forms.get(form).cloned());
        let mut built = BTreeSet::new();
        self.built_of(like.filter(|_| !changed_product).unwrap_or(asm), &mut built);
        let k = self.publish(at, (asm, form), what, (mass, reads), shared, own, built, given, moment, changed_product)?;
        let f = self.g.var(Var::Param(k as u32));
        let said = self.worked_density(at);
        for b in names {
            let shape = self.body(&b).unwrap().shape;
            let rho = match (self.g.depends_on_t(shape), moment) {
                (true, Some(t0)) => {
                    let kept = self.params.len();
                    let name = format!("{asm}.{b}.kept-density");
                    self.add_param(Param { name: name.clone(), default: f64::NAN, tol: None });
                    let share = KeptShare { name, shape, of: k, moment: t0, owns: [kept], tape: Default::default() };
                    let fields = vec![shape, f];
                    self.keep_form("mass", "mass", at, Arc::new(share), Reads { fields, ..Reads::default() })?;
                    self.load_reads.masses.insert(kept, Arc::from([Read::Param(k)]));
                    self.published.push((kept, format!("the mass '{b}' has of '{asm}'s published mass at t = {t0}, over its volume at each moment")));
                    self.g.var(Var::Param(kept as u32))
                }
                _ => f,
            };
            self.shares.entry(b).or_default().push((asm.to_string(), Value::Field(rho, Some(said.clone()))));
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

    /// Count by body and density. An inner assembly's share belongs to that placement alone.
    /// When finding an assembly's own density, its bare bodies are still unassigned.
    fn count_placed(&mut self, at: &Sexp, asm: &str, owner: Option<&str>, out: &mut Vec<(String, Option<NodeId>, f64)>) -> R<()> {
        let children: Vec<_> = self.assembly(asm).unwrap().instances.iter().map(|i| i.child.clone()).collect();
        for child in children {
            if let Some(b) = self.body(&child) {
                let attrs = if owner.is_some() || b.scope != self.scope { self.weighed_attrs(b, owner) } else { b.attrs.clone() };
                let rho = attr(&mut self.g, &format!("'{child}'"), &attrs, "density").map_err(|e| self.err(at, e.message))?;
                match out.iter_mut().find(|(b, r, _)| *b == child && *r == rho) {
                    Some((_, _, n)) => *n = graph::exact_bin(BinOp::Add, *n, 1.0).ok_or_else(|| self.err(at, "body count exceeds exact measurement range"))?,
                    None => out.push((child, rho, 1.0)),
                }
            } else {
                let inner = self.mass_owner(&child).or(owner);
                self.count_placed(at, &child, inner, out)?;
            }
        }
        Ok(())
    }

    pub(crate) fn unverified_mass(&self, solve: usize) -> Option<&str> {
        self.ext[self.solves[solve].ext].downcast::<PublishedMass>()?.unverified.as_deref()
    }

    pub(crate) fn mass_owner<'a>(&self, asm: &'a str) -> Option<&'a str> {
        self.assembly(asm)?.mass.as_ref()?.density.map(|_| asm)
    }

    fn total_mass(&self, at: &Sexp, mass: &Value) -> R<NodeId> {
        let Value::Field(mass, _) = *mass else { return Err(self.err(at, "attr mass must be a number in grams")) };
        if self.g.depends_on_spatial(mass) {
            return Err(self.err(at, "attr mass is a total mass, so it cannot vary with x, y or z"));
        }
        if !self.g.depends_on_t(mass) {
            let m = self.quiet_eval(mass);
            if !m.is_finite() || m < 0.0 {
                return Err(self.err(at, format!("attr mass must be finite and nonnegative (grams), not {m}")));
            }
        }
        Ok(mass)
    }

    /// What an `(attr mass-params ...)` gives, by param.
    fn mass_params(&mut self, at: &Sexp, given: Option<&Value>, body: Option<(&str, Option<&str>)>) -> R<(Vec<(usize, f64)>, bool)> {
        let mut config = Vec::new();
        let mut poses = HashSet::new();
        let usage = "attr mass-params is the configuration the mass is published for: (read-json FILE), FILE a JSON object of param values, e.g. {\"length\": 1193.8}";
        let Some(given) = given else { return Ok((config, false)) };
        let Some(given) = (match given {
            Value::Data(d) => d.value().as_object().cloned(),
            _ => None,
        }) else {
            return Err(self.err_hint(at, "bad attr mass-params", Some(usage.into())));
        };
        for (name, v) in given {
            if body.is_some() && self.param_index(&name).is_none() && v.as_str() == Some("pose") && self.args.iter().any(|(arg, _)| *arg == name) {
                if !self.args.iter().any(|(arg, v)| *arg == name && matches!(v, Value::Field(..))) {
                    return Err(self.err(at, format!("attr mass-params: '{name}' is not a numeric body argument")));
                }
                poses.insert(name);
                continue;
            }
            let Some(k) = self.param_index(&name) else {
                return Err(self.err_hint(at, format!("attr mass-params: '{name}' is not a number param"), Some(usage.into())));
            };
            let v = match v.as_f64() {
                Some(v) => v,
                None if v.as_str() == Some("pose") => self.load_params()[k],
                None => return Err(self.err_hint(at, format!("attr mass-params: give '{name}' a number or \"pose\""), Some(usage.into()))),
            };
            // The last of a param's two names holds.
            config.retain(|(j, _)| *j != k);
            config.push((k, v));
        }
        // A pose changes the drawing at constant mass only if the definition and the instance
        // agree about the poses and every other argument still has its original value.
        let Some((name, of)) = body.filter(|_| !poses.is_empty()) else { return Ok((config, false)) };
        // Keep the field and its physical dimensions, independent of spelling and source location.
        let fixed: Env = self
            .args
            .iter()
            .filter(|(arg, _)| !poses.contains(arg))
            .map(|(arg, v)| match v {
                Value::Field(f, Some(s)) => (format!("{arg} {:?} {}", s.dims(), s.is_point()), Value::Field(*f, None)),
                _ => (arg.clone(), v.clone()),
            })
            .collect();
        let key = self.env_key(&fixed, &[], at)?;
        let Some(def) = of else {
            self.load_reads.pose_defaults.insert(name.to_string(), key);
            return Ok((config, false));
        };
        if self.load_reads.pose_defaults.get(def) != Some(&key) {
            return Ok((config, false));
        }
        // A parameter passed as a pose can also set a size. Keep its current value
        // only when neither shape nor material reads it independently of the pose.
        let (mut position, mut size) = (Vec::new(), Vec::new());
        for (arg, v) in &self.args {
            v.fields_into(if poses.contains(arg) { &mut position } else { &mut size }, true);
        }
        let other = self.reads_behind(self.body_mass_reads(name).chain(self.params_read(&size).into_iter().map(Read::Param)));
        if !other.contains(&Read::Other) {
            let now = self.load_params();
            for k in self.params_read(&position) {
                if !other.contains(&Read::Param(k)) && !config.iter().any(|g| g.0 == k) {
                    config.push((k, now[k]));
                }
            }
        }
        Ok((config, true))
    }

    /// Complete the reference configuration and flag a catalog weight that may no longer apply.
    fn mass_reference(
        &mut self,
        name: &str,
        mass: NodeId,
        follows: &mut BTreeSet<Read>,
        shared: &[(NodeId, f64)],
        own: &[(NodeId, NodeId, f64)],
        built: &BTreeSet<Read>,
        given: &mut Vec<(usize, f64)>,
        changed_product: bool,
    ) -> Option<String> {
        // An import sets the working dimensions, just as --param does. Only the file stating this
        // mass knows its nominal dimensions. Settings it gives its own imports are part of its design.
        let file = &self.files[self.scope.file as usize];
        if file.given.is_empty() && self.overrides.is_empty() && !changed_product {
            return None;
        }
        let shapes: Vec<_> = shared.iter().map(|s| s.0).chain(own.iter().map(|s| s.0)).collect();
        let shape_reads = self.params_read(&shapes);
        if self.cited_mass(name, mass) {
            // A whole product can include imported parts. Follow settings through their import
            // arguments and load-time choices, including text switches that leave no graph node.
            let inputs = self.reads_behind(built.iter().copied().chain(shape_reads.into_iter().map(Read::Param)));
            let now = self.load_params();
            let mut unverified = Vec::new();
            if changed_product {
                unverified.push("the product built with arguments".to_string());
            }
            for input in inputs {
                if follows.contains(&input) {
                    continue;
                }
                let local = file.given.iter().any(|g| match self.scoped(&g.name).map(|b| &b.value) {
                    Some(BoundName::Param(k)) => input == Read::Param(*k),
                    Some(BoundName::Text { param, .. }) => input == Read::Text(*param),
                    _ => false,
                });
                if !local && !self.overridden(input) {
                    continue;
                }
                let changed = match input {
                    Read::Param(k) if !given.iter().any(|g| g.0 == k) => {
                        given.push((k, now[k]));
                        let nominal = self.set_at.get(&k).filter(|_| local).map_or(self.params[k].default, |p| p.0);
                        now[k] != nominal
                    }
                    Read::Text(i) => {
                        // Keep this choice when rebuilding the reference configuration.
                        follows.insert(input);
                        self.texts[i].value != self.texts[i].default || !local && self.texts[i].set_at.is_some()
                    }
                    _ => continue,
                };
                if changed {
                    unverified.push(self.read_name(input).to_string());
                }
            }
            if unverified.is_empty() {
                return None;
            }
            let why = format!(
                "{MASS_BASIS} '{name}' is that the product stays the same when {} changes. The recorded weight is unverified here. Declare pose settings in mass-params or supply the weight for the new size.",
                unverified.join(", ")
            );
            self.warn_once(why.clone());
            return Some(why);
        }
        let imported = file.given.iter().filter_map(|g| self.param_index(&g.name));
        let overridden = self.overrides.iter().filter_map(|(name, _)| {
            let local = match &file.ns {
                Some(ns) => name.strip_prefix(ns)?.strip_prefix('.')?,
                None => name,
            };
            let binding = file.bindings.get(local)?;
            (binding.file == self.scope.file).then(|| self.param_index(local)).flatten()
        });
        let changed: BTreeSet<_> = imported.chain(overridden).filter(|&k| !given.iter().any(|g| g.0 == k) && !follows.contains(&Read::Param(k))).collect();
        if !changed.is_empty() {
            let now = self.load_params();
            for k in changed {
                let nominal = self.set_at.get(&k).map_or(self.params[k].default, |p| p.0);
                let reads = shape_reads.contains(&k) || built.contains(&Read::Param(k));
                if self.set_at.contains_key(&k) {
                    given.push((k, nominal));
                }
                if now[k] != nominal && reads {
                    let param = &self.params[k].name;
                    let local = param.rsplit('.').next().unwrap();
                    self.warn_once(format!("{MASS_BASIS} '{name}' is that {param} changes size. Ink uses density at {param}={nominal} and scales mass with volume. For a pose, give the part (attr mass-params (data {local} \"pose\"))."));
                }
            }
        }
        None
    }

    fn publish(
        &mut self,
        at: &Sexp,
        (name, def): (&str, &str),
        what: String,
        (mass, reads): (NodeId, ReadSet),
        shared: Vec<(NodeId, f64)>,
        own: Vec<(NodeId, NodeId, f64)>,
        built: BTreeSet<Read>,
        mut given: Vec<(usize, f64)>,
        moment: Option<f64>,
        changed_product: bool,
    ) -> R<usize> {
        let mut follows: BTreeSet<Read> = self.reads_behind(reads.iter().flat_map(|r| r.iter().copied()).chain(self.params_read(&[mass]).into_iter().map(Read::Param)));
        let unverified = self.mass_reference(name, mass, &mut follows, &shared, &own, &built, &mut given, changed_product);
        let solved: HashSet<usize> = self.solves.iter().flat_map(|s| s.owns.iter().copied()).collect();
        let mut config: Vec<(usize, f64)> = (0..self.params.len()).filter(|k| !solved.contains(k)).map(|k| (k, self.params[k].default)).collect();
        for &(k, v) in &given {
            config.iter_mut().filter(|c| c.0 == k).for_each(|c| c.1 = v);
        }
        let k = self.params.len();
        let derived = format!("{name}.mass-density");
        self.add_param(Param { name: derived.clone(), default: f64::NAN, tol: None });
        let fields: Vec<NodeId> = std::iter::once(mass).chain(shared.iter().map(|s| s.0)).chain(own.iter().flat_map(|o| [o.0, o.1])).collect();
        let uses_t = moment.is_none() && fields.iter().any(|&r| self.g.depends_on_t(r));
        let elsewhere = self.published_elsewhere((name, def), mass, &follows, &fields[1..], built, &given);
        let mut shared_counts = std::collections::BTreeMap::<NodeId, f64>::new();
        for &(shape, n) in &shared {
            let count = shared_counts.entry(shape).or_default();
            *count = graph::exact_bin(BinOp::Add, *count, n).ok_or_else(|| self.err(at, "body count exceeds exact measurement range"))?;
        }
        let p = PublishedMass {
            name: derived,
            shared_shapes: shared_counts.into_iter().collect(),
            own: own.iter().map(|&(s, rho, n)| KnownIds::new(&mut self.g, s, rho, n)).collect(),
            shared,
            mass,
            at: config.into_iter().filter(|(k, _)| !follows.contains(&Read::Param(*k))).collect(),
            moment,
            owns: [k],
            uses_t,
            elsewhere,
            unverified,
            found: None,
            tapes: Default::default(),
        };
        self.keep_form("mass", "mass", at, Arc::new(p), Reads { fields, ..Reads::default() })?;
        self.load_reads.masses.insert(k, follows.into_iter().collect());
        self.published.push((k, what));
        Ok(k)
    }

    pub(crate) fn material_of(&mut self, m: &Sexp, env: &mut Env) -> R<serde_json::Value> {
        let name = match &m.k {
            SK::Sym(s) | SK::Str(s) => Some(s.clone()),
            // A grade alone: (material 6061).
            SK::Num(..) => Some(m.to_string()),
            _ => None,
        };
        if let Some(v) = name.as_deref().and_then(written) {
            return Ok(v);
        }
        let refuse = |d: &Self, n: &str| d.err_hint(m, format!("unknown material '{n}'"), Some(which(n)));
        // The model's own name before another spelling of the library's.
        if let Some(n) = name.as_deref().filter(|n| self.def(n).is_none() && env.iter().all(|(k, _)| k != n)) {
            return lookup(n).ok_or_else(|| refuse(self, n));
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
                self.load_reads.note([Read::Other]);
                let usage = "usage: (by-body target key [default]): a field with each body's property where it is (attr key, else its material's key)";
                let (target, key, default, fallback) = match args {
                    [t, k] => (t, k, None, None),
                    [t, k, d] => {
                        let (v, read) = self.reading_separately(|me| me.eval(d, env));
                        let v = v?;
                        let Value::Field(f, said) = v else { return Err(self.err(d, "by-body's default must be a number or a field")) };
                        (t, k, Some((f, said)), read)
                    }
                    _ => return Err(self.err_hint(e, "bad by-body", Some(usage.into()))),
                };
                let target = self.name_of(target)?;
                let key = self.name_of(key)?;
                let (path, items) = self.scoped_items(&target).map_err(|m| self.err(e, m))?;
                self.read_placement(path.clone());
                // Nearest body wins inside and out: solvers sample properties slightly past surfaces.
                let mut acc: Option<(Value, NodeId)> = None;
                let mut each = HashMap::new();
                let mut sources = FxMap::default();
                for it in items {
                    let who = self.named(&it);
                    let (shape, attrs) = (self.placed_field(&it), self.placed_attrs(&it));
                    let attr = attr_value(&mut self.g, &who, &attrs, &key).map_err(|m| self.err_hint(e, m.message, m.hint.or(Some(usage.into()))))?;
                    let read = if attr.is_none() {
                        fallback.clone()
                    } else if key == "density" {
                        self.load_reads.note([Read::Density]);
                        None
                    } else {
                        let body = it.instance.as_ref().map_or(&it.label, |(body, _)| body);
                        self.reading_separately(|me| me.note_property(body, &attrs, &key, &path)).1
                    };
                    if let Some(read) = read {
                        self.load_reads.note(read.iter().copied().filter(|r| !matches!(r, Read::Mass(_) | Read::ByBody(_))));
                        if let Some(k) = self.load_reads.mass_source(read.iter().copied()) {
                            sources.insert(it.label.clone(), Some(k));
                        }
                    }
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
                    each.insert(it.label, value);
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
                let Value::Field(f, said) = v else { return Ok(v) };
                self.want(&[f]);
                if !sources.is_empty() {
                    for label in each.keys() {
                        sources.entry(label.clone()).or_insert(None);
                    }
                    self.load_reads.note([Read::ByBody(self.load_reads.by_body.len())]);
                    self.load_reads.by_body.push(sources);
                }
                if each.values().all(|&v| v == f) {
                    return Ok(Value::Field(f, said));
                }
                // A name of its own, so no field written out by hand is taken for it.
                let named = self.g.tag(&format!("by-body {}", self.by_body.len()), f);
                self.by_body.insert(named, each);
                Ok(Value::Field(named, said))
            }
            _ => unreachable!(),
        }
    }
}
