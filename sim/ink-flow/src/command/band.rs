//! The band: the flow run at placements of its lattice and at coarser cells, and the spread of its answers.

use super::*;

/// The placements `ink flow` runs by default: its lattice at this many
/// places among the cells, each again at twice the cell size (a sixteenth of
/// a run: an eighth of the cells, half the steps).
pub(crate) const PLACEMENTS: usize = 4;

/// Student's t at 95% (two-sided), for 1, 2, ... degrees of freedom.
pub(super) const T95: [f64; 15] = [12.706, 4.303, 3.182, 2.776, 2.571, 2.447, 2.365, 2.306, 2.262, 2.228, 2.201, 2.179, 2.160, 2.145, 2.131];

/// How an answer's band is measured, as `ink flow` states it.
pub(super) const BAND_BASIS: &str = "measured, an estimate, not a bound. The flow is run with its lattice moved among the cells (placements: \
    shift_cells along x, y, z; none along a periodic axis), each again at twice and four times the cell size; a placement counts \
    where it is steady, or stationary (its time averages), not where it failed or was still changing. The answer above is the \
    first placement's (shift 0). Per number: mean, the placements' mean; placement.half_width, a 95% prediction interval for \
    another placement, Student's t(n-1) times their standard deviation times sqrt(1 + 1/n), which holds each run's own \
    convergence and time-averaging error, and in an unsteady flow the rounding of the one GPU all its runs took, which moves an \
    answer as a placement does (not measured apart; another GPU rounds otherwise, and its answer can lie outside the band); grid.half_width, continuous uncertainty-aware Roache grid convergence index from the means at the three cell sizes and each \
    mean's 95% confidence half-width (t(n-1) sd / sqrt(n) = placement.half_width / sqrt(n + 1), a size's mean of two placements \
    or more), as a study claim's (1.25 |x - x2| / (2^p - 1) floored at 1.25 |x - x2| with the curvature margin discounted by its \
    own uncertainty and damped on clear monotone coarse blowups, smoothly blended with a weighted flatness test Q for flat means, \
    a capped turning/oscillating envelope continuous across d1 = 0, and a coarsest-grid uncertainty floor where convergence is not \
    yet proven above noise; none, low and high null, where the means move apart or swing wider outside the flatness allowance; \
    where fewer than two runs at 4h answered, from h, 1.41h and 2h by the same rule; \
    cells_mm and means, the three it was read from, cells_mm each size's finest cells \
    (half its res where a refined flow takes a level of its own, which every run puts round what the answer's run put its own \
    round, or leaves as that run left it); none from \
    two sizes, which show no order nor that the means converge); low and high, mean -+ their sum, null where a part is not \
    measured (incomplete says why); dominant, the larger part";

/// Placement k's shift, in cells along x, y and z: 0 first, then Roberts'
/// R3 sequence (spread evenly over the cell however many are taken).
pub(super) fn shift(k: usize) -> [f64; 3] {
    // the root of x^4 = x + 1
    const G: f64 = 1.220_744_084_605_759_5;
    std::array::from_fn(|a| (k as f64 / G.powi(a as i32 + 1)).fract())
}

/// The band of a flow's answer `out` (its first placement's, `sol`, which
/// took `one` seconds, `stream` its free stream's direction): the flow run at
/// `placements` placements and each again at twice and four times the cell
/// size, as many as the call's time limit leaves time for (`band`).
///
/// The sizes are the answer's `res` (`Solution::res`) so many times over,
/// and each run's level of its own is the answer's (`Solution::level`: put
/// round the cells the answer's run put its own round, or left as it left
/// it), so that its finest cells are the answer's (`Solution::h`) as many
/// times over, round the same walls: a run that cannot have it so is
/// refused before a step (`ink_lbm::LevelAs`), and gives no answer. Sized
/// from the answer's finest cells, a flow that took the level ran its other
/// placements at half its `res` (no level there: its layer was past a
/// cell), "twice" at its own `res` and level again, and "four times" on a
/// level of twice its cells: a block at Reynolds 100, `(res 1) (levels 2)`,
/// stated cells of 0.5, 1 and 2 mm whose finest were 0.5, 0.5 and 1, the
/// first two means (2.2769 and 2.2727 uN) no two grids'; and one at `(res
/// 0.5)`, which takes none, the same, its "twice" taking one (2026-11-28,
/// RTX 3080).
#[allow(clippy::too_many_arguments)]
pub(super) fn measure_band(
    doc: &mut ink_lang::Doc,
    ctx: &crate::eval::Ctx,
    name: &str,
    sol: &crate::Solution,
    out: &J,
    metrics: Vec<(Metric, f64)>,
    placements: usize,
    coarser: bool,
    deadline: Option<f64>,
    one: f64,
    stream: Option<[f64; 3]>,
    label: &dyn Fn(usize, u32) -> String,
) -> Band {
    let (h, fine) = (sol.res, sol.h);
    let numbers = answer_numbers(out);
    let paths: Vec<String> = numbers.iter().map(|p| p.0.clone()).collect();
    // (as `numbers` leaves out a piece's force that is not settled)
    let asked: Vec<Metric> = metrics.iter().filter(|(k, _)| k.settled(sol)).map(|(k, _)| k.clone()).collect();
    // each level's runs: cells of h, 2h, 4h and 1.41h (CELLS)
    let mut runs: [Members; 4] = [vec![member(sol, numbers, metrics)], Vec::new(), Vec::new(), Vec::new()];
    let mut cut = None;
    // the first placement's coarser runs, then each next placement's h, 2h
    // and 4h, then, where 4h gave fewer than two, each placement's 1.41h; but none
    // on a cell size dropped before its first run (`rung`: per level, None
    // until asked)
    let main: &[u32] = if coarser { &[0, 1, 2] } else { &[0] };
    let order = main[1..].iter().map(|&l| (0, l)).chain((1..placements).flat_map(|k| main.iter().map(move |&l| (k, l))));
    let third = coarser.then(|| (0..placements).map(|k| (k, THIRD))).into_iter().flatten();
    let order: Vec<(usize, u32)> = order.chain(third).collect();
    let mut costs = Costs([Some(one), None, None, None]);
    let (mut checked, mut base): ([Option<Option<String>>; 4], _) = ([None, None, None, None], None);
    for (i, &(k, level)) in order.iter().enumerate() {
        let l = level as usize;
        // (1.41h only once every 4h run is done, and fewer than two answered)
        let wanted = |level: u32| level != THIRD || runs[2].iter().filter(|m| m.is_ok()).count() < 2;
        if checked[l].as_ref().is_some_and(|d| d.is_some()) || !wanted(level) {
            continue;
        }
        let need = costs.of(level);
        let live = |o: &&(usize, u32)| checked[o.1 as usize].as_ref().is_none_or(|d| d.is_none()) && wanted(o.1);
        let share = deadline.map(|d| share(d - unix(), need, order[i..].iter().filter(live).map(|o| costs.of(o.1)).sum()));
        if let Some(d) = deadline
            && d - unix() < 1.25 * need
        {
            cut = Some(format!(
                "the call's time limit left time for {} of {placements} placements ({}, {} and {} at twice, four and 1.41 times the cell size); a longer limit, or fewer placements, measures it",
                runs[0].len(),
                runs[1].len(),
                runs[2].len(),
                runs[3].len()
            ));
            break;
        }
        if checked[l].is_none() {
            let why = rung(doc, ctx, name, h, level, placements, &mut base);
            let gone = why.is_some();
            checked[l] = Some(why);
            if gone {
                continue;
            }
        }
        let t = unix();
        let r = placement(doc, ctx, name, Some(h * CELLS[l]), Some(sol.level.clone()), shift(k), false, deadline, share, &label(k, level));
        let m = r.map_err(|e| e.message).and_then(|(sol, stopped)| match stopped {
            // (stopped short of steady: no answer, saying where)
            Some(why) if !sol.report.converged => Err(format!("stopped {why}")),
            _ => {
                let (answer, metrics) = answer(name, &sol, stopped, false, stream);
                member(&sol, answer_numbers(&answer), metrics)
            }
        });
        costs.ran(level, unix() - t, m.is_ok());
        runs[level as usize].push(m);
    }
    band(&paths, &asked, &runs, h, fine, coarser, &checked.map(Option::flatten), cut)
}

/// What a band's run on each level is taken to take (seconds): the slowest
/// so far on it that answered, else a sixteenth of the level before's (an
/// eighth of the cells, half the steps), and on 1.41h a quarter of h's. A
/// run that gave no answer (its port touched no fluid at twice the cell
/// size, say: at once) tells nothing of one that does.
pub(super) struct Costs(pub(super) [Option<f64>; 4]);

impl Costs {
    pub(super) fn of(&self, level: u32) -> f64 {
        let l = level as usize;
        self.0[l].unwrap_or_else(|| match level {
            0 => 0.0,
            THIRD => self.of(0) / 4.0,
            _ => self.of(level - 1) / 16.0,
        })
    }
    pub(super) fn ran(&mut self, level: u32, seconds: f64, answered: bool) {
        if answered {
            let l = level as usize;
            self.0[l] = Some(self.0[l].unwrap_or(0.0).max(seconds));
        }
    }
}

/// A band level's cells, in the answer's (h): h, 2h and 4h, and where
/// fewer than two runs at 4h answer (a passage its cells close, a port
/// they lose) 1.41h (THIRD), so that the grid's part still comes from
/// three cell sizes.
pub(super) const CELLS: [f64; 4] = [1.0, 2.0, 4.0, std::f64::consts::SQRT_2];

/// A cell size as words give it, to a micrometre's ten-thousandth (1.4142,
/// not 1.4142135623730951).
pub(super) fn mm(x: f64) -> f64 {
    (x * 1e4).round() / 1e4
}

/// The level of 1.41h (`CELLS`): the third cell size where 4h gave fewer
/// than two answers.
/// Its runs take a quarter of h's (half the cells' 2.83 times fewer, steps
/// 1.41 times fewer), a run's time for 4 placements.
pub(super) const THIRD: u32 = 3;

/// A band's run's time, of `left` seconds, a run like it taking `need` and
/// the runs still to run (it among them) `rest`: its share of what is left
/// by its cost, or room for one like it (a quarter more), the more, and no
/// more than is left. A slow run stops there, and the runs after it keep
/// theirs. (A run starts only where one like it fits.)
pub(super) fn share(left: f64, need: f64, rest: f64) -> f64 {
    (left * need / rest).max(1.25 * need).min(left)
}

/// A flow's metric, of its whole or of one part of it: what a claim asks
/// (`forms::SolvedFlow`), read from a run's report (`metrics`) and banded
/// by this name (`Band::metrics`), never looked up in its answer's JSON by
/// a key's spelling. `flow-out` is `FlowIn` negated.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Metric {
    /// `drag`: the force on the walls along the free stream (N), or on one
    /// named piece of them.
    Drag(Option<String>),
    /// `pressure-drop` (MPa).
    PressureDrop,
    /// `max-speed` (mm/s).
    MaxSpeed,
    /// `flow-in` of one port (mm^3/s).
    FlowIn(String),
}

impl Metric {
    /// Whether `sol` holds it settled: not a piece's drag whose force its
    /// solve marks not settled (`ink_lbm::RIDING_CUT`): no band holds it.
    fn settled(&self, sol: &crate::Solution) -> bool {
        !matches!(self, Metric::Drag(Some(piece)) if sol.report.pieces.iter().any(|p| &p.0 == piece && p.3.is_some()))
    }
}

/// Every metric a solved flow gives, with its value, as `answer` states
/// each (its `drag_n`, `pressure_drop_mpa`, `max_speed_mm_s`, each port's
/// `flow_in_mm3_s` and each piece's `drag_n`): drag along `stream`, the
/// free stream's direction, where it has one; a pressure drop with two
/// ports or more.
pub(super) fn metrics(sol: &crate::Solution, stream: Option<[f64; 3]>) -> Vec<(Metric, f64)> {
    let r = &sol.report;
    let mut v = vec![(Metric::MaxSpeed, r.max_speed)];
    if let Some(u) = stream {
        v.push((Metric::Drag(None), ink_core::v3::dot(r.force, u)));
        v.extend(r.pieces.iter().map(|(k, f, ..)| (Metric::Drag(Some(k.clone())), ink_core::v3::dot(*f, u))));
    }
    if r.ports.len() > 1 {
        let pressures = r.ports.iter().map(|p| p.1);
        v.push((Metric::PressureDrop, pressures.clone().fold(f64::NEG_INFINITY, f64::max) - pressures.fold(f64::INFINITY, f64::min)));
    }
    v.extend(r.ports.iter().map(|(k, _, q)| (Metric::FlowIn(k.clone()), *q)));
    v
}

/// What a placement answered: its numbers by their paths in its answer
/// (`numbers`), which `ink flow` bands, and its metrics (`metrics`), which
/// claims read.
pub(super) struct Member {
    pub(super) numbers: Vec<(String, f64)>,
    pub(super) metrics: Vec<(Metric, f64)>,
}

/// A level's runs: what each placement answered, or why it gave nothing.
pub(super) type Members = Vec<Result<Member, String>>;

/// What a placement answered (`Member`), or why it gave nothing: it
/// failed, decided nothing (steady past transition), or was still changing.
/// A flow that is not steady but stationary counts: its time averages, their
/// own error within the placements' spread; but not its largest speed
/// (UNSTEADY_PEAK). Nor a piece's drag whose force is not settled.
pub(super) fn member(sol: &crate::Solution, mut numbers: Vec<(String, f64)>, mut metrics: Vec<(Metric, f64)>) -> Result<Member, String> {
    if let Some(why) = sol.failure().or_else(|| sol.quiet_past_transition()) {
        return Err(why);
    }
    if let Some(why) = sol.still_changing() {
        return Err(why);
    }
    metrics.retain(|(k, _)| k.settled(sol));
    if !matches!(sol.report.regime, Regime::Steady) {
        numbers.retain(|(path, _)| path.strip_prefix("results.") != Some(MAX_SPEED));
        metrics.retain(|(k, _)| *k != Metric::MaxSpeed);
    }
    Ok(Member { numbers, metrics })
}

/// The key of an answer's `results` its largest speed is under (`answer`
/// writes it there): an unsteady flow's has no band (`member`).
pub(super) const MAX_SPEED: &str = "max_speed_mm_s";

/// Why an unsteady flow's largest speed has no band, and `max-speed` no
/// value: the band's runs other than the answer's read it from means of
/// the velocity sampled at its checks, which alias its oscillations
/// (`max_speed_basis`), so its placements' spread is not where the
/// lattice sits alone.
pub(crate) const UNSTEADY_PEAK: &str = "the flow is not steady: its largest speed is read from means of the velocity sampled at its checks, \
    which alias its oscillations, so no band over placements holds it; a claim on an unsteady flow is decided on its drag or pressure-drop";

fn answer_numbers(out: &J) -> Vec<(String, f64)> {
    let mut values = Vec::new();
    for key in ["results", "heat"] {
        numbers(&out[key], key, &mut values);
    }
    values
}

/// Of an answer's keys, those of the cells, not of the flow: each changes
/// with the cell size by what it is (a cell's Reynolds number, the first
/// node's y+, a layer counted in cells), so has no band.
const OF_THE_CELLS: [&str; 2] = ["cell_reynolds", "walls"];

/// Every measured number in an answer `v` at `path`, each by its path (an
/// array's members by their name where they have one, a vector's by x, y and
/// z): not counts (whole numbers), a time average's own spread, nor what is
/// of the cells (OF_THE_CELLS), nor what is marked not settled (a piece's
/// force, `"settled": false`, its `why`: no band holds it).
pub(super) fn numbers(v: &J, path: &str, out: &mut Vec<(String, f64)>) {
    match v {
        J::Number(x) if x.is_f64() => out.push((path.into(), x.as_f64().unwrap_or(f64::NAN))),
        J::Object(m) if m.get("settled") == Some(&J::Bool(false)) => {}
        J::Object(m) => {
            for (k, v) in m.iter().filter(|(k, _)| !k.ends_with("_spread") && !OF_THE_CELLS.contains(&k.as_str())) {
                numbers(v, &format!("{path}.{k}"), out);
            }
        }
        J::Array(a) => {
            for (i, v) in a.iter().enumerate() {
                let key = match (v["name"].as_str(), a.len()) {
                    (Some(k), _) => k.to_string(),
                    (None, 3) if v.is_number() || v.is_null() => ["x", "y", "z"][i].to_string(),
                    _ => i.to_string(),
                };
                numbers(v, &format!("{path}.{key}"), out);
            }
        }
        _ => {}
    }
}

/// An answer's band as it was measured: what `ink flow` states (`json`), and
/// what a claim on one of its metrics reads (`metric`).
pub(crate) struct Band {
    /// How it was measured (BAND_BASIS).
    pub basis: String,
    /// Why it is not whole, where it is not: runs that gave nothing, a cell
    /// size dropped, a part not measured.
    pub incomplete: Option<String>,
    /// The answer's `res`: the cells it was asked on (mm; `Solution::res`).
    h: f64,
    /// Per placement, whether its run on each level answered (None: not run).
    placements: Vec<[Option<bool>; 4]>,
    /// Each number the answer gives, by its path in it (`numbers`).
    pub(super) rows: Vec<(String, Row)>,
    /// Each metric it gives (`Metric`).
    metrics: Vec<(Metric, Row)>,
}

/// One number's band: BAND_BASIS says each part.
pub(crate) struct Row {
    /// The placements' mean; None where no placement gave it, or a run that
    /// answered did not (`lacking`).
    pub mean: Option<f64>,
    /// The placements that gave it.
    values: Vec<f64>,
    /// The placements' 95% prediction half-width.
    pub placement: Option<f64>,
    /// The grid's part (`grid_part`): its half-width, how it was found, and
    /// the cells (mm) and means it was read from.
    pub grid: Option<(f64, &'static str, [f64; 3], [f64; 3])>,
    /// The band's half-width about the mean: the parts' sum, or without the
    /// coarser runs the placements' part alone; None where a part is not
    /// measured.
    pub half: Option<f64>,
    /// The larger part.
    dominant: Option<&'static str>,
    /// The runs that answered without it, where some did.
    pub lacking: Option<String>,
}

impl Row {
    /// What its mean is known to (`known_to`, of the placements that gave
    /// it): none where fewer than two did.
    pub(crate) fn known(&self) -> Option<f64> {
        self.placement.map(|p| known_to(p, self.values.len()))
    }

    pub(crate) fn mean_and_half(&self) -> Option<(f64, f64)> {
        self.mean.zip(self.half)
    }

    /// Its row in `ink flow`'s answer, `of` the number it is of.
    pub(super) fn json(&self, of: &str) -> J {
        let end = |sign: f64| self.mean_and_half().map_or(J::Null, |(m, w)| measured(m + sign * w));
        let mut row = json!({"of": of, "mean": self.mean.map_or(J::Null, measured), "low": end(-1.0), "high": end(1.0), "dominant": self.dominant,
            "placement": {"values": self.values.iter().map(|v| measured(*v)).collect::<Vec<_>>(), "half_width": self.placement.map_or(J::Null, measured)},
            "grid": self.grid.map_or(J::Null, |(g, how, cells, means)| json!({"cells_mm": cells.map(n), "means": means.map(measured), "half_width": measured(g), "how": how}))});
        if let Some(lacking) = &self.lacking {
            row["lacking"] = json!(lacking);
        }
        row
    }
}

impl Band {
    /// As `ink flow` states it.
    pub(super) fn json(&self) -> J {
        let mut out = json!({"basis": self.basis, "res": n(self.h),
            "placements": self.placements.iter().enumerate().map(|(k, answered)| json!({"shift_cells": shift(k).to_vec(), "answered": answered})).collect::<Vec<_>>(),
            "rows": self.rows.iter().map(|(of, row)| row.json(of)).collect::<Vec<_>>()});
        if let Some(why) = &self.incomplete {
            out["incomplete"] = json!(why);
        }
        out
    }

    /// The row of one of its metrics, if it has it.
    pub(crate) fn metric(&self, of: &Metric) -> Option<&Row> {
        self.metrics.iter().find(|m| &m.0 == of).map(|m| &m.1)
    }
}

/// An answer's band, per number it gives (`paths`, as `numbers` names them)
/// and per metric (`asked`), from what its placements answered on each
/// level (`runs`: at a `res` of `h`, the first the answer's, then of 2h, 4h
/// and 1.41h, CELLS; their finest cells `fine` so many times over, half
/// their `res` where the flow takes a level of its own), `cut` saying why
/// runs were left out: per number its mean, the placements' 95% prediction
/// half-width and the grid's error (BAND_BASIS, `grid_part`).
#[allow(clippy::too_many_arguments)]
pub(super) fn band(paths: &[String], asked: &[Metric], runs: &[Members; 4], h: f64, fine: f64, coarser: bool, dropped: &[Option<String>; 4], cut: Option<String>) -> Band {
    let answered = |level: usize| runs[level].iter().filter(|m| m.is_ok()).count();
    let placement_at = |level: usize, k: usize| {
        let at = if level > 0 { format!(" at {} mm cells", mm(h * CELLS[level])) } else { String::new() };
        let shift = shift(k).map(|v| (v * 1e3).round() / 1e3);
        format!("placement {} (shift {shift:?} cells){at}", k + 1)
    };
    let mut incomplete: Vec<String> = Vec::new();
    for (level, ms) in runs.iter().enumerate() {
        for (k, m) in ms.iter().enumerate() {
            if let Err(why) = m {
                incomplete.push(format!("{} gave no answer: {why}", placement_at(level, k)));
            }
        }
    }
    // (a cell size dropped before its runs, `rung`: why)
    incomplete.extend(dropped.iter().flatten().cloned());
    if answered(0) < 2 {
        incomplete.push(format!("placement: not measured, {} placement answered", answered(0)));
    }
    // (a size's mean is read from two placements or more, as a claim's grid
    // is, `forms::SolvedFlow::metric_of`: one says nothing of what it is
    // known to)
    let measured = |level: usize| answered(level) >= 2;
    if coarser && !measured(1) {
        incomplete.push(format!(
            "grid: not measured, {} placement answered at twice the cell size ({} mm), and a size's mean takes two; a finer res lets twice it run",
            answered(1),
            2.0 * h
        ));
    } else if coarser && !measured(2) && !measured(3) {
        incomplete.push(format!(
            "grid: not measured, {} placement answered at four times the cell size ({} mm) and {} at 1.41 times it ({} mm), and a size's mean takes two: two cell sizes show neither an order nor that the means converge",
            answered(2),
            4.0 * h,
            answered(3),
            mm(h * CELLS[THIRD as usize])
        ));
    } else if coarser && !measured(2) {
        incomplete.push(format!("grid: from cells of 1.41 times the cell size ({} mm) for want of four times it", mm(h * CELLS[THIRD as usize])));
    }
    incomplete.extend(cut);
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    // The placements' 95% prediction half-width (BAND_BASIS): none from one.
    let spread = |v: &[f64], m: f64| {
        let n = v.len();
        (n >= 2).then(|| T95[(n - 2).min(T95.len() - 1)] * (v.iter().map(|v| (v - m).powi(2)).sum::<f64>() / (n - 1) as f64).sqrt() * (1.0 + 1.0 / n as f64).sqrt())
    };
    // A run that answered without this number invalidates the row if its
    // cell size is one of those used for the grid part.
    let third = if measured(2) { 2 } else { THIRD as usize };
    let row = |of: &dyn Fn(&Member) -> Option<f64>| {
        let mut lacking = Vec::new();
        let [values, twice, four, between] = std::array::from_fn(|l| {
            runs[l]
                .iter()
                .enumerate()
                .filter_map(|(k, m)| {
                    let v = of(m.as_ref().ok()?).filter(|v| v.is_finite());
                    if v.is_none() && (l < 2 || l == third) {
                        lacking.push(placement_at(l, k));
                    }
                    v
                })
                .collect::<Vec<_>>()
        });
        let m = (!values.is_empty() && lacking.is_empty()).then(|| mean(&values));
        let placement = m.and_then(|m| spread(&values, m));
        let grid = m.zip(placement).and_then(|(m, p)| {
            // All three cell sizes need at least two values for a grid part.
            let estimate = |v: &[f64]| {
                let m = (v.len() >= 2).then(|| mean(v));
                (m, m.and_then(|m| spread(v, m)).map_or(0.0, |p| known_to(p, v.len())))
            };
            let (m2, k2) = estimate(&twice);
            let (m4, k4) = estimate(&four);
            let (mr, kr) = estimate(&between);
            grid_part(fine, m, m2?, m4, mr, [known_to(p, values.len()), k2, k4, kr])
        });
        // (without coarser runs, the placements' part alone: a claim
        // widens it by its own grids' error)
        let half = if coarser { placement.zip(grid).map(|(p, (g, ..))| p + g) } else { placement };
        let dominant = match (placement, grid) {
            (Some(p), Some((g, ..))) => Some(if g > p { "grid" } else { PLACEMENT }),
            (Some(_), None) if !coarser => Some(PLACEMENT),
            _ => None,
        };
        let lacking = (!lacking.is_empty()).then(|| format!("{} answered without it", lacking.join(", ")));
        Row { mean: m, values, placement, grid, half, dominant, lacking }
    };
    let at = |m: &[(String, f64)], path: &str| m.iter().find(|(p, _)| p == path).map(|(_, v)| *v);
    let basis = if coarser {
        BAND_BASIS.to_string()
    } else {
        format!("{BAND_BASIS}. Here without the coarser runs: low and high are the placements' part alone, a claim widening it by its own grids' error (grid.half_width's rule)")
    };
    Band {
        basis,
        incomplete: (!incomplete.is_empty()).then(|| incomplete.join("; ")),
        h,
        placements: (0..runs[0].len()).map(|k| std::array::from_fn(|l| runs[l].get(k).map(|m| m.is_ok()))).collect(),
        rows: paths.iter().map(|path| (path.clone(), row(&|m| at(&m.numbers, path)))).collect(),
        metrics: asked.iter().map(|k| (k.clone(), row(&|m| m.metrics.iter().find(|v| &v.0 == k).map(|v| v.1)))).collect(),
    }
}
