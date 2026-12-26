use super::*;

impl Doc {
    fn field_items(name: &str, value: &Value) -> Result<Vec<Item>, String> {
        match value {
            Value::Field(f, _) => Ok(vec![Item { label: name.into(), shape: *f, attrs: Attrs::default(), instance: None, links: Vec::new() }]),
            other => Err(format!("def '{name}' is a {}, not a field", other.kind())),
        }
    }

    pub(super) fn scoped_field(&self, written: &str) -> Option<usize> {
        if written.contains('/') || self.files[self.scope.file as usize].objects.contains_key(written) {
            return None;
        }
        self.def_index_of(written)
    }

    pub(super) fn scoped_items(&mut self, written: &str) -> Result<(String, Vec<Item>), String> {
        if let Some(i) = self.scoped_field(written) {
            return Ok((written.to_string(), Self::field_items(written, &self.defs[i].1)?));
        }
        let path = self.resolve(written)?;
        let items = self.items(&path)?;
        Ok((path, items))
    }

    pub fn items(&mut self, target: &str) -> Result<Vec<Item>, String> {
        let mut items = self.target_items(target)?;
        // A wire's assembly may be turned in this particular placement.
        // Keep its gravity condition on the item, including pair checks.
        for group in &self.placed_wires {
            for it in &mut items {
                if group.wires.iter().any(|w| w.path == it.label) {
                    it.shape = self.g.select(group.guard, it.shape, it.shape);
                }
            }
        }
        Ok(items)
    }

    /// What a target with a `*` in it names: the highest placements whose paths it matches, or where it matches none the
    /// bodies and assemblies called so. A `*` stands for any run of characters.
    pub fn targets_like(&mut self, target: &str) -> Result<Vec<String>, String> {
        let labels: Vec<String> = self.default_items()?.into_iter().map(|i| i.label).collect();
        let mut named: Vec<String> = Vec::new();
        for label in &labels {
            let ends = label.match_indices('/').map(|(at, _)| at).chain([label.len()]);
            let path = ends.map(|end| &label[..end]).find(|path| crate::matches(target, path));
            if let Some(path) = path
                && named.last().is_none_or(|last| last != path)
                && !named.iter().any(|n| n == path)
            {
                named.push(path.to_string());
            }
        }
        let own = self.bodies.iter().map(|b| b.name.as_str()).chain(self.assemblies.iter().map(|a| a.name.as_str()));
        if named.is_empty() {
            // (What is made in one has its name before its own: the highest is meant here too.)
            let highest = |n: &&str| crate::matches(target, n) && !n.match_indices('/').any(|(at, _)| crate::matches(target, &n[..at]));
            named = own.clone().filter(highest).map(String::from).collect();
        }
        if named.is_empty() {
            let near = crate::nearest(target, "its parts, bodies and assemblies", labels.iter().map(String::as_str).chain(own));
            return Err(format!("nothing placed, no body and no assembly matches '{target}': {near}"));
        }
        Ok(named)
    }

    fn target_items(&mut self, target: &str) -> Result<Vec<Item>, String> {
        if target.contains('*') {
            let mut items: Vec<Item> = Vec::new();
            for name in self.targets_like(target)? {
                items.extend(self.target_items(&name)?);
            }
            return Ok(items);
        }
        let parts: Vec<&str> = target.split('/').collect();
        if parts.len() == 1 {
            if let Some(b) = self.body(target) {
                let (name, shape, attrs) = (b.name.clone(), b.shape, self.body_attrs(b));
                let id = self.identity();
                return Ok(vec![Item { label: name.clone(), shape, attrs, instance: Some((name, id)), links: Vec::new() }]);
            }
            if self.assembly(target).is_some() {
                let id = self.identity();
                let items = self.flatten(target, &id, target, &[])?;
                return self.held_once(items);
            }
            if let Some(v) = self.def(target) {
                return Self::field_items(target, v);
            }
            let names = self.bodies.iter().map(|b| b.name.as_str()).chain(self.assemblies.iter().map(|a| a.name.as_str()));
            return Err(format!("no body, assembly, or field def named '{target}'. {}", choices(target, "Its bodies and assemblies", names)));
        }
        let mut asm_name = parts[0].to_string();
        if self.assembly(&asm_name).is_none() {
            return Err(format!("'{asm_name}' is not an assembly"));
        }
        let mut xf = self.identity();
        let mut above: Vec<Link> = Vec::new();
        let mut owner = None;
        for (k, seg) in parts[1..].iter().enumerate() {
            if self.mass_owner(&asm_name).is_some() {
                owner = Some(asm_name.clone());
            }
            let asm = self.assembly(&asm_name).unwrap();
            let inst = asm
                .instances
                .iter()
                .find(|i| i.name == *seg)
                .ok_or_else(|| format!("assembly '{asm_name}' has no instance '{seg}'. {}", choices(seg, "Its instances", asm.instances.iter().map(|i| i.name.as_str()))))?;
            let (child, at, joint, on, reads) = (inst.child.clone(), inst.at, inst.joint.clone(), inst.on.clone(), inst.reads.clone());
            xf = self.compose(&at, &xf);
            above.push(Link { path: parts[..k + 2].join("/"), at, joint, on, reads });
            let last = k == parts.len() - 2;
            if let Some(b) = self.body(&child) {
                if !last {
                    return Err(format!("'{seg}' is a body, with no instances"));
                }
                return Ok(vec![Item { label: target.to_string(), shape: b.shape, attrs: self.weighed_attrs(b, owner.as_deref()), instance: Some((child, xf)), links: above }]);
            }
            if last {
                let items = self.flatten_weighed(&child, &xf, target, &above, owner.as_deref())?;
                return self.held_once(items);
            }
            asm_name = child;
        }
        unreachable!()
    }

    /// A mount or a tie stands once where it is, however many cables hold their wires in it: each cable's harness makes its own.
    fn held_once(&self, items: Vec<Item>) -> Result<Vec<Item>, String> {
        let hardware = items.iter().filter_map(|i| {
            let kind = i.attrs.iter().find(|(k, _)| k == "harness").and_then(|(_, v)| if let Value::Str(s) = v { Some(s) } else { None }).filter(|k| *k != "wire")?;
            Some((i, kind, i.instance.as_ref()?.1))
        });
        let at = |xf: &Xf| -> Vec<Result<f64, NodeId>> { xf.r.iter().flatten().chain(&xf.t).map(|&n| self.g.as_const(n).ok_or(n)).collect() };
        let mut stand: HashMap<(&String, Vec<Result<i64, NodeId>>), &Item> = HashMap::new();
        for (item, kind, xf) in hardware {
            // To a ten-thousandth of a mm: one place worked out two ways.
            let mut place: Vec<Result<i64, NodeId>> = at(&xf).into_iter().map(|x| x.map(|x| (1e4 * x).round() as i64)).collect();
            // A mount is the same turned half round, its x and z both the other way.
            let along = [2, 5, 8].into_iter().find_map(|k| place[k].ok().filter(|z| *z != 0));
            if kind == "mount" && along.is_some_and(|z| z < 0) {
                [0, 2, 3, 5, 6, 8].into_iter().for_each(|k| place[k] = place[k].map(|x| -x));
            }
            if let Some(first) = stand.insert((kind, place), item) {
                return Err(format!(
                    "two {kind}s stand in one place, {} and {}: two cables each bring their own. Settle their wires together, in one settle-wires, or give one cable the tie mount or tie, with \
                     room for the other's wires in its rows, and the other a (hold FRAME GRIP (seat NAME X Y)) there",
                    first.label, item.label
                ));
            }
        }
        Ok(items)
    }

    pub(super) fn flatten(&mut self, asm: &str, parent: &Xf, prefix: &str, links: &[Link]) -> Result<Vec<Item>, String> {
        self.flatten_weighed(asm, parent, prefix, links, None)
    }

    fn flatten_weighed(&mut self, asm: &str, parent: &Xf, prefix: &str, links: &[Link], owner: Option<&str>) -> Result<Vec<Item>, String> {
        let owner = self.mass_owner(asm).or(owner);
        let a = self.assembly(asm).unwrap();
        if a.unlaid {
            return Err(format!("the wires of '{asm}' are not laid: this design places it nowhere. Ask of it where it is placed, or of the file it is written in"));
        }
        let insts: Vec<(String, String, Xf, Option<Joint>, Vec<Rest>, Vec<String>)> =
            a.instances.iter().map(|i| (i.name.clone(), i.child.clone(), i.at, i.joint.clone(), i.on.clone(), i.reads.clone())).collect();
        let mut out = Vec::new();
        for (name, child, at, joint, on, reads) in insts {
            let xf = self.compose(&at, parent);
            let label = format!("{prefix}/{name}");
            let mut path = links.to_vec();
            path.push(Link { path: label.clone(), at, joint, on, reads });
            if let Some(b) = self.body(&child) {
                out.push(Item { label, shape: b.shape, attrs: self.weighed_attrs(b, owner), instance: Some((child, xf)), links: path });
            } else {
                out.extend(self.flatten_weighed(&child, &xf, &label, &path, owner)?);
            }
        }
        Ok(out)
    }

    pub fn tolerance(&self, attrs: &[(String, Value)]) -> Option<f64> {
        match attrs.iter().find(|(k, _)| k == "tolerance")? {
            (_, Value::Field(f, _)) => self.g.as_const(*f),
            _ => None,
        }
    }

    pub fn parts_of(&self, f: NodeId) -> Vec<Option<(String, f64)>> {
        use crate::graph::Node;
        let mut bodies: HashMap<u32, Vec<&Body>> = HashMap::new();
        for b in &self.bodies {
            if let Node::Tag(t, _) = self.g.nodes[b.shape as usize] {
                bodies.entry(t).or_default().push(b);
            }
        }
        let (mut out, mut seen, mut tags, mut stack) = (Vec::new(), HashSet::new(), HashSet::new(), vec![(f, false)]);
        let mut loose = false;
        while let Some((n, inside)) = stack.pop() {
            if !seen.insert((n, inside)) {
                continue;
            }
            match self.g.nodes[n as usize] {
                Node::Tag(t, a) if let Some(bs) = bodies.get(&t) => {
                    if tags.insert(t) {
                        out.extend(bs.iter().map(|b| self.tolerance(&b.attrs).map(|x| (b.name.clone(), x))));
                    }
                    stack.push((a, true));
                }
                Node::Var(Var::X | Var::Y | Var::Z) => loose |= !inside,
                node => {
                    let (ch, k) = node.children();
                    stack.extend(ch[..k].iter().map(|&c| (c, inside)));
                }
            }
        }
        if loose {
            out.push(None);
        }
        out
    }

    pub fn placement_of(&self, w: NodeId) -> Option<Placed> {
        self.placed
            .get(&w)
            .copied()
            .or_else(|| self.placed_fields.iter().filter(|(k, x)| **x == w && k.0 != w).map(|(k, _)| Placed { shape: k.0, at: k.1 }).min_by_key(|p| (p.shape, p.at.r, p.at.t)))
    }

    pub fn placements(&self) -> Vec<(NodeId, Placed)> {
        let mut out: Vec<(NodeId, Placed)> = self.placed.iter().map(|(w, p)| (*w, *p)).collect();
        out.extend(self.placed_fields.iter().filter(|((f, _), w)| *w != f && !self.placed.contains_key(w)).map(|(k, w)| (*w, Placed { shape: k.0, at: k.1 })));
        let mut i = 0;
        while i < out.len() {
            let (w, p) = out[i];
            if let (crate::graph::Node::Tag(t, inner), crate::graph::Node::Tag(u, shape)) = (self.g.nodes[w as usize], self.g.nodes[p.shape as usize])
                && t == u
                && inner != shape
            {
                out.push((inner, Placed { shape, at: p.at }));
            }
            i += 1;
        }
        out.sort_unstable_by_key(|x| (x.0, x.1.shape, x.1.at.r, x.1.at.t));
        out.dedup_by_key(|x| x.0);
        out
    }

    pub fn placed_field(&mut self, it: &Item) -> NodeId {
        let Some((_, xf)) = &it.instance else { return it.shape };
        let f = self.warped(it.shape, xf);
        self.record_placed(f, it.shape, xf);
        self.placed_labels.entry(f).or_insert_with(|| it.label.clone());
        f
    }

    pub fn place(&mut self, f: NodeId, it: &Item) -> NodeId {
        match &it.instance {
            Some((_, xf)) if self.xyz_reads(f).contains(&true) => self.warped(f, xf),
            _ => f,
        }
    }

    pub fn warped(&mut self, f: NodeId, xf: &Xf) -> NodeId {
        if let Some(&w) = self.placed_fields.get(&(f, *xf)) {
            return w;
        }
        let map = self.inverse_map(xf);
        let identity = map.iter().all(|&(v, u)| self.g.motion_reads(u).is_empty() && matches!(self.g.nodes[u as usize], crate::graph::Node::Var(w) if w == v));
        let w = if identity { f } else { self.g.subst(f, &map) };
        self.placed_fields.insert((f, *xf), w);
        w
    }

    pub(super) fn write_value(&self, v: &Value, w: &mut dyn std::fmt::Write) -> std::fmt::Result {
        match v {
            Value::Str(s) => w.write_str(s),
            Value::Field(f, _) => match self.load_value(*f) {
                Some(x) => write!(w, "{x}"),
                None => w.write_str("(a field of x, y, z or t)"),
            },
            Value::Vec(items) => {
                w.write_str("[")?;
                for (i, x) in items.iter().enumerate() {
                    if i > 0 {
                        w.write_str(", ")?;
                    }
                    self.write_value(x, w)?;
                }
                w.write_str("]")
            }
            Value::Data(d) => write!(w, "{}", d.value()),
            other => write!(w, "(a {})", other.kind()),
        }
    }

    pub fn placed_attrs(&mut self, it: &Item) -> Attrs {
        fn placed(doc: &mut Doc, v: &Value, it: &Item) -> Value {
            match v {
                Value::Field(f, said) => {
                    let said = said.as_ref().map(|s| match s.explicit_when {
                        Some(w) => Arc::new(units::Said { explicit_when: Some(doc.place(w, it)), ..(**s).clone() }),
                        None => s.clone(),
                    });
                    Value::Field(doc.place(*f, it), said)
                }
                Value::Vec(items) => Value::list(items.iter().map(|x| placed(doc, x, it)).collect()),
                other => other.clone(),
            }
        }
        Attrs::new(it.attrs.iter().map(|(k, v)| (k.clone(), placed(self, v, it))).collect())
    }

    pub fn placed_reads(&mut self, items: &[Item]) -> Vec<NodeId> {
        let mut out = Vec::new();
        for it in items {
            out.push(it.shape);
            let Some((_, xf)) = &it.instance else { continue };
            let reads = self.xyz_reads(it.shape);
            if reads.contains(&true) {
                let map = self.inverse_map(xf);
                out.extend(map.into_iter().zip(reads).filter(|(_, r)| *r).map(|((_, u), _)| u));
            }
        }
        out
    }

    fn xyz_reads(&mut self, f: NodeId) -> [bool; 3] {
        let g = &self.g;
        *self.xyz_read.entry(f).or_insert_with(|| {
            let r = g.reachable(&[f]);
            [Var::X, Var::Y, Var::Z].map(|v| r.iter().any(|&n| matches!(g.nodes[n as usize], crate::graph::Node::Var(w) if w == v)))
        })
    }

    pub fn top_assemblies(&self) -> Vec<&str> {
        let own: Vec<&Assembly> = self.assemblies.iter().filter(|a| a.of.is_none() && self.is_own_file(&a.file)).collect();
        own.iter().filter(|a| !self.placed(&a.name)).map(|a| a.name.as_str()).collect()
    }

    /// Whether `by` places the definition `def`: as a child by its name, or as the copy built from it with arguments
    /// (`(instance u (unit 40))` places `root/u`, whose `of` is `unit`).
    pub fn places(&self, by: &Assembly, def: &str) -> bool {
        let of = |child: &str| self.assembly(child).map(|a| &a.of).or_else(|| self.body(child).map(|b| &b.of)).and_then(|o| o.as_deref());
        by.instances.iter().any(|i| i.child == def || of(&i.child) == Some(def))
    }

    /// Whether any assembly places the definition `def`.
    pub fn placed(&self, def: &str) -> bool {
        self.assemblies.iter().any(|a| self.places(a, def))
    }

    /// Default target name when `--target` is omitted: `"root"` if present, else the first
    /// non-empty top-level assembly written in this file that no other assembly places, else
    /// `None` (meaning all top-level non-parameterized bodies).
    pub fn default_target_name(&self) -> Option<&str> {
        if self.body("root").is_some() || self.assembly("root").is_some() {
            return Some("root");
        }
        self.top_assemblies().into_iter().find(|&name| self.assembly(name).is_some_and(|a| !a.instances.is_empty()))
    }

    pub fn default_items(&mut self) -> Result<Vec<Item>, String> {
        if let Some(target) = self.default_target_name().map(str::to_owned) {
            return self.items(&target);
        }
        if self.bodies.is_empty() {
            return Err("document has no bodies; add (body name (shape expr))".into());
        }
        let names: Vec<String> = self.bodies.iter().filter(|b| b.of.is_none()).map(|b| b.name.clone()).collect();
        let mut out = Vec::new();
        for n in names {
            out.extend(self.items(&n)?);
        }
        Ok(out)
    }
}
