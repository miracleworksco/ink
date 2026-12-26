use super::*;

pub(crate) struct DriveWitness {
    pub node: u32,
    pub k: u32,
    pub span: (f64, f64),
    pub scope: Ctx,
    pub world: Option<[u32; 3]>,
    pub tol: f64,
    pub charge: f64,
}

impl DriveWitness {
    pub(super) fn confirmed(&self, v: &mut ModelView, claim: &Claim, bound: Option<u32>, mut e: Evidence) -> Option<Evidence> {
        let (target, scope) = {
            let (params, _) = witness_at(&mut e)?;
            let target = params.iter().find(|p| p.0 == self.k)?.1;
            let mut scope = self.scope.into_scope();
            for &(k, x) in params.iter().filter(|p| p.0 != self.k) {
                let (lo, hi) = scope.p_spans.get(k)?;
                if !(lo..=hi).contains(&x) {
                    return None;
                }
                scope.params[k as usize] = x;
            }
            (target, scope.point())
        };
        let roots: Vec<_> = v.doc.claim_roots(claim).into_iter().chain(bound).collect();
        let read = v.doc.params_read(&roots);
        let bands = v.at_point(self.scope.clone(), |v| claims::error_bands(v, &roots));
        if !bands.0.is_empty() || !bands.1.is_empty() || v.doc.allowances.iter().any(|&(k, w)| w != 0.0 && read.contains(&k)) {
            return None;
        }
        let tape = Tape::new(&v.doc.g, self.node);
        if let Claim::Value(f, cmp, limit) = *claim {
            let (f, limit) = bound.map_or((f, limit), |b| (v.doc.g.sub(f, b), 0.0));
            let value = Tape::new(&v.doc.g, f);
            let cmp = ink_kernel::ranged::Comparison { cmp, bound: limit, tol: self.tol };
            let origin = [interval::I::point(0.0); 3];
            let Evidence::ValueSpan(proof) = &mut e else { return None };
            let (mut at, shown) = invert_drive(&tape, scope, self.span, target, |ctx| {
                let shown = ink_core::eval::eval_interval(&value, ctx, origin, None);
                cmp.fails_on(shown).then_some((ink_kernel::scope::At::of(ctx), shown))
            })?;
            at.params.iter_mut().find(|p| p.0 == self.k)?.1 = at.t;
            proof.witness = Some((at, shown.mid()));
            proof.witness_bounds = Some(shown);
            let over = Ctx { t: ink_core::eval::span_mid(self.span), t_span: Some(self.span), ..self.scope.clone() };
            let range = ink_core::eval::eval_interval_scope(&value, &over, origin, None);
            proof.range = (range.lo, range.hi);
            return Some(e);
        }
        let world = self.world.unwrap_or_else(|| [Var::X, Var::Y, Var::Z].map(|x| v.doc.g.var(x)));
        let frame = v.at_point(self.scope.clone(), |v| Frame::new(v, claim, world, self.k, self.span, self.tol, self.charge))?;
        invert_drive(&tape, scope, self.span, target, |ctx| {
            let (params, t) = witness_at(&mut e)?;
            params.iter_mut().find(|p| p.0 == self.k)?.1 = ctx.t;
            *t = ctx.t;
            frame.confirmed(v, e.clone())
        })
    }
}

fn witness_at(e: &mut Evidence) -> Option<(&mut Vec<(u32, f64)>, &mut f64)> {
    use ink_kernel::query::Verdict;
    match e {
        Evidence::Empty(ink_kernel::ranged::Proof { verdict, .. })
        | Evidence::Overlaps(ink_kernel::ranged::Proof { verdict, .. }, _)
        | Evidence::ClearanceSearch { verdict, .. } => {
            let Verdict::Disproven { params, t, .. } = verdict else { return None };
            Some((params, t))
        }
        Evidence::Touches { overlap, gap } => witness_at(overlap).or_else(|| witness_at(gap)),
        Evidence::ValueSpan(p) => p.witness.as_mut().map(|(at, _)| (&mut at.params, &mut at.t)),
        _ => None,
    }
}

// Outward enclosure only proposes a candidate moment; `confirm` must verify the witness there.
fn invert_drive<T>(tape: &Tape, mut ctx: Ctx, span: (f64, f64), target: f64, mut confirm: impl FnMut(&Ctx) -> Option<T>) -> Option<T> {
    let origin = [interval::I::point(0.0); 3];
    let mut todo = vec![span];
    let mut confirmations = 0;
    for _ in 0..256 {
        if ink_kernel::stop::reached() || confirmations >= 4 {
            break;
        }
        let (lo, hi) = todo.pop()?;
        let mid = ink_core::eval::span_mid((lo, hi));
        (ctx.t, ctx.t_span) = (mid, Some((lo, hi)));
        if !ink_core::eval::eval_interval_scope(tape, &ctx, origin, None).contains(target) {
            continue;
        }
        if !(lo < mid && mid < hi) {
            for t in [lo, hi] {
                (ctx.t, ctx.t_span) = (t, Some((t, t)));
                confirmations += 1;
                if let Some(answer) = confirm(&ctx) {
                    return Some(answer);
                }
            }
            continue;
        }
        ctx.t_span = Some((mid, mid));
        if ink_core::eval::eval_interval(tape, &ctx, origin, None).contains(target) {
            confirmations += 1;
            if let Some(answer) = confirm(&ctx) {
                return Some(answer);
            }
        }
        todo.extend([(mid, hi), (lo, mid)]);
    }
    None
}

/// What is worked out of a claim's fields before it is asked (a drive's period, a
/// shape's turn symmetry, a field written again), worked out with every param
/// the claim will range over a band (`claims::banded_reads`) ranged over it,
/// and told which: at the one number written it would hold of that number
/// alone. None where a band has no finite bounds.
pub(super) fn over_bands<R>(v: &mut ModelView, roots: &[u32], f: impl FnOnce(&mut ModelView, &[u32]) -> Option<R>) -> Option<R> {
    let banded = claims::banded_reads(v, roots);
    if banded.is_empty() {
        return f(v, &[]);
    }
    if !banded.iter().all(|b| b.1.is_finite()) {
        return None;
    }
    let spans: Vec<(u32, (f64, f64))> = banded
        .iter()
        .map(|&(k, w)| {
            let b = interval::add_o(interval::I::point(v.ctx.params[k]), interval::I::new(-w, w));
            (k as u32, (b.lo, b.hi))
        })
        .collect();
    let ks: Vec<u32> = spans.iter().map(|s| s.0).collect();
    let over = Ctx { p_spans: v.ctx.p_spans.clone().with_derived(&spans), ..v.ctx.clone() };
    v.at_point(over, |v| f(v, &ks))
}

/// Re-express (rate * d) mod pitch using the remainder of d itself, which can
/// share a period with another part on the same drive. All three scalar ranges
/// are independent of space and model parameters.
pub(super) fn folded_phase(v: &mut ModelView, claim: &Claim, span: (f64, f64)) -> Option<(Claim, u32)> {
    let roots = v.doc.claim_roots(claim);
    let g = &mut v.doc.g;
    let ctx = Ctx { t_span: Some(span), ..v.ctx.clone() };
    let mut by = std::collections::HashMap::new();
    let mut first = None;
    let nodes = g.reachable(&roots);
    for &n in &nodes {
        let range = |n| ink_core::eval::eval_interval_scope(&Tape::new(g, n), &ctx, [interval::I::point(0.0); 3], None);
        // A guarded phase may use the folded branch only if the same branch is
        // active throughout the original motion, including its endpoints.
        if let Node::Select(c, yes, _) = g.nodes[n as usize]
            && let Some(&phase) = by.get(&yes)
            && !g.depends_on(c, |w| w != Var::T)
            && range(c).hi < 0.0
        {
            by.insert(n, phase);
            continue;
        }
        let Node::Bin(BinOp::Sub, a, m) = g.nodes[n as usize] else { continue };
        let Node::Bin(BinOp::Mul, x, y) = g.nodes[m as usize] else { continue };
        let Some((p, _)) = [(x, y), (y, x)].into_iter().find(|&(p, f)| {
            let Node::Un(UnOp::Floor, q) = g.nodes[f as usize] else { return false };
            matches!(g.nodes[q as usize], Node::Bin(BinOp::Div, b, k) if b == a && k == p)
        }) else {
            continue;
        };
        let Node::Bin(BinOp::Mul, x, y) = g.nodes[a as usize] else { continue };
        let Some((rate, d)) = [(x, y), (y, x)].into_iter().find(|&(r, d)| !g.depends_on(r, |_| true) && g.depends_on_t(d)) else { continue };
        if g.depends_on(p, |_| true) || g.depends_on(d, |w| w != Var::T) {
            continue;
        }
        let (pitch, rate_range, travel) = (range(p), range(rate), range(d));
        let period = (pitch.lo / rate_range.mid()).round();
        let full_product = interval::mul_up(travel.hi, rate_range.hi);
        use ink_core::period::exact_integer_remainder;
        if !(travel.lo < travel.hi
            && rate_range.lo > 0.0
            && pitch.lo == pitch.hi
            && exact_integer_remainder(travel, period)
            && exact_integer_remainder(interval::I::new(0.0, full_product), pitch.lo))
        {
            continue;
        }

        // For d = n*period + r, the full product less n*pitch differs from
        // rate*r by n*(rate*period - pitch), plus rounding of both products.
        // Enclose this BEFORE the outer floor so either side of a seam is kept.
        let ideal = interval::bin(BinOp::Div, pitch, interval::I::point(period)).0;
        let mismatch = interval::mag(interval::bin(BinOp::Sub, rate_range, ideal).0);
        let rounding = interval::add_up(interval::mul_up(full_product, 4.0 * f64::EPSILON), f64::MIN_POSITIVE);
        let error = interval::add_up(rounding, interval::mul_up(travel.hi, mismatch)).max(1e-100);
        if !(error < 0.25 * pitch.lo) {
            continue;
        }
        let wrap = |g: &mut ink_core::graph::Graph, a, p| {
            let q = g.bin(BinOp::Div, a, p);
            let f = g.un(UnOp::Floor, q);
            let m = g.mul(p, f);
            g.sub(a, m)
        };
        let period = g.constant(period);
        let r = wrap(g, d, period);
        let scaled = g.mul(rate, r);
        let id = ink_core::graph::Fingerprint::default().str("folded phase").word(n as u64).f64(error).value() as u64;
        let noise = g.within(-error, error, 0.0, id);
        let enclosed = g.add(scaled, noise);
        by.insert(n, wrap(g, enclosed, p));
        first.get_or_insert(d);
    }
    let drive = first?;
    // At each moment one error value covers the whole spatial field.
    // A time derivative would also need the rate of that error.
    if nodes.iter().any(|&n| matches!(g.nodes[n as usize], Node::Deriv(_, _, 3))) {
        return None;
    }
    Some((with_nodes(claim, &mut |n| g.replace(n, &by))?, drive))
}

/// The claim asked of each turning shape's cover in its place, and each cover as
/// placed with the symmetry a search charges it (for `ModelView::covers`), where
/// one has a fold that overruns the circle (`ink_core::symmetry::cover`). None
/// where none has, or the claim is not one a larger solid makes harder (disjoint,
/// a clearance over 0), or reads a covered shape where its slack is not the
/// claim's (`slack_read`). Its yes is the claim's; its no is the cover's alone.
///
/// The cover is worked out at the values the shape's fixed params have, and read
/// on in the shape as written: it reads every param the shape does (a solve's,
/// which may move with t, as well), and is the same cover at those values. The
/// fold's pitch as the claim reads it, in reals, is held to the cover's slack.
pub(super) fn covered(v: &mut ModelView, claim: &Claim) -> Option<(Claim, Vec<(u32, ink_core::symmetry::Symmetry)>)> {
    use ink_core::symmetry::{Order, cover, folds, read_on, turn_symmetry};
    let (a, b) = match *claim {
        Claim::Disjoint(a, b) => (a, b),
        Claim::Clearance(a, b, gap) if gap > 0.0 => (a, b),
        _ => return None,
    };
    let reached: std::collections::HashSet<u32> = v.doc.g.reachable(&[a, b]).into_iter().collect();
    let g = &v.doc.g;
    let turning: Vec<(u32, crate::Placed)> = v
        .doc
        .placements()
        .into_iter()
        .filter(|(w, p)| reached.contains(w) && p.at.r.iter().flatten().chain(&p.at.t).any(|&n| g.depends_on_t(n)) && !g.depends_on_t(p.shape))
        .collect();
    let (mut by, mut covers) = (std::collections::HashMap::new(), Vec::new());
    for (w, p) in turning {
        let fixed = fixed_params(v, p.shape);
        if turn_symmetry(&v.doc.g, fixed).order != Order::Of(1) {
            continue;
        }
        let Some(c) = cover(&mut v.doc.g, fixed) else { continue };
        let Order::Of(n) = c.symmetry.order else { continue };
        // The shape's folds as written that are the cover's at the fixed values.
        let read: Vec<(u32, Option<u32>)> = folds(&v.doc.g, p.shape).into_iter().filter(|f| c.folds.contains(&fixed_params(v, f.0))).map(|f| (f.0, f.2)).collect();
        let other = read_on(&mut v.doc.g, p.shape, &read.iter().map(|f| f.0).collect::<Vec<_>>(), c.by);
        if fixed_params(v, other) != c.other {
            continue;
        }
        // Each fold turned 2 pi / n reads within |n P - 2 pi| + (2 pi - TAU) of a point
        // of the cover, under the 2 slack charged: P as read, at the params' values.
        let charged = 2.0 * c.symmetry.slack;
        let held = read.iter().all(|&(_, pitch)| {
            let at = interval::I::point(0.0);
            let pitch = pitch.map_or(interval::I::point(1.0), |q| ink_core::eval::eval_interval(&Tape::new(&v.doc.g, q), &v.ctx, [at; 3], None));
            let pitch = interval::un(UnOp::Abs, pitch);
            let turns = interval::mul_o(interval::I::point(n as f64), pitch);
            let off = interval::mag(interval::bin(BinOp::Sub, turns, interval::I::new(std::f64::consts::TAU, std::f64::consts::TAU.next_up())).0);
            interval::add_up(off, 2.5e-16) <= charged
        });
        if !held {
            continue;
        }
        if !slack_read(&v.doc.g, claim, &[a, b], w) {
            return None;
        }
        let s = v.doc.g.min(p.shape, other);
        let crate::Value::Field(world, _) = v.doc.to_world(&crate::Value::Field(s, None), &p.at) else { continue };
        // In w's place the cover takes on what w reads over the motion, under a name
        // no shape the claim was written with has: the same shape written out, or
        // rewritten into it, is no cover. Placed as the cover, so a search knows it.
        let name = cover_name(v, &reached);
        let world = v.doc.g.tag(&name, world);
        v.doc.record_placed(world, s, &p.at);
        by.insert(w, world);
        covers.push((world, c.symmetry));
    }
    if by.is_empty() {
        return None;
    }
    let (a, b) = (v.doc.g.replace(a, &by), v.doc.g.replace(b, &by));
    let asked = match *claim {
        Claim::Clearance(_, _, gap) => Claim::Clearance(a, b, gap),
        _ => Claim::Disjoint(a, b),
    };
    Some((asked, covers))
}

/// The name every cover `covered` places is tagged with: reused while no node
/// reachable from the current claim carries that tag, and freshly allocated
/// unused in the graph if a later authored node ever reuses the cached name.
fn cover_name(v: &mut ModelView, reached: &std::collections::HashSet<u32>) -> String {
    let g = &v.doc.g;
    if let Some(name) = v.cover_tag.as_ref() {
        let used_in_claim =
            g.tag_names.iter().position(|n| n == name).is_some_and(|tid| reached.iter().any(|&id| matches!(g.nodes[id as usize], Node::Tag(t, _) if t as usize == tid)));
        if !used_in_claim {
            return name.clone();
        }
    }
    let fresh = (0..).map(|i| format!("cover {i}")).find(|n| !g.tag_names.contains(n)).expect("a name");
    v.cover_tag = Some(fresh.clone());
    fresh
}

/// Whether the claim may read w, placed, by a symmetry with slack s (a fold that
/// falls short of the circle, a cover): each point of w turned lies within s of
/// a point of w (of the cover) along its circle, each part of w by a turn of its
/// own, the parts either side of a seam overlapping.
///
/// A clearance over 0 asks the distance between solids, and a union's is its
/// members' least: w may be read through unions and names. Where it meets
/// another, or is cut from one, what is left after the turn may lie anywhere:
/// two blades each within their slack of a copy need not share one.
///
/// Disjoint (or empty) asks for a cube inside the solids. Every point of w turned
/// has one of w (of the cover) within s that reads as it does, so a cube inside
/// w turned is, s in from each face, inside w. Of a union of w and another, each
/// member's turn is its own, and the two may part to open a slit through the
/// cube: w only as it is, through names. No other claim reads w by a slack.
pub(super) fn slack_read(g: &ink_core::graph::Graph, claim: &Claim, roots: &[u32], w: u32) -> bool {
    match *claim {
        Claim::Clearance(_, _, gap) if gap > 0.0 => read_through(g, roots, w, |n| matches!(n, Node::Bin(BinOp::Min, ..) | Node::Tag(..))),
        Claim::Disjoint(..) | Claim::Empty(..) => read_through(g, roots, w, |n| matches!(n, Node::Tag(..))),
        _ => false,
    }
}

/// What node n reads: its children, and a corner's reach its corner's two ends.
pub(super) fn node_reads(g: &ink_core::graph::Graph, n: u32) -> impl Iterator<Item = u32> {
    let node = g.nodes[n as usize];
    let (c, k) = node.children();
    let corner = match node {
        Node::CornerReach(ci, ..) => Some([g.corners[ci as usize].0, g.corners[ci as usize].1]),
        _ => None,
    };
    c.into_iter().take(k).chain(corner.into_iter().flatten())
}

/// Whether the roots read w only through nodes that `pass`.
pub(super) fn read_through(g: &ink_core::graph::Graph, roots: &[u32], w: u32, pass: impl Fn(Node) -> bool) -> bool {
    // Reachable comes in node order, every node after what it reads.
    let mut on = std::collections::HashSet::from([w]);
    for n in g.reachable(roots) {
        if n == w || !node_reads(g, n).any(|x| on.contains(&x)) {
            continue;
        }
        if !pass(g.nodes[n as usize]) {
            return false;
        }
        on.insert(n);
    }
    true
}
