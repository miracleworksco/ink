use super::over::{Over, ZERO, invert, read};
use crate::model::{Actuator, Model, Num, Sets};
use ink_core::eval::{Ctx, span_mid};
use ink_core::interval::{I, RAD, add_o, add_up, div_o, mag, mul_o, mul_up, sub_o};
use std::sync::Arc;

pub(crate) struct Plan {
    pub(super) block: Block,
    pub(super) i: usize,
    pub(super) others: Vec<Block>,
    pub(super) limits: Vec<usize>,
    pub(super) loss: Option<Loss>,
    /// The joint it is read at (`Model::own_rows`), where nothing joins it to the other motors on its coordinate.
    pub(super) own: Option<usize>,
}

/// Each site doubles the ways power may pass over a step.
const SITES: usize = 8;

pub(super) struct Loss {
    pub(super) sites: Vec<LossSite>,
    pub(super) ways: Vec<Option<Vec<Vec<Over>>>>,
    pub(super) reach: Vec<Vec<f64>>,
}

pub(super) struct LossSite {
    pub(super) lin: Arc<crate::model::couplings::Linear>,
    pub(super) holding: bool,
    pub(super) share: I,
    pub(super) gain: Vec<(usize, I)>,
    pub(super) unit: I,
}

/// A moment's gains, summed from tensions' slopes, are within this share of a step's.
const GAIN: f64 = 1e-6;

pub(super) struct Block {
    pub(super) axes: Vec<usize>,
    pub(super) drives: Vec<usize>,
}

impl Actuator {
    /// Whether this actuator's lower and upper effort limits are one
    /// expression (a fixed-effort drive).
    pub fn held(&self) -> bool {
        match (&self.lo, &self.hi) {
            (Num::C(lo), Num::C(hi)) => lo == hi,
            (Num::T(lo), Num::T(hi)) => Arc::ptr_eq(lo, hi),
            _ => false,
        }
    }
}

impl Model {
    pub(crate) fn bounded(&self, a: usize) -> Result<Plan, String> {
        let act = &self.actuators[a];
        if self.springs.is_some() || !self.simulated.is_empty() || self.states.is_some() {
            return Err("its motion is simulated, not written".into());
        }
        if !self.solves.is_empty() || self.reads_moment {
            return Err("its mechanism moves through a solve made again at each moment (a loop's closure), which has no bound over a step here".into());
        }
        if let Some(s) = self.strips.first() {
            return Err(format!("{}'s material moves round its path, not bounded over a step here", s.label));
        }
        if act.coupled.is_empty() || self.commanded(a) || !act.leaves_out.is_empty() {
            return Err("its effort is not the motion's inverse dynamics".into());
        }
        if act.held() {
            return Err("its rating is one number, held only to its rounding".into());
        }
        if let Some(b) = self.bodies.iter().find(|b| b.unknown != [0.0; 2] && b.rest.is_none()) {
            return Err(format!("{}'s departure from round about its spin is not known within its measure", b.label));
        }
        if let Some(b) = self.bodies.iter().find(|b| b.measure.iter().any(|(dm, dc, di)| !dm.is_finite() || !dc.iter().chain(di.iter().flatten()).all(|x| x.is_finite()))) {
            return Err(format!("{} has no finite mass or inertia bounds", b.label));
        }
        let nq = self.coords.len();
        let moves = |d: usize, k: usize| !matches!(self.actuators[d].along[k], Num::C(x) if x == 0.0);
        let mut sets = Sets((0..nq).collect());
        for d in 0..self.actuators.len() {
            let axes: Vec<usize> = (0..nq).filter(|&k| moves(d, k)).collect();
            sets.join(&axes);
        }
        let root: Vec<usize> = (0..nq).map(|k| sets.find(k)).collect();
        let constant = |n: &Num| matches!(n, Num::C(_));
        let block = |r: usize| -> Result<(Block, bool), String> {
            let axes: Vec<usize> = (0..nq).filter(|&k| root[k] == r).collect();
            let drives: Vec<usize> = (0..self.actuators.len()).filter(|&d| axes.iter().any(|&k| moves(d, k))).collect();
            if drives.len() < axes.len() {
                return Err(format!("{} drives join {} coordinates, too few to balance each", drives.len(), axes.len()));
            }
            let shared = drives.len() > axes.len();
            let b = Block { axes, drives };
            let moving = b.drives.iter().map(|&d| &self.actuators[d]).any(|d| !b.axes.iter().all(|&k| constant(&d.along[k])) || shared && !(constant(&d.lo) && constant(&d.hi)));
            if !moving {
                let anywhere = Ctx::new(0.0, self.params.clone());
                self.shares_over(&b, &anywhere, &anywhere, 0.0)
                    .ok_or("its drives' directions are too close to separate, or those whose limits lie apart do not span the coordinates they share")?;
            }
            Ok((b, moving))
        };
        let own = |b: usize| (0..nq).filter(|&k| moves(b, k)).collect::<Vec<usize>>();
        let mine = own(a);
        let limits = std::iter::once(a).chain((0..self.actuators.len()).filter(|&b| b != a && own(b).iter().any(|k| mine.contains(k)))).collect();
        if let Some(row) = self.own_row(a)? {
            return Ok(Plan { block: Block { axes: Vec::new(), drives: vec![a] }, i: 0, others: Vec::new(), limits, loss: None, own: Some(row) });
        }
        let first = *mine.first().ok_or("its drive moves no coordinate")?;
        let mut others = Vec::new();
        let mut seen = vec![root[first]];
        for &k in act.coupled.iter().filter(|&&k| self.needs_drive(k)) {
            if seen.contains(&root[k]) {
                continue;
            }
            seen.push(root[k]);
            if !(0..self.actuators.len()).any(|d| moves(d, k)) {
                return Err(format!("{} moves and no actuator drives it", self.coords[k].name));
            }
            let (b, moving) = block(root[k])?;
            if moving {
                others.push(b);
            }
        }
        let (block, _) = block(root[first])?;
        let i = block.drives.iter().position(|&d| d == a).expect("its own block");
        let loss = self.loss_plan(a)?;
        Ok(Plan { block, i, others, limits, loss, own: None })
    }

    fn loss_plan(&self, a: usize) -> Result<Option<Loss>, String> {
        // Keep all balances and loss sites on a connected train together. A refused
        // installation on a separate drive contributes no lines to this proof.
        let trains: Vec<_> = self.moving_trains(&self.actuators[a].coupled).collect();
        if trains.is_empty() {
            return Ok(None);
        }
        let over = self.span.map(|s| Ctx { t: span_mid(s), params: self.params.clone(), t_span: Some(s), p_spans: Default::default() });
        // A field of t whose rate bound is exactly 0 is still (a frame turned by the joint it rides).
        let constant = |n: &Num| match (n, &over) {
            (Num::C(_), _) => true,
            (Num::T(_), Some(over)) => read(n, over, over).is_some_and(|x| x.d == ZERO),
            _ => false,
        };
        // A slide's origin moves along its own axis, which moves no force along it.
        let still = |frame: &[Num; 12], axis: usize, turn: bool| [axis, 3 + axis, 6 + axis].iter().chain(if turn { &[9, 10, 11][..] } else { &[] }).all(|&k| constant(&frame[k]));
        let t = self.span.map_or(0.0, |s| s.0);
        let at = Ctx::new(t, self.params.clone());
        let used = || self.couplings.iter().zip(&self.trains).filter_map(|(c, t)| trains.contains(t).then_some(c));
        // The point solver validates *all* geometry and supplied installation
        // values before partitioning. A bad value anywhere rolls back every train.
        for (c, train) in self.couplings.iter().zip(&self.trains) {
            let local = trains.contains(train);
            if c.link {
                return Err(format!("{} closes a loop: its links' forces are a solve whose coefficients move with the loop, not bounded over a step here", c.name));
            }
            if local && c.pretension.is_none() {
                return Err(format!("{} has unknown installed pretension", c.name));
            }
            if !c.lines.iter().all(|(p, u, h, l)| p.iter().chain(u).chain([h, l]).all(constant)) || !c.pretension.iter().chain(&c.share).all(constant) {
                return Err(format!("{}'s lines move or installation varies over t, so its tensions are not bounded over a step here", c.name));
            }
            if let Some(pretension) = &c.pretension {
                let t0 = pretension.at(&at);
                if !(t0.is_finite() && t0 >= 0.0) {
                    return Err(format!("{}'s pretension is {t0}: not bounded over a step here", c.name));
                }
            }
            if !c.held
                && !c.lines.iter().all(|(_, _, _, l)| {
                    let len = l.at(&at);
                    len.is_finite() && len > 0.0
                })
            {
                return Err(format!("{}'s lines have non-positive length weight: not bounded over a step here", c.name));
            }
            match &c.efficiency {
                Some((e, b)) if constant(e) && constant(b) => {}
                Some(_) => return Err(format!("{}'s efficiency moves with t, not bounded over a step here", c.name)),
                // Its two ends turn as one about one axis: it loses nothing.
                None if c.torque || !local => {}
                None => return Err(format!("{} gives no efficiency, so the loss it may charge is not known", c.name)),
            }
            if c.ends.iter().any(|e| !e.carriers.is_empty()) {
                return Err(format!(
                    "an end of {} rides a joint another carries (a planet on its carrier, a pulley on a carriage): its loss is charged in a frame that moves, not bounded over a step here",
                    c.name
                ));
            }
            if let Some(i) = c.ends.iter().filter_map(|e| e.input.as_ref()).find(|i| !still(&i.frame, i.axis, i.turn)) {
                return Err(format!("the axis of {}, an end of {}, moves: not bounded over a step here", i.joint, c.name));
            }
            if !local && c.ends.iter().flat_map(|e| e.chain()).any(|i| !i.along.iter().all(|(_, d)| constant(d))) {
                return Err(format!("{}'s joint ratios vary over t, so its motion may fail validation within a step", c.name));
            }
            // For torque-only couplings, proving coaxial compatibility at t = span.0 certifies the whole span only
            // when both ends' placements outside their joint motion (above and below), coordinate ratios, and explicit
            // time rates stay constant over the span.
            if c.torque {
                for end in &c.ends {
                    let (Some(inp), Some((base, below, extra_moves))) = (&end.input, &end.outside) else {
                        return Err(format!("{} passes torque alone and {} rides no joint: not bounded over a step here", c.name, end.path));
                    };
                    if *extra_moves || !base.iter().chain(below).all(constant) || !inp.along.iter().all(|(_, d)| constant(d)) || !constant(&inp.partial_t) {
                        return Err(format!("{}'s ends' angular motion varies over t, not bounded over a step here", c.name));
                    }
                }
            }
        }
        if let Some(b) = self.balances.iter().find(|b| !still(&self.reactions[b.reaction].frame, b.axis, b.turn)) {
            return Err(format!("the axis of {}, which balances couplings, moves: not bounded over a step here", self.reactions[b.reaction].path));
        }
        if self.loss_leaves_out(a) {
            return Err(format!("its couplings' loss rests on tensions that leave out what {} exert", self.unseparated.join(", ")));
        }
        let m = self.at_once(t);
        if let Some(why) = m.unsolved.as_ref().or(m.coupling.as_ref()) {
            return Err(format!("its couplings' tensions are not found at {t}: {why}"));
        }
        let lines = || used().flat_map(|c| c.line_range());
        if let Some(l) = lines().find(|&l| m.fixed[l]) {
            let c = self.couplings.iter().rfind(|c| c.first <= l).expect("a line's coupling");
            return Err(format!(
                "line {} of {} is a one-way line with no tightening mode (its tension can fall below 0 and be refused mid-step): not bounded over a step here",
                l - c.first + 1,
                c.name
            ));
        }
        let nl = lines().count();
        let nb = self.train_balances(&trains).count();
        let nm = lines().filter_map(|l| m.tension_modes[l]).collect::<std::collections::HashSet<_>>().len();
        if nm + nb != nl {
            return Err(format!("its couplings' {nb} balances over {nl} lines ({nm} modes) are overdetermined (a balance may fail mid-step): not bounded over a step here"));
        }
        // Losses settle in one global solve. Even an independent site's overflow
        // can refuse this actuator. Missing installations create no loss sites.
        if m.sites.len() > SITES {
            return Err(format!("its couplings charge losses at {} places, more than the {SITES} whose ways power may pass are read over a step", m.sites.len()));
        }
        let widen = |g: f64| {
            let by = GAIN * g.abs();
            I::new(g - by, g + by)
        };
        let sites = m
            .sites
            .iter()
            .enumerate()
            .map(|(j, s)| {
                let lin = s.lin.clone().ok_or("a routed belt's loss is shared among its parts by their pulls, not bounded over a step here")?;
                if !lin.cancels {
                    return Err(format!("the pretension of the lines {} passes moves the moment they exert there, not bounded over a step here", lin.input.joint));
                }
                let (e, g) = (I::point(s.eff), s.gain.iter().find(|g| g.0 == j).map_or(ZERO, |g| widen(g.1)));
                let lost = sub_o(I::point(1.0), e);
                let d = sub_o(e, mul_o(lost, g));
                let share = if s.holding {
                    I::point(1.0)
                } else if d.lo > 0.0 {
                    div_o(lost, d)
                } else if d.hi <= 0.0 {
                    lost
                } else {
                    return Err("a coupling's friction is at the edge of locking itself (its efficiency against what it gains of itself): not bounded over a step here".into());
                };
                let gain = s.gain.iter().filter(|g| g.0 != j).map(|&(k, g)| (k, widen(g))).collect();
                Ok(LossSite { unit: if lin.input.turn { RAD } else { I::point(1.0) }, lin, holding: s.holding, share, gain })
            })
            .collect::<Result<Vec<LossSite>, String>>()?;
        let n = sites.len();
        // x_j = share_j (held_j + Σ g_jk x_k) where power enters at j, else 0.
        let ways = (0..1usize << n)
            .map(|on| {
                let m = (0..n)
                    .map(|j| {
                        (0..n)
                            .map(|k| {
                                let own = if j == k { I::point(1.0) } else { ZERO };
                                let g = sites[j].gain.iter().filter(|g| g.0 == k).fold(ZERO, |x, g| add_o(x, g.1));
                                Over::exact(if on >> j & 1 == 1 { sub_o(own, mul_o(sites[j].share, g)) } else { own })
                            })
                            .collect()
                    })
                    .collect();
                invert(m, 0.0)
            })
            .collect::<Vec<_>>();
        // Friction is 0 where the way power passes changes, so each way's slope bounds its move.
        let nb = self.balances.len();
        let reach = (0..n)
            .map(|j| {
                (0..nb)
                    .map(|b| {
                        ways.iter()
                            .enumerate()
                            .map(|(on, g)| match g {
                                None => f64::INFINITY,
                                Some(g) => (0..n).filter(|&k| on >> k & 1 == 1).fold(0.0, |x, k| {
                                    add_up(x, mul_up(mul_up(mag(g[j][k].v), mag(sites[k].share)), add_up(sites[k].lin.per_need[b].abs(), sites[k].lin.lift1[b])))
                                }),
                            })
                            .fold(0.0, f64::max)
                    })
                    .map(|x| mul_up(x, 1.0 + 1e-9))
                    .collect()
            })
            .collect();
        Ok(Some(Loss { sites, ways, reach }))
    }
}
