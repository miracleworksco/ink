//! Multi-step assembly build/disassembly sequence verification.
//!
//! The scene holds every part in its final, assembled pose. Each step names the parts it
//! places and the path they are withdrawn along from that pose (insertion is the same path
//! run backwards, so one proof covers both). Following Runout's convention:
//! - parts no step names are the base, in place from the start;
//! - step `k` is proven against the base and everything placed by steps `0..k`; parts of
//!   later steps are absent;
//! - requested tool work sees the parts of step `k` seated as well;
//! - a part may be placed by one step only;
//! - a welded pair moves in the same step or the step fails.
//!
//! Steps are numbered from 0 in the results.

use crate::scene::AssemblyScene;
use crate::swept::{check_swept, endpoint, path_total_travel, validate_options};
use crate::tool_access::access::{check_step_tools, validate_tool_order};
use crate::types::{PrecisionPreset, SequenceResult, SequenceStepResult, SequenceStepSpec, SweptOptions, SweptResult};
use rayon::prelude::*;

#[derive(Clone, Debug)]
pub struct SequenceOptions {
    pub default_min_clearance_mm: f64,
    pub precision: PrecisionPreset,
    /// Welded pairs `(a, b)` that must move together and cannot be split.
    pub welds: Vec<(String, String)>,
    /// Stop on the first blocked step instead of continuing.
    pub stop_on_first_failure: bool,
    pub at_time_s: f64,
}

impl Default for SequenceOptions {
    fn default() -> Self {
        Self { default_min_clearance_mm: 0.0, precision: PrecisionPreset::Standard, welds: Vec::new(), stop_on_first_failure: true, at_time_s: 0.0 }
    }
}

/// Verify a multi-step build/disassembly sequence.
///
/// `Err` is a malformed request (unknown part, a part placed twice, a bad weld or path);
/// a sequence that cannot be built is `Ok` with `passed = false`.
pub fn check_sequence(scene: &AssemblyScene, steps: &[SequenceStepSpec], opts: &SequenceOptions) -> Result<SequenceResult, String> {
    let started = std::time::Instant::now();
    let name = |i: usize| scene.parts[i].name.clone();
    validate_options(&SweptOptions { min_clearance_mm: opts.default_min_clearance_mm, precision: opts.precision, sliding_parts: Vec::new(), at_time_s: opts.at_time_s })?;

    // Which step places each part; `None` is the base.
    let mut placed_by: Vec<Option<usize>> = vec![None; scene.parts.len()];
    let mut endpoints = Vec::with_capacity(steps.len());
    let mut moving: Vec<Vec<usize>> = Vec::with_capacity(steps.len());
    for (k, step) in steps.iter().enumerate() {
        if step.parts.is_empty() {
            return Err(format!("step {k} names no parts"));
        }
        if !step.tool_checks.is_empty() && opts.at_time_s != scene.ctx.t {
            return Err(format!("step {k}: load the scene at t = {} s for tool access", opts.at_time_s));
        }
        if step.tool_checks.iter().any(|t| t.installed_parts.is_some()) {
            return Err(format!("step {k}: the sequence determines installed_parts for tool checks"));
        }
        let mut ids = Vec::with_capacity(step.parts.len());
        for part in &step.parts {
            let i = scene.find_part(part)?;
            if let Some(earlier) = placed_by[i].replace(k) {
                return Err(if earlier == k { format!("step {k} names part '{part}' twice") } else { format!("part '{part}' is placed by step {earlier} and again by step {k}") });
            }
            ids.push(i);
        }
        let mut sliding_ids = Vec::with_capacity(step.sliding.len());
        for part in &step.sliding {
            let i = scene.find_part(part)?;
            if sliding_ids.contains(&i) {
                return Err(format!("step {k}: sliding part '{part}' is listed twice"));
            }
            sliding_ids.push(i);
        }
        endpoints.push(endpoint(&step.path).map_err(|e| format!("step {k}: {e}"))?);
        let step_opts = SweptOptions {
            min_clearance_mm: step.min_clearance_mm.unwrap_or(opts.default_min_clearance_mm),
            precision: opts.precision,
            sliding_parts: step.sliding.clone(),
            at_time_s: opts.at_time_s,
        };
        validate_options(&step_opts).map_err(|e| format!("step {k}: {e}"))?;
        moving.push(ids);
    }
    validate_tool_order(scene, &placed_by, steps.iter().map(|s| s.tool_checks.as_slice()))?;
    let mut welds = Vec::with_capacity(opts.welds.len());
    for (a, b) in &opts.welds {
        let (ia, ib) = (scene.find_part(a)?, scene.find_part(b)?);
        if ia == ib {
            return Err(format!("weld ({a}, {b}) joins a part to itself"));
        }
        welds.push((ia, ib));
    }

    let sweep = |k: usize| -> Result<SweptResult, String> {
        let step = &steps[k];
        let movers: Vec<String> = moving[k].iter().map(|&i| name(i)).collect();
        let placed: Vec<String> = (0..scene.parts.len()).filter(|&i| placed_by[i].is_none_or(|by| by < k)).map(name).collect();
        let split = welds.iter().find_map(|&(a, b)| match (moving[k].contains(&a), moving[k].contains(&b)) {
            (true, false) => Some((a, b)),
            (false, true) => Some((b, a)),
            _ => None,
        });
        if let Some((moved, left)) = split {
            let total = path_total_travel(&step.path);
            return Ok(SweptResult {
                passed: false,
                status: "blocked".into(),
                reason: format!("splits weld ({}, {})", name(moved), name(left)),
                moving: movers,
                placed,
                blocked_by: Some(name(left)),
                min_gap_mm: None,
                failure_t_mm: None,
                witness_point: None,
                certified_travel_mm: 0.0,
                total_travel_mm: total,
                n_evals: 0,
                wall_ms: 0.0,
            });
        }
        let swept = SweptOptions {
            min_clearance_mm: step.min_clearance_mm.unwrap_or(opts.default_min_clearance_mm),
            precision: opts.precision,
            sliding_parts: step.sliding.clone(),
            at_time_s: opts.at_time_s,
        };
        check_swept(scene, &movers, Some(&placed), &step.path, &swept).map_err(|e| format!("step {k}: {e}"))
    };

    let run = |k: usize| -> Result<SequenceStepResult, String> {
        let step = &steps[k];
        let swept = sweep(k)?;
        let tool_checks = check_step_tools(scene, &placed_by, k, &step.tool_checks).map_err(|e| format!("step {k}: {e}"))?;
        Ok(SequenceStepResult { step: k, step_id: step.step_id.clone(), swept, tool_checks })
    };

    // Steps are independent proofs. When stopping at the first failure they run a wave at a
    // time, and whatever a wave proved past its first failure is dropped, so the report does
    // not depend on the thread count.
    let order: Vec<usize> = (0..steps.len()).collect();
    let wave = if opts.stop_on_first_failure { rayon::current_num_threads().max(1) } else { steps.len().max(1) };
    let mut per_step = Vec::with_capacity(steps.len());
    'waves: for chunk in order.chunks(wave) {
        let results: Vec<_> = chunk.par_iter().map(|&k| run(k)).collect();
        for result in results {
            let step = result?;
            let failed = !step.passed();
            per_step.push(step);
            if failed && opts.stop_on_first_failure {
                break 'waves;
            }
        }
    }

    // A clear path can end inside the assembly. Compare the requested endpoint
    // against the installed envelope, independently of the collision verdict.
    let installed_base = (0..scene.parts.len()).filter(|&i| placed_by[i].is_none()).map(name).collect();
    let (_, _, bounds) = scene.poses_at(opts.at_time_s);
    let mut envelope = (0..scene.parts.len()).filter(|&i| placed_by[i].is_none()).map(|i| bounds[i]).reduce(|a, b| a.union(&b));
    let mut scope_notes = Vec::new();
    let checked: std::collections::HashSet<_> = per_step.iter().flat_map(|s| s.tool_checks.iter().map(|t| &t.target_part)).collect();
    if !checked.is_empty() {
        scope_notes.push("Only requested tool approaches and swings are checked. Drive engagement is unverified.".into());
    }
    for (k, group) in moving.iter().take(per_step.len()).enumerate() {
        for &i in group {
            let part = &scene.parts[i];
            if part.drive.is_some() && !checked.contains(&part.name) {
                scope_notes.push(format!("Step {k} places {} without a tool access check.", part.name));
            }
        }
        for t in &steps[k].tool_checks {
            if !t.ignore_parts.is_empty() {
                scope_notes.push(format!("Step {k} tool access for {} excludes {}.", t.target_part, t.ignore_parts.join(", ")));
            }
            if let Some(d) = t.approach_travel_mm {
                scope_notes.push(format!("Step {k} tool approach for {} is limited to {d} mm.", t.target_part));
            }
        }
        if group.len() > 1 {
            scope_notes.push(format!("Step {k} moves a group together. Internal assembly is unverified."));
        }
        if let Some(placed) = envelope {
            for &i in group {
                if endpoints[k].apply_aabb(&bounds[i]).intersect(&placed).is_some() {
                    scope_notes.push(format!("Step {k} requested endpoint leaves the bounds of {} overlapping the installed envelope. Full exit is unverified.", name(i)));
                }
            }
        } else {
            scope_notes.push(format!("Step {k} has no installed obstacles."));
        }
        for &i in group {
            envelope = Some(envelope.map_or(bounds[i], |b| b.union(&bounds[i])));
        }
    }

    let mut problems = Vec::new();
    for step in per_step.iter().filter(|s| !s.passed()) {
        let id = step.step_id.as_ref().map_or_else(String::new, |id| format!(" ({id})"));
        let mut problem = |reason: &str| problems.push(format!("step {}{id}: {reason}", step.step));
        if !step.swept.passed {
            problem(&step.swept.reason);
        }
        for t in step.tool_checks.iter().filter(|t| !t.passed) {
            problem(&t.reason);
        }
    }
    let first = per_step.iter().find(|s| !s.passed());
    let (status, blocked_by, failure_t_mm, witness_point) = match first {
        None => ("passed", None, None, None),
        Some(s) if !s.swept.passed => (s.swept.status.as_str(), s.swept.blocked_by.clone(), s.swept.failure_t_mm, s.swept.witness_point),
        Some(s) => {
            let t = s.tool_checks.iter().find(|t| !t.passed).expect("failed step with clear sweep");
            (if t.blocked_by.is_some() { "blocked" } else { "unresolved" }, t.blocked_by.clone(), None, t.witness_point)
        }
    };
    Ok(SequenceResult {
        installed_base,
        scope_notes,
        passed: first.is_none(),
        status: status.into(),
        first_blocked_step: first.map(|s| s.step),
        blocked_by,
        min_gap_mm: per_step.iter().filter_map(|s| s.swept.min_gap_mm).min_by(f64::total_cmp),
        failure_t_mm,
        witness_point,
        n_evals: per_step.iter().map(|s| s.swept.n_evals + s.tool_checks.iter().map(|t| t.n_evals).sum::<usize>()).sum(),
        per_step,
        problems,
        wall_ms: started.elapsed().as_secs_f64() * 1000.0,
    })
}
