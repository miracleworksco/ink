//! `(harness NAME CABLE ... [(attr KEY VALUE)])`: cables as parts (std.ink, "harness"). Any cable std lays, loose or
//! routed: a body for each wire, by its name, with its colour, stock and cut length, and for each hold what it is
//! drawn as (a mount, a tie), round the wires that lie in it.
use super::*;

const USAGE: &str = "usage: (harness NAME CABLE ... [(attr KEY VALUE)]): NAME the harness's instance, CABLE what settle-wires, wire-bundle or \
                     ribbon-cable gives, by name or in a list, and attributes for every wire. `ink spec --section Harness`";

/// What a wire was laid as, that its bill is read from.
const FACTS: [&str; 10] = ["manufacturer", "mpn", "harness", "cut-length-mm", "section-mm", "description", "from", "to", "also", "stretch-of"];

/// One part of a harness: its instance, its solid and colours, and what else it says.
pub(super) struct Made {
    pub(super) name: String,
    pub(super) at: Option<[[f64; 3]; 4]>,
    /// How what it rides has moved since the model loaded, which is where it is laid.
    pub(super) on: Option<Xf>,
    pub(super) shape: Value,
    pub(super) attrs: Vec<(&'static str, Value)>,
    /// A loose wire, that says itself what it is.
    pub(super) loose: bool,
}

impl Doc {
    pub(super) fn harness(&mut self, c: &Sexp, parts: &[Sexp]) -> R<()> {
        let [_, name, rest @ ..] = parts else { return Err(self.err_hint(c, "bad harness", Some(USAGE.into()))) };
        let name = self.name_of(name)?;
        if name.contains('/') || self.building.as_ref().unwrap().instance(&name).is_some() {
            return Err(self.err(&parts[1], format!("a harness's NAME is its instance: '{name}' is invalid or duplicated")));
        }
        let (own, given): (Vec<&Sexp>, Vec<&Sexp>) = rest.iter().partition(|p| matches!(p.head_args(), Some(("attr", _))));
        let mut made = Vec::new();
        for g in given {
            let cable = self.eval(g, &mut self.arg_env())?;
            self.harness_cable(g, &cable, &mut made)?;
        }
        if made.is_empty() {
            return Err(self.err_hint(c, format!("harness '{name}' has no wires"), Some(USAGE.into())));
        }
        if let Some(twice) = (0..made.len()).find(|&i| made[..i].iter().any(|m| m.name == made[i].name)) {
            return Err(self.err_hint(c, format!("harness '{name}' has two parts called '{}'", made[twice].name), Some("name each wire apart: (called NAME)".into())));
        }
        let own: Vec<Sexp> = own.into_iter().cloned().collect();
        self.harness_made(c, &name, made, &own, Vec::new())
    }

    /// The instance `name`, an assembly of these and of what is `placed` with them. `own` are the attributes given to every wire.
    pub(super) fn harness_made(&mut self, c: &Sexp, name: &str, made: Vec<Made>, own: &[Sexp], placed: Vec<Instance>) -> R<()> {
        let asm = format!("{}/{name}", self.building.as_ref().unwrap().asm.name);
        let sym = |k: &str| Sexp::new(SK::Sym(k.to_string()), c.line, c.col);
        let list = |items: Vec<Sexp>| Sexp::new(SK::List(items.into()), c.line, c.col);
        let mut instances = placed;
        for Made { name, at, on, shape, attrs, loose } in made {
            let body = format!("{asm}/{name}");
            let wire = at.is_none();
            let mut clauses = vec![list(vec![sym("shape"), sym("harness.shape")])];
            let mut given = vec![("harness.shape".to_string(), shape)];
            // What is measured of a wire, or its make says, no attribute says otherwise.
            for a in own.iter().filter(|_| wire) {
                let Some([_, key, _]) = a.list() else { continue };
                let key = key.sym().unwrap_or_default();
                let fact = match key {
                    "cut-length" => "cut-length-mm",
                    "gauge" | "wire-gauge" | "awg" | "stock" => "description",
                    key => key,
                };
                if FACTS.contains(&fact) && (loose && fact == "stretch-of" || attrs.iter().any(|(k, _)| *k == fact)) {
                    return Err(self.err_hint(
                        a,
                        format!("(attr {key} ...) would stand in place of what is known of wire '{name}': its {fact} is read from it as it was laid"),
                        Some("take the attribute out: a wire's length, stock, terminals and stretch are said among its own options, (length MM), its make, (terminal ...), (also ...), (stretch-of ...)".into()),
                    ));
                }
            }
            // What else the harness says of every wire stands before what std says of it.
            let said = |key: &str| wire && own.iter().any(|a| matches!(a.list(), Some([_, k, _]) if k.sym() == Some(key)));
            for (key, value) in attrs.into_iter().filter(|(key, _)| !said(key)) {
                clauses.push(list(vec![sym("attr"), sym(key), sym(&format!("harness.{key}"))]));
                given.push((format!("harness.{key}"), value));
            }
            if wire {
                clauses.extend(own.iter().cloned());
            }
            let built = self.made_body(&body, given, &clauses, c)?;
            self.made_kept(built);
            // A frame by its rows: the columns of its turn are its axes.
            let at = match at {
                None => self.identity(),
                Some([t, x, y, z]) => {
                    let mut number = |x: f64| self.g.constant(x);
                    Xf { r: std::array::from_fn(|i| [x[i], y[i], z[i]].map(&mut number)), t: t.map(&mut number) }
                }
            };
            let at = on.map_or(at, |on| self.compose(&at, &on));
            instances.push(Instance::of(name, body, at));
        }
        let at = self.identity();
        if let Some(rec) = &mut self.construction {
            rec.harnesses.insert(asm);
        }
        self.made_assembly(name, instances, at, None);
        Ok(())
    }

    /// A cable's parts, or those of every cable in a list: std's `harness-parts` says what each is.
    fn harness_cable(&mut self, at: &Sexp, cable: &Value, made: &mut Vec<Made>) -> R<()> {
        let Value::Vec(fields) = cable else { return Err(self.err_hint(at, format!("a harness takes cables, not a {}", cable.kind()), Some(USAGE.into()))) };
        // A cable begins with its paths and its shapes, as many of each; a list of cables with a cable.
        let count = |k: usize| if let Some(Value::Vec(v)) = fields.get(k) { v.len() } else { 0 };
        let shapes = matches!(fields.get(1), Some(Value::Vec(v)) if v.iter().all(|s| matches!(s, Value::Field(..))));
        if !(fields.len() > 3 && shapes && count(0) == count(1)) {
            for part in fields.iter() {
                self.harness_cable(at, part, made)?;
            }
            return Ok(());
        }
        let before = made.len();
        let Value::Vec(parts) = self.std_call("harness-parts", vec![cable.clone()], at)? else { return Err(self.err(at, "std's harness-parts gives a list")) };
        for part in parts.iter() {
            let Value::Vec(part) = part else { continue };
            let [Value::Str(kind), Value::Str(name), frame, shape, color, roughness, Value::Str(what), more @ ..] = part.as_slice() else {
                return Err(self.err(at, "std's harness-parts gives (vec KIND NAME FRAME SHAPE COLOR ROUGHNESS WHAT) and what is known of a wire"));
            };
            let name = match name.as_str() {
                "" => format!("{kind}-{}", made.iter().filter(|m| m.name.starts_with(&format!("{kind}-"))).count() + 1),
                name => name.to_string(),
            };
            if name.contains('/') {
                return Err(self.err(at, format!("'{name}' names a part of a harness, whose path it would break: no '/' in it")));
            }
            let mut attrs = vec![("color", color.clone()), ("roughness", roughness.clone()), ("process", Value::Str("buy".into())), ("harness", Value::Str(kind.clone()))];
            if !what.is_empty() {
                attrs.push(("description", Value::Str(what.clone())));
            }
            let loose = matches!(more, [_, _, Value::Vec(facts)] if facts.iter().take(2).any(|f| matches!(f, Value::Str(s) if !s.is_empty())));
            let frame = match frame {
                Value::Vec(axes) if axes.len() == 4 => {
                    let mut out = [[0.0; 3]; 4];
                    for (to, axis) in out.iter_mut().zip(axes.iter()) {
                        let Value::Vec(axis) = axis else { return Err(self.err(at, "a hold's frame is four vectors")) };
                        for (x, v) in to.iter_mut().zip(axis.iter()) {
                            let f = self.as_field(v.clone(), at)?;
                            *x = self.const_of(at, f)?;
                        }
                    }
                    Some(out)
                }
                _ => {
                    let [length, section, Value::Vec(facts)] = more else { return Err(self.err(at, "std's harness-parts gives a wire's length, section and facts")) };
                    attrs.extend([("cut-length-mm", length.clone()), ("section-mm", section.clone())]);
                    for (k, key) in [(2, "from"), (3, "to"), (5, "also")] {
                        if let Some(Value::Str(s)) = facts.get(k)
                            && !s.is_empty()
                        {
                            attrs.push((key, Value::Str(s.clone())));
                        }
                    }
                    if let [Value::Str(of), ..] = &facts[6..]
                        && !of.is_empty()
                    {
                        attrs.push(("stretch-of", Value::list(facts[6..].to_vec())));
                    }
                    None
                }
            };
            made.push(Made { name, at: frame, on: None, shape: shape.clone(), attrs, loose });
        }
        debug_assert!(made.len() > before);
        Ok(())
    }
}
