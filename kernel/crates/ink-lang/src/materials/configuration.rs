//! The configuration a published mass is published for.
//!
//! It is the file as it loads with nothing overridden but what the mass reads (and what its `mass-params` say). Where
//! only fields read an overridden param, its published value goes back into the tapes (`PublishedMass::at`). Where
//! the load read one (a count of holes, a branch, a text), what it built holds no param to put back: once the mass is
//! asked for, the file is loaded as published too, and the density is the one found there.

use super::published::PublishedMass;
use super::*;
use crate::load_reads::Read;
use ink_core::interval::I;
use std::collections::BTreeSet;
use std::sync::Arc;

ink_core::saved! {
/// What a mass that this load's shapes cannot weigh is published for.
pub(crate) struct Published {
    /// The body or assembly that states it, and its definition.
    of: String,
    def: String,
    /// What to load the file with, and the params that leaves at other values than this load's.
    overrides: Vec<(String, Given)>,
    off: Vec<Read>,
    /// The number params the mass reads.
    reads: Vec<usize>,
    /// The mass here, as the file loads. It is the same there, unless something not known to chose it.
    mass: f64,
}
}

// Asked for once a load is done, so in none kept after its imports.
ink_core::saved!(never Found, Configuration);

/// What loading the file as published found.
#[derive(Clone)]
pub(crate) enum Found {
    There(Arc<There>),
    Unknown(Refused),
}

/// A density in the file as published.
pub(crate) struct There {
    params: Arc<Vec<f64>>,
    /// Its solve, after those it reads.
    solves: Vec<Link>,
    /// Each param the mass reads, here and there.
    reads: Vec<(usize, usize)>,
    /// Those of a load with coordinates (`Reload::with_coordinates`), which the file has not: 0 at rest.
    rest: Vec<usize>,
}

#[derive(Clone)]
struct Link {
    solve: Solve,
    provider: Arc<dyn ParamProvider>,
    /// Whether what it is found from bounds it (`Doc::measurement_inputs`).
    bounded: bool,
}

impl Link {
    fn inputs(&self, known: &[ProvidedParam]) -> Vec<ProvidedParam> {
        known.iter().filter(|b| self.solve.reads.contains(&b.param)).cloned().collect()
    }
}

impl There {
    /// Its own solve, the params there with every density it reads worked out, and their bounds.
    fn before(&self, params: &[f64], t: f64) -> Result<(&Link, Vec<f64>, Vec<ProvidedParam>), Refused> {
        if self.rest.iter().any(|&k| params[k] != 0.0) {
            return Err(Refused::from("a mass that moves with a joint, in a part an overridden param built, is known only at rest"));
        }
        let mut there = self.params.to_vec();
        for &(here, k) in &self.reads {
            there[k] = params[here];
        }
        let (own, first) = self.solves.split_last().expect("its own solve");
        let mut known = Vec::new();
        for link in first {
            let mut bounds = Vec::new();
            link.provider.provide_with_bounds(&mut there, t, &link.inputs(&known), &mut bounds)?;
            known.extend(bounds.into_iter().filter(|_| link.bounded));
        }
        let inputs = own.inputs(&known);
        Ok((own, there, inputs))
    }

    pub(super) fn density(&self, params: &[f64], t: f64) -> Result<(f64, Option<I>, Option<String>), Refused> {
        let (own, mut there, inputs) = self.before(params, t)?;
        let mut bounds = Vec::new();
        let unsettled = own.provider.provide_with_bounds(&mut there, t, &inputs, &mut bounds)?;
        let k = own.solve.owns[0];
        Ok((there[k], bounds.iter().find(|b| b.param == k && own.bounded).map(|b| b.range), unsettled))
    }

    pub(super) fn feasibility(&self, params: &[f64], t: f64) -> Result<Option<String>, Refused> {
        let (own, there, inputs) = self.before(params, t)?;
        own.provider.feasibility(&there, t, Some(&inputs))
    }
}

/// What the file as published has instead of the mass asked.
enum Other {
    NotLoaded,
    NotMade,
    Mass(f64),
    NoUnweighed,
}

/// A mass of the file as published: its density's param, and its value as the file loads.
type Stated = (Option<usize>, f64);

/// The file as loaded for what a mass is published for: what its densities are found from.
pub(crate) struct Configuration {
    params: Arc<Vec<f64>>,
    index: HashMap<String, usize>,
    /// Each solve in order, and the published mass in it whose shapes are not this file's as published either.
    links: Vec<(Link, Option<PublishedMass>)>,
    /// Every body and assembly: its definition, and its mass if it has one.
    parts: HashMap<String, (String, Option<Stated>)>,
    /// What each instance of an assembly places.
    children: HashMap<String, HashMap<String, String>>,
    files: Vec<(std::path::PathBuf, Option<u128>)>,
}

impl Configuration {
    fn of(doc: &Doc) -> Configuration {
        let link = |s: &Solve| {
            let e = &doc.ext[s.ext];
            let bounded = e.package == "mass" && (doc.g.grids.is_empty() || doc.g.sources(&doc.form_inputs(e)).is_empty());
            let provider = e.form.provider(doc).expect("a solve provides params");
            (Link { solve: s.clone(), provider, bounded }, e.downcast::<PublishedMass>().filter(|p| p.elsewhere.is_some()).cloned())
        };
        let param = |f: NodeId| match doc.g.nodes[f as usize] {
            graph::Node::Var(Var::Param(k)) => Some(k as usize),
            _ => None,
        };
        let field = |attrs: &Attrs, key: &str| {
            attrs.iter().find_map(|(k, v)| match v {
                Value::Field(f, _) if k == key => Some(*f),
                _ => None,
            })
        };
        let bodies = doc.bodies.iter().map(|b| {
            let stated = field(&b.attrs, "mass").map(|m| (field(&b.attrs, "density").and_then(param), doc.quiet_eval(m)));
            (b.name.clone(), (b.of.as_ref().unwrap_or(&b.name).clone(), stated))
        });
        // One built with arguments that leave its mass as defined weighs as defined (`Doc::assembly_mass`).
        let mass = |a: &Assembly| a.mass.clone().or_else(|| doc.assembly(a.of.as_deref()?)?.mass.clone());
        let assemblies = doc.assemblies.iter().map(|a| {
            let stated = mass(a).map(|m| (m.density.and_then(param), doc.quiet_eval(m.mass)));
            (a.name.clone(), (a.of.as_ref().unwrap_or(&a.name).clone(), stated))
        });
        Configuration {
            params: Arc::new(doc.load_params()),
            index: doc.params.iter().enumerate().rev().map(|(k, p)| (p.name.clone(), k)).collect(),
            links: doc.solves.iter().map(link).collect(),
            parts: bodies.chain(assemblies).collect(),
            children: doc.assemblies.iter().map(|a| (a.name.clone(), a.instances.iter().map(|i| (i.name.clone(), i.child.clone())).collect())).collect(),
            files: doc.files_read.clone(),
        }
    }

    /// The body or assembly named `of` in this load: under its own name, or what is placed where it is named for
    /// (one built with arguments is named for its first place, which another may be there).
    fn part<'a>(&'a self, of: &'a str) -> Option<&'a str> {
        if self.parts.contains_key(of) {
            return Some(of);
        }
        let (asm, instance) = of.rsplit_once('/')?;
        self.children.get(self.part(asm)?)?.get(instance).map(String::as_str)
    }

    /// The solves `k` is found from, each after what it reads (as `Doc::order_solves` has them), its own last.
    fn under(&self, k: usize) -> Option<BTreeSet<usize>> {
        let own = self.links.iter().position(|(l, _)| l.solve.owns.contains(&k))?;
        let mut needed = BTreeSet::from([own]);
        for i in (0..=own).rev() {
            if needed.contains(&i) {
                needed.extend((0..i).filter(|&j| self.links[j].0.solve.owns.iter().any(|k| self.links[i].0.solve.reads.contains(k))));
            }
        }
        Some(needed)
    }
}

impl Doc {
    /// What the mass of `of` is published for, where the shapes built here cannot give its density. `follows` is what
    /// the mass reads and all behind it, `fields` its shapes and the densities it subtracts,
    /// `built` what those read as they were built, `given` its `mass-params`.
    pub(super) fn published_elsewhere(
        &self,
        (of, def): (&str, &str),
        mass: NodeId,
        follows: &BTreeSet<Read>,
        fields: &[NodeId],
        built: BTreeSet<Read>,
        given: &[(usize, f64)],
    ) -> Option<Arc<Published>> {
        if self.overrides.is_empty() && given.is_empty() {
            return None;
        }
        let now = self.load_params();
        let off = |r: Read| match given.iter().find(|g| r == Read::Param(g.0)) {
            Some(&(k, v)) => now[k] != v,
            None => self.overridden(r),
        };
        // What an inner density or a solve reads for itself cannot be put back either. Where a part of another is read,
        // anything the load read may be behind it.
        let mut behind: Vec<Read> = built.iter().copied().collect();
        if built.contains(&Read::Other) || follows.contains(&Read::Other) {
            behind.extend(self.load_reads.all());
        }
        for k in self.params_read(fields) {
            self.behind(Read::Param(k), &mut behind);
        }
        let off: BTreeSet<Read> = self.reads_behind(behind).into_iter().filter(|&r| !follows.contains(&r) && off(r)).collect();
        if off.is_empty() {
            return None;
        }
        let names: HashSet<&str> = follows.iter().map(|&r| self.read_name(r)).collect();
        let mut overrides: Vec<(String, Given)> = self.overrides.iter().filter(|(n, _)| names.contains(n.as_str())).cloned().collect();
        overrides.extend(
            given.iter().map(|&(k, v)| (self.params[k].name.clone(), Given { unit: self.param_unit_at(k), ..Given::from(v) })).filter(|(n, _)| !names.contains(n.as_str())),
        );
        let reads = follows.iter().filter_map(|r| if let Read::Param(k) = *r { Some(k) } else { None }).collect();
        Some(Arc::new(Published { of: of.to_string(), def: def.to_string(), overrides, off: off.into_iter().collect(), reads, mass: self.quiet_eval(mass) }))
    }

    /// Whether this load gives the param of `r` another value than its file does.
    pub(crate) fn overridden(&self, r: Read) -> bool {
        let Some((_, given)) = self.overrides.iter().find(|(n, _)| n == self.read_name(r)) else { return false };
        match r {
            Read::Param(k) => given.value != self.params[k].default,
            Read::Text(i) => self.texts[i].set_at.is_some() || self.texts[i].value != self.texts[i].default,
            Read::Other
            | Read::Mass(_)
            | Read::ByBody(_)
            | Read::Placement(_)
            | Read::AssemblyInput
            | Read::Density
            | Read::Material
            | Read::SwapInput
            | Read::Shape(_)
            | Read::ProductMass(_) => false,
        }
    }

    /// Loads what the published masses among `solves` are published for, where this load cannot weigh them. A file
    /// loaded for that settles none itself: it is asked for one mass, and what that rests on.
    pub(crate) fn settle_masses(&mut self, solves: &[usize]) {
        if self.for_weighing() {
            return;
        }
        let asked: Vec<(usize, Arc<Published>)> = (solves.iter())
            .filter_map(|&i| {
                let ext = self.solves[i].ext;
                let published = self.ext[ext].downcast::<PublishedMass>()?.elsewhere.clone()?;
                (!self.found.contains_key(&ext)).then_some((ext, published))
            })
            .collect();
        if asked.is_empty() {
            return;
        }
        // The last first: a load as far as it has made those before it too (`configuration`).
        for (ext, published) in asked.into_iter().rev() {
            if let Some(found) = self.as_published(&published) {
                self.found.insert(ext, found);
            }
        }
        *self.follow.borrow_mut() = None;
    }

    /// Drops what `settle_masses` found, which rests on the whole file: a copy kept after its imports holds however the
    /// rest of it changes.
    pub(crate) fn forget_published(&mut self) {
        for ext in std::mem::take(&mut self.found).into_keys() {
            self.provided.get_mut().remove(&ext);
        }
        self.configurations.clear();
        self.weighing_sources.clear();
        *self.follow.get_mut() = None;
    }

    /// Finds again, for this file as it is now, what the masses this copy had asked for rest on.
    pub(crate) fn settle_wanted(&mut self) {
        let wanted: Vec<usize> = (0..self.solves.len()).filter(|&i| self.solves[i].owns.iter().any(|k| self.wanted.contains(k))).collect();
        self.settle_masses(&wanted);
    }

    /// `None` where the time limit or a cancel stopped it: not known yet.
    fn as_published(&mut self, p: &Published) -> Option<Found> {
        // A form reads only what stands before it, so the file as far as the part says what the whole of it would.
        if !p.of.contains('/')
            && let Ok(found @ Found::There(_)) = self.stated_at(p, Some(&p.of))?
        {
            return Some(found);
        }
        let (there, fix_params) = match self.stated_at(p, None)? {
            Ok(found) => return Some(found),
            Err(Other::NotLoaded) => ("the file does not load".to_string(), false),
            Err(Other::NotMade) => ("no such part is made".into(), false),
            Err(Other::Mass(m)) => (format!("its mass is {m} g"), false),
            Err(Other::NoUnweighed) => ("no unweighed body is placed there (so that mass weighs nothing)".into(), true),
        };
        // Every param this load gives a value of its own that the mass does not read: any may have made the part.
        let given: Vec<&str> = self.overrides.iter().map(|(n, _)| n.as_str()).filter(|n| !p.overrides.iter().any(|(m, _)| m == n)).collect();
        let (at, say) = match given[..] {
            [] if fix_params => ("as its mass-params say".into(), ". Set (attr mass-params ...) to a configuration where that mass weighs a body".into()),
            [] => ("as its mass-params say".into(), String::new()),
            _ => (
                format!("with {} as the file has {}", given.join(", "), if given.len() == 1 { "it" } else { "them" }),
                format!(". Say what it is published for, e.g. (attr mass-params (data {} VALUE))", given.join(" VALUE ")),
            ),
        };
        Some(Found::Unknown(format!("the size the mass of '{}' is published for is not known: it is {} g here, and {at} {there}{say}", p.of, p.mass).into()))
    }

    /// The density of `p` in the file loaded as it is published for, where that states the mass it has here.
    fn stated_at(&mut self, p: &Published, until: Option<&str>) -> Option<Result<Found, Other>> {
        let unknown = |why: &str| Some(Ok(Found::Unknown(format!("the mass of '{}' is not known here: {why}", p.of).into())));
        let Ok(file) = self.configuration(&p.overrides, until)? else { return Some(Err(Other::NotLoaded)) };
        // Another definition's part in its place is not it, whatever that weighs.
        let density = match file.part(&p.of).map(|part| &file.parts[part]).filter(|(def, _)| *def == p.def).map(|(_, stated)| *stated) {
            Some(Some((Some(density), mass))) if mass == p.mass => density,
            Some(Some((None, mass))) if mass == p.mass => return Some(Err(Other::NoUnweighed)),
            Some(Some((_, mass))) => return Some(Err(Other::Mass(mass))),
            Some(None) => return unknown("it is not stated as published"),
            None => return Some(Err(Other::NotMade)),
        };
        let coordinates: Vec<usize> = self.coords.iter().flat_map(|c| [Some(c.param), c.jet.map(|j| j.0), c.jet.map(|j| j.1)]).flatten().chain(self.state_t).collect();
        let (rest, reads): (Vec<usize>, Vec<usize>) = p.reads.iter().partition(|k| coordinates.contains(k));
        let Some(reads) = reads.into_iter().map(|k| Some((k, *file.index.get(&self.params[k].name)?))).collect::<Option<Vec<_>>>() else {
            return unknown("a param it reads is not in the file as published");
        };
        let Some(under) = file.under(density) else { return unknown("no density is found for it as published") };
        let own = *under.last().expect("its own solve");
        // What a package works out may come of all in the design.
        if until.is_some() && under.iter().any(|&i| !file.links[i].0.bounded) {
            return unknown("the whole design may decide it");
        }
        let mut solves = Vec::new();
        for i in under {
            let (link, inner) = &file.links[i];
            let mut link = link.clone();
            if let Some(inner) = inner {
                let elsewhere = inner.elsewhere.clone().expect("kept for that");
                if i == own {
                    return unknown("its own shapes change as published");
                }
                // Another mass inside it, published for a third configuration.
                let found = self.as_published(&elsewhere)?;
                link.provider = Arc::new(PublishedMass { found: Some(found), ..inner.clone() });
            }
            solves.push(link);
        }
        Some(Ok(Found::There(Arc::new(There { params: file.params.clone(), solves, reads, rest }))))
    }

    /// This file loaded with `overrides` instead, once: as far as the part `until`, or any longer load of it that has that.
    fn configuration(&mut self, overrides: &[(String, Given)], until: Option<&str>) -> Option<Result<Arc<Configuration>, String>> {
        let key = (format!("{overrides:?}"), until.map(str::to_string));
        let has = |part: &str| self.configurations.iter().find(|((given, _), made)| *given == key.0 && made.as_ref().is_ok_and(|file| file.parts.contains_key(part)));
        if let Some(made) = self.configurations.get(&key).or_else(|| Some(has(until?)?.1)) {
            return Some(made.clone());
        }
        let made = match self.load_for_weighing(overrides, until) {
            Some(Ok(Doc { unfounded: Some(why), .. })) => Err(why),
            Some(Ok(doc)) if until.is_some() && !doc.settled_so_far() => Err("the whole design may decide it".into()),
            Some(Ok(doc)) => Ok(Arc::new(Configuration::of(&doc))),
            Some(Err(_)) if self.nobody_waits()() => return None,
            Some(Err(e)) => Err(e.message),
            None => Err("its source is not held".into()),
        };
        if let Ok(file) = &made {
            let news: Vec<_> = file.files.iter().filter(|f| !self.files_read.contains(f)).cloned().collect();
            self.files_read.extend(news);
        }
        self.configurations.insert(key, made.clone());
        Some(made)
    }
}
