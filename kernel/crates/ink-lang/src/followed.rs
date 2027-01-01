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

ink_core::saved! {
/// A moving wire: what it is drawn from, its length, tightest bend and how fast its row turns, and its radius.
#[derive(Clone)]
pub(crate) struct Strung {
    of: ink_route::moving::Strung,
    fit: [f64; 3],
    radius: f64,
}
}

#[cfg(test)]
impl Strung {
    pub(crate) fn radius(&self) -> f64 {
        self.radius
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

    /// A wire that moves as std draws it, and what it is drawn from kept.
    pub(crate) fn moving_wire(&mut self, c: ink_route::moving::Conductor, fit: [f64; 3], radius: f64, at: &Sexp) -> R<NodeId> {
        let said = self.route_moved(fit, &c);
        let up = Value::list(c.strung.row().map(|n| Value::Field(n, None)).to_vec());
        let path = self.std_call("moving-path", vec![said, up], at)?;
        let wide = Value::Field(self.g.constant(radius), None);
        let shape = self.std_field("moving-wire", vec![path, wide], at)?;
        self.strung.insert(shape, Strung { of: c.strung, fit, radius });
        Ok(shape)
    }

    /// The moving wires `roots` read.
    pub(crate) fn wires_in(&self, roots: &[NodeId]) -> Vec<NodeId> {
        if self.strung.is_empty() { Vec::new() } else { self.g.reachable(roots).into_iter().filter(|n| self.strung.contains_key(n)).collect() }
    }

    /// `f` as it is placed by `at`, each moving wire in it drawn there anew: from where its ends and joints are in that frame,
    /// where all it shares with the frame's own motion is gone before a proof bounds any of it. Warped (`Doc::warped`), each
    /// point of space goes the whole way the frame does, and so do the wire's own, and what they share is never seen to
    /// cancel. None where it reads no moving wire, or `at` is no true turn and move.
    pub(crate) fn wire_seen(&mut self, f: NodeId, at: &Xf, over: &Ctx) -> Option<NodeId> {
        let wires = self.wires_in(&[f]);
        if wires.is_empty() {
            return None;
        }
        ink_kernel::rigid::Isometry::over(&self.g, &at.r, &at.t, over)?;
        let there = |g: &mut Graph, p: [NodeId; 3], point: bool| -> [NodeId; 3] {
            std::array::from_fn(|i| {
                let [x, y, z] = std::array::from_fn(|k| g.mul(at.r[i][k], p[k]));
                let s = g.add(x, y);
                let s = g.add(s, z);
                if point { g.add(s, at.t[i]) } else { s }
            })
        };
        // (A port that rides the frame stands still in it, and is written so. A joint is a long formula, that never does.)
        let still = |g: &mut Graph, p: [NodeId; 3], point: bool| {
            let p = there(g, p, point);
            ink_kernel::rigid::simplified(g, &p, over).and_then(|p| p.try_into().ok()).unwrap_or(p)
        };
        let mut map: HashMap<NodeId, NodeId> = self.inverse_map(at).into_iter().map(|(v, n)| (self.g.var(v), n)).collect();
        let nowhere = Sexp::new(sexp::SK::List([].into()), 0, 0);
        for w in wires {
            let Strung { of, fit, radius } = self.strung[&w].clone();
            let c = of.seen(&mut self.g, still, there).drawn(&mut self.g);
            map.insert(w, self.moving_wire(c, fit, radius, &nowhere).ok()?);
        }
        Some(self.g.replace(f, &map))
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
