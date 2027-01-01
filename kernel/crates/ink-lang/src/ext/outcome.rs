use super::*;
use std::any::Any;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RunOpts {
    pub res: Option<f64>,
    pub tol: f64,
    pub accuracy: Option<f64>,
    pub split_as: Option<f64>,
    pub both_ways: bool,
}

impl Default for RunOpts {
    fn default() -> Self {
        RunOpts { res: None, tol: 1e-8, accuracy: None, split_as: None, both_ways: false }
    }
}

impl RunOpts {
    pub(crate) fn bits(&self) -> RunBits {
        let RunOpts { res, tol, accuracy, split_as, both_ways } = *self;
        (res.map(f64::to_bits), tol.to_bits(), accuracy.map(f64::to_bits), split_as.map(f64::to_bits), both_ways)
    }
}

pub(crate) type RunBits = (Option<u64>, u64, Option<u64>, Option<u64>, bool);

pub trait Outcome {
    fn as_any(&self) -> Option<&dyn Any> {
        None
    }
    fn failure(&self) -> Option<String> {
        None
    }
    fn samples(&self, _result: &str) -> Option<Samples> {
        None
    }
    fn undecided(&self, _result: &str) -> Option<String> {
        None
    }
    fn field(&self, result: &str) -> Option<crate::grid::GridData> {
        let s = self.samples(result)?;
        Some(crate::results::sampled_result(s.values, s.dims, s.origin, s.h, 0.0))
    }
    fn mode(&self, _k: usize) -> Result<(Box<dyn Outcome>, String), String> {
        Err("it has no modes".into())
    }
    fn metric(&self, _metric: &str) -> Option<Measured> {
        None
    }
    fn metric_of(&self, metric: &str, of: Option<&str>) -> Option<Measured> {
        match of {
            None => self.metric(metric),
            Some(_) => None,
        }
    }
    fn adjoint(&self, _metric: &str) -> Option<Adjoint<'_>> {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResultSpec {
    pub name: &'static str,
    pub unit: &'static str,
    pub vector: Option<[&'static str; 3]>,
    pub shape: bool,
}

impl ResultSpec {
    pub const fn scalar(name: &'static str, unit: &'static str) -> Self {
        ResultSpec { name, unit, vector: None, shape: false }
    }
}

#[derive(Clone, Debug)]
pub struct Samples {
    pub origin: V3,
    pub h: f64,
    pub dims: [usize; 3],
    pub values: Vec<f32>,
    pub cover: Vec<f32>,
}

#[derive(Clone, Debug)]
pub struct Measured {
    /// For an unfinished search this is the upper endpoint. Use
    /// `search_bounds()` to distinguish that interval from an estimate.
    pub value: Result<f64, String>,
    pub at: Option<V3>,
    pub res: Option<f64>,
    pub finest: Option<f64>,
    pub setup: Option<String>,
    pub warnings: Vec<String>,
    pub excluded: Vec<Excluded>,
    pub unseen: Option<String>,
    pub unseen_finer: bool,
    pub resolves: f64,
    pub unbounded: Option<String>,
    pub extent: Option<f64>,
    /// Of a peak over a part, what a tenth of the part's volume reaches: the peak is no less wherever it lies, and
    /// however it grows as the cells shrink (of a safety factor, no more).
    pub widely: Option<f64>,
    /// Of a peak that leaves out more of the part the larger the cells (a support's margin): the peak leaving out what
    /// these cells, cells twice and cells four times these do. The whole's is no less (of a safety factor, no more).
    pub clear: [Option<ClearPeak>; 3],
    /// Of a peak on a round its cells are large to: what it leaves out where the coarser grids do not peak there too.
    pub round: Option<Box<PeakRound>>,
    pub read_error: Option<ReadError>,
    pub proven: bool,
    pub held: Option<crate::claims::Held>,
    pub band: Option<Band>,
}

/// A peak read further from the supports than its grid's own margin, and why it may grow without bound there.
#[derive(Clone, Debug)]
pub struct ClearPeak {
    pub value: f64,
    pub unbounded: Option<String>,
}

pub const NOT_CLASSIFIED: &str = "nothing has shown that it cannot grow without bound as the cells shrink";

impl Measured {
    /// Only the search's interval can be reported on this grid.
    pub fn search_bounds(&self) -> Option<&Band> {
        self.band.as_ref().filter(|b| self.value.is_ok() && b.parts.iter().any(|(part, _)| part == Band::SEARCH_LIMIT))
    }

    pub fn none(why: String) -> Measured {
        Measured {
            value: Err(why),
            at: None,
            res: None,
            finest: None,
            setup: None,
            warnings: Vec::new(),
            excluded: Vec::new(),
            unseen: None,
            unseen_finer: true,
            resolves: 0.0,
            unbounded: Some(NOT_CLASSIFIED.to_string()),
            extent: None,
            widely: None,
            clear: [None, None, None],
            round: None,
            read_error: None,
            proven: false,
            held: None,
            band: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReadError {
    pub below: Option<f64>,
    pub above: Option<f64>,
    pub proven: bool,
    pub how: &'static str,
}

impl ReadError {
    pub fn span(&self, x: f64) -> (f64, f64) {
        if !x.is_finite() {
            return (x, x);
        }
        let by = |r: Option<f64>| r.map_or(f64::INFINITY, |r| if r == 0.0 { 0.0 } else { r * x.abs() });
        (x - by(self.below), x + by(self.above))
    }
}

#[derive(Clone, Debug)]
pub struct Band {
    pub low: f64,
    pub high: f64,
    pub parts: Vec<(String, f64)>,
    pub basis: String,
    pub narrows: Vec<(String, String)>,
}

impl Band {
    pub(crate) const MODEL_LOADS: &'static str = "what the model gives";
    const SEARCH_LIMIT: &'static str = "search limit";

    /// A search that established two limits without resolving a point estimate.
    pub fn search_limit(low: f64, high: f64, basis: String) -> Self {
        Self { low, high, parts: vec![(Self::SEARCH_LIMIT.into(), 0.5 * (high - low))], basis, narrows: Vec::new() }
    }

    pub fn dominant(&self) -> Option<&str> {
        self.parts.iter().max_by(|a, b| a.1.total_cmp(&b.1)).map(|p| p.0.as_str())
    }
}

#[derive(Clone, Debug)]
pub struct Excluded {
    pub possible: bool,
    pub key: &'static str,
    pub value: f64,
    pub at: Option<V3>,
    pub what: String,
    pub decide: String,
    pub singular: bool,
}

/// The round a grid's peak is on: three grids judge it only where all three peak on it.
#[derive(Clone, Debug)]
pub struct PeakRound {
    /// Points all over it, and how far about each is it.
    pub on: Vec<(V3, f64)>,
    pub counted: Excluded,
}

impl PeakRound {
    pub fn holds(&self, at: V3) -> bool {
        self.on.iter().any(|(p, reach)| (0..3).all(|a| (at[a] - p[a]).abs() <= *reach))
    }
}

pub struct Adjoint<'a> {
    pub shape: NodeId,
    pub weight: Box<dyn Fn(V3) -> f64 + Sync + 'a>,
    pub uncovered: Vec<NodeId>,
}

ink_core::saved! {
#[derive(Clone, Debug)]
pub struct FormMetric {
    pub package: &'static str,
    pub form: String,
    pub metric: &'static str,
    pub shape: Option<NodeId>,
    pub of: Option<String>,
}
}

impl FormMetric {
    pub fn of_clause(&self) -> String {
        self.of.as_ref().map_or(String::new(), |p| format!(" (of {p})"))
    }

    pub(crate) fn linear_in_worst(&self, form: &dyn Form) -> Option<bool> {
        if self.of.is_some() { None } else { form.linear_in_worst(self.metric) }
    }

    pub fn said(&self) -> String {
        match &self.of {
            Some(p) => format!("'{}' of '{p}'", self.metric),
            None => format!("'{}'", self.metric),
        }
    }
}
