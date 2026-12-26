//! What following a free wire through its motion proved, for a pair of parts to be answered from.
//!
//! The walk (`ink_route::moving`) bounds the clearance of the very arcs that are drawn over every interval of the motion,
//! against each obstacle as it was given. Where that was the whole of a part, that is all a pair of the two is asked. Where
//! room was cut out of it, for a wire in its own hold or terminal, it proved less than that, and none of it is kept.
use super::*;

ink_core::saved! {
/// Of one wire that was followed, by its field where it is placed.
#[derive(Clone)]
pub(crate) struct Followed {
    span: (f64, f64),
    /// Every other slider and param stood at these.
    params: Vec<f64>,
    /// The parts it is clear of, whole, by their fields where they are placed. A field is one shape and
    /// one motion: another of either is another.
    clear_of: HashSet<NodeId>,
}
}

/// A field without the names put on it and the guards that only say where it is known (`Doc::rest_guard`): neither says
/// anything of where it is. The guards are asked themselves.
fn bare(doc: &Doc, mut f: NodeId) -> NodeId {
    loop {
        f = match doc.g.nodes[f as usize] {
            graph::Node::Tag(_, of) => of,
            graph::Node::Select(_, a, b) if a == b => a,
            _ => return f,
        }
    }
}

impl Doc {
    pub(crate) fn nothing_followed(&self) -> bool {
        self.followed.is_empty()
    }

    /// `of`: the parts it was followed past with nothing cut out of them.
    pub(crate) fn followed_clear(&mut self, wire: NodeId, span: (f64, f64), params: &[f64], of: impl IntoIterator<Item = NodeId>) {
        let wire = bare(self, wire);
        self.followed.insert(wire, Followed { span, params: params.to_vec(), clear_of: of.into_iter().collect() });
    }
}

/// Whether the load's own proof is all that is asked of two placed fields over the view's motion: that nothing is in both.
pub(crate) fn shows_apart(v: &view::ModelView, [a, b]: [NodeId; 2]) -> bool {
    let Some(span) = v.motion.filter(|_| v.ctx.t_span.is_none()) else { return false };
    let of = |wire, part| v.doc.followed.get(&bare(&v.doc, wire)).filter(|f: &&Followed| f.clear_of.contains(&part));
    let Some(f) = of(a, b).or_else(|| of(b, a)) else { return false };
    if span.0 < f.span.0 || f.span.1 < span.1 || !claims::banded_reads(v, &[a, b]).is_empty() {
        return false;
    }
    // A shape a solve moves is only as it was followed where that solve is; an estimate says for itself where it applies.
    let (mut reads, mut owned) = (v.doc.params_read(&[a, b]), HashSet::<usize>::new());
    for s in v.doc.solves_read(&[a, b]) {
        if !v.doc.is_conditional(s) {
            return false;
        }
        reads.extend(&v.doc.solves[s].reads);
        owned.extend(&v.doc.solves[s].owns);
    }
    let same = |k: usize| f.params.get(k).zip(v.ctx.params.get(k)).is_some_and(|(x, y)| x.to_bits() == y.to_bits());
    let as_it_was = |k: usize| same(k) && v.ctx.p_spans.get(k as u32).is_none();
    reads.into_iter().all(|k| owned.contains(&k) || as_it_was(k)) && v.doc.estimates_apply_over(&[a, b], &v.ctx.params, span).is_ok()
}
