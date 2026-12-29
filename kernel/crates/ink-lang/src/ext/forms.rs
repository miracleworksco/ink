use super::*;
use ink_core::save::{Loader, Save, Saver};
use std::any::Any;
use std::sync::Arc;

#[derive(Clone)]
pub struct ExtForm {
    pub package: &'static str,
    pub head: &'static str,
    pub name: String,
    pub form: Arc<dyn Form>,
    pub reads: Reads,
    pub file: Arc<str>,
    pub scope: Scope,
    pub line: u32,
    pub col: u32,
}

impl Save for ExtForm {
    fn save(&self, w: &mut Saver) {
        let ExtForm { package, head, name, form, reads, file, scope, line, col } = self;
        ink_core::saved!(to w; package, head, name, reads, file, scope, line, col);
        Kept::save(form.as_ref() as &dyn Any, w);
    }
    fn load(r: &mut Loader) -> Option<ExtForm> {
        let ((package, head, name, reads), (file, scope, line, col)) = Save::load(r)?;
        let KeptAs::Form(form) = Kept::load(r)? else { return None };
        Some(ExtForm { package, head, name, form, reads, file, scope, line, col })
    }
}

impl ExtForm {
    pub(crate) fn downcast<T: Form>(&self) -> Option<&T> {
        (self.form.as_ref() as &dyn Any).downcast_ref::<T>()
    }

    pub(super) fn said(&self) -> String {
        format!("{} '{}'", self.head, self.form.name())
    }
}

ink_core::saved! {
#[derive(Clone, Debug, Default)]
pub struct Reads {
    pub fields: Vec<NodeId>,
    pub own_clock: Vec<NodeId>,
    pub worst: Vec<NodeId>,
    pub forms: Vec<usize>,
}
}

impl Doc {
    pub(crate) fn keep_form(&mut self, package: &'static str, head: &'static str, form: &Sexp, f: Arc<dyn Form>, reads: Reads) -> R<()> {
        let provider = f.provider(self);
        let name = self.public(f.name());
        self.file_mut(self.scope.file).objects.insert(f.name().to_string(), name.clone());
        self.ext.push(ExtForm { package, head, name, form: f, reads, scope: self.scope, file: self.file.clone(), line: form.line, col: form.col });
        if let Some(p) = provider {
            let ext = self.ext.len() - 1;
            let owns = p.owns();
            let mut reads: Vec<usize> = self.params_read(&self.inputs_of(&self.ext[ext].reads, true)).into_iter().filter(|k| !owns.contains(k)).collect();
            reads.sort_unstable();
            reads.dedup();
            let mut solves = self.solves.clone();
            if !p.on_demand() {
                self.want_params(&reads);
            }
            solves.push(Solve { ext, owns: owns.to_vec(), reads, on_t: p.uses_t(), on_demand: p.on_demand(), warm_starts: p.warm_starts() });
            let mut solves = self.order_solves(solves, None).map_err(|m| self.err(form, m))?;
            for i in 0..solves.len() {
                let (before, rest) = solves.split_at_mut(i);
                rest[0].on_t |= before.iter().any(|b| b.on_t && b.owns.iter().any(|k| rest[0].reads.contains(k)));
            }
            self.solves = solves;
            *self.follow.borrow_mut() = None;
            self.varies_held().map_err(|m| {
                let hint = "write the solve before what differentiates through what it sets (a diff)";
                self.err_hint(form, format!("{}: {m}", self.ext[ext].said()), Some(hint.into()))
            })?;
            self.changes_no_use(ext).map_err(|(m, hint)| self.err_hint(form, m, Some(hint)))?;
            self.solve_at_load();
        }
        Ok(())
    }

    fn changes_no_use(&self, ext: usize) -> Result<(), (String, String)> {
        let Some(at) = self.solves.iter().position(|s| s.ext == ext) else { return Ok(()) };
        let name = |s: &Solve| self.ext[s.ext].said();
        let new = &self.solves[at];
        let mut changed: Vec<(usize, Option<&Solve>)> = new.owns.iter().map(|&k| (k, None)).collect();
        for s in &self.solves[at + 1..] {
            if s.reads.iter().any(|k| changed.iter().any(|(c, _)| c == k)) {
                changed.extend(s.owns.iter().map(|&k| (k, Some(s))));
            }
        }
        for (k, by) in changed {
            let Some(site) = self.materialized(k).or_else(|| self.covered(k).map(|c| c.1.to_string())) else { continue };
            let p = &self.params[k].name;
            let what = match by {
                None => format!("{} sets '{p}'", name(new)),
                Some(s) => format!("{} changes '{p}' ({} solves it from what this one sets)", name(new), name(s)),
            };
            return Err((
                format!("{what}, whose value is used at load time at {site}. A solved value cannot shape the model at load time, whatever the solve order"),
                inexact::USE_IN_FIELDS.into(),
            ));
        }
        Ok(())
    }

    pub fn form_inputs(&self, e: &ExtForm) -> Vec<NodeId> {
        self.inputs_of(&e.reads, true)
    }

    pub fn form_motion_inputs(&self, e: &ExtForm) -> Vec<NodeId> {
        self.inputs_of(&e.reads, false)
    }

    pub(crate) fn inputs_of(&self, reads: &Reads, include_own_clock: bool) -> Vec<NodeId> {
        self.collect_inputs(reads, include_own_clock, None)
    }

    pub(crate) fn collect_inputs(&self, reads: &Reads, include_own_clock: bool, checked_by: Option<&dyn Form>) -> Vec<NodeId> {
        let mut fields = Vec::new();
        let mut add = |r: &Reads, source: Option<&dyn Form>| {
            let params = |f| {
                self.g.motion_reads(f).iter().filter_map(|read| match *read {
                    crate::graph::MotionRead::Param(k) => self.g.var_node(Var::Param(k)),
                    _ => None,
                })
            };
            if let Some((provider, source)) = checked_by.zip(source) {
                for &f in &r.fields {
                    if provider.checks_clock(source, f) && self.solves_read(&[f]).is_empty() {
                        fields.extend(params(f));
                    } else {
                        fields.push(f);
                    }
                }
            } else {
                fields.extend(&r.fields);
            }
            if include_own_clock {
                fields.extend(&r.own_clock);
                fields.extend(&r.worst);
            } else if !r.own_clock.is_empty() {
                fields.extend(self.g.reachable(&r.own_clock).into_iter().filter(|&n| matches!(self.g.nodes[n as usize], crate::graph::Node::Var(Var::X | Var::Y | Var::Z))));
                for &f in &r.own_clock {
                    fields.extend(params(f));
                }
            }
        };
        add(reads, None);
        let mut todo = reads.forms.clone();
        let mut seen = HashSet::new();
        while let Some(i) = todo.pop() {
            if seen.insert(i) {
                add(&self.ext[i].reads, Some(self.ext[i].form.as_ref()));
                todo.extend(&self.ext[i].reads.forms);
            }
        }
        fields
    }

    pub fn forms<T: Form>(&self) -> impl Iterator<Item = &T> + '_ {
        self.ext.iter().filter_map(ExtForm::downcast)
    }

    pub fn form<T: Form>(&self, name: &str) -> Option<&T> {
        self.ext.iter().filter(|e| e.name == name).find_map(ExtForm::downcast)
    }

    pub fn pick<T: Form>(&self, kind: &str, name: Option<&str>) -> Result<&T, InkError> {
        self.picked::<T>(kind, name).map(|e| e.downcast().expect("a form of its type"))
    }

    pub fn picked<T: Form>(&self, kind: &str, name: Option<&str>) -> Result<&ExtForm, InkError> {
        let all: Vec<&ExtForm> = self.ext.iter().filter(|e| e.downcast::<T>().is_some()).collect();
        let names: Vec<&str> = all.iter().map(|e| e.name.as_str()).collect();
        let there = if names.is_empty() { format!("the document has no {kind}") } else { format!("the document's {kind} names: {}", names.join(", ")) };
        match name {
            Some(n) => match all.iter().filter(|e| e.name == n).collect::<Vec<_>>()[..] {
                [e] => Ok(e),
                [] => Err(InkError::msg(format!("no {kind} named '{n}' ({there})"))),
                [a, b, ..] => Err(InkError {
                    hint: Some(format!("import the file one is in ({} or {}) under a namespace, (import \"FILE\" as NAME), and name it NAME.{n}", a.file, b.file)),
                    ..InkError::msg(format!("more than one {kind} is named '{n}' ({}:{} and {}:{})", a.file, a.line, b.file, b.line))
                }),
            },
            None if all.len() == 1 => Ok(all[0]),
            None if all.is_empty() => Err(InkError::msg(there)),
            None => Err(InkError::msg(format!("the document has more than one {kind} ({}): name one", names.join(", ")))),
        }
    }

    /// The name the document keeps `form` under: the one it was written with, behind its file's namespace
    /// where it came in by `(import "FILE" as NAME)`. A form asking the document for itself asks by this,
    /// and one the document does not keep is refused, never answered by another of its written name.
    pub fn kept_name(&self, form: &dyn Form) -> R<&str> {
        let kept = self.ext.iter().find(|e| std::ptr::addr_eq(Arc::as_ptr(&e.form), form));
        kept.map(|e| e.name.as_str()).ok_or_else(|| InkError::msg(format!("'{}' is asked of a document that does not keep it", form.name())))
    }

    pub fn providers(&self) -> Providers {
        Providers(self.solves.iter().filter_map(|s| self.ext[s.ext].form.provider(self)).collect())
    }

    pub fn ext_form(&self, package: Option<&str>, name: &str) -> Option<&ExtForm> {
        self.ext.iter().find(|e| package.is_none_or(|p| p == e.package) && e.name == name)
    }

    pub(crate) fn form_metric(&mut self, head: &str, form: &Sexp, part: Option<&Sexp>, env: &mut Env, user: &str) -> R<FormMetric> {
        let Some((package, metric)) = self.registry.metric(head) else {
            return Err(self.err_hint(form, format!("'{head}' is not a metric"), Some(format!("package metrics: {}", self.registry.metrics()))));
        };
        if package.shape_metrics().contains(&metric) {
            if let Some(p) = part {
                return Err(self.err(p, format!("'{metric}' is a metric of a shape, and takes no (of ...): ask it of that part's shape")));
            }
            return Ok(FormMetric { package: package.name(), form: String::new(), metric, shape: Some(self.field(form, env)?), of: None });
        }
        let name = self.path_of(form)?;
        let Some(e) = self.ext_form(Some(package.name()), &name) else {
            let heads = package.forms().join(" or ");
            return Err(self.err(form, format!("no {heads} named '{name}' (define it before the {user})")));
        };
        self.load_reads.note_set(self.load_reads.forms.get(&e.name));
        let gives = e.form.metrics();
        if !gives.contains(&metric) {
            let about = package.metrics().iter().find(|m| m.0 == metric).map_or("", |m| m.1);
            let list = if gives.is_empty() { "nothing".to_string() } else { gives.join(", ") };
            return Err(self.err_hint(form, format!("{} '{name}' does not give '{metric}'", e.head), Some(format!("{metric} is {about}; {} '{name}' gives {list}", e.head))));
        }
        let of = match part {
            None => {
                if !e.form.metric_whole(metric) {
                    let parts = e.form.metric_parts(metric);
                    let hint = if parts.is_empty() { None } else { Some(format!("ask it with (of NAME): {}", parts.join(", "))) };
                    return Err(self.err_hint(form, format!("'{metric}' of {} '{name}' must name a part with (of NAME)", e.head), hint));
                }
                None
            }
            Some(p) => {
                let parts = e.form.metric_parts(metric);
                let Some(want) = p.sym() else {
                    return Err(self.err_hint(
                        p,
                        format!("expected a name in (of NAME), not {p}"),
                        Some(format!("(of NAME): the part of {} '{name}' its '{metric}' is of", e.head)),
                    ));
                };
                if parts.is_empty() {
                    return Err(self.err(p, format!("'{metric}' of {} '{name}' is of the whole {}, and takes no (of ...)", e.head, e.head)));
                }
                if !parts.iter().any(|q| q == want) {
                    return Err(self.err_hint(p, format!("{} '{name}' has no '{metric}' of '{want}'", e.head), Some(format!("its '{metric}' is of: {}", parts.join(", ")))));
                }
                Some(want.to_string())
            }
        };
        Ok(FormMetric { package: package.name(), form: name, metric, shape: None, of })
    }
}
