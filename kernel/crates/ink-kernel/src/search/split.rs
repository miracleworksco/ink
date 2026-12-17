use super::{Axis, Node, Open, Search, Smear};
use crate::scope;
use ink_core::eval::{Ctx, span_mid};
use ink_core::interval::I;
use std::sync::Arc;

impl<S: Clone + Send + Sync, W: Send + Sync> Search<S, W> {
    fn space_halvable(&self, n: &Node<S>, s: &Smear, k: usize) -> bool {
        let x = n.b[k];
        let m = x.mid();
        !s.still[k] && x.is_finite() && x.hi - x.lo > self.p.finest && x.lo < m && m < x.hi
    }

    /// Of the sides and ranged inputs that can still be halved, the one of the largest share, a
    /// side where they tie: one that cannot be halved keeps no other from it, whatever its share.
    /// With no share among them, the widest side.
    pub(super) fn axis(&self, n: &Node<S>, s: &Smear) -> Option<Axis> {
        let halvable = |a: Axis| match a {
            Axis::Space(k) => self.space_halvable(n, s, k),
            Axis::Param(p) => n.ctx.p_spans.iter().any(|s| s.k == p && !s.derived && scope::can_halve(s.span, s.band, self.p.splits)),
            Axis::T => n.ctx.t_span.is_some_and(|s| s.0 < span_mid(s) && span_mid(s) < s.1),
        };
        let best = |c: &mut dyn Iterator<Item = (Axis, f64, f64)>| {
            c.filter(|&(a, v, _)| v > 0.0 && halvable(a)).fold(None, |b: Option<(Axis, f64, f64)>, (a, v, w)| match b {
                Some((_, bv, bw)) if !(v > bv || v == bv && w > bw) => b,
                _ => Some((a, v, w)),
            })
        };
        let space = best(&mut (0..3).map(|k| (Axis::Space(k), s.space[k], n.b[k].hi - n.b[k].lo)));
        let scope = best(&mut std::iter::once((Axis::T, s.t, 0.0)).chain(s.params.iter().map(|&(p, v)| (Axis::Param(p), v, 0.0))));
        let widest = || (0..3).filter(|&k| halvable(Axis::Space(k))).max_by(|&i, &j| (n.b[i].hi - n.b[i].lo).total_cmp(&(n.b[j].hi - n.b[j].lo))).map(Axis::Space);
        match (space, scope) {
            (Some(x), Some(p)) => Some(if p.1 > x.1 { p.0 } else { x.0 }),
            (Some(x), None) => Some(x.0),
            (None, Some(p)) => Some(p.0),
            (None, None) => widest(),
        }
    }

    pub(super) fn together(&self, n: &Node<S>, s: &Smear, axis: Option<Axis>) -> [bool; 3] {
        let Some(Axis::Space(k)) = axis else { return [false; 3] };
        std::array::from_fn(|j| j != k && s.space[j] > 0.0 && s.space[j] >= 0.5 * s.space[k] && self.space_halvable(n, s, j))
    }
}

pub(super) fn halve<S: Clone>(o: &Open<S>) -> Vec<Node<S>> {
    let (b, n) = (o.node.b, &o.node);
    match o.axis.expect("a stuck box is set aside, never waits to be halved") {
        Axis::Space(k) => {
            let mut boxes = vec![b];
            for j in (0..3).filter(|&j| j == k || o.with[j]) {
                let m = b[j].mid();
                boxes = boxes
                    .into_iter()
                    .flat_map(|x| {
                        let (mut lo, mut hi) = (x, x);
                        lo[j] = I::new(x[j].lo, m);
                        hi[j] = I::new(m, x[j].hi);
                        [lo, hi]
                    })
                    .collect();
            }
            boxes.into_iter().map(|b| Node { b, ctx: n.ctx.clone(), state: n.state.clone() }).collect()
        }
        Axis::Param(p) => {
            let (lo, hi) = scope::halves(&n.ctx, p);
            [lo, hi].into_iter().map(|c| Node { b, ctx: Arc::new(c), state: n.state.clone() }).collect()
        }
        Axis::T => {
            let s = n.ctx.t_span.expect("a time span");
            let m = span_mid(s);
            [(s.0, m), (m, s.1)].into_iter().map(|h| Node { b, ctx: Arc::new(Ctx { t: span_mid(h), t_span: Some(h), ..(*n.ctx).clone() }), state: n.state.clone() }).collect()
        }
    }
}
