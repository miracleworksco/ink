use super::*;

pub(super) fn bodies_at(v: &ModelView, operands: &[u32], check: &Check) -> Vec<Vec<String>> {
    if check.status != Status::Fails || operands.is_empty() {
        return Vec::new();
    }
    let (pts, t, params): ([V3; 2], f64, &[(u32, f64)]) = match &check.evidence {
        Evidence::Empty(Proof { verdict: Verdict::Disproven { witness, t, params, .. }, .. }) => ([*witness; 2], *t, params),
        Evidence::Print(ink_kernel::query::PrintProof { verdict: Verdict::Disproven { witness, t, params, .. }, .. }) => ([*witness; 2], *t, params),
        Evidence::ClearanceSearch { verdict: Verdict::Disproven { t, params, .. }, pair: Some((second, first)), .. } => ([*first, *second], *t, params),
        Evidence::Point { at, .. } => ([*at; 2], v.ctx.t, &[]),
        _ => return Vec::new(),
    };
    // A ranged search can encode time as a parameter. Use the same
    // resolved instant that is reported with the counterexample.
    let t = check.motion.as_ref().and_then(|s| s.motion.t).unwrap_or(t);
    let mut c = Ctx { t, ..v.ctx.clone() };
    for &(k, x) in params {
        c.params[k as usize] = x;
    }
    if !resolve_at(v, operands, &mut c) {
        return Vec::new();
    }
    let c = c.point();
    let g = &v.doc.g;
    operands
        .iter()
        .enumerate()
        .map(|(i, &f)| {
            // Field magnitudes need not share a scale. Test each body
            // at its own certified point instead of ranking distances.
            let mut names: Vec<_> = g
                .reachable(&[f])
                .into_iter()
                .filter_map(|n| {
                    let label = v.doc.placed_labels.get(&n)?;
                    let mut out = Vec::new();
                    eval_points(&Tape::new(g, n), &c, &[pts[i]], &mut out);
                    (out[0] <= 0.0).then(|| label.clone())
                })
                .collect();
            names.sort();
            names.dedup();
            names
        })
        .collect()
}

fn resolve_at(v: &ModelView, nodes: &[u32], c: &mut Ctx) -> bool {
    if c.t == v.ctx.t || v.doc.solves.is_empty() {
        return true;
    }
    let moving: Vec<usize> = v.doc.solves_read(nodes).into_iter().filter(|&i| v.doc.solves[i].on_t).collect();
    if !moving.is_empty() {
        let Ok((at, unsolved)) = v.doc.ctx_at(&v.overrides, c.t) else { return false };
        if unsolved.iter().any(|(i, _)| moving.contains(i)) {
            return false;
        }
        for k in moving.iter().flat_map(|&i| v.doc.solves[i].owns.clone()) {
            c.params[k] = at.params[k];
        }
    }
    true
}

pub(super) fn terms_at(v: &ModelView, terms: &[(String, u32)], mut c: Ctx) -> Vec<(String, f64)> {
    let nodes: Vec<u32> = terms.iter().map(|t| t.1).collect();
    if !resolve_at(v, &nodes, &mut c) {
        return Vec::new();
    }
    terms.iter().map(|(n, f)| (n.clone(), v.doc.scalar(*f, &c))).collect()
}

pub(super) fn at_one_value(v: &ModelView, nodes: &[u32]) -> String {
    v.doc.at_one_value(&v.ranged_reads(nodes).into_iter().map(|(k, _)| k as usize).collect::<Vec<_>>(), &v.ctx.p_spans)
}

/// Roots that read t make a model that does (`model_reads_t`): t only through
/// a node of the graph or a solve on t. So that is not asked as well, which
/// walked every node of the graph for each claim and pair (18% of a 1.6
/// million node robot's `check`).
pub fn one_moment_of(v: &ModelView, roots: &[u32]) -> Option<f64> {
    v.unspanned_moment().filter(|_| reads_t(v, roots)).map(|_| v.ctx.t)
}

pub fn model_reads_t(v: &ModelView) -> bool {
    v.doc.g.nodes.iter().any(|n| matches!(n, ink_core::graph::Node::Var(Var::T))) || v.doc.solves.iter().any(|s| s.on_t)
}

// Inverse dynamics accepts a time even for a parked mechanism. Its clock
// alone is not evidence of motion. Keep the solver's conservative on_t flag
// for evaluation and caching, and inspect the actual inputs for the warning.
fn inverse_dynamics(e: &crate::ExtForm) -> bool {
    e.package == "dynamics" && matches!(e.head, "effort-limits" | "reaction" | "tension")
}

fn clock_input(v: &ModelView, roots: &[u32]) -> bool {
    roots.iter().any(|&f| v.doc.g.depends_on_t(f))
        || v.doc.solves_read(roots).into_iter().any(|i| {
            let s = &v.doc.solves[i];
            s.on_t && !inverse_dynamics(&v.doc.ext[s.ext])
        })
}

pub fn assembly_reads_t(v: &mut ModelView, top: &str) -> bool {
    let mut reader = crate::Reader::new(&mut v.doc);
    if reader.items(top).is_err() {
        return true;
    }
    let _ = reader.relations_under(top);
    let _ = reader.clauses_under(top, "dynamics");
    let mut reads = reader.into_reads();
    // A rating can read a stated load anywhere on the supporting assembly.
    let mut todo = vec![top];
    while let Some(name) = todo.pop() {
        if let Some(a) = v.doc.assembly(name) {
            for i in &a.instances {
                reads.fields.extend(i.facts.iter().map(|f| f.value));
                todo.push(&i.child);
            }
        }
    }
    if top == "root" {
        for (index, e) in v.doc.ext.iter().enumerate() {
            if e.package == "dynamics" {
                if matches!(e.head, "springs" | "simulate" | "following-error" | "command") {
                    return true;
                }
                reads.forms.push(index);
            }
        }
    }
    clock_input(v, &v.doc.inputs_of(&reads, false))
}

pub fn claims_at_one_moment(v: &mut ModelView) -> Result<Vec<String>, InkError> {
    let span_of = v.doc.claim_span();
    let list: Vec<(String, Claim, Option<u32>, Option<(f64, f64)>)> = v.doc.asserts.iter().map(|a| (a.name.clone(), a.claim.clone(), a.bound, span_of(a))).collect();
    let mut out = Vec::new();
    let mut dynamics = None;
    for (name, claim, bound, span) in list {
        v.motion_over(span)?;
        let c = v.doc.claim_at(&claim, bound, &v.ctx);
        let roots = v.doc.claim_motion_inputs(&c, bound);
        if one_moment_of(v, &roots).is_some() && (clock_input(v, &roots) || *dynamics.get_or_insert_with(|| assembly_reads_t(v, "root"))) {
            out.push(format!("claim {name}"));
        }
    }
    Ok(out)
}

pub fn reads_t(v: &ModelView, nodes: &[u32]) -> bool {
    nodes.iter().any(|&f| v.doc.g.depends_on_t(f)) || v.doc.solves_read(nodes).iter().any(|&i| v.doc.solves[i].on_t)
}

/// Whether any of `nodes` may change over `span`, at any value its allowances take: at the one number written for each,
/// a motion that only another of its values has would be missed.
pub fn moves(v: &ModelView, nodes: &[u32], span: (f64, f64)) -> bool {
    v.doc.solves_read(nodes).iter().any(|&i| v.doc.solves[i].on_t)
        || nodes.iter().filter(|&&f| v.doc.g.depends_on_t(f)).any(|&f| {
            let bands = banded_reads(v, &[f]);
            !bands.iter().all(|b| b.1.is_finite()) || !ink_kernel::motion::still(&Tape::new(&v.doc.g, f), &over_band(v, &bands), [I::ENTIRE; 3], span)
        })
}

pub(crate) fn in_window(status: Status, whole: bool, evidence: Evidence) -> Check {
    let mut c = checked(status, evidence);
    if !whole && status != Status::Fails {
        if status == Status::Holds {
            (c.status, c.in_window) = (Status::Unknown, Some(status));
        }
        c.unbounded = match &c.evidence {
            Evidence::Empty(proof) | Evidence::Overlaps(proof, _) => !proof.stopped(),
            Evidence::Print(proof) => !proof.stopped(),
            _ => true,
        };
    }
    c
}
