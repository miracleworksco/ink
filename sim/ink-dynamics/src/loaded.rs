//! The assembly-wide question is stricter than a joint margin. A placement can bypass a
//! drive entirely, and a perfect static hold says nothing about running at speed.
//! Keep check cheap. Only effort has the inverse dynamics run and can prove the limits.
use crate::{Read, drive_rate, gravity, joint, loads_not_applied, loads_to_ground, package::actuators, path::missing_paths};
use ink_lang::view::ModelView;
use serde_json::{Value, json};

const SCOPE: &str = "Actuator effort limits over the prescribed motion under gravity and declared loads only. Geometry, control and structural strength are separate checks.";

fn gaps(s: &mut ModelView, target: &str, span: Option<(f64, f64)>) -> Vec<String> {
    let doc = &mut s.doc;
    let mut why = missing_paths(doc, target).unwrap_or_else(|e| vec![e]);
    match gravity(doc) {
        None => why.push(crate::NOT_CHECKED.into()),
        Some([0.0, 0.0, 0.0]) => why.push("Gravity is zero. Declare operating gravity to check motion under weight.".into()),
        _ => {}
    }
    if !span.is_some_and(|(a, b)| a < b) {
        why.push("A pose alone cannot verify motion. Specify a t-span and drive the joint over time.".into());
    }
    why.extend(loads_to_ground(doc, target));
    why.extend(loads_not_applied(doc, target).iter().map(|l| l.said()));
    why
}

pub(crate) fn check(s: &mut ModelView) -> Option<Value> {
    let items = s.doc.items("root").ok()?;
    let drives = actuators(&items);
    if !items.iter().flat_map(|i| &i.links).any(|l| l.joint.is_some() || l.at.r.iter().flatten().chain(&l.at.t).any(|&n| s.doc.g.depends_on_t(n))) {
        return None;
    }
    let mut reasons = gaps(s, "root", s.doc.t_span);
    if drives.is_empty() {
        reasons.push("No rated actuator. Declare effort-limits on the joint driving the load.".into());
    }
    for (path, j) in drives {
        let lim = joint::effort(&j).unwrap();
        let unbounded = !lim.claimed && (s.doc.g.as_const(lim.lo).is_some_and(|v| !v.is_finite()) || s.doc.g.as_const(lim.hi).is_some_and(|v| !v.is_finite()));
        if unbounded {
            reasons.push(format!("{path}: declare finite limits with effort-limits or (actuator LO HI) to check the actuator rating."));
        }
        let timed = s.doc.g.depends_on_t(j.drive) || s.doc.solves_read(&[j.drive]).iter().any(|&i| s.doc.solves[i].on_t);
        if !timed || drive_rate(&mut s.doc, &j).is_some_and(|n| s.doc.g.as_const(n) == Some(0.0)) {
            reasons.push(format!("{path}: zero rate. Drive the joint as a function of t."));
        }
    }
    reasons.push("Run ink effort to check load paths, carried mass, inertia and actuator margins over time.".into());
    Some(json!({"status":"unchecked", "scope":SCOPE, "reasons":reasons}))
}

fn unpinned_ranged(s: &ModelView, model: &crate::Model) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut push = |name: &str| {
        if !names.iter().any(|n| n == name) {
            names.push(name.to_string());
        }
    };
    for p in s.ctx.p_spans.iter().filter(|p| !p.derived && p.span.0 < p.span.1) {
        let name = &s.doc.params[p.k as usize].name;
        push(if ink_lang::unnamed_range(name) { "(ranged)" } else { name });
    }
    // Load-time inputs (gravity, span endpoints, structural choices) have already become
    // numbers. Their dependencies no longer appear in the compiled equations.
    let reads: std::collections::HashSet<_> = model.reads.iter().chain(&model.reads_carried).collect();
    let direct: Vec<usize> = s.doc.params.iter().enumerate().filter_map(|(k, p)| (reads.contains(&p.name) || s.doc.materialized(k).is_some()).then_some(k)).collect();
    let mut used: std::collections::HashSet<usize> = direct.iter().copied().collect();
    for i in s.doc.solves_under(&direct) {
        used.extend(s.doc.solves[i].reads.iter().copied());
    }
    let is_pinned = |name: &str| s.overrides.iter().any(|(n, _)| n == name);
    for &(k, (lo, hi)) in &s.doc.ranged {
        if lo < hi && used.contains(&k) {
            let name = &s.doc.params[k].name;
            if !is_pinned(name) {
                push(if ink_lang::unnamed_range(name) { "(ranged)" } else { name });
            }
        }
    }
    for (k, p) in s.doc.params.iter().enumerate() {
        if p.tol.is_some_and(|deviations| deviations != (0.0, 0.0)) && used.contains(&k) && !is_pinned(&p.name) {
            push(&p.name);
        }
    }
    names
}

pub(crate) fn report(s: &mut ModelView, target: &str, run: &Read) -> Value {
    let model = &run.model;
    let mut reasons = gaps(s, target, run.span);
    if model.actuators.is_empty() {
        reasons.push("No actuator. Declare effort-limits on the joint driving the load.".into());
    }
    for (path, by) in &model.unlinked {
        reasons.push(format!("{path} shares a coordinate with {} without a load path. Model their transmission or use the moving frame.", by.join(", ")));
    }
    for path in &model.driven_by_nothing {
        reasons.push(format!("{path}: motion prescribed outside the joints. Connect it to the drive."));
    }
    // Re-read the physical chain in coordinate space. Different functions of the
    // same argument can share no expression after placement, yet exchange virtual work.
    for r in &model.reactions {
        if !r.moves_with.is_empty() && model.actuators.iter().any(|a| a.path == r.path) {
            reasons.push(format!("{} moves with {} outside its load path. Model how the joint carries it.", r.moves_with.join(", "), r.path));
        }
    }
    for (k, c) in model.coords.iter().enumerate() {
        if model.undriven(k) || run.at.iter().any(|(_, m)| m.unpowered[k].is_some()) {
            reasons.push(format!("{} needs effort no actuator supplies. Add a drive or coupling.", c.name));
        }
    }
    for path in model.unsettled.iter().chain(&model.unsettled_carried) {
        reasons.push(format!("{path}: mass did not settle. Refine the mass measurement."));
    }
    let ranged = unpinned_ranged(s, model);
    if !ranged.is_empty() {
        reasons.push(format!(
            "This effort run covers one parameter setting (ranged: {}). Pin ranged parameters with --param NAME=VALUE for a loaded motion check.",
            ranged.join(", ")
        ));
    } else if !s.ctx.p_spans.is_empty() {
        reasons.push("This effort run covers one parameter setting. Pin ranged parameters for a loaded motion check.".into());
    }
    if let Some(steps) = &run.steps
        && (!steps.unchecked.is_empty() || !steps.loose.is_empty() || run.gaps.iter().any(|g| !g.is_empty()))
    {
        reasons.push("The motion has unchecked or unresolved intervals. Inspect motion.unchecked and motion.loose.".into());
    }
    for (path, ..) in &model.massless {
        reasons.push(format!("{path}: supply mass or material for the moving load."));
    }
    let mut drives = Vec::new();
    let mut failed = false;
    for (a, drive) in model.actuators.iter().enumerate() {
        let path = &drive.path;
        let moving = run.at.iter().any(|(_, m)| m.rate[a].is_finite() && m.rate[a] != 0.0);
        let inertia = run.at.iter().any(|(_, m)| m.reflected[a].is_finite() && m.reflected[a] > 0.0) || model.carries_mass(a);
        let rated = !run.at.is_empty() && run.at.iter().all(|(_, m)| m.lo[a].is_finite() && m.hi[a].is_finite() && m.lo[a] <= m.hi[a]);
        if !matches!(run.sprung[a], Ok(false)) || !model.simulated.is_empty() {
            reasons.push(format!("{path}: simulated or spring-driven effort cannot be verified by prescribed motion."));
        }
        if !moving {
            reasons.push(format!("{path}: no nonzero rate observed. Drive the joint over the operating t-span."));
        }
        if !inertia {
            reasons.push(format!("{path}: no positive reflected inertia. Connect the payload and supply its mass."));
        }
        // Limits that cross hold no effort: the motion is faster than the drive's own torque is known to go, said below.
        if run.at.iter().any(|(_, m)| m.lo[a] > m.hi[a]) {
            failed = true;
        } else if !rated {
            reasons.push(format!("{path}: provide finite force or torque limits with effort-limits or (actuator LO HI)."));
        }
        if drive.unverified_load.is_none()
            && let Some(why) = run.at.iter().find_map(|(_, m)| model.refused(a, m))
        {
            reasons.push(format!("{path}: {}", why.why));
        }
        let carried = model.reactions.iter().find(|r| r.path == *path).map(|r| &r.carries);
        drives.push(json!({"path":path, "nonzero_rate":moving, "positive_reflected_inertia":inertia, "finite_limits":rated,
            "effort_limits_claimed":drive.accuracy.is_some(), "carried_by_joint":carried}));
    }
    // An overload of an incomplete model need not survive attaching the missing load.
    // Preserve its raw margin, but only judge operation once the prerequisites hold.
    if reasons.is_empty()
        && let (Some(span), Some(_)) = (run.span, &run.steps)
    {
        for (a, drive) in model.actuators.iter().enumerate() {
            let path = &drive.path;
            if drive.unverified_load.is_some() {
                continue;
            }
            let tol = drive.accuracy.unwrap_or_default();
            // A fixed rating has no interval proof. A wire allowance can
            // leave a midpoint open even when a sampled endpoint fails.
            if (drive.held() || model.effort_wires_off(a).is_some())
                && let Some((_, m)) =
                    run.at.iter().find(|(_, m)| model.effort_within(a, m, tol) == Some(false) && (drive.held() || model.point_effort(a, m.t, tol).is_ok_and(|p| !p.holds)))
            {
                failed = true;
                reasons.push(format!("{path} exceeds its effort limits at t = {}.", m.t));
                continue;
            }
            let plan = match model.bounded(a) {
                Ok(plan) => plan,
                Err(why) => {
                    reasons.push(format!("{path}: effort between samples is unchecked. {why}"));
                    continue;
                }
            };
            let b = model.bound_steps(a, tol, &plan, &model.steps_eased(span, a, tol));
            if b.failed {
                failed = true;
                reasons.push(format!("{path} exceeds its effort limits during motion."));
            } else if b.proven == 0 || !b.unsettled.is_empty() || !b.steps.unchecked.is_empty() {
                reasons.push(format!("{path}: effort is not bounded within its limits over the full span. Inspect motion gaps and margin."));
            } else {
                let mids = b.steps.ends.windows(2).map(|w| ink_core::eval::span_mid((w[0], w[1])));
                for t in [span.0, span.1].into_iter().chain(mids) {
                    match model.point_effort(a, t, tol) {
                        Ok(p) if p.holds => continue,
                        Ok(_) => {
                            failed = true;
                            reasons.push(format!("{path} exceeds its effort limits at t = {t}."));
                        }
                        Err(why) => reasons.push(format!("{path} at t = {t}: {}", why.why)),
                    }
                    break;
                }
            }
        }
    }
    // An unverified load on one axis cannot erase a failure on an independent axis.
    for drive in &model.actuators {
        if let Some(why) = &drive.unverified_load {
            reasons.push(format!("{}: {why}", drive.path));
        }
    }
    // A wire can load a joint without being attached to it. Even a large
    // margin against gravity says nothing about tether tension or contacts.
    for (a, drive) in model.actuators.iter().enumerate() {
        if let Some(why) = model.wire_omission(a) {
            reasons.push(format!("{}: {why}", drive.path));
        }
    }
    // Keep any observed overload. An estimated input cannot justify a verified motion.
    reasons.extend(model.estimated_inputs.iter().map(|why| format!("This motion uses an estimate ({why}).")));
    let status = if failed {
        "failed"
    } else if reasons.is_empty() {
        "verified"
    } else {
        "unknown"
    };
    let couplings: Vec<_> = model.couplings().into_iter().map(|(name, _)| name).collect();
    json!({"status":status, "scope":SCOPE, "gravity":gravity(&s.doc), "actuators":drives, "couplings":couplings, "reasons":reasons})
}
