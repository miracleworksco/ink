//! A sheet proof describes the real field. Establish the signs used to draw it on
//! the tape actually sampled, which can be more focused than the proof's tape.

use super::report::Ran;
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval, eval_interval_clamped, eval_points_guarded};
use ink_core::interval::I;
use ink_core::tape::{Pass, Tape};
use std::sync::atomic::Ordering::Relaxed;

pub(super) struct Samples<'a> {
    pub tape: &'a Tape,
    whole: &'a Tape,
    domain: [I; 3],
    padded: &'a Tape,
    padded_domain: [I; 3],
    pub ctx: &'a Ctx,
    error: f64,
    guards: Vec<f64>,
    /// What the tape's rounding reads; None where the brick has no bound of its own (`Samples::new`).
    cone: Option<Vec<bool>>,
    /// Each part's rounding bound once a pair of probes in it asked (`part`).
    parts: std::cell::RefCell<[Option<f64>; KEPT]>,
    /// The tapes that show the samples of a brick with no bound of its own (`sided`), made when one
    /// first asks. Empty where the tape has none (`Tape::sample_sides_with_switches`).
    sides: std::cell::OnceCell<Sides<'a>>,
    ran: Option<&'a Ran>,
    /// The boxes a rounding bound was made over, past the brick's own.
    #[cfg(test)]
    pub bounds: std::cell::Cell<usize>,
    /// The samples a brick's sides showed in place of the field's bounds at the point.
    #[cfg(test)]
    pub sided: std::cell::Cell<usize>,
    /// The samples shown by resolving the brick's switches over a sub-box holding the point.
    #[cfg(test)]
    pub switched: std::cell::Cell<usize>,
}

/// One of a brick's sides: its tape, what its rounding reads, and its rounding bound and guards over the
/// brick's box and then over each part of it, each made when a sample in it first asks.
struct Side<'a> {
    tape: std::borrow::Cow<'a, Tape>,
    cone: Vec<bool>,
    bounds: std::cell::RefCell<Vec<Option<std::rc::Rc<(f64, Vec<f64>)>>>>,
}

/// The sides of a brick with no bound of its own, plus the `Op::Select` SSA indices split to form them
/// and a lazy per-sub-box cache of which sides can be taken (`switch_masks`).
struct Sides<'a> {
    sides: Vec<Side<'a>>,
    switches: Vec<usize>,
    /// Bit `ways` is 1 iff side `ways` is compatible with `eval_interval` choices over that sub-box,
    /// for each sub-box asked about.
    switch_masks: std::cell::RefCell<std::collections::HashMap<usize, u8>>,
}

/// The box cut into this many along each axis, coarser first: a singularity that spoils the box's
/// rounding bound (a square root's operand reaching 0) is in few of its parts. Of curves' and the swept
/// pipe's probe pairs, 85% and 98% are within a half's bound, all but 1 in 500 within a quarter's.
const PARTS: [usize; 2] = [2, 4];
const KEPT: usize = PARTS[0].pow(3) + PARTS[1].pow(3);

/// Sub-box subdivisions for resolving `switches` over a brick: an eighth is one grid cell, and the
/// finer ones follow a crossing's probes as they close on it. A switch that reads a corner's reach is
/// bounded over a box several times wider than the box, so most of a fillet's fill is settled only
/// well inside a cell: of a filleted gyroid's such samples the first three settle 8% and all seven
/// 87%, a box for every two or three of them. The rest are bounded at their points.
const SWITCH_PARTS: [usize; 7] = [2, 4, 8, 16, 32, 64, 128];

impl<'a> Samples<'a> {
    pub fn new(tape: &'a Tape, whole: &'a Tape, ctx: &'a Ctx, b: [I; 3], ran: Option<&'a Ran>) -> Self {
        // Every operand, including those whose rounded value could change a
        // branch. No pruning using a real-number choice on this pass.
        // A brick that reads an atan2 of a rounded operand is left without a bound of its own, as one
        // that reads a corner's reach is: each of its samples is shown at its point (`bounded`), by its
        // sides where they show it. Its box has a bound off the atan2's cut; were that to show them, a
        // crossing would be refined by other probes: other vertices, and other work counted
        // toward the view's mesh budget.
        let cone = tape.sample_cone().filter(|cone| !tape.sample_turned(cone));
        let (error, guards) = match &cone {
            Some(cone) => {
                let mut vals = Vec::new();
                eval_interval_clamped(tape, ctx, b, &[], &mut vals);
                tape.sample_rounding(cone, &vals)
            }
            None => (f64::INFINITY, Vec::new()),
        };
        // Counted as the bound it was made for, made or not, here and for a pair of probes: the view
        // budget's ratios are fitted to that count, and it decides which meshes a view affords.
        if let Some(ran) = ran {
            ran.boxes.fetch_add(tape.work(Pass::Box) + tape.len(), Relaxed);
        }
        Self {
            tape,
            whole,
            domain: b,
            padded: whole,
            padded_domain: [I::ENTIRE; 3],
            ctx,
            error,
            guards,
            cone,
            parts: std::cell::RefCell::new([None; KEPT]),
            sides: Default::default(),
            ran,
            #[cfg(test)]
            bounds: Default::default(),
            #[cfg(test)]
            sided: Default::default(),
            #[cfg(test)]
            switched: Default::default(),
        }
    }

    /// Attach a wider narrowed tape valid on `domain` (e.g. a brick's 0.5h-padded tape) so
    /// neighbourhood queries around points inside the brick avoid falling back to `whole`.
    pub fn with_padded(mut self, padded: &'a Tape, domain: [I; 3]) -> Self {
        self.padded = padded;
        self.padded_domain = domain;
        self
    }

    fn tape_around(&self, b: [I; 3]) -> &Tape {
        if (0..3).all(|k| self.padded_domain[k].lo <= b[k].lo && b[k].hi <= self.padded_domain[k].hi) { self.padded } else { self.whole }
    }

    pub fn drawn(&self, pts: &[V3], vals: &mut Vec<f64>) -> Vec<V3> {
        let certain = self.read(pts, vals);
        // Only exact zeros go through the regular-solid boundary convention.
        let mut open = Vec::new();
        let mut work = 0usize;
        for (&p, v) in pts.iter().zip(vals.iter_mut()).filter(|(_, v)| **v == 0.0) {
            let t = self.tape_around(ink_core::sign::at_box(p));
            work += 4 * t.work(Pass::Box);
            match ink_core::sign::at(t, self.ctx, p, 0.0) {
                Some(true) => *v = ink_core::sign::SOLID,
                Some(false) => {}
                None => open.push(p),
            }
        }
        self.count_box_work(work);
        if !certain {
            for (p, v) in pts.iter().zip(vals).filter(|(_, v)| v.is_nan()) {
                *v = 0.0;
                open.push(*p);
            }
        }
        open
    }

    fn count_box_work(&self, work: usize) {
        if work != 0
            && let Some(ran) = self.ran
        {
            ran.boxes.fetch_add(work, Relaxed);
        }
    }

    fn contains(&self, p: V3) -> bool {
        (0..3).all(|k| self.domain[k].contains(p[k]))
    }

    pub fn raw(&self, pts: &[V3], vals: &mut Vec<f64>) {
        // The error and branch guards hold only inside the focus box. Mark
        // outside points for a singleton interval read on the whole tape.
        let local_count = if pts.iter().all(|&p| self.contains(p)) {
            eval_points_guarded(self.tape, self.ctx, pts, vals, &self.guards);
            pts.len()
        } else {
            let local: Vec<_> = pts.iter().copied().filter(|&p| self.contains(p)).collect();
            let mut inside = Vec::new();
            eval_points_guarded(self.tape, self.ctx, &local, &mut inside, &self.guards);
            let mut inside = inside.into_iter();
            vals.clear();
            vals.extend(pts.iter().map(|&p| if self.contains(p) { inside.next().unwrap() } else { f64::NAN }));
            local.len()
        };
        if let Some(ran) = self.ran {
            ran.points.fetch_add(local_count * self.tape.work(Pass::Point), Relaxed);
        }
    }

    pub fn certain(&self, v: f64) -> bool {
        v.is_finite() && (v.abs() > self.error || self.error == 0.0)
    }

    fn tape_at(&self, p: V3) -> &Tape {
        if self.contains(p) { self.tape } else { self.whole }
    }

    /// The sample's value within the field's bounds at the point, NaN where they do not show its sign.
    /// A sample its brick's sides have `shown` is its own value. Counted as those bounds, made or not
    /// (`Samples::new`).
    fn bounded(&self, tape: &Tape, p: V3, v: f64, shown: bool, work: &mut usize) -> f64 {
        *work += tape.work(Pass::Box);
        if shown {
            return v;
        }
        let r = eval_interval(tape, self.ctx, p.map(I::point), None);
        if !r.is_finite() || (r.lo <= 0.0 && r.hi >= 0.0 && r != I::point(0.0)) {
            return f64::NAN;
        }
        if v.is_nan() { r.mid() } else { v.clamp(r.lo, r.hi) }
    }

    /// Two nearby probes can share a tighter rounding bound when the brick
    /// includes a singularity far from both. Recheck any local branch guards.
    /// Where the tape has no bound over any box, the pair's is not looked for.
    pub fn strict_pair(&self, q: &[V3; 2], v: &[f64; 2]) -> bool {
        if !v.iter().all(|&x| x.is_finite() && x != 0.0 && !self.certain(x)) || !q.iter().all(|&p| self.contains(p)) {
            return false;
        }
        self.count_box_work(self.tape.work(Pass::Box) + self.tape.len());
        let Some(cone) = &self.cone else { return false };
        let b: [I; 3] = std::array::from_fn(|k| I::new(q[0][k].min(q[1][k]), q[0][k].max(q[1][k])));
        let within = |error: f64| v.iter().all(|x| x.abs() > error);
        // A bound over a box that holds the pair bounds the pair. Its ranges hold those over the pair's
        // own box, and an operation's error grows with its operands' ranges and errors, so it is no
        // tighter than the pair's: what it shows, the pair's would. Every pair in a part shares the part's.
        (0..PARTS.len()).any(|level| self.part(cone, level, b).is_some_and(within)) || within(self.rounding(cone, b))
    }

    /// Whether a sample's sign may be shown by its brick's sides (`sided`): the brick has no bound of
    /// its own.
    pub fn has_sides(&self) -> bool {
        self.cone.is_none()
    }

    /// Which samples `vals` at `pts` have their sign shown by all sides of a brick agreeing.
    #[cfg(test)]
    pub fn sided(&self, pts: &[V3], vals: &[f64]) -> Vec<bool> {
        self.sided_in(pts, vals, false)
    }

    /// Which samples `vals` at `pts` have their sign shown by the sides of a brick with no bound of its
    /// own: either every side agrees past its rounding bound, or a sub-box holding the point proves which
    /// side(s) the brick's switches can take and every such side proves the sign.
    pub fn shown(&self, pts: &[V3], vals: &[f64]) -> Vec<bool> {
        self.sided_in(pts, vals, true)
    }

    fn sided_in(&self, pts: &[V3], vals: &[f64], resolve_switches: bool) -> Vec<bool> {
        let mut shown = vec![false; pts.len()];
        if self.cone.is_some() {
            return shown;
        }
        let open: Vec<usize> = (0..pts.len()).filter(|&i| vals[i].is_finite() && vals[i] != 0.0 && self.contains(pts[i])).collect();
        if open.is_empty() {
            return shown;
        }
        let sides = self.sides.get_or_init(|| {
            let (raw, switches) = self.tape.sample_sides_with_switches().unwrap_or_default();
            let sides = raw.into_iter().map(|(tape, cone)| Side { tape, cone, bounds: vec![None; 1 + KEPT].into() }).collect();
            Sides { sides, switches, switch_masks: Default::default() }
        });
        if sides.sides.is_empty() {
            return shown;
        }
        let (mut at, mut read, mut rest, mut parts) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let past = |v: f64, read: f64, error: f64| read.abs() > error && (read < 0.0) == (v < 0.0);
        // Where a side's value over the whole box is already strictly past its error on the OPPOSITE side
        // of 0 from `v`, no sub-box can ever prove it agrees with `v`: skip halves and quarters for it.
        let ruled_out = |v: f64, read: f64, error: f64| read.abs() > error && (read < 0.0) != (v < 0.0);

        // With no switches there is one side, so its bit alone settles the sign.
        let mut side_ok = vec![0u8; pts.len()];
        for (s_idx, side) in sides.sides.iter().enumerate() {
            let bit = 1u8 << s_idx;
            at.clear();
            at.extend(open.iter().map(|&i| pts[i]));
            let error = self.side_read(side, 0, self.domain, &at, &mut read);
            rest.clear();
            for (k, &i) in open.iter().enumerate() {
                if let Some(error) = error {
                    if past(vals[i], read[k], error) {
                        side_ok[i] |= bit;
                    } else if !ruled_out(vals[i], read[k], error) {
                        rest.push(i);
                    }
                } else {
                    rest.push(i);
                }
            }
            for level in 0..PARTS.len() {
                if rest.is_empty() {
                    break;
                }
                parts.clear();
                parts.extend(rest.iter().filter_map(|&i| self.part_of(level, pts[i].map(I::point)).map(|(slot, b)| (slot, i, b))));
                parts.sort_unstable_by_key(|&(slot, i, _)| (slot, i));
                for part in parts.chunk_by(|a, b| a.0 == b.0) {
                    at.clear();
                    at.extend(part.iter().map(|&(_, i, _)| pts[i]));
                    if let Some(error) = self.side_read(side, 1 + part[0].0, part[0].2, &at, &mut read) {
                        for (&(_, i, _), &r) in part.iter().zip(&read) {
                            if past(vals[i], r, error) {
                                side_ok[i] |= bit;
                            }
                        }
                    }
                }
                rest.retain(|&i| (side_ok[i] & bit) == 0);
            }
        }
        let all_mask = (1u8 << sides.sides.len()) - 1;
        let mut unresolved: Vec<usize> = Vec::new();
        let mut agreed_count = 0usize;
        for &i in &open {
            if side_ok[i] == all_mask {
                shown[i] = true;
                agreed_count += 1;
            } else if resolve_switches && side_ok[i] != 0 {
                unresolved.push(i);
            }
        }
        #[cfg(test)]
        self.sided.set(self.sided.get() + agreed_count);
        // Points where the sides disagree (e.g. inside a fillet fill): check whether the switch itself
        // settles over a sub-box holding the point, coarser first, so every possible side in that
        // sub-box already proved the point's sign.
        let mut switched_count = 0usize;
        let mut ch = Vec::new();
        for level in 0..SWITCH_PARTS.len() {
            if unresolved.is_empty() {
                break;
            }
            parts.clear();
            parts.extend(unresolved.iter().filter_map(|&i| self.part_of_in(&SWITCH_PARTS, level, pts[i].map(I::point)).map(|(slot, b)| (slot, i, b))));
            parts.sort_unstable_by_key(|&(slot, i, _)| (slot, i));
            for part in parts.chunk_by(|a, b| a.0 == b.0) {
                let mask = self.switch_mask(sides, part[0].0, part[0].2, &mut ch);
                for &(_, i, _) in part {
                    if (mask & !side_ok[i]) == 0 {
                        shown[i] = true;
                        switched_count += 1;
                    }
                }
            }
            unresolved.retain(|&i| !shown[i]);
        }
        let _ = (agreed_count, switched_count);
        #[cfg(test)]
        self.switched.set(self.switched.get() + switched_count);
        shown
    }

    /// Cached bitmask of sides compatible with `eval_interval` choices over `sub_box`.
    fn switch_mask(&self, sides: &Sides<'_>, slot: usize, sub_box: [I; 3], ch: &mut Vec<u8>) -> u8 {
        if let Some(&kept) = sides.switch_masks.borrow().get(&slot) {
            return kept;
        }
        ch.clear();
        ch.resize(self.tape.len(), ink_core::tape::BOTH);
        eval_interval(self.tape, self.ctx, sub_box, Some(ch));
        let mut mask = 0u8;
        for ways in 0..(1usize << sides.switches.len()) {
            let compat = sides.switches.iter().enumerate().all(|(k, &j)| {
                let want = if (ways >> k) & 1 == 0 { ink_core::tape::FIRST } else { ink_core::tape::SECOND };
                ch[j] == ink_core::tape::BOTH || ch[j] == want
            });
            if compat {
                mask |= 1u8 << ways;
            }
        }
        debug_assert!(mask != 0);
        sides.switch_masks.borrow_mut().insert(slot, mask);
        mask
    }

    /// A side's rounding bound over `b`, the brick's box or a part of it, kept at `slot`, with its samples
    /// at `pts`, each NaN where the bound's guards leave it uncertain. None, and nothing read, where it
    /// has no bound over `b`.
    fn side_read(&self, side: &Side, slot: usize, b: [I; 3], pts: &[V3], read: &mut Vec<f64>) -> Option<f64> {
        let kept = side.bounds.borrow()[slot].clone();
        let bound = kept.unwrap_or_else(|| {
            let mut ranges = Vec::new();
            eval_interval_clamped(&side.tape, self.ctx, b, &[], &mut ranges);
            let bound = std::rc::Rc::new(side.tape.sample_rounding(&side.cone, &ranges));
            side.bounds.borrow_mut()[slot] = Some(bound.clone());
            bound
        });
        read.clear();
        bound.0.is_finite().then(|| {
            eval_points_guarded(&side.tape, self.ctx, pts, read, &bound.1);
            bound.0
        })
    }

    /// The rounding bound over a box within the brick's, for samples the brick's guards were checked on:
    /// a looser guard on the same instruction is then sufficient for each. Infinite where one is tighter.
    fn rounding(&self, cone: &[bool], b: [I; 3]) -> f64 {
        let mut ranges = Vec::new();
        eval_interval_clamped(self.tape, self.ctx, b, &[], &mut ranges);
        let (error, guards) = self.tape.sample_rounding(cone, &ranges);
        #[cfg(test)]
        self.bounds.set(self.bounds.get() + 1);
        let guarded = guards.iter().enumerate().all(|(i, &g)| g <= self.guards.get(i).copied().unwrap_or(0.0));
        if guarded { error } else { f64::INFINITY }
    }

    /// The bound over the part of the brick's box, one of `PARTS[level]` each way, that holds `b`: bounded
    /// when first asked for. None where no one part holds it.
    fn part(&self, cone: &[bool], level: usize, b: [I; 3]) -> Option<f64> {
        let (slot, part) = self.part_of(level, b)?;
        let kept = self.parts.borrow()[slot];
        Some(kept.unwrap_or_else(|| {
            let error = self.rounding(cone, part);
            self.parts.borrow_mut()[slot] = Some(error);
            error
        }))
    }

    /// The part of the brick's box, one of `PARTS[level]` each way, that holds `b`, and where it is kept
    /// among the `KEPT`. None where no one part holds it.
    fn part_of(&self, level: usize, b: [I; 3]) -> Option<(usize, [I; 3])> {
        self.part_of_in(&PARTS, level, b)
    }

    fn part_of_in(&self, parts: &[usize], level: usize, b: [I; 3]) -> Option<(usize, [I; 3])> {
        let n = parts[level];
        let (mut at, mut part) = (0, self.domain);
        for k in (0..3).rev() {
            let d = self.domain[k];
            let edge = |i: usize| if i == n { d.hi } else { d.lo + (d.hi - d.lo) * (i as f64 / n as f64) };
            // The first part that holds it: one of those beside where its low end falls.
            let near = ((b[k].lo - d.lo) / (d.hi - d.lo) * n as f64).floor().clamp(0.0, n as f64) as usize;
            let i = (near.saturating_sub(2)..(near + 3).min(n)).find(|&i| edge(i) <= b[k].lo && b[k].hi <= edge(i + 1))?;
            (at, part[k]) = (at * n + i, I::new(edge(i), edge(i + 1)));
        }
        Some((parts[..level].iter().map(|m| m.pow(3)).sum::<usize>() + at, part))
    }

    /// Classify a side probe with the same whole-field zero convention as grid corners. `shown` is what
    /// its brick's sides said of it where they were already asked (`sided`).
    pub fn drawn_at(&self, p: V3, v: f64, shown: Option<bool>) -> Option<f64> {
        self.drawn_on(self.tape_at(p), p, v, shown)
    }

    pub fn whole_matches(&self, p: V3, v: f64, inside: bool) -> bool {
        if let Some(drawn) = self.drawn_on(self.tape_at(p), p, v, None) {
            return ink_core::sign::inside(drawn) == inside;
        }
        // At a flush join the singleton interval can span zero even when
        // the entire neighbourhood of the trial is provably solid or air.
        let b = p.map(|x| I::new(x.next_down(), x.next_up()));
        let t = self.tape_around(b);
        self.count_box_work(4 * t.work(Pass::Box));
        if inside { ink_core::sign::solid(t, self.ctx, b) } else { ink_core::sign::air(t, self.ctx, b) }
    }

    fn drawn_on(&self, tape: &Tape, p: V3, mut v: f64, shown: Option<bool>) -> Option<f64> {
        if !self.certain(v) {
            let mut work = 0;
            let shown = shown.unwrap_or_else(|| self.shown(&[p], &[v])[0]);
            v = self.bounded(tape, p, v, shown, &mut work);
            self.count_box_work(work);
        }
        if v == 0.0 {
            let t = self.tape_around(ink_core::sign::at_box(p));
            self.count_box_work(4 * t.work(Pass::Box));
            return ink_core::sign::at(t, self.ctx, p, v).map(|inside| if inside { ink_core::sign::SOLID } else { v });
        }
        (!v.is_nan()).then_some(v)
    }

    /// Undecided values read NaN. Returns true if every sign was decided.
    pub fn read(&self, pts: &[V3], vals: &mut Vec<f64>) -> bool {
        self.raw(pts, vals);
        let mut certain = true;
        let mut work = 0;
        let shown = self.shown(pts, vals);
        for (i, v) in vals.iter_mut().enumerate() {
            if self.certain(*v) {
                continue;
            }
            *v = self.bounded(self.tape_at(pts[i]), pts[i], *v, shown[i], &mut work);
            certain &= !v.is_nan();
        }
        self.count_box_work(work);
        certain
    }
}
