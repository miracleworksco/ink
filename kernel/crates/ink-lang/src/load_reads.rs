//! The params that chose a value worked out as the model loads.
//!
//! A value read at load (an `if`'s condition, a count, an index, an import's value, a text) leaves a constant in
//! the graph, which says nothing of the params it came from. Each is noted as it is read (`Doc::pin`,
//! `Doc::load_ctx_for`, `Doc::lookup`), and kept with what was worked out from it: a def, an argument, a loop's
//! element (`Sexp::reads`), a param's value, an attribute. So a published mass knows every param it reads
//! (`materials::configuration`).

use super::*;
use std::collections::BTreeSet;

type FxSet<T> = HashSet<T, ink_core::hash::FxHash>;

ink_core::saved! {
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Read {
    /// A number param, by index.
    Param(usize),
    /// A text param, by index.
    Text(usize),
    /// Another part's shape, frame or attribute, or a package's value: what those read is not followed here.
    Other,
    /// The number a body states as its mass, by the body's place in `LoadReads::stated`.
    Mass(usize),
    /// A field whose stated mass depends on which placement is being integrated.
    ByBody(usize),
    /// A placed field or frame, before two identical field nodes can be confused.
    Placement(usize),
    /// A structural let or loop can substitute an assembly input by its value.
    AssemblyInput,
    /// The catalog's whole-product weight in grams with a source citation, by its bits.
    ProductMass(u64),
    /// The integrand reads a density, directly or through a named field.
    Density,
    /// The solid used by a shape-of field, distinct from a frame or attribute read at that path.
    Shape(usize),
    /// A material borrowed from a named body.
    Material,
    /// An explicit argument of an assembly built with replacement parts.
    SwapInput,
}
}

/// What one value read: none, for nearly every value.
pub(crate) type ReadSet = Option<Arc<[Read]>>;

/// An argument given a body or an assembly: its value, its text and what it read.
pub(crate) type Passed = (Value, String, ReadSet);

pub(crate) fn both(a: &ReadSet, b: &ReadSet) -> ReadSet {
    match (a, b) {
        (None, x) | (x, None) => x.clone(),
        (Some(a), Some(b)) => set(a.iter().chain(b.iter()).copied()),
    }
}

ink_core::saved! {
#[derive(Clone, Default)]
pub(crate) struct LoadReads {
    /// What each evaluation under way has read, the innermost last (`Doc::reading`).
    open: std::cell::RefCell<Vec<FxSet<Read>>>,
    pub(crate) defs: FxMap<usize, Arc<[Read]>>,
    /// Those of `Doc::args`, by its index.
    pub(crate) args: Vec<ReadSet>,
    /// What gave an imported param its value.
    pub(crate) given: FxMap<Read, Arc<[Read]>>,
    /// Bodies and assemblies, each with what it places as it is built.
    pub(crate) made: FxMap<String, Arc<[Read]>>,
    /// A body's or an assembly's attribute.
    pub(crate) attrs: FxMap<(String, String), Arc<[Read]>>,
    /// Individual properties in an inline material record, including those that read nothing.
    pub(crate) properties: FxMap<(String, String), ReadSet>,
    /// What chose an instance or what it places, by its assembly and name.
    pub(crate) placed: FxMap<(String, String), Arc<[Read]>>,
    /// Each published mass's own reads, by its derived density.
    pub(crate) masses: FxMap<usize, Arc<[Read]>>,
    /// What chose the form that defines a body or an assembly.
    pub(crate) forms: FxMap<String, Arc<[Read]>>,
    /// What chose the file being read.
    pub(crate) file: ReadSet,
    /// A number that something went by with no value, or that may be another, the first: what the load made of it, it made by a
    /// 0 that stands for none, or by one of its values (`Doc::unfounded`).
    undefined: std::cell::RefCell<Option<String>>,
    either: std::cell::RefCell<Option<String>>,
    /// The first that a wire may be laid by (`Doc::either`), each choice by the allowance it turns on, and whether a wiring is read.
    wires: std::cell::RefCell<Option<String>>,
    jumps: std::cell::RefCell<FxMap<usize, String>>,
    pub(crate) wiring: std::cell::Cell<bool>,
    /// The load-time choices of the solid alone, followed through shape-of.
    pub(crate) shapes: FxMap<String, Arc<[Read]>>,
    /// Track file-level inputs separately from arguments in a shape with declared poses.
    pub(crate) tracking_pose: bool,
    /// A body with pose arguments, keyed by the arguments it has not declared to be poses.
    pub(crate) pose_defaults: FxMap<String, u128>,
    /// Whether any part so far is published for its own `mass-params`.
    pub(crate) mass_params: bool,
    /// A load read paint as data, so a change of paint can move a part.
    pub(crate) read_color: std::cell::Cell<bool>,
    /// Everything the load has read.
    all: std::cell::RefCell<FxSet<Read>>,
    /// While what is read says nothing of what the load makes (`Doc::quiet_eval`).
    quiet: std::cell::Cell<bool>,
    /// Each body whose stated mass was read as a number.
    stated: Vec<String>,
    pub(crate) by_body: Vec<FxMap<String, Option<usize>>>,
    pub(crate) paths: Vec<String>,
}

}

impl LoadReads {
    /// Follow only given values. A solved density may depend on a published mass without reading it as a number.
    pub(crate) fn mass_source(&self, reads: impl IntoIterator<Item = Read>) -> Option<usize> {
        if self.stated.is_empty() {
            return None;
        }
        let mut todo: Vec<_> = reads.into_iter().collect();
        let mut seen = FxSet::default();
        while let Some(r) = todo.pop() {
            match r {
                Read::Mass(k) => return Some(k),
                Read::ByBody(i) => return self.by_body[i].values().flatten().copied().min(),
                _ if seen.insert(r) => todo.extend(self.given.get(&r).into_iter().flat_map(|s| s.iter().copied())),
                _ => (),
            }
        }
        None
    }

    /// Resolve a named `by-body` field at the same placement as its numeric value. Outside its
    /// target any of its bodies can be nearest, so all their sources still count.
    pub(crate) fn note_integrand(&self, read: ReadSet, label: &str) {
        if let Some(read) = read {
            self.note(read.iter().filter_map(|&r| match r {
                Read::ByBody(i) => self.by_body[i].get(label).map_or(Some(r), |k| k.map(Read::Mass)),
                _ => Some(r),
            }));
        }
    }

    pub(crate) fn note_undefined(&self, why: String) {
        if !self.quiet.get() {
            self.undefined.borrow_mut().get_or_insert(why);
        }
    }

    /// As `note_undefined`, of a number that may be another: said in a warning too, as nothing else says it. One that only a
    /// wiring goes by leaves its wires open (`Doc::either`), and what they are among as it was.
    pub(crate) fn note_either(&self, why: String) {
        if self.quiet.get() {
            return;
        }
        if self.wiring.get() {
            self.wires.borrow_mut().get_or_insert(why);
            return;
        }
        self.either.borrow_mut().get_or_insert_with(|| why.clone());
        self.note_undefined(why);
    }

    /// A choice that the allowance `k` may take either way, and why.
    pub(crate) fn note_jump(&self, k: usize, why: String) {
        if !self.quiet.get() {
            self.jumps.borrow_mut().entry(k).or_insert(why);
        }
    }

    pub(crate) fn jumped(&self, reads: &[usize]) -> Option<String> {
        let jumps = self.jumps.borrow();
        reads.iter().find_map(|k| jumps.get(k)).cloned()
    }

    /// Why a wire may be laid by one of two values: a number of its own, or a choice among what the load, or `placed`, reads.
    pub(crate) fn laid_by_one(&self, placed: impl FnOnce() -> Vec<usize>) -> Option<String> {
        if let Some(why) = self.wires.borrow().clone() {
            return Some(why);
        }
        if self.jumps.borrow().is_empty() {
            return None;
        }
        let gone_by: Vec<usize> = self.all().into_iter().filter_map(|r| if let Read::Param(k) = r { Some(k) } else { None }).collect();
        self.jumped(&gone_by).or_else(|| self.jumped(&placed()))
    }

    /// Nothing `ask` reads is noted as read.
    pub(crate) fn quietly<T>(&self, ask: impl FnOnce() -> T) -> T {
        let was = self.quiet.replace(true);
        let out = ask();
        self.quiet.set(was);
        out
    }

    /// Why a number that something went by may be another.
    pub(crate) fn take_either(&self) -> Option<String> {
        self.either.take()
    }

    pub(crate) fn take_undefined(&self) -> Option<String> {
        self.undefined.take()
    }

    pub(crate) fn note(&self, read: impl IntoIterator<Item = Read>) {
        if self.quiet.get() {
            return;
        }
        let (mut open, mut all) = (self.open.borrow_mut(), self.all.borrow_mut());
        for r in read {
            all.insert(r);
            if let Some(open) = open.last_mut() {
                open.insert(r);
            }
        }
    }

    pub(crate) fn note_set(&self, read: Option<&Arc<[Read]>>) {
        if let Some(read) = read {
            self.note(read.iter().copied());
        }
    }

    pub(crate) fn all(&self) -> Vec<Read> {
        self.all.borrow().iter().copied().collect()
    }

    /// What the innermost evaluation under way has read so far.
    pub(crate) fn so_far(&self) -> ReadSet {
        set(self.open.borrow().last().into_iter().flatten().copied())
    }
}

pub(crate) fn set(read: impl IntoIterator<Item = Read>) -> ReadSet {
    let read: BTreeSet<Read> = read.into_iter().collect();
    (!read.is_empty()).then(|| read.into_iter().collect())
}

/// The packages whose solves read what they name and no more: a mass, an estimate.
const OWN: [&str; 2] = ["mass", "std"];
/// The assembly any other solves for.
const SOLVED: &str = "root";

/// Whether `e` writes the word `name` anywhere.
pub(crate) fn mentions(e: &Sexp, name: &str) -> bool {
    e.sym() == Some(name) || e.list().is_some_and(|l| l.iter().any(|x| mentions(x, name)))
}

/// What a number worked out rests on: the clauses of the form (`Doc::ext`) that solves it, or all at a path.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Rests {
    Form(usize),
    At(String),
}

impl Doc {
    /// `run`, with the params it reads at load, which what is under way around it reads too.
    pub(crate) fn reading<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> (T, ReadSet) {
        let (made, read) = self.reading_separately(run);
        self.load_reads.note_set(read.as_ref());
        (made, read)
    }

    /// For a field or a fallback whose reads the caller will note only where used.
    pub(crate) fn reading_separately<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> (T, ReadSet) {
        self.load_reads.open.get_mut().push(FxSet::default());
        let made = run(self);
        let read = self.load_reads.open.get_mut().pop().expect("pushed above");
        (made, set(read))
    }

    /// `reads` and all behind them: what gave an imported param its value, what a published mass reads for its
    /// density, what a solve reads for what it sets.
    pub(crate) fn reads_behind(&self, reads: impl IntoIterator<Item = Read>) -> BTreeSet<Read> {
        let mut todo: Vec<Read> = reads.into_iter().collect();
        let mut all = BTreeSet::new();
        while let Some(r) = todo.pop() {
            if all.insert(r) {
                self.behind(r, &mut todo);
            }
        }
        all
    }

    /// What `part` read as it was built, all it places, however deep, and what chose them.
    pub(crate) fn built_of(&self, part: &str, out: &mut BTreeSet<Read>) {
        let of = self.assembly(part).and_then(|a| a.of.as_deref()).or_else(|| self.body(part)?.of.as_deref());
        for read in [self.load_reads.made.get(part), self.load_reads.forms.get(of.unwrap_or(part))].into_iter().flatten() {
            out.extend(read.iter().copied());
        }
        for i in self.assembly(part).into_iter().flat_map(|a| &a.instances) {
            self.built_of(&i.child, out);
        }
    }

    /// Use the same read sets as defs, calls, let bindings and expanded loops.
    pub(crate) fn read_placement(&mut self, path: String) {
        if self.building.is_some() {
            return;
        }
        // A named body has its own coordinates but can wrap a placed field.
        // Look through it even on a shape cache hit. A specialized body can
        // itself be named after the instance path, which is still placed.
        if !path.contains('/') && self.body(&path).is_some() {
            if let Some(reads) = self.load_reads.made.get(&path) {
                self.load_reads.note(reads.iter().copied().filter(|r| matches!(r, Read::Placement(_))));
            }
            return;
        }
        let k = self.read_path(&path);
        self.load_reads.note([Read::Placement(k)]);
    }

    fn read_path(&mut self, path: &str) -> usize {
        let paths = &mut self.load_reads.paths;
        paths.iter().rposition(|p| p == path).unwrap_or_else(|| {
            paths.push(path.to_owned());
            paths.len() - 1
        })
    }

    pub(crate) fn read_solid(&mut self, path: &str) {
        let i = self.read_path(path);
        self.load_reads.note([Read::Shape(i)]);
    }

    /// What chose a referenced shape, even where a load-time switch left no field node.
    pub(crate) fn note_shape(&self, path: &str) {
        let Some(part) = self.note_path(path) else { return };
        let mut choices = BTreeSet::new();
        if let Some(body) = self.body(part) {
            for read in [self.load_reads.shapes.get(part), self.load_reads.forms.get(body.of.as_deref().unwrap_or(part))].into_iter().flatten() {
                choices.extend(read.iter().copied());
            }
        } else {
            self.built_of(part, &mut choices);
        }
        self.load_reads.note(choices.into_iter().filter(|r| matches!(r, Read::Param(_) | Read::Text(_))));
    }

    /// Notes what chose each instance down `path`.
    pub(crate) fn note_path<'a>(&'a self, path: &'a str) -> Option<&'a str> {
        let mut steps = path.split('/');
        let mut part = steps.next().unwrap_or_default();
        for step in steps {
            self.load_reads.note_set(self.load_reads.placed.get(&(part.to_string(), step.to_string())));
            part = &self.assembly(part)?.instances.iter().find(|i| i.name == step)?.child;
        }
        Some(part)
    }

    /// Notes what every word and value of `e` was made from: a clause's own words are not evaluated.
    pub(crate) fn note_words(&self, e: &Sexp) {
        self.load_reads.note_set(e.reads.as_ref());
        e.list().into_iter().flatten().for_each(|x| self.note_words(x));
    }

    /// What chose `form`, which defines `name`: what chose its file, and the lists of the loops it is made in, but
    /// those its name is made from: a loop makes many under names of their own, and one or none under a fixed one.
    pub(crate) fn form_reads(&self, form: &Sexp, name: &Sexp) -> ReadSet {
        let of_name = name.reads.as_deref().unwrap_or_default();
        let chose = form.reads.iter().flat_map(|r| r.iter().copied()).filter(|r| !of_name.contains(r));
        both(&set(chose), &self.load_reads.file)
    }

    /// Whether a package works out a number `fields` read, a force in a joint: it comes of all in the design with a mass
    /// or a place (`SOLVED`).
    fn works_out(&self, fields: &[NodeId]) -> bool {
        self.solves_read(fields).iter().any(|&i| !OWN.contains(&self.ext[self.solves[i].ext].package))
    }

    /// `top` and each part that it places however deep, by their names.
    fn all_in(&self, top: &str) -> FxSet<String> {
        let (mut all, mut todo) = (FxSet::default(), Vec::from([top.to_string()]));
        while let Some(p) = todo.pop() {
            if !all.contains(&p) {
                todo.extend(self.assembly(&p).into_iter().flat_map(|a| a.instances.iter().map(|i| i.child.clone())));
                all.insert(p);
            }
        }
        all
    }

    // An exponential is defined everywhere, so it needn't inhibit folding. In a scalar
    // input to a solve, though, its rounding to zero or infinity can lose a whole load.
    fn check_solve_input(&self, f: NodeId) -> bool {
        use graph::Node;
        self.g.may_lack_a_result(f)
            || (!matches!(self.g.nodes[f as usize], Node::Const(_) | Node::Var(_))
                && !self.g.depends_on_spatial(f)
                && self.g.reachable(&[f]).into_iter().any(|n| matches!(self.g.nodes[n as usize], Node::Un(UnOp::Exp, _))))
    }

    /// The numbers a package works by, of all under the assembly `top` and of its forms, that may have no result: what is
    /// measured of a part, where each stands and what moves it.
    fn numbers_in(&self, top: &str) -> Vec<NodeId> {
        let mut out = self.numbers_of(top);
        out.extend(self.ext.iter().filter(|e| !OWN.contains(&e.package)).flat_map(|e| self.form_inputs(e)).filter(|&f| self.check_solve_input(f)));
        out
    }

    /// `numbers_in`, of the part `top` and all that it places alone.
    fn numbers_of(&self, top: &str) -> Vec<NodeId> {
        fn at(out: &mut Vec<NodeId>, x: &crate::Xf) {
            out.extend(x.r.iter().flatten().chain(&x.t));
        }
        let mut out = Vec::new();
        // What each was made of stands at values of its own: it is no part of the design.
        for p in self.all_in(top) {
            if let Some(b) = self.body(&p) {
                out.push(b.shape);
                b.attrs.iter().for_each(|(_, v)| v.fields_into(&mut out, false));
            }
            let Some(asm) = self.assembly(&p) else { continue };
            out.extend(asm.mass.iter().flat_map(|m| std::iter::once(m.mass).chain(m.density)).chain(asm.coordinate_inputs.iter().copied()));
            for r in &asm.relations {
                out.extend(r.zone.iter().flat_map(|z| std::iter::once(z.a).chain(z.b)));
                out.extend(r.kind.iter().flat_map(|k| &k.clauses).flat_map(|c| self.inputs_of(&c.reads, true)));
            }
            out.extend(asm.clauses.iter().flat_map(|c| self.inputs_of(&c.reads, true)));
            for i in &asm.instances {
                at(&mut out, &i.at);
                out.extend(i.facts.iter().map(|f| f.value));
                let Some(j) = &i.joint else { continue };
                out.push(j.drive);
                out.extend([j.limits, j.speed_limits].into_iter().flatten().flat_map(|(lo, hi)| [lo, hi]));
                out.extend(j.clauses.iter().flat_map(|c| self.inputs_of(&c.reads, true)));
            }
        }
        out.sort_unstable();
        out.dedup();
        out.retain(|&f| self.check_solve_input(f));
        out
    }

    /// What the solves behind `fields` rest on.
    pub(crate) fn rests_of(&self, fields: &[NodeId]) -> Vec<Rests> {
        let all = self.works_out(fields).then(|| Rests::At(SOLVED.to_string()));
        self.solves_read(fields).iter().map(|&i| Rests::Form(self.solves[i].ext)).chain(all).collect()
    }

    /// The numbers of `on` that may have no result.
    pub(crate) fn numbers_on(&self, on: &Rests) -> Vec<NodeId> {
        match on {
            Rests::Form(e) => self.form_inputs(&self.ext[*e]).into_iter().filter(|&f| self.check_solve_input(f)).collect(),
            Rests::At(path) => self.numbers_at(path),
        }
    }

    /// The numbers that what is worked out of `path` rests on, that may have no result. A design's own name asks for those
    /// of all in it, and of the forms of the packages that work on it; a path below for what is stated of it and all it is
    /// made of.
    fn numbers_at(&self, path: &str) -> Vec<NodeId> {
        let mut steps = path.split('/');
        let mut part = steps.next().unwrap_or_default().to_string();
        if part == path {
            return self.numbers_in(path);
        }
        let mut stated = Vec::new();
        for step in steps {
            let Some(i) = self.assembly(&part).and_then(|a| a.instances.iter().find(|i| i.name == step)) else { break };
            stated.extend(i.facts.iter().map(|f| f.value));
            part = i.child.clone();
        }
        stated.extend(self.numbers_of(&part));
        stated
    }

    /// `f`'s value as the file loads, read by nothing the load makes.
    pub(crate) fn quiet_eval(&self, f: NodeId) -> f64 {
        let was = self.load_reads.quiet.replace(true);
        let v = self.load_eval(f);
        self.load_reads.quiet.set(was);
        v
    }

    /// A field reads the body's own attribute, or the material that supplied it. As with its shape,
    /// a part may be made with a density derived from a stated mass. Integrating that density weighs
    /// the part as made, while reading a copy of the stated number proves nothing about its weight.
    pub(crate) fn note_property(&mut self, body: &str, attrs: &Attrs, key: &str, target: &str) {
        match key {
            "mass" => self.note_mass(target),
            "density" => self.load_reads.note([Read::Density]),
            _ => {
                let at = (body.to_string(), key.to_string());
                let reads = if attrs.iter().any(|(k, _)| k == key) {
                    self.load_reads.attrs.get(&at)
                } else if let Some(read) = self.load_reads.properties.get(&at) {
                    read.as_ref()
                } else {
                    self.load_reads.attrs.get(&(body.to_string(), "material".into()))
                };
                self.load_reads.note_set(reads);
            }
        }
    }

    /// Notes that the mass the body at `path` states was read as a number.
    pub(crate) fn note_mass(&mut self, path: &str) {
        let stated = &mut self.load_reads.stated;
        let k = stated.iter().position(|p| p == path).unwrap_or_else(|| {
            stated.push(path.to_string());
            stated.len() - 1
        });
        self.load_reads.note([Read::Mass(k)]);
    }

    /// The body whose stated mass `reads` or what `fields` read came from, through any def, param or choice.
    pub(crate) fn mass_behind(&self, reads: &ReadSet, fields: &[NodeId]) -> Option<&str> {
        if self.load_reads.stated.is_empty() {
            return None;
        }
        let params = self.params_read(fields).into_iter().map(Read::Param);
        let k = self.load_reads.mass_source(reads.iter().flat_map(|r| r.iter().copied()).chain(params))?;
        Some(&self.load_reads.stated[k])
    }

    /// What gave the param about to be made its value, unless an override did.
    pub(crate) fn given_by(&mut self, name: &str, r: Read, reads: ReadSet) {
        if let Some(reads) = reads.filter(|_| !self.overrides.iter().any(|(n, _)| n == name)) {
            self.load_reads.given.insert(r, reads);
        }
    }

    /// What is one step behind `r`.
    pub(crate) fn behind(&self, r: Read, out: &mut Vec<Read>) {
        out.extend(self.load_reads.given.get(&r).into_iter().flat_map(|s| s.iter().copied()));
        if let Read::Param(k) = r {
            out.extend(self.load_reads.masses.get(&k).into_iter().flat_map(|s| s.iter().copied()));
            let solved = self.solves.iter().find(|s| self.ext[s.ext].package != "mass" && s.owns.contains(&k));
            out.extend(solved.into_iter().flat_map(|s| s.reads.iter().map(|&k| Read::Param(k))));
        }
    }

    pub(crate) fn read_name(&self, r: Read) -> &str {
        match r {
            Read::Param(k) => &self.params[k].name,
            Read::Text(i) => &self.texts[i].name,
            Read::Other
            | Read::Mass(_)
            | Read::ByBody(_)
            | Read::Placement(_)
            | Read::AssemblyInput
            | Read::Density
            | Read::Material
            | Read::SwapInput
            | Read::Shape(_)
            | Read::ProductMass(_) => "",
        }
    }
}
