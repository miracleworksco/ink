use super::*;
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
    fn read(&self, r: &mut Reader, form: &Sexp, head: &str, args: &[Sexp]) -> R<Arc<dyn Form>>;
    fn finish(&self, _r: &mut Reader) -> R<()> {
        Ok(())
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
    fn commands(&self) -> &'static [crate::command::Command] {
        &[]
    }
    fn check_command(&self, _cmd: &str, _a: &crate::command::Args) -> R<()> {
        Ok(())
    }
    fn unchecked_claims(&self, _doc: &mut Doc) -> R<Vec<UncheckedClaim>> {
        Ok(Vec::new())
    }
    fn check(&self, _s: &mut crate::view::ModelView) -> serde_json::Map<String, serde_json::Value> {
        serde_json::Map::new()
    }
}

pub type Runs = Vec<Box<dyn Outcome>>;

pub trait Form: Any + Send + Sync {
    fn name(&self) -> &str;
    fn results(&self) -> Vec<ResultSpec> {
        Vec::new()
    }
    fn metrics(&self) -> Vec<&'static str> {
        Vec::new()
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
