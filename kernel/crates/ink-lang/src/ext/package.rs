use super::*;
use ink_core::save::{Loader, Save, Saver};
use std::any::Any;
use std::sync::Arc;

pub trait Package: Sync {
    fn name(&self) -> &'static str;
    fn forms(&self) -> &'static [&'static str];
    /// The code behind this package's forms and hooks, its crate's `code()`
    /// (ink-core's build/code.rs), for a cache of what loading a document
    /// gives (`Registry::code`). None: not known, and that cache keys on the
    /// whole program.
    fn code(&self) -> Option<u128> {
        None
    }
    /// Distinct placed parts with estimates beyond cosmetic and standard defaults.
    /// Informational only. Evidence for a particular claim comes from the field.
    fn parts_with_estimates(&self, _doc: &Doc, _items: &[crate::Item]) -> Vec<String> {
        Vec::new()
    }
    fn metrics(&self) -> &'static [(&'static str, &'static str)] {
        &[]
    }
    fn metric_quantity(&self, _metric: &str) -> Option<Quantity> {
        None
    }
    fn exclusions(&self) -> &'static [(&'static str, &'static str)] {
        &[]
    }
    fn shape_metrics(&self) -> &'static [&'static str] {
        &[]
    }
    fn shape_accuracy(&self, _metric: &str) -> bool {
        false
    }
    fn plane_metric(&self, _metric: &str) -> bool {
        false
    }
    fn rigid_metric(&self, _metric: &str) -> bool {
        false
    }
    fn shape_metric(&self, _v: &mut crate::view::ModelView, metric: &str, _f: NodeId, _res: Option<f64>, _accuracy: f64) -> Result<Measured, InkError> {
        Err(InkError::msg(format!("'{metric}' is no metric of a shape")))
    }
    fn metric_order(&self, _metric: &str) -> f64 {
        2.0
    }
    fn metric_grid_error(&self, _metric: &str, _grids: [&Measured; 3]) -> Option<(f64, &'static str)> {
        None
    }
    /// How far under its value the metric may lie, where that is not how far over it (`metric_grid_error`).
    fn metric_grid_error_under(&self, _metric: &str, _grids: [&Measured; 3]) -> Option<f64> {
        None
    }
    fn read(&self, r: &mut Reader, form: &Sexp, head: &str, args: &[Sexp]) -> R<Arc<dyn Form>>;
    fn finish(&self, _r: &mut Reader) -> R<()> {
        Ok(())
    }
    /// Which way things fall in the design, where a form of this package says it.
    fn down(&self, _doc: &Doc) -> Option<[f64; 3]> {
        None
    }
    fn values(&self) -> &'static [&'static str] {
        &[]
    }
    fn value(&self, r: &mut Reader, e: &Sexp, head: &str, _args: &[Sexp]) -> R<Value> {
        Err(r.err(e, format!("'{head}' gives no value")))
    }
    fn clauses(&self) -> &'static [&'static str] {
        &[]
    }
    fn joint_clauses(&self) -> &'static [&'static str] {
        &[]
    }
    fn relation_clauses(&self) -> &'static [&'static str] {
        &[]
    }
    fn clause(&self, r: &mut Reader, c: &Sexp, head: &str, _args: &[Sexp]) -> R<Arc<dyn Any + Send + Sync>> {
        Err(r.err(c, format!("'{head}' is no clause of {}", self.name())))
    }
    /// Its forms and clauses that can be written, for a later process to start from what this one's load made
    /// (`warm`). A document with one it does not list is loaded from the start by each process.
    fn kept(&self) -> &'static [Kept] {
        &[]
    }
    fn commands(&self) -> &'static [crate::command::Command] {
        &[]
    }
    fn check_command(&self, _cmd: &str, _a: &crate::command::Args) -> R<()> {
        Ok(())
    }
    /// Motion of parts that is missing from their placed fields.
    fn spring_motion(&self, _doc: &mut Doc, _target: &str) -> Option<SpringMotion> {
        None
    }
    fn unchecked_claims(&self, _doc: &mut Doc) -> R<Vec<UncheckedClaim>> {
        Ok(Vec::new())
    }
    fn check(&self, _s: &mut crate::view::ModelView) -> serde_json::Map<String, serde_json::Value> {
        serde_json::Map::new()
    }
    /// Each motor placed under `target`, for a proof to name those no requirement holds to their torque over speed: its `path`,
    /// the parts its ratings are answered `on`, the `claim` its joint makes of it, if any, and `why` it is not checked where
    /// none of these is answered.
    fn motors(&self, _s: &mut crate::view::ModelView, _target: &str) -> Vec<serde_json::Value> {
        Vec::new()
    }
    /// What the joints under `target` do not state and a proof cannot check for that, a row for each question left open: its
    /// `ask`, its `why_not`, and how many `joints`.
    fn unstated(&self, _s: &mut crate::view::ModelView, _target: &str) -> Vec<serde_json::Value> {
        Vec::new()
    }
    /// What a proof asks of the motors under `target` that no requirement does: that each turns no faster than its torque is
    /// known (`motor-speed:PATH`), and has the torque it needs (its joint's `effort-limits:PATH`).
    fn motor_claims(&self, _s: &mut crate::view::ModelView, _target: &str) -> Vec<crate::AssertDef> {
        Vec::new()
    }
}

/// A type of what a package keeps in a document, written and read again.
pub struct Kept {
    is: fn(&dyn Any) -> bool,
    write: fn(&dyn Any, &mut Saver),
    read: fn(&mut Loader) -> Option<KeptAs>,
}

pub(crate) enum KeptAs {
    Form(Arc<dyn Form>),
    Clause(Arc<dyn Any + Send + Sync>),
}

impl Kept {
    pub const fn form<T: Form + Save>() -> Kept {
        Kept { is: |v| v.is::<T>(), write: write_as::<T>, read: |r| Some(KeptAs::Form(Arc::new(T::load(r)?))) }
    }

    pub const fn clause<T: Any + Send + Sync + Save>() -> Kept {
        Kept { is: |v| v.is::<T>(), write: write_as::<T>, read: |r| Some(KeptAs::Clause(Arc::new(T::load(r)?))) }
    }

    /// Those of the language itself, then of each package of the document's registry.
    fn all(with: &'static (dyn Any + Sync)) -> impl Iterator<Item = &'static Kept> {
        let packages = (with as &dyn Any).downcast_ref::<Registry>().map_or(&[][..], |r| r.packages);
        crate::materials::KEPT.iter().chain(crate::estimate::KEPT).chain(packages.iter().flat_map(|p| p.kept()))
    }

    pub(crate) fn save(v: &dyn Any, w: &mut Saver) {
        match Kept::all(w.with).enumerate().find(|(_, k)| (k.is)(v)) {
            Some((i, k)) => (i.save(w), (k.write)(v, w)).1,
            None => w.refuse("a plugin's own form or clause"),
        }
    }

    pub(crate) fn load(r: &mut Loader) -> Option<KeptAs> {
        let i = usize::load(r)?;
        (Kept::all(r.with).nth(i)?.read)(r)
    }
}

fn write_as<T: Any + Save>(v: &dyn Any, w: &mut Saver) {
    v.downcast_ref::<T>().expect("asked what it is").save(w);
}

pub type Runs = Vec<Box<dyn Outcome>>;

pub trait Form: Any + Send + Sync {
    /// A smaller case which can still disprove the claim when the full result is unavailable.
    fn remainder(&self, _out: &dyn Outcome) -> Option<Arc<dyn Form>> {
        None
    }

    fn name(&self) -> &str;
    fn results(&self) -> Vec<ResultSpec> {
        Vec::new()
    }
    fn metrics(&self) -> Vec<&'static str> {
        Vec::new()
    }
    /// The setup behind a metric. Without a result, say only what the form declares.
    fn metric_setup(&self, _metric: &str, _result: Option<&dyn Outcome>) -> Option<String> {
        None
    }
    fn metric_parts(&self, _metric: &str) -> Vec<String> {
        Vec::new()
    }
    fn metric_whole(&self, _metric: &str) -> bool {
        true
    }
    fn measures_all(&self) -> bool {
        false
    }
    fn unavailable(&self, _metric: &str) -> Option<String> {
        None
    }
    fn clock(&self) -> Option<(f64, f64)> {
        None
    }
    fn worst_reads(&self) -> Vec<(String, Vec<NodeId>)> {
        Vec::new()
    }
    fn linear_in_worst(&self, _metric: &str) -> Option<bool> {
        None
    }
    fn run_each(&self, doc: &mut Doc, at: &[(Ctx, RunOpts)]) -> R<Vec<Box<dyn Outcome>>> {
        at.iter().map(|(ctx, opts)| self.run(doc, ctx, opts)).collect()
    }
    /// Run the moments and, when supported, the pure load rates on the same system.
    /// Each rate follows flattened worst_reads order. All other loads and prescribed moves
    /// are zero. An empty second result leaves the response to nonzero rates unknown.
    fn run_with_rates(&self, doc: &mut Doc, at: &[(Ctx, RunOpts)], _rates: &[&[f64]]) -> R<(Runs, Runs)> {
        Ok((self.run_each(doc, at)?, Vec::new()))
    }
    fn of_sums(&self, _outcomes: &[&dyn Outcome], _weights: &[Vec<f64>], _metric: &str) -> Option<Vec<Measured>> {
        None
    }
    /// Only fields marked with Reader::at_worst may vary over a model load band.
    fn needs_fixed_besides(&self) -> bool {
        false
    }
    /// Apply any limits on superposition over independent, signed load bands. `rates` is empty
    /// for a moment summed from several runs without a band: its sum alone is checked then.
    fn check_load_band(&self, _moment: &[(f64, &dyn Outcome)], _rates: &[(f64, &dyn Outcome)], _metric: &str, _measured: &mut Measured) {}
    fn steady_besides(&self, _doc: &mut Doc, _at: &[Ctx], _opts: &RunOpts) -> Result<(), String> {
        Ok(())
    }
    fn besides_worst(&self) -> bool {
        true
    }
    fn unavailable_in(&self, _doc: &Doc, _ctx: &Ctx, metric: &str) -> Option<String> {
        self.unavailable(metric)
    }
    fn provider(&self, _doc: &Doc) -> Option<Arc<dyn ParamProvider>> {
        None
    }
    /// This provider checks the direct speed reads of this input on its
    /// own time span. Other uses of the field and its providers still need
    /// their ordinary motion checks.
    fn checks_clock(&self, _source: &dyn Form, _field: NodeId) -> bool {
        false
    }

    fn integration_inputs(&self) -> &[NodeId] {
        &[]
    }

    fn integrated_on(&self, _field: NodeId, _span: (f64, f64)) -> Option<Result<(), String>> {
        None
    }

    fn integrated_coordinate(&self) -> Option<NodeId> {
        None
    }

    fn run(&self, _doc: &mut Doc, _ctx: &Ctx, _opts: &RunOpts) -> R<Box<dyn Outcome>> {
        Err(InkError::msg(format!("'{}' has nothing to run", self.name())))
    }
}

pub struct Registry {
    pub packages: &'static [&'static dyn Package],
}

impl Registry {
    pub const fn new(packages: &'static [&'static dyn Package]) -> Registry {
        Registry { packages }
    }

    pub fn package(&self, head: &str) -> Option<(&'static dyn Package, &'static str)> {
        self.owner(head, |p| p.forms())
    }

    pub fn clause(&self, head: &str) -> Option<(&'static dyn Package, &'static str)> {
        self.owner(head, |p| p.clauses())
    }

    pub fn joint_clause(&self, head: &str) -> Option<(&'static dyn Package, &'static str)> {
        self.owner(head, |p| p.joint_clauses())
    }

    pub fn relation_clause(&self, head: &str) -> Option<(&'static dyn Package, &'static str)> {
        self.owner(head, |p| p.relation_clauses())
    }

    fn owner(&self, head: &str, heads: impl Fn(&dyn Package) -> &'static [&'static str]) -> Option<(&'static dyn Package, &'static str)> {
        self.packages.iter().find_map(|p| heads(*p).iter().find(|h| **h == head).map(|h| (*p, *h)))
    }

    pub fn value(&self, head: &str) -> Option<(&'static dyn Package, &'static str)> {
        self.owner(head, |p| p.values())
    }

    /// What loading a document here runs: the language's code and each
    /// package's, in order. None where a package does not say its own.
    pub fn code(&self) -> Option<u128> {
        let mut fp = ink_core::graph::Fingerprint::default();
        fp.key(crate::code());
        for p in self.packages {
            fp.str(p.name()).key(p.code()?);
        }
        Some(fp.value())
    }

    pub fn heads(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.packages.iter().flat_map(|p| p.forms().iter().copied())
    }

    pub fn metric(&self, head: &str) -> Option<(&'static dyn Package, &'static str)> {
        self.packages.iter().find_map(|p| p.metrics().iter().find(|m| m.0 == head).map(|m| (*p, m.0)))
    }

    pub fn metric_quantity(&self, head: &str) -> Option<Quantity> {
        self.metric(head).and_then(|(p, m)| p.metric_quantity(m))
    }

    pub fn shape_accuracy(&self, head: &str) -> bool {
        self.metric(head).is_some_and(|(p, m)| p.shape_accuracy(m))
    }

    pub fn plane_metric(&self, head: &str) -> bool {
        self.metric(head).is_some_and(|(p, m)| p.plane_metric(m))
    }

    pub fn rigid_metric(&self, head: &str) -> bool {
        self.metric(head).is_some_and(|(p, m)| p.rigid_metric(m))
    }

    pub fn exclusions(&self, head: &str) -> &'static [(&'static str, &'static str)] {
        self.metric(head).map_or(&[], |(p, _)| p.exclusions())
    }

    pub fn metrics(&self) -> String {
        self.packages.iter().flat_map(|p| p.metrics().iter().map(|m| m.0)).collect::<Vec<_>>().join(" ")
    }

    pub fn command(&self, name: &str) -> Option<&'static crate::command::Command> {
        self.commands().find(|c| c.name == name)
    }

    pub fn commands(&self) -> impl Iterator<Item = &'static crate::command::Command> + '_ {
        self.packages.iter().flat_map(|p| p.commands().iter())
    }

    pub fn check_command(&self, a: &crate::command::Args) -> R<()> {
        if let Some(p) = self.packages.iter().find(|p| p.commands().iter().any(|c| c.name == a.cmd)) {
            p.check_command(&a.cmd, a)?;
        }
        Ok(())
    }

    pub fn top_forms(&self) -> String {
        CORE_FORMS.iter().copied().chain(self.heads()).collect::<Vec<_>>().join(", ")
    }
}
