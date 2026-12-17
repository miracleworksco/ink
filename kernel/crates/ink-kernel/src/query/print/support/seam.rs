use super::*;
use crate::query::print::implies::{collect_terms, oppose_given, oppose_under_shifts};
use crate::query::proof::grow_box;
use ink_core::eval::eval_point;
use ink_core::sign::inside;

/// A union branch's conjuncts, and those f_b < 0 does not carry over a map (None: more than allowed).
struct Branch {
    conjs: Vec<Arc<Tape>>,
    left: Option<Vec<Arc<Tape>>>,
}

/// c(q + v) >= 0 at a sample q of material: c cannot follow from f_b < 0 under shift v.
fn refuted(c: &Tape, ctx: &Ctx, samples: &[V3], v: V3) -> bool {
    samples.iter().any(|q| !inside(eval_point(c, ctx, std::array::from_fn(|k| q[k] + v[k]))))
}

impl Support<'_> {
    /// The union the segment's points may lie in, split into branches (up to four) with the conjuncts
    /// every branch shares, each with the conjuncts f_b < 0 does not carry over the map.
    fn seam_branches(&self, map: MapP, budget: f64, most: usize) -> Option<Vec<Branch>> {
        let Self { f_b, f, ctx, b, .. } = *self;
        let q_hull = grow_box(map.image(b), budget);
        let g_hull = signed(f, ctx, q_hull);
        let mut top_conj = Vec::new();
        collect_terms(&g_hull, true, 8, &mut top_conj);
        let mut union_idx = None;
        for (idx, c) in top_conj.iter().enumerate() {
            let mut br = Vec::new();
            collect_terms(c, false, 6, &mut br);
            if br.len() >= 2 {
                union_idx = Some((idx, br));
                break;
            }
        }
        let (u_idx, raw_branches) = union_idx?;
        let outer_conj: Vec<Arc<Tape>> = top_conj.into_iter().enumerate().filter_map(|(i, c)| (i != u_idx).then_some(c)).collect();
        let samples = self.segment_samples(map);
        let branches: Vec<Branch> = raw_branches
            .into_iter()
            .filter(|br| !eval_interval(br, ctx, q_hull, None).none_inside())
            .take(4)
            .map(|br| {
                let mut conjs = Vec::new();
                collect_terms(&br, true, 8, &mut conjs);
                conjs.extend(outer_conj.iter().cloned());
                let mut left = Some(Vec::new());
                for c in &conjs {
                    if refuted(c, ctx, &samples, [0.0; 3]) || !implies_inside(f_b, c, ctx, b, map, None) {
                        let l = left.as_mut().unwrap();
                        l.push(c.clone());
                        if l.len() > most {
                            left = None;
                            break;
                        }
                    }
                }
                Branch { conjs, left }
            })
            .collect();
        (branches.len() >= 2).then_some(branches)
    }

    /// Points q(p, u) for material p at the middle and corners of b, at five u along the map:
    /// a conjunct positive at one cannot follow from f_b < 0.
    fn segment_samples(&self, map: MapP) -> Vec<V3> {
        let Self { f_b, ctx, b, .. } = *self;
        let mut out = Vec::with_capacity(25);
        let ps = std::iter::once(b.map(|x| x.mid())).chain(box_corners(b)).filter(|&p| inside(eval_point(f_b, ctx, p))).take(5);
        for p in ps {
            for i in 0..=4 {
                let u = map.u_lo + (map.u_hi - map.u_lo) * (f64::from(i) / 4.0);
                out.push(MapP { u_lo: u, u_hi: u, ..map }.image(p.map(I::point)).map(|x| x.mid()));
            }
        }
        out
    }

    /// Every point of the segment within delta of one branch of a union, across a seam.
    pub(super) fn seam_split(&self, map: MapP, pairs: bool) -> bool {
        let Some(branches) = self.seam_branches(map, self.delta, if pairs { 4 } else { 1 }) else { return false };
        self.seam_single(map, self.delta, &branches).is_some() || (pairs && self.seam_pairs(map, self.delta, &branches))
    }

    /// Some(r): every q(p, u) + v lies in one branch of a union with |v| <= r <= budget, beyond map's own shift.
    pub(super) fn cond_seam_split(&self, map: MapP, budget: f64) -> Option<f64> {
        if !(budget > 0.0) {
            return None;
        }
        self.seam_single(map, budget, &self.seam_branches(map, budget, 1)?)
    }

    /// Two branches each with one unproved conjunct, opposed under shifts.
    fn seam_single(&self, map: MapP, budget: f64, branches: &[Branch]) -> Option<f64> {
        let Self { f_b, ctx, b, .. } = *self;
        let q_box = map.image(b);
        let mut one_rem: Vec<(Arc<Tape>, Vec<Arc<Tape>>)> = Vec::new();
        for br in branches {
            match br.left.as_deref() {
                Some([]) => return Some(0.0),
                Some([phi]) => one_rem.push((phi.clone(), br.conjs.iter().filter(|c| !Arc::ptr_eq(c, phi)).cloned().collect())),
                _ => {}
            }
        }
        if one_rem.len() < 2 {
            return None;
        }
        for i in 0..one_rem.len() {
            let (ref phi, ref other_a) = one_rem[i];
            let g_phi = eval_interval_grad(phi, ctx, q_box);
            let n = [g_phi.d[0].mid(), g_phi.d[1].mid(), g_phi.d[2].mid()];
            let nm = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            if !(nm > 1e-12 && nm.is_finite()) {
                continue;
            }
            let u = [n[0] / nm, n[1] / nm, n[2] / nm];
            let Some(v_in_a) = clamp_vec_norm([-0.98 * budget * u[0], -0.98 * budget * u[1], -0.98 * budget * u[2]], budget) else { continue };
            let Some(v_in_b) = clamp_vec_norm([0.98 * budget * u[0], 0.98 * budget * u[1], 0.98 * budget * u[2]], budget) else { continue };
            for (psi, other_b) in &one_rem[(i + 1)..] {
                for (va, vb) in [(v_in_a, [0.0; 3]), ([0.0; 3], v_in_b), (v_in_a, v_in_b)] {
                    if !oppose_under_shifts(phi, psi, ctx, q_box, va, vb) {
                        continue;
                    }
                    let ok_a = va == [0.0; 3] || {
                        let ma = map.shifted(va);
                        other_a.iter().all(|c| implies_inside(f_b, c, ctx, b, ma, None))
                    };
                    if !ok_a {
                        continue;
                    }
                    let ok_b = vb == [0.0; 3] || {
                        let mb = map.shifted(vb);
                        other_b.iter().all(|c| implies_inside(f_b, c, ctx, b, mb, None))
                    };
                    if ok_b {
                        return Some(norm(va).max(norm(vb)));
                    }
                }
            }
        }
        None
    }

    /// Every q(p, u) + v_a in branch A or q(p, u) + v_b in branch B, |v_a|, |v_b| <= budget: each
    /// branch may leave conjuncts unproved, so long as each unproved pair is opposed given f_b < 0,
    /// since (and A) or (and B) is the and of every (a or b). Unlike seam_single, the hand-over may
    /// move with p and cross other faces: a gusset's lookdown leaves it where it meets the wall.
    fn seam_pairs(&self, map: MapP, budget: f64, branches: &[Branch]) -> bool {
        let Self { f_b, ctx, b, .. } = *self;
        if !(budget > 0.0) {
            return false;
        }
        let samples = self.segment_samples(map);
        let holds = |c: &Arc<Tape>, v: V3| !refuted(c, ctx, &samples, v) && implies_inside(f_b, c, ctx, b, map.shifted(v), None);
        let q_mid = map.image(b).map(|x| x.mid());
        // 0.98 budget into all unproved conjuncts at once, then into each, then no shift: a face the
        // segment runs along, turned off the axes, rises by roundings that any shift into it undoes.
        let shifts = |left: &[Arc<Tape>]| -> Vec<V3> {
            let mut out = Vec::new();
            let mut sum = [0.0; 3];
            let mut push = |u: V3| {
                let n = norm(u);
                if n > 0.0
                    && n.is_finite()
                    && let Some(v) = clamp_vec_norm(u.map(|x| -0.98 * budget * x / n), budget)
                    && !out.contains(&v)
                {
                    out.push(v);
                }
            };
            let grads: Vec<V3> = left.iter().map(|c| eval_grad(c, ctx, q_mid)).map(|g| [g[1], g[2], g[3]]).collect();
            for g in &grads {
                let n = norm(*g);
                if n > 0.0 && n.is_finite() {
                    sum = std::array::from_fn(|k| sum[k] + g[k] / n);
                }
            }
            if left.len() > 1 {
                push(sum);
            }
            for g in grads {
                push(g);
            }
            out.push([0.0; 3]);
            out
        };
        // Given f_b < 0, or given one of its conjuncts < 0: across an edge of b, one face's slope alone.
        let faces = std::cell::OnceCell::new();
        let faces = || {
            faces.get_or_init(|| {
                let mut out = Vec::new();
                collect_terms(f_b, true, 3, &mut out);
                if out.len() < 2 {
                    out.clear();
                }
                out.truncate(4);
                out
            })
        };
        let at = |c: &Tape, q: &V3, v: V3| inside(eval_point(c, ctx, std::array::from_fn(|k| q[k] + v[k])));
        let opposed = |a: &Arc<Tape>, bb: &Arc<Tape>, va: V3, vb: V3| {
            samples.iter().all(|q| at(a, q, va) || at(bb, q, vb))
                && (oppose_given(f_b, a, bb, ctx, b, map, va, vb) || faces().iter().any(|h| oppose_given(h, a, bb, ctx, b, map, va, vb)))
        };
        // Per branch and shift: which unproved conjuncts stay unproved, and whether the conjuncts
        // proved without a shift still hold, each found once and only when needed.
        struct Side {
            conjs: Vec<Arc<Tape>>,
            left: Vec<Arc<Tape>>,
            shifts: Vec<(V3, Option<Vec<Arc<Tape>>>, Option<bool>)>,
        }
        let side = |br: &Branch| -> Option<Side> {
            let left = br.left.clone()?;
            let shifts = shifts(&left).into_iter().map(|v| (v, (v == [0.0; 3]).then(|| left.clone()), None)).collect();
            Some(Side { conjs: br.conjs.clone(), left, shifts })
        };
        let still = |s: &mut Side, k: usize| -> Vec<Arc<Tape>> {
            let v = s.shifts[k].0;
            let left = &s.left;
            s.shifts[k].1.get_or_insert_with(|| left.iter().filter(|c| !holds(c, v)).cloned().collect()).clone()
        };
        let rest_hold = |s: &mut Side, k: usize| -> bool {
            let v = s.shifts[k].0;
            let (conjs, left) = (&s.conjs, &s.left);
            *s.shifts[k].2.get_or_insert_with(|| v == [0.0; 3] || conjs.iter().filter(|c| !left.iter().any(|l| Arc::ptr_eq(l, c))).all(|c| holds(c, v)))
        };
        for (i, ba) in branches.iter().enumerate() {
            for bb in &branches[i + 1..] {
                if crate::stop::reached() {
                    return false;
                }
                let (Some(mut sa), Some(mut sb)) = (side(ba), side(bb)) else { continue };
                for ka in 0..sa.shifts.len() {
                    for kb in 0..sb.shifts.len() {
                        let (va, vb) = (sa.shifts[ka].0, sb.shifts[kb].0);
                        // Each sampled point must land in one branch or the other.
                        if !samples.iter().all(|q| sa.conjs.iter().all(|c| at(c, q, va)) || sb.conjs.iter().all(|c| at(c, q, vb))) {
                            continue;
                        }
                        // Conjuncts a sample refutes stay unproved, so their pairs must oppose.
                        let ra: Vec<_> = sa.left.iter().filter(|c| refuted(c, ctx, &samples, va)).collect();
                        let rb: Vec<_> = sb.left.iter().filter(|c| refuted(c, ctx, &samples, vb)).collect();
                        if ra.len() * rb.len() > 6 || !ra.iter().all(|a| rb.iter().all(|c| opposed(a, c, va, vb))) {
                            continue;
                        }
                        let (ua, ub) = (still(&mut sa, ka), still(&mut sb, kb));
                        // A branch left with nothing unproved holds alone once its rest does.
                        if (ua.is_empty() && rest_hold(&mut sa, ka)) || (ub.is_empty() && rest_hold(&mut sb, kb)) {
                            return true;
                        }
                        if !ua.is_empty()
                            && !ub.is_empty()
                            && ua.len() * ub.len() <= 6
                            && ua.iter().all(|a| ub.iter().all(|c| opposed(a, c, va, vb)))
                            && rest_hold(&mut sa, ka)
                            && rest_hold(&mut sb, kb)
                        {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }
}
