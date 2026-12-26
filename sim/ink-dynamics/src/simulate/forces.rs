use super::linalg::{Lu, solve};
pub(super) use super::slope::Slope;
use super::slope::ways;
use super::types::{Fail, Grip, Layout};
use crate::model::springs::At;
use crate::model::{Model, ROUNDING, Site};

#[derive(Clone)]
pub(super) struct Eval {
    pub(super) closure: crate::couple::Closure,
    pub(super) acc: Vec<f64>,
    pub(super) inertia: Vec<f64>,
    pub(super) mss: Vec<Vec<f64>>,
    pub(super) keff: Vec<Vec<f64>>,
    pub(super) two_sided: bool,
    pub(super) tensions: Vec<f64>,
    pub(super) drives: Vec<[f64; 3]>,
    /// What each stepped row needs for each sprung joint's give, and its speed (`springs::Give`).
    pub(super) give: [Vec<Vec<f64>>; 2],
    /// What a unit of each sprung joint's give changes of the inertia between two stepped rows (`springs::Give`).
    pub(super) swung: Vec<(usize, usize, usize, f64)>,
    /// Each simulated coordinate a coupling's loss turns with.
    pub(super) turns: Vec<bool>,
    /// Each held coordinate, and the acceleration what drives it would give it free of its couplings' friction:
    /// stepped in its speed's place, so the steps resolve what drives it as finely as if it moved.
    pub(super) watch: Vec<(usize, f64)>,
    /// What an acceleration costs where a coupling's loss turns the efforts, on the ways power passes the couplings
    /// here (as `mss`, a held coordinate's row its own): none where no loss does, and `mss` is it.
    pub(super) left: Option<Vec<Vec<f64>>>,
    /// Whether a coupling's load changes sign at these accelerations (power passes it neither way here): `left` is
    /// then what an acceleration costs to one side of the change, and to the other it costs another.
    pub(super) edge: bool,
    /// What each row's drive loses to a written coordinate's acceleration (as `mss`), by coordinate.
    pub(super) written: Vec<Vec<f64>>,
}

impl Eval {
    /// What holds the sprung joints where they are (N/mm, N, or N mm): their springs, less what each asks more as it leans.
    pub(super) fn held(&self, ns: usize) -> Vec<Vec<f64>> {
        self.keff.iter().zip(&self.give[0][ns..]).map(|(k, more)| k.iter().zip(more).map(|(k, x)| k + 1e-6 * x).collect()).collect()
    }

    /// The accelerations a change of the rows' drives (1e6 of an effort) gives, by the inertia the losses leave.
    pub(super) fn gives(&self) -> Option<Lu> {
        Lu::of(self.left.as_ref().unwrap_or(&self.mss).clone())
    }
}

/// The speed a coordinate at rest is read at, for the way its couplings' losses turn.
const IMPENDING: f64 = 1e-12;

pub fn accelerations(model: &Model, t: f64, q: &[f64], v: &[f64], guess: &[f64]) -> Result<Vec<f64>, String> {
    super::sticking::settle(model, &Layout::of(model), t, q, v, guess, &mut 0, &[]).map(|x| x.ev.acc).map_err(|f| said(model, t, v, f))
}

pub(super) fn said(model: &Model, t: f64, v: &[f64], f: Fail) -> String {
    let names = model.simulated.iter().map(|&(k, _)| model.coords[k].name.as_str()).collect::<Vec<_>>().join(", ");
    match f {
        Fail::Refused(why) => why,
        Fail::Unbalanced { locked: true, .. } => format!(
            "a coupling along {names} that self-locks (its efficiency driven back, EB, at most 0: a lead screw or worm of efficiency at most 0.5) is \
             driven back {} at t = {t}: its effective inertia there is negative (I + EB m r^2 below 0), so a rigid model's motion is not unique: \
             write the motion and read its effort (ink effort), or command it past what drives it back",
            if v[..model.simulated.len()].iter().all(|x| *x == 0.0) { "from rest, by more than its friction holds," } else { "at speed" }
        ),
        Fail::Unbalanced { why, .. } => format!("no accelerations of {names} balance the forces at t = {t}: {why}"),
    }
}

/// The speed each simulated coordinate's couplings' losses turn with.
fn seen(grip: &[Grip], v: &[f64], acc: &[f64]) -> Vec<f64> {
    (grip.iter().enumerate())
        .map(|(i, g)| match *g {
            Grip::Held => 0.0,
            Grip::Slip(way) if way * v[i] > 0.0 => v[i],
            Grip::Slip(way) => way * IMPENDING,
            Grip::Free if v[i] == 0.0 => IMPENDING * acc[i],
            Grip::Free => v[i],
        })
        .collect()
}

fn held(model: &Model, st: &At, fr: &[f64], lay: &Layout, d: &mut [f64]) -> Result<(), String> {
    if lay.y.is_empty() {
        return Ok(());
    }
    let taut = |d: &[f64]| -> Vec<bool> { (0..st.kl.len()).map(|l| st.t0[l] + st.kl[l] * st.g[l].iter().zip(d).map(|(g, x)| g * x).sum::<f64>() >= 0.0).collect() };
    for &y in &lay.y {
        d[y] = 0.0;
    }
    for _ in 0..16 {
        let before = taut(d);
        let fs = st.force(d);
        let k = st.stiffness(d);
        let kyy: Vec<Vec<f64>> = lay.y.iter().map(|&a| lay.y.iter().map(|&b| k[a][b]).collect()).collect();
        let ry: Vec<f64> = lay.y.iter().map(|&y| fs[y] - fr[y]).collect();
        let Some(step) = Lu::of(kyy).map(|lu| lu.solve(&ry)) else {
            let names: Vec<&str> = lay.y.iter().map(|&y| model.released()[y].0).collect();
            return Err(format!("{} carry no inertia along their own motion and no spring holds them there: their motion is not determined", names.join(", ")));
        };
        for (i, &y) in lay.y.iter().enumerate() {
            d[y] += step[i];
        }
        if taut(d) == before {
            return Ok(());
        }
    }
    Err("the springs' lines on the released joints carrying no inertia go slack and taut in turn: where they hold them is not found".into())
}

/// Guyan condensation: K_ww - K_wy K_yy^-1 K_yw.
fn condensed(k: &[Vec<f64>], lay: &Layout) -> Vec<Vec<f64>> {
    let kww: Vec<Vec<f64>> = lay.w.iter().map(|&a| lay.w.iter().map(|&b| k[a][b]).collect()).collect();
    if lay.y.is_empty() {
        return kww;
    }
    let kyy: Vec<Vec<f64>> = lay.y.iter().map(|&a| lay.y.iter().map(|&b| k[a][b]).collect()).collect();
    let lu = Lu::of(kyy);
    let cols: Vec<Vec<f64>> =
        lay.w.iter().map(|&b| lu.as_ref().map_or_else(|| vec![0.0; lay.y.len()], |lu| lu.solve(&lay.y.iter().map(|&a| k[a][b]).collect::<Vec<_>>()))).collect();
    (0..lay.w.len()).map(|i| (0..lay.w.len()).map(|j| kww[i][j] - lay.y.iter().enumerate().map(|(c, &y)| k[lay.w[i]][y] * cols[j][c]).sum::<f64>()).collect()).collect()
}

type Springy = (Vec<Vec<f64>>, bool, Vec<f64>, Vec<[f64; 3]>, f64, [Vec<Vec<f64>>; 2], Vec<(usize, usize, usize, f64)>);

struct Balance {
    r: Vec<f64>,
    tol: Vec<f64>,
    mss: Vec<Vec<f64>>,
    locked: bool,
    turns: Vec<bool>,
    /// Each lossy coupling's end, the load on it the way power enters there: above zero its loss is charged there
    /// (`ways`), and the efforts are linear in the accelerations for as long as none of these changes sign.
    loads: Vec<f64>,
    /// Of `loads`, those on the couplings whose losses are charged on a stepped row, straight or through the
    /// couplings they feed (`charged`): read only where `State::reach` asks.
    felt: Vec<f64>,
    springy: Springy,
    written: Vec<Vec<f64>>,
    closure: crate::couple::Closure,
}

struct State<'a> {
    model: &'a Model,
    lay: &'a Layout,
    t: f64,
    q: &'a [f64],
    rows: Vec<usize>,
    d: Vec<f64>,
    /// How fast each released joint gives.
    dv: Vec<f64>,
    /// A mass source this share of the way to the far side of its bounds (`Model::mass_sources` numbers them).
    moved: Option<(usize, f64)>,
    /// Whether `Balance::felt` is read.
    reach: bool,
}

impl<'a> State<'a> {
    fn of(model: &'a Model, lay: &'a Layout, t: f64, q: &'a [f64], v: &[f64]) -> State<'a> {
        let nq = model.coords.len();
        let rows = model.simulated.iter().map(|s| s.0).chain(lay.w.iter().map(|&j| nq + j)).collect();
        let (mut d, mut dv) = (vec![0.0; lay.nr], vec![0.0; lay.nr]);
        for (j, &w) in lay.w.iter().enumerate() {
            (d[w], dv[w]) = (q[lay.ns + j], v[lay.ns + j]);
        }
        State { model, lay, t, q, rows, d, dv, moved: None, reach: false }
    }

    /// What is left of each row's drive, the simulated coordinates at `speed` and all at `acc`.
    fn balance(&mut self, speed: &[f64], acc: &[f64]) -> Result<Balance, Fail> {
        let (model, lay, t, q, rows) = (self.model, self.lay, self.t, self.q, &self.rows);
        let (ns, n, nq, sims) = (lay.ns, lay.n(), model.coords.len(), &model.simulated);
        let sim: Vec<[f64; 3]> = (0..ns).map(|i| [q[i], speed[i], acc[i]]).collect();
        let m = model.state_moved(t, &model.beside(t, &sim).map_err(Fail::Refused)?, self.moved);
        if let Some(why) = &m.unsolved {
            return Err(Fail::Refused(why.clone()));
        }
        if let Some(why) = model.forward_refusal(&m) {
            return Err(Fail::Refused(why));
        }
        let locked = m.sites.iter().any(|s| s.eff <= 0.0 && crate::model::enters(s.total, s.rate));
        let turns = sims.iter().map(|&(k, _)| m.sites.iter().any(|s| s.worst > 0.0 && s.weights[k] != 0.0)).collect();
        // As `model::enters` reads the signs: above zero where the load and the rate are of opposite signs.
        let load = |s: &Site| {
            if s.rate > 0.0 {
                -s.total
            } else if s.rate < 0.0 {
                s.total
            } else {
                0.0
            }
        };
        let loads = m.sites.iter().filter(|s| s.worst > 0.0).map(load).collect();
        let felt = if self.reach {
            let on = charged(&sims.iter().map(|s| s.0).collect::<Vec<_>>(), &Turned::of(&m.sites));
            m.sites.iter().zip(&on).filter(|(s, on)| s.worst > 0.0 && on.contains(&true)).map(|(s, _)| load(s)).collect()
        } else {
            Vec::new()
        };
        let mut tau = vec![0.0; model.actuators.len()];
        for (a, act) in model.actuators.iter().enumerate() {
            if !sims.iter().any(|&(k, _)| m.bm[a][k] != 0.0) {
                continue;
            }
            if let Some(k) = (0..m.q.len()).find(|&k| m.bm[a][k] != 0.0 && model.coords[k].moves() && !sims.iter().any(|s| s.0 == k)) {
                return Err(Fail::Refused(format!(
                    "{} moves the simulated coordinates and {}, whose motion is written: simulate it too, or drive it by another actuator",
                    act.path, model.coords[k].name
                )));
            }
            let Some(c) = m.command[a] else { continue };
            if m.lo[a] > m.hi[a] {
                return Err(Fail::Refused(format!("{} gives no effort at its speed, {:.6}: its limits cross there (past its curve's last speed)", act.path, m.rate[a])));
            }
            if c.is_nan() {
                return Err(Fail::Refused(format!("the command on {} is not a number at t = {t}", act.path)));
            }
            tau[a] = c.clamp(m.lo[a], m.hi[a]);
            if !tau[a].is_finite() {
                return Err(Fail::Refused(format!(
                    "the command on {} is {c} at t = {t}, and its limits there, [{}, {}], do not bound it: no finite effort",
                    act.path, m.lo[a], m.hi[a]
                )));
            }
        }
        let (mut r, mut tol) = (vec![0.0; n], vec![0.0; n]);
        for (i, &(k, _)) in sims.iter().enumerate() {
            let q: f64 = (0..tau.len()).map(|a| m.bm[a][k] * tau[a]).sum();
            r[i] = q - m.f[k];
            tol[i] = 16.0 * m.rounding(k) + 1e-14 * q.abs();
        }
        let lossy = 1.0 + m.sites.iter().map(|s| s.worst).fold(0.0, f64::max);
        let mut springy: Springy = (Vec::new(), true, Vec::new(), Vec::new(), lossy, [Vec::new(), Vec::new()], Vec::new());
        if lay.nr > 0 {
            let st = m.springs.as_ref().expect("the springs at a state of a model with springs");
            let fr: Vec<f64> = (0..lay.nr).map(|j| m.fr[j] + st.give.needs(nq + j, lay.w.iter().map(|&w| (w, self.d[w], self.dv[w]))).0).collect();
            held(model, st, &fr, lay, &mut self.d).map_err(Fail::Refused)?;
            let fs = st.force(&self.d);
            for (j, &w) in lay.w.iter().enumerate() {
                r[ns + j] = fs[w] - m.fr[w];
                tol[ns + j] = 16.0 * m.noise_r[w] + 1e-14 * fs[w].abs();
            }
            for (a, &k) in rows.iter().enumerate() {
                let (need, size) = st.give.needs(k, lay.w.iter().map(|&w| (w, self.d[w], self.dv[w])));
                r[a] -= need;
                tol[a] += 16.0 * ROUNDING * size;
            }
            let (tangent, two_sided) = st.tangent(&self.d);
            let give = [&st.give.place, &st.give.speed].map(|of| rows.iter().map(|&k| lay.w.iter().map(|&w| of[k][w]).collect()).collect());
            let row = |k: usize| rows.iter().position(|&r| r == k);
            let mut swung: Vec<(usize, usize, usize, f64)> = Vec::new();
            for &(w, k, l, x) in &st.give.inertia {
                let (Some(j), Some(a), Some(b)) = (row(nq + w), row(k), row(l)) else { continue };
                match swung.iter_mut().find(|s| (s.0, s.1, s.2) == (j - ns, a, b)) {
                    Some(s) => s.3 += x,
                    None => swung.push((j - ns, a, b, x)),
                }
            }
            springy = (condensed(&tangent, lay), two_sided, st.tensions(&self.d), st.drive.clone(), lossy, give, swung);
        }
        for a in 0..n {
            let terms: Vec<f64> = lay.w.iter().enumerate().map(|(j, &w)| m.gm[rows[a]][nq + w] * acc[ns + j]).collect();
            r[a] -= 1e-6 * terms.iter().sum::<f64>();
            tol[a] += 1e-15 * terms.iter().map(|x| x.abs()).sum::<f64>();
        }
        if r.iter().any(|x| !x.is_finite()) {
            return Err(Fail::Refused(format!(
                "the forces at t = {t} are not finite (the efforts needed: {:?})",
                rows.iter().map(|&k| if k < nq { m.f[k] } else { m.fr[k - nq] }).collect::<Vec<_>>()
            )));
        }
        let mut mss: Vec<Vec<f64>> = rows.iter().map(|&k| rows.iter().map(|&l| m.gm[k][l]).collect()).collect();
        for (a, &k) in rows.iter().enumerate() {
            if mss[a][a] <= ROUNDING * m.heft[k] {
                (0..n).for_each(|b| (mss[a][b], mss[b][a]) = (0.0, 0.0));
            }
        }
        let written = rows.iter().map(|&k| m.gm[k][..nq].to_vec()).collect();
        Ok(Balance { r, tol, mss, locked, turns, loads, felt, springy, written, closure: m.closure })
    }
}

fn finite(t: f64, q: &[f64], v: &[f64]) -> Result<(), Fail> {
    if q.iter().chain(v).any(|x| !x.is_finite()) {
        return Err(Fail::Refused(format!("its state is not finite at t = {t} (positions {q:?}, speeds {v:?})")));
    }
    Ok(())
}

/// Each simulated coordinate a coupling's loss turns with at this state.
pub(super) fn turning(model: &Model, lay: &Layout, t: f64, q: &[f64], v: &[f64]) -> Result<Vec<bool>, Fail> {
    finite(t, q, v)?;
    State::of(model, lay, t, q, v).balance(&v[..lay.ns], &vec![0.0; lay.n()]).map(|b| b.turns)
}

/// A coupling's site, as the groups read it: the coordinates it turns with (written ones too), and the sites whose
/// losses feed its load.
pub(super) struct Turned {
    pub(super) with: Vec<usize>,
    pub(super) fed: Vec<usize>,
}

impl Turned {
    /// Those of a site that loses nothing (`worst` 0: its efficiency 1, and its loss, `losses`' (1 - E) / d of its
    /// load, 0 whatever the load) are none: its loss is charged on nothing and feeds no load, so nothing reaches
    /// another through it (a lossless coupling between two lossy ones joined the coordinates at the
    /// chain's ends). What a loss does to another's load through the tensions a lossless coupling passes is that
    /// other's own gain on it (`Site::gain`, read through every balance at once), not a step through the lossless one.
    pub(super) fn of(sites: &[Site]) -> Vec<Turned> {
        let loses = |s: &Site| s.worst > 0.0;
        let with = |s: &Site| (0..s.weights.len()).filter(|&k| s.weights[k] != 0.0).collect();
        let fed = |s: &Site| s.gain.iter().map(|g| g.0).filter(|&k| loses(&sites[k])).collect();
        sites.iter().map(|s| if loses(s) { Turned { with: with(s), fed: fed(s) } } else { Turned { with: Vec::new(), fed: Vec::new() } }).collect()
    }
}

/// What each site has of `own` (one flag a row), and all that the sites next to it along the feeding have: with
/// `back`, those whose losses feed its load; without, those whose loads its loss feeds. Followed through every site,
/// whatever it turns with.
fn through(sites: &[Turned], mut own: Vec<Vec<bool>>, back: bool) -> Vec<Vec<bool>> {
    loop {
        let mut more = false;
        for j in 0..sites.len() {
            for &k in sites[j].fed.iter().filter(|&&k| k != j) {
                let (to, from) = if back { (j, k) } else { (k, j) };
                for a in 0..own[to].len() {
                    if own[from][a] && !own[to][a] {
                        (own[to][a], more) = (true, true);
                    }
                }
            }
        }
        if !more {
            return own;
        }
    }
}

/// Each site, the rows (each the coordinate `rows` names) its loss is charged on: those it turns with, and those the
/// sites its loss feeds are charged on.
fn charged(rows: &[usize], sites: &[Turned]) -> Vec<Vec<bool>> {
    through(sites, sites.iter().map(|s| rows.iter().map(|r| s.with.contains(r)).collect()).collect(), false)
}

/// The group of each row (the coordinate each of `rows` names), by what acts on what. A row's balance reads another's
/// acceleration through an inertia between the two, or through a coupling's loss: one charged on it (`charged`)
/// whose load reads the other, which it does through a coordinate it turns with (the other itself, or one with an
/// inertia to it, written though it be), or through a site whose loss feeds it. Both are followed through every
/// site, those on written joints too: a loss that feeds a written joint's coupling, whose loss feeds a third, acts
/// on what the third turns with (only two sites next to one another, each turning with a simulated
/// coordinate, were read, and a chain through a written joint's site left its two ends in two groups).
///
/// A written coordinate's inertia alone ties nothing: its acceleration is given, so two mechanisms riding one written
/// base are apart, unless a coupling charged on one reads the base.
pub(super) fn joined(rows: &[usize], sites: &[Turned], inertia: &dyn Fn(usize, usize) -> bool) -> Vec<usize> {
    let n = rows.len();
    let tied = |k: usize, l: usize| inertia(k, l) || inertia(l, k);
    let acts = charged(rows, sites);
    let reads = through(sites, sites.iter().map(|s| rows.iter().map(|&r| s.with.iter().any(|&p| p == r || tied(p, r))).collect()).collect(), true);
    let mut group: Vec<usize> = (0..n).collect();
    for a in 0..n {
        for b in 0..a {
            let lost = (0..sites.len()).any(|j| (acts[j][a] && reads[j][b]) || (acts[j][b] && reads[j][a]));
            if group[a] != group[b] && (lost || tied(rows[a], rows[b])) {
                let (from, to) = (group[a], group[b]);
                group.iter_mut().filter(|g| **g == from).for_each(|g| *g = to);
            }
        }
    }
    group
}

/// The group each stepped row (the simulated coordinates, then the sprung joints) is of at this state (`joined`).
/// Those of one group act on one another's balance, and those of two do not: how the coordinates at rest of one are
/// held asks nothing of the other's.
pub(super) fn groups(model: &Model, lay: &Layout, t: f64, q: &[f64], v: &[f64]) -> Result<Vec<usize>, Fail> {
    let (ns, nq) = (lay.ns, model.coords.len());
    let sim: Vec<[f64; 3]> = (0..ns).map(|i| [q[i], v[i], 0.0]).collect();
    let m = model.state_near(t, &model.beside(t, &sim).map_err(Fail::Refused)?);
    if let Some(why) = &m.unsolved {
        return Err(Fail::Refused(why.clone()));
    }
    let rows: Vec<usize> = model.simulated.iter().map(|s| s.0).chain(lay.w.iter().map(|&j| nq + j)).collect();
    Ok(joined(&rows, &Turned::of(&m.sites), &|k, l| m.gm[k][l] != 0.0))
}

/// Each held coordinate `asked`, and what is left of its drive with its couplings' losses charged as for a motion
/// back and a motion on, each from rest at these accelerations, with the rounding either is known to: their friction
/// holds it while the first is not below zero nor the second above (between EB W and W / E on a screw).
#[allow(clippy::too_many_arguments)]
pub(super) fn band(model: &Model, lay: &Layout, grip: &[Grip], t: f64, q: &[f64], v: &[f64], acc: &[f64], asked: &dyn Fn(usize) -> bool) -> Result<Vec<(usize, [f64; 3])>, Fail> {
    let mut at = State::of(model, lay, t, q, v);
    let speed = seen(grip, v, acc);
    (0..lay.ns)
        .filter(|&i| grip[i] == Grip::Held && asked(i))
        .map(|i| {
            let mut left = |way: f64| {
                let mut speed = speed.clone();
                speed[i] = way * IMPENDING;
                at.balance(&speed, acc).map(|b| (b.r[i], b.tol[i]))
            };
            let ((back, e0), (on, e1)) = (left(-1.0)?, left(1.0)?);
            Ok((i, [back, on, e0.max(e1)]))
        })
        .collect()
}

/// What is left of each stepped row's drive at these accelerations, the mass source `moved` that share of the way to
/// the far side of its bounds, and the ways power passes the couplings then: against the same with none moved, what
/// that source changes of the efforts through the couplings' losses, where the ways are the same.
#[allow(clippy::too_many_arguments)]
pub(super) fn left(model: &Model, lay: &Layout, grip: &[Grip], t: f64, q: &[f64], v: &[f64], acc: &[f64], moved: Option<(usize, f64)>) -> Result<Left, Fail> {
    let mut at = State::of(model, lay, t, q, v);
    (at.moved, at.reach) = (moved, true);
    at.balance(&seen(grip, v, acc), acc).map(|b| Left { ways: ways(&b.loads), r: b.r, tol: b.tol, felt: b.felt })
}

/// What `left` reads: what is left of each stepped row's drive and the rounding it is known to, the ways power passes
/// the couplings, and the loads on those whose losses are charged on a stepped row (`Balance::felt`).
pub(super) struct Left {
    pub(super) r: Vec<f64>,
    pub(super) tol: Vec<f64>,
    pub(super) ways: Vec<bool>,
    pub(super) felt: Vec<f64>,
}

impl Left {
    /// Whether a mass moved, `self` read with it and `here` without, changes anything of the stepped rows: what is
    /// left of a row's drive, past its rounding, or the load on a coupling whose loss is charged on one (at all: a
    /// load that changes though power does not enter there yet may come to, moved further).
    pub(super) fn reaches(&self, here: &Left) -> bool {
        let same = |a: &f64, b: &f64| a.to_bits() == b.to_bits();
        let level = (0..self.r.len()).all(|i| (self.r[i] - here.r[i]).abs() <= self.tol[i].max(here.tol[i]));
        !(level && self.felt.len() == here.felt.len() && self.felt.iter().zip(&here.felt).all(|(a, b)| same(a, b)))
    }
}

/// The accelerations balancing the forces; a held coordinate's is zero, its row left to its couplings' friction.
pub(super) fn forces(model: &Model, lay: &Layout, grip: &[Grip], t: f64, q: &[f64], v: &[f64], guess: &[f64]) -> Result<Eval, Fail> {
    forces_of(model, lay, grip, t, q, v, guess, None)
}

/// As `forces`, for the rows of one group alone (`groups`) where `part` marks them: the accelerations balancing
/// those rows, the others left as guessed and their rows not asked. No row of the group reads another group's
/// acceleration, so its balance is its own whatever the others' are, and whether or not they have one.
#[allow(clippy::too_many_arguments)]
pub(super) fn forces_of(model: &Model, lay: &Layout, grip: &[Grip], t: f64, q: &[f64], v: &[f64], guess: &[f64], part: Option<&[bool]>) -> Result<Eval, Fail> {
    let (ns, n) = (lay.ns, lay.n());
    finite(t, q, v)?;
    let sims = &model.simulated;
    let held: Vec<usize> = (0..ns).filter(|&i| grip[i] == Grip::Held).collect();
    // The rows no acceleration is found for: a held coordinate's, and those of no part of this.
    let fixed: Vec<usize> = (0..n).filter(|&i| held.contains(&i) || part.is_some_and(|p| !p[i])).collect();
    let mut at = State::of(model, lay, t, q, v);
    let mut acc = guess.to_vec();
    held.iter().for_each(|&i| acc[i] = 0.0);
    let Balance { mut r, tol: tol0, mut mss, mut locked, turns, closure, written, springy: (keff, two_sided, tensions, drives, lossy, give, swung), .. } =
        at.balance(&seen(grip, v, &acc), &acc)?;
    let inertia: Vec<_> = (0..ns).map(|i| mss[i][i]).collect();
    for &i in &fixed {
        (0..n).for_each(|b| (mss[i][b], mss[b][i]) = (0.0, 0.0));
        mss[i][i] = 1.0;
    }
    // A held row's residual is its friction's to carry: taken out of the solve, as is a row of no part of this.
    let apart = |r: &mut [f64]| -> Vec<f64> {
        let rest = held.iter().map(|&i| r[i]).collect();
        fixed.iter().for_each(|&i| r[i] = 0.0);
        rest
    };
    let done = |acc: Vec<f64>, rest: &[f64], left: Option<(Vec<Vec<f64>>, bool)>| Eval {
        closure,
        acc,
        edge: left.as_ref().is_some_and(|l| l.1),
        left: left.map(|l| l.0),
        inertia: inertia.clone(),
        mss: mss.clone(),
        keff: keff.clone(),
        two_sided,
        give: give.clone(),
        swung: swung.clone(),
        tensions: tensions.clone(),
        drives: drives.clone(),
        turns: turns.clone(),
        written: written.clone(),
        watch: held.iter().zip(rest).map(|(&i, x)| (i, if inertia[i] > 0.0 { 1e6 * x / inertia[i] } else { 0.0 })).collect(),
    };
    let mut rest = apart(&mut r);
    let pushed = !r.iter().zip(&tol0).all(|(x, e)| x.abs() <= *e);
    let step = solve(&mss, &r.iter().map(|x| 1e6 * x).collect::<Vec<_>>()).or_else(|| (!pushed).then(|| vec![0.0; n])).ok_or_else(|| {
        let names: Vec<&str> = sims.iter().map(|&(k, _)| model.coords[k].name.as_str()).chain(lay.w.iter().map(|&w| model.released()[w].0)).collect();
        let springs = if lay.nr > 0 {
            "; a simulated coordinate whose every body rides joints released for springs moves nothing of its own: write its motion, which commands them"
        } else {
            ""
        };
        Fail::Refused(format!("nothing with mass moves along {} at t = {t} (no inertia{springs}), so their accelerations are not determined", names.join(", ")))
    })?;
    for i in 0..n {
        acc[i] += step[i];
    }
    if ns == 0 {
        return Ok(done(acc, &rest, None));
    }
    // Accelerations already balanced to their rounding are stepped by the inertia alone only where that leaves them no
    // further off: a loss past a half takes more of a change than the inertia's share, so the step from a residual of
    // rounding grew it by half again at every evaluation, up to the tolerance.
    let off = |r: &[f64], tol: &[f64]| (0..n).filter(|i| !fixed.contains(i)).map(|i| r[i].abs() / tol[i]).fold(0.0f64, f64::max);
    let initial_error = (!pushed && !locked).then(|| off(&r, &tol0));
    let mut last = step;
    let mut ever = locked;
    let mut read: Option<Slope> = None;
    for k in 0..30 {
        let mut balance = at.balance(&seen(grip, v, &acc), &acc);
        if k == 0 {
            // The inertia step can put a hoist's cord in compression. Approach from the feasible guess.
            for _ in 0..16 {
                if !matches!(balance, Err(Fail::Refused(_))) {
                    break;
                }
                last.iter_mut().for_each(|x| *x *= 0.5);
                (0..n).for_each(|i| acc[i] = guess[i] + last[i]);
                held.iter().for_each(|&i| acc[i] = 0.0);
                balance = at.balance(&seen(grip, v, &acc), &acc);
            }
            if initial_error.is_some_and(|before| match &balance {
                Ok(b) => off(&b.r, &b.tol) > before,
                Err(f) => matches!(f, Fail::Refused(_)),
            }) {
                acc.copy_from_slice(guess);
                held.iter().for_each(|&i| acc[i] = 0.0);
                balance = at.balance(&seen(grip, v, &acc), &acc);
            }
        }
        let b = balance?;
        (r, locked) = (b.r, b.locked);
        rest = apart(&mut r);
        ever |= locked;
        // Where a loss turns the efforts the generalized inertia is not their slope, and the step by it leaves the
        // accelerations only within the efforts' rounding of the balance: one step by the slope itself lands on it
        // (the efforts are linear in them between turns), as the rates read from differences of them need.
        let balanced = r.iter().zip(&b.tol).all(|(x, e)| x.abs() <= *e) && (lossy == 1.0 || k > 0);
        if balanced && lossy == 1.0 && !locked {
            return Ok(done(acc, &rest, None));
        }
        // The slope on the ways power passes the couplings here: the one read a step ago where they are the same.
        let slope = match read.take_if(|s| balanced && s.holds_at(&b.loads)) {
            Some(slope) => slope,
            None => {
                let mut read = |acc: &[f64]| at.balance(&seen(grip, v, acc), acc).map(|b| (b.r, b.loads));
                Slope::at(&mut read, &acc, &last, &r, &b.loads, &fixed)?
            }
        };
        if balanced {
            if slope.edge && !slope.whole {
                return Err(Fail::Unbalanced {
                    locked: false,
                    why: "their couplings' loads change sign together there, and what an acceleration costs is not read to every side of them (more of them \
                          than are tried every way of, one's loss feeding another, or two changing nearer one another than the accelerations tried \
                          tell apart): whether this balance is the only one is not known"
                        .into(),
                });
            }
            // A self-locking coupling driven back: this motion is the one there is where the inertia it leaves is
            // positive (what an acceleration costs, its symmetric part), and one of none or several where it is not.
            if (locked || slope.edge) && !slope.positive() {
                return Err(Fail::Unbalanced { locked: true, why: String::new() });
            }
            return Ok(done(acc, &rest, Some((slope.inertia(&fixed), slope.edge))));
        }
        let lu = Lu::of(slope.jac.clone());
        let Some(step) = lu.map(|lu| lu.solve(&r.iter().map(|x| -x).collect::<Vec<_>>())) else {
            return Err(Fail::Unbalanced {
                locked: ever,
                why: "the efforts do not change with them there (a coupling's loss making them independent of the accelerations)".into(),
            });
        };
        for i in 0..n {
            acc[i] += step[i];
        }
        last = step;
        read = Some(slope);
    }
    Err(Fail::Unbalanced {
        locked: ever,
        why: format!("Newton's method on them, the couplings' losses turning with the power's direction, did not converge in 30 steps (what is left: {r:?})"),
    })
}
