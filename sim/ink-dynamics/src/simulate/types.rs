use crate::model::Model;

pub struct Stepped {
    pub end: f64,
    pub steps: usize,
    pub rejected: usize,
    pub evaluations: usize,
    pub stopped: Option<(f64, String)>,
}

pub struct Springs {
    pub joints: Vec<Following>,
    pub held: Vec<String>,
    pub spans: Vec<Span>,
    pub still: Option<f64>,
}

#[derive(Clone)]
pub struct Following {
    pub path: String,
    pub turn: bool,
    pub peak: f64,
    pub at: f64,
    pub end: f64,
    pub ringing: Option<Ringing>,
    pub effort: Option<f64>,
}

#[derive(Clone)]
pub struct Ringing {
    pub from: f64,
    pub amplitude: f64,
    pub frequency: Option<f64>,
    pub share: Option<f64>,
}

pub struct Span {
    pub name: String,
    pub site: String,
    pub least: (f64, f64),
    pub most: (f64, f64),
}

/// How a simulated coordinate's couplings' friction takes its motion: no loss turns with it; it slips the way of
/// the sign, its loss charged that way even where a stage's speed has not yet turned; it is held where it stopped.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Grip {
    Free,
    Slip(f64),
    Held,
}

pub enum Fail {
    Refused(String),
    Unbalanced { locked: bool, why: String },
}

pub struct Layout {
    pub ns: usize,
    pub w: Vec<usize>,
    pub y: Vec<usize>,
    pub nr: usize,
    pub gyration: Vec<f64>,
    pub own: Vec<f64>,
    /// Whether each stepped released joint turns.
    pub turn: Vec<bool>,
    /// The group of each released joint, where every motion that carries them is written (`Model::sprung_groups`): empty
    /// where one is simulated, and all are one.
    pub group: Vec<usize>,
    /// The released joints not followed, each kept where it is written and said why: they, and what moves with them,
    /// gave way (`Simulation::rest`).
    pub left: Vec<(usize, String)>,
    /// The joint whose springs hold no rest to start from, though each is pulled no further than it bears, and why: its
    /// part starts to fall.
    pub falls: Option<(usize, String)>,
}

impl Layout {
    pub(super) fn n(&self) -> usize {
        self.ns + self.w.len()
    }

    /// The furthest any sprung joint of each stepped row's group has given until now, at what it moves: `before`, and in `y`.
    /// What a joint of another group does is no part of how finely this one is followed.
    pub(super) fn furthest(&self, before: &[f64], y: &[f64]) -> Vec<f64> {
        let group = |k: usize| k.checked_sub(self.ns).and_then(|w| self.group.get(self.w[w]));
        let of = |k: usize| (self.ns..self.n()).filter(move |&i| k < self.ns || group(i) == group(k)).map(|i| self.gyration[i] * y[i].abs());
        before.iter().enumerate().map(|(k, b)| of(k).fold(*b, f64::max)).collect()
    }

    pub(super) fn of(model: &Model) -> Layout {
        let (ns, nr) = (model.simulated.len(), model.released().len());
        Layout {
            ns,
            w: (0..nr).collect(),
            y: Vec::new(),
            nr,
            gyration: vec![1.0; ns + nr],
            own: vec![1.0; ns + nr],
            turn: model.released().iter().map(|r| r.1).collect(),
            group: Vec::new(),
            left: Vec::new(),
            falls: None,
        }
    }
}
