use super::*;
use crate::{Doc, Link, Xf};
use ink_core::eval::{eval_point, span_mid};
use ink_core::graph::Graph;
use ink_core::tape::Tape;
use ink_kernel::query::Verdict;
use ink_kernel::ranged::Proof;
use ink_kernel::rigid::{Isometry, Rigid};
use std::sync::Arc;

pub(super) struct Frame {
    to_world: Xf,
    pub world: u32,
}

fn fold(doc: &mut Doc, links: &[Link]) -> Xf {
    links.iter().fold(doc.identity(), |x, l| doc.compose(&l.at, &x))
}

// The world placements must factor exactly as S A and S R B. Before R
// the fields are A and R B, after R they are R^-1 A and B. Keep the smaller
// body fixed and split only the opposite field: radii stay put but an
// eccentric feature still sweeps its entire arc.
pub(super) fn question(v: &mut ModelView, items: [&Item; 2], world: &Question) -> Option<Question> {
    let k = items[0].links.iter().zip(&items[1].links).take_while(|(a, b)| a.path == b.path && a.at == b.at).count();
    let i = items.iter().position(|it| it.links.get(k).is_some_and(|l| !v.ranged_reads(l.at.r.as_flattened()).is_empty()))?;
    let carrier = fold(&mut v.doc, &items[0].links[..k]);
    let turn = items[i].links[k].at;
    let g = &v.doc.g;
    if !carrier.preserves_distances(g, &v.ctx) || turn.r.iter().flatten().chain(&turn.t).any(|&n| g.depends_on_spatial(n)) {
        return None;
    }
    Isometry::over(g, &turn.r, &turn.t, &v.ctx)?;
    if carrier.motion_sensitive_fractions(&v.doc) || turn.motion_sensitive_fractions(&v.doc) {
        return None;
    }
    let rotor = v.doc.compose(&turn, &carrier);
    let mut fields = [0; 2];
    let mut bounds = [([0.0; 3], [0.0; 3]); 2];
    for (j, it) in items.iter().enumerate() {
        let (body, at) = it.instance.as_ref()?;
        let q = fold(&mut v.doc, &it.links[k + usize::from(i == j)..]);
        let parent = if i == j { rotor } else { carrier };
        if !v.ranged_reads(&[it.shape]).is_empty() || !crate::pairs::factors(&mut v.doc, it.shape, &q, &parent, *at) {
            return None;
        }
        let local = v.local_at(body, &q)?;
        if it.shape != local.shape || q.r.iter().flatten().chain(&q.t).any(|&n| v.doc.g.depends_on_spatial(n)) {
            return None;
        }
        let (lo, hi, _) = v.bounds(local.shape)?;
        bounds[j] = local.world_box(lo, hi);
        fields[j] = v.doc.warped(it.shape, &q);
    }
    let extent = |j: usize| ink_kernel::query::max_extent(bounds[j].0, bounds[j].1);
    let fixed = usize::from(extent(1) < extent(0));
    let (rel, to_world) = if i == fixed { (v.doc.inverse(&turn), rotor) } else { (turn, carrier) };
    let other = crate::motion::split_turn(v, fields[1 - fixed], &rel)?;
    let f = v.doc.g.max(fields[fixed], other);
    let (lo, hi) = bounds[fixed];
    let pad = 1e-6 * extent(fixed).max(1e-9);
    let region = (lo.map(|x| x - pad), hi.map(|x| x + pad));
    let node = v.doc.clip(f, region.0, region.1);
    let turn = Some(Frame { to_world, world: world.node });
    Some(Question { outer: false, node, region, except: None, framed: false, turn, tol: world.tol, ready: None, thinnest: None })
}

impl Frame {
    // Projection can discard the carrier parameter entirely. Choose a real
    // point in its span and report it along with the surviving parameters.
    pub fn pose(&self, g: &Graph, ctx: &Ctx, params: &[(u32, f64)]) -> (Ctx, Rigid) {
        let mut at = ctx.clone();
        for s in ctx.p_spans.iter().filter(|s| !s.derived) {
            at.params[s.k as usize] = params.iter().find(|(k, _)| *k == s.k).map_or_else(|| span_mid(s.span), |p| p.1);
        }
        let at = at.point();
        let num = |n| eval_point(&Tape::new(g, n), &at, [0.0; 3]);
        let map = Rigid { r: self.to_world.r.map(|row| row.map(num)), t: self.to_world.t.map(num) };
        (at, map)
    }

    pub fn confirmed(&self, g: &Graph, ctx: &Ctx, p: &Proof) -> Option<Proof> {
        let mut out = p.clone();
        out.loose.clear();
        match &mut out.verdict {
            Verdict::Disproven { witness, params, value, .. } => {
                let (at, map) = self.pose(g, ctx, params);
                let w = map.apply(*witness);
                let world = Arc::new(Tape::new(g, self.world));
                if !claims::contains_ball(&world, &at, w, p.tol) {
                    return None;
                }
                *params = at.p_spans.values(&at.params);
                *witness = w;
                (*value, out.deepest) = claims::bound_depth(&world, &at, w, p.deepest.map(|(point, _)| map.apply(point)));
            }
            Verdict::Unknown { cell, .. } => *cell = None,
            Verdict::Proven => {}
        }
        Some(out)
    }
}
