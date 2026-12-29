use super::Model;
use ink_core::eval::Ctx;
use ink_core::graph::{NodeId, Var};
use ink_core::interval::I;
use ink_lang::Doc;
use ink_lang::motion::check_local_clock;

pub(crate) enum LoadClock<'a> {
    Request(Option<&'a Model>),
    Rms,
    Simulation,
}

impl Model {
    /// A load can read a derivative whose arithmetic simplified away. Check
    /// the written drives on the requested clock before trusting the forces.
    /// Match on the loaded part, never node ids from the reloaded mechanism.
    pub(crate) fn check_loads(&mut self, v: &mut ink_lang::view::ModelView, target: &str, span: (f64, f64), clock: LoadClock<'_>) {
        if self.loads.is_empty() || !v.doc.g.has_speed_reads() {
            return;
        }
        let restore = if matches!(clock, LoadClock::Simulation) { commands(&mut v.doc) } else { Vec::new() };
        for (path, components, at, ..) in crate::clause::pushes(&mut v.doc, target) {
            let Some(load) = self.loads.iter().find(|l| l.path == path) else { continue };
            let affected = |coords: &[usize]| load.dq.iter().any(|(k, _)| coords.iter().any(|&c| self.sets[c] == self.sets[*k]));
            // A later pose on a released joint still depends on every push
            // since the simulation began. A rigid neighbour does not.
            let span = match clock {
                LoadClock::Request(Some(sim)) if sim.loads.iter().any(|l| l.path == path && !l.released.is_empty()) => (sim.span.map_or(span.0, |s| s.0.min(span.0)), span.1),
                _ => span,
            };
            for f in components.into_iter().flatten().chain(at.into_iter().flat_map(|xf| xf.t)) {
                let f = if restore.is_empty() { f } else { v.doc.g.subst(f, &restore) };
                let Err(e) = check_local_clock(&v.doc, &v.ctx, f, span) else { continue };
                let estimate = estimated_join(&mut v.doc, &v.ctx, f, span);
                if matches!(clock, LoadClock::Simulation) {
                    if !estimate && (!load.released.is_empty() || self.simulated.iter().any(|&(k, _)| affected(&[k]))) {
                        // Find a checked prefix at the resolution of the clock check.
                        // Test every component, since the next may jump earlier.
                        let (mut lo, mut hi) = span;
                        for _ in 0..ink_kernel::motion::MAX_STEPS.ilog2() {
                            let mid = ink_core::eval::span_mid((lo, hi));
                            let prefix = (span.0, mid);
                            if check_local_clock(&v.doc, &v.ctx, f, prefix).is_ok() || estimated_join(&mut v.doc, &v.ctx, f, prefix) {
                                lo = mid;
                            } else {
                                hi = mid;
                            }
                        }
                        let why = format!("The load on {path} reads a drive whose position or speed may jump. The first unresolved step is [{lo}, {hi}].");
                        self.load_stops.push((lo, load.released.first().copied(), why));
                    }
                    continue;
                }
                let why = format!("Over this run on {path}, {}. Use continuous position and speed for the load.", e.message);
                // A shared command alone does not join two motors. Use the
                // same independent joint reactions as the interval solve.
                let drives: Vec<_> = (0..self.actuators.len())
                    .filter(|&a| match self.own_row(a) {
                        Ok(Some(row)) => self.own_rows().nth(row).is_some_and(|(r, ..)| load.of.contains(&r)),
                        _ => affected(&self.actuators[a].coupled),
                    })
                    .collect();
                if matches!(clock, LoadClock::Rms) && !estimate {
                    for a in drives {
                        self.actuators[a].rms_refusal.get_or_insert_with(|| why.clone());
                    }
                    break;
                }
                if estimate {
                    let note = format!("the load on {path} appears to join without a speed jump within time resolution");
                    self.estimated_inputs.push(note.clone());
                    for a in drives {
                        let drive = &mut self.actuators[a];
                        drive.estimated_join = true;
                        if !drive.estimated_inputs.contains(&note) {
                            drive.estimated_inputs.push(note.clone());
                        }
                    }
                    continue;
                }
                for a in drives {
                    self.actuators[a].unverified_load.get_or_insert_with(|| why.clone());
                }
                for &r in &load.of {
                    self.reactions[r].unverified_load.get_or_insert_with(|| why.clone());
                }
                for (k, _) in &load.dq {
                    self.coords[*k].unverified_load.get_or_insert_with(|| why.clone());
                }
                break;
            }
        }
        self.load_stops.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
}

/// At the state time an argument is its position, rate and acceleration.
/// Restore those of the written motion in the load's speed reads. The local
/// quadratic alone would hide a speed step. A simulated coordinate has no
/// written command and the integrator supplies its own state.
fn commands(doc: &mut Doc) -> Vec<(Var, NodeId)> {
    let Some(t) = doc.state_t else { return Vec::new() };
    let integrated: Vec<_> = doc.forms::<crate::Simulated>().map(|s| doc.g.numeric(s.field)).collect();
    let mut map = Vec::new();
    for c in &doc.coords {
        let Some((v, a)) = c.jet else { continue };
        if integrated.contains(&doc.g.numeric(c.value)) {
            continue;
        }
        let rate = doc.g.diff(c.value, Var::T);
        let acc = doc.g.diff(rate, Var::T);
        map.extend([(Var::Param(c.param as u32), c.value), (Var::Param(v as u32), rate), (Var::Param(a as u32), acc)]);
    }
    if !map.is_empty() {
        map.push((Var::Param(t as u32), doc.g.var(Var::T)));
    }
    map
}

/// Check piecewise motion at its switches. A speed held from rest can
/// read sin(2π) a few ulps from zero. For estimates
/// alone, accept a switch indistinguishable from the speed change across the
/// neighbouring instants on the moving side. A ramp's speed step stays
/// wide even there, and its speed on either branch is constant.
fn estimated_join(doc: &mut Doc, ctx: &Ctx, f: NodeId, span: (f64, f64)) -> bool {
    use ink_core::eval::{eval_interval, span_mid};
    use ink_core::graph::{MotionRead, Node};
    use ink_core::tape::Tape;
    let origin = [I::point(0.0); 3];
    if !ctx.p_spans.is_empty() || !doc.solves_read(&[f]).is_empty() {
        return false;
    }
    for read in doc.g.motion_reads(f).to_vec() {
        let MotionRead::Drive(d) = read else { continue };
        // A damper reading the velocity being integrated needs no
        // external drive. Its state is unavailable before integration.
        if doc.states() && d.at.is_none() && doc.forms::<crate::Simulated>().any(|s| s.field == d.field) {
            continue;
        }
        if d.at.is_some() || d.near_params || d.near_space.contains(&true) || !doc.solves_read(&[d.field]).is_empty() {
            return false;
        }
        let speed = Tape::new(&doc.g, d.field);
        let over = (span.0.next_down(), span.1.next_up());
        if ink_kernel::motion::rate(&speed, ctx, origin, over).is_some() {
            continue;
        }
        // A trapezoid reaches cruising speed without stopping. Compare
        // the exact limits of both speed and position at each switch,
        // and still require finite slopes on the individual branches.
        if ink_core::eval::time_continuity(&speed, ctx, over).is_ok() {
            let scope = Ctx { t: span_mid(over), t_span: Some(over), ..ctx.clone() };
            let slope = doc.g.diff(d.field, Var::T);
            if eval_interval(&Tape::new(&doc.g, slope), &scope, origin, None).is_finite() {
                continue;
            }
        }
        if !matches!(doc.g.nodes[d.field as usize], Node::Deriv(_, _, 3)) {
            return false;
        }
        let mut todo = vec![over];
        let mut budget = ink_kernel::motion::MAX_STEPS;
        while let Some(s) = todo.pop() {
            if budget == 0 || ink_kernel::stop::reached() {
                return false;
            }
            budget -= 1;
            if ink_kernel::motion::rate(&speed, ctx, origin, s).is_some() {
                continue;
            }
            let t = span_mid(s);
            if s.0 < t && t < s.1 {
                todo.extend([(s.0, t), (t, s.1)]);
                continue;
            }
            let at = Ctx { t, t_span: Some(s), ..ctx.clone() };
            let v = eval_interval(&speed, &at, origin, None);
            // An acceleration interval across the switch can combine
            // incompatible branches. Instead require one held side and
            // a speed that shrinks to zero on the other. Compare the
            // residual with the speed lost over another such interval,
            // capped at the duration's resolution for distant time origins.
            let (left, right) = (s.0.next_down(), s.1.next_up());
            let (start, end) = doc.t_span.unwrap_or(span);
            let dt = end - start;
            let width = (right - left).min(3.0 * (dt.next_up() - dt));
            let held = |pair: (f64, f64)| {
                let at = Ctx { t: span_mid(pair), t_span: Some(pair), ..ctx.clone() };
                ink_core::interval::mag(eval_interval(&speed, &at, origin, None)) == 0.0
            };
            let approaching = |near, far| {
                let read = |t| ink_core::eval::eval_point(&speed, &Ctx { t, t_span: None, ..ctx.clone() }, [0.0; 3]);
                let (a, b) = (read(near), read(far));
                let change = (b - a).abs();
                change.is_finite() && a.abs() <= b.abs() && ink_core::interval::mag(v) <= change
            };
            if !(held((left.next_down(), left)) && approaching(right, right + width) || held((right, right.next_up())) && approaching(left, left - width)) {
                return false;
            }
        }
    }
    true
}
