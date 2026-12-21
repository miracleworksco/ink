use super::maker::{Maker, State, Tree};
use super::{TURN, step_arity};
use crate::fit::Step;
use crate::ink_open::program::{Node, Program};
use std::collections::HashMap;
use std::f64::consts::PI;

impl Maker<'_> {
    /// Proves whether `self.code` evaluates identically across two evaluations at a polar seam:
    /// - For a `Tree::Floor` seam: `start_step = floor_step`, `atan2 = (ray, ray)`, `floor = (ka, kb)`.
    /// - For a `Tree::Cut` seam: `start_step = atan2_step`, `atan2 = (-PI, +PI)`, and any downstream
    ///   `floor` consuming `atan2` is checked across all integer values it can take on either side.
    ///
    /// Tracks `(va, vb, err)` for pure functions of `(atan2, floor)` and sign-flip parity
    /// (`0` = invariant, `1` = negates, `2` = unknown/discontinuous) for dependent steps.
    pub(super) fn polar_seam_continuous(&self, st: &State, start_step: usize, atan2_step: u32, ray: (f64, f64, f64), floor_pair: Option<(f64, f64)>) -> bool {
        let (ray_a, ray_b, ray_err) = ray;
        let pair_parity = |va: f64, vb: f64, err: f64| -> u8 {
            let tol = err + 16.0 * f64::EPSILON * (va.abs() + vb.abs());
            if !va.is_finite() || !vb.is_finite() || !tol.is_finite() || tol > TURN {
                2
            } else if (va - vb).abs() <= tol {
                0
            } else if (va + vb).abs() <= tol {
                1
            } else {
                2
            }
        };
        const ULP: f64 = 2.0 * f64::EPSILON;

        let check = |cut_floor: Option<(usize, f64, f64)>| -> Result<bool, (usize, f64, f64, f64, f64)> {
            let n = self.code.len();
            let mut val: Vec<Option<(f64, f64, f64)>> = vec![None; n];
            let mut deps = vec![false; n];
            let mut parity = vec![0u8; n];

            for k in 0..n {
                if !self.need[k] {
                    continue;
                }
                let s = self.code[k];
                if k < start_step {
                    let out_id = st.id[k];
                    if let Some(c) = self.constant(out_id) {
                        val[k] = Some((c, c, 0.0));
                    } else if let Some(g) = self.angle(out_id)
                        && g.at == atan2_step
                    {
                        let va = g.p * ray_a + g.q;
                        let vb = g.p * ray_b + g.q;
                        let err = g.error_at(PI) + ray_err * g.p.abs();
                        val[k] = Some((va, vb, err));
                        parity[k] = pair_parity(va, vb, err);
                    }
                    continue;
                }
                if k == start_step {
                    deps[k] = true;
                    let (va, vb, err) = match floor_pair {
                        Some((ka, kb)) => (ka, kb, 0.0),
                        None => ray,
                    };
                    val[k] = Some((va, vb, err));
                    parity[k] = pair_parity(va, vb, err);
                    continue;
                }
                if s.op == 0 {
                    val[k] = Some((s.v, s.v, 0.0));
                    continue;
                }
                let arity = step_arity(s.op);
                let (a, b, c) = (s.a as usize, s.b as usize, s.c as usize);
                let uses = (arity >= 1 && deps[a]) || (arity >= 2 && deps[b]) || (arity >= 3 && deps[c]);
                deps[k] = uses;

                if arity == 1
                    && let Some((va, vb, ea)) = val[a]
                {
                    let evaluated = match s.op {
                        5 => Some((-va, -vb, ea)),
                        6 => Some((va.abs(), vb.abs(), ea)),
                        8 => {
                            let m = va.abs().max(vb.abs());
                            Some((va * va, vb * vb, ea * (2.0 * m + ea) + ULP * m * m))
                        }
                        11 => Some((va.sin(), vb.sin(), ea + ULP)),
                        12 => Some((va.cos(), vb.cos(), ea + ULP)),
                        14 if floor_pair.is_none() => {
                            if let Some((fk, ka, kb)) = cut_floor
                                && fk == k
                            {
                                Some((ka, kb, 0.0))
                            } else {
                                let eps_a = ea + 16.0 * f64::EPSILON * (va.abs() + 1.0);
                                let eps_b = ea + 16.0 * f64::EPSILON * (vb.abs() + 1.0);
                                let (la, ha) = ((va - eps_a).floor(), (va + eps_a).floor());
                                let (lb, hb) = ((vb - eps_b).floor(), (vb + eps_b).floor());
                                if la == ha && lb == hb {
                                    Some((la, lb, 0.0))
                                } else if cut_floor.is_none() && ha - la <= 1.0 && hb - lb <= 1.0 {
                                    return Err((k, la, ha, lb, hb));
                                } else {
                                    None
                                }
                            }
                        }
                        _ => None,
                    };
                    if let Some((ra, rb, re)) = evaluated
                        && ra.is_finite()
                        && rb.is_finite()
                        && re.is_finite()
                    {
                        val[k] = Some((ra, rb, re));
                        parity[k] = pair_parity(ra, rb, re);
                        continue;
                    }
                } else if arity == 2
                    && let (Some((va, vb, ea)), Some((wa, wb, eb))) = (val[a], val[b])
                {
                    let evaluated = match s.op {
                        15 => Some((va + wa, vb + wb, ea + eb + ULP * (va.abs().max(vb.abs()) + wa.abs().max(wb.abs())))),
                        16 => Some((va - wa, vb - wb, ea + eb + ULP * (va.abs().max(vb.abs()) + wa.abs().max(wb.abs())))),
                        17 => {
                            let ma = va.abs().max(vb.abs());
                            let mb = wa.abs().max(wb.abs());
                            Some((va * wa, vb * wb, ea * mb + eb * ma + ea * eb + ULP * ma * mb))
                        }
                        18 => {
                            let lo = wa.abs().min(wb.abs()) - eb;
                            if lo > 0.0 {
                                let (ra, rb) = (va / wa, vb / wb);
                                let mr = ra.abs().max(rb.abs());
                                Some((ra, rb, (ea + mr * eb) / lo + ULP * mr))
                            } else {
                                None
                            }
                        }
                        19 => Some((va.min(wa), vb.min(wb), ea.max(eb))),
                        20 => Some((va.max(wa), vb.max(wb), ea.max(eb))),
                        _ => None,
                    };
                    if let Some((ra, rb, re)) = evaluated
                        && ra.is_finite()
                        && rb.is_finite()
                        && re.is_finite()
                    {
                        val[k] = Some((ra, rb, re));
                        parity[k] = pair_parity(ra, rb, re);
                        continue;
                    }
                }

                if !uses {
                    parity[k] = 0;
                    continue;
                }

                let pa = if arity >= 1 { parity[a] } else { 0 };
                let pb = if arity >= 2 { parity[b] } else { 0 };
                let pc = if arity >= 3 { parity[c] } else { 0 };
                parity[k] = if pa == 2 || pb == 2 || pc == 2 || matches!(s.op, 14 | 21 | 25) {
                    2
                } else if s.op == 24 {
                    if !deps[a] && pb == 0 && pc == 0 { 0 } else { 2 }
                } else if pa == 0 && pb == 0 && pc == 0 {
                    0
                } else {
                    match s.op {
                        5 | 11 | 13 => pa,
                        6 | 8 | 12 => 0,
                        15 | 16 if pa == pb => pa,
                        17 | 18 => pa ^ pb,
                        _ => 2,
                    }
                };
            }
            Ok(self.roots.iter().all(|&r| parity[r as usize] == 0))
        };

        match check(None) {
            Ok(ok) => ok,
            Err((fk, la, ha, lb, hb)) => {
                for ka in [la, ha] {
                    for kb in [lb, hb] {
                        if !matches!(check(Some((fk, ka, kb))), Ok(true)) {
                            return false;
                        }
                    }
                }
                true
            }
        }
    }

    /// The steps a root needs, in order.
    fn cone(&self, root: u32) -> Vec<u32> {
        let mut kept = vec![false; root as usize + 1];
        kept[root as usize] = true;
        for k in (0..=root as usize).rev() {
            if kept[k] {
                let s = self.out[k];
                [s.a, s.b, s.c][..step_arity(s.op)].iter().for_each(|&j| kept[j as usize] = true);
            }
        }
        (0..=root).filter(|&k| kept[k as usize]).collect()
    }

    fn program(&self, root: u32) -> Program {
        let cone = self.cone(root);
        let mut to = vec![0usize; root as usize + 1];
        let code = cone
            .iter()
            .enumerate()
            .map(|(n, &k)| {
                to[k as usize] = n;
                let s = self.out[k as usize];
                Node { op: s.op, a: to[s.a as usize], b: to[s.b as usize], c: to[s.c as usize], v: s.v }
            })
            .collect();
        Program { code }
    }

    /// The root with the step `from` read as `to`.
    fn with(&mut self, root: u32, from: u32, to: u32) -> u32 {
        let none = &mut State { id: Vec::new(), val: Vec::new() };
        let mut at: HashMap<u32, u32> = HashMap::new();
        for k in self.cone(root) {
            let s = self.out[k as usize];
            let arg = |i: u32, n: u8| if s.op >= n { at[&i] } else { 0 };
            let (a, b, c) = (arg(s.a, 5), arg(s.b, 15), arg(s.c, 24));
            let same = s.op < 5 || (a == s.a && (s.op < 15 || b == s.b) && (s.op < 24 || c == s.c));
            at.insert(
                k,
                if k == from {
                    to
                } else if same {
                    k
                } else {
                    self.node(none, s.op, a, b, c)
                },
            );
        }
        at[&root]
    }

    /// The step of `a`'s that `b` has otherwise, all else alike below them, as it may be: the
    /// one step of each the other has none of; or one's, and the step it offsets (a row's
    /// first copy is offset by 0: it reads the step itself).
    fn parted(&self, a: u32, b: u32) -> Vec<(u32, u32)> {
        let (ca, cb) = (self.cone(a), self.cone(b));
        let own = |mine: &[u32], theirs: &[u32]| -> Option<u32> {
            let new = |k: u32| self.out[k as usize].op != 0 && theirs.binary_search(&k).is_err();
            let mut least = mine.iter().copied().filter(|&k| new(k)).filter(|&k| {
                let s = self.out[k as usize];
                [s.a, s.b, s.c][..step_arity(s.op)].iter().all(|&j| !new(j))
            });
            least.next().filter(|_| least.next().is_none())
        };
        let offset = |w: u32, theirs: &[u32]| {
            let s = self.out[w as usize];
            let of = match (s.op, self.constant(s.a), self.constant(s.b)) {
                (15 | 16, None, Some(_)) => Some(s.a),
                (15 | 16, Some(_), None) => Some(s.b),
                _ => None,
            };
            of.filter(|k| theirs.binary_search(k).is_ok())
        };
        let (wa, wb) = (own(&ca, &cb), own(&cb, &ca));
        let both = wa.zip(wb);
        let first = wb.and_then(|wb| Some((offset(wb, &ca)?, wb)));
        let last = wa.and_then(|wa| Some((wa, offset(wa, &cb)?)));
        [both, first, last].into_iter().flatten().collect()
    }
}

/// A slope bound of the formula over the cell (the most its value changes per unit of
/// distance, the kernel's): its own where that is finite, else, on a repeat's seam, its
/// copies'. A floor has no slope where it steps, and a cell on a seam is two copies, each
/// with one. Where the outcomes come to one (`collapse`), that one's slope is the cell's.
/// Where they are two, a row's copy on each side of one seam, the larger of their slopes
/// is the cell's if the formula is continuous across the seam: along any path each stretch
/// on one side changes by at most its copy's slope, and nothing is gained crossing. It is
/// continuous where all three hold, each checked on the steps themselves:
/// - the copies read their index through one step each, w and w', and are otherwise the
///   same steps (w' put for w in the one gives the other);
/// - on the seam (where the floor's operand is the next whole number: the operand and
///   both steps are p a + q of one step a) w' is -w;
/// - the steps are even in w: -w put for w gives the same steps (|-w| is |w|, (-w)^2 w^2).
///
/// So a row of copies each mirrored in its own middle (a post, a housing, a hole) is
/// marched across its seams by its slope; a copy not so mirrored steps at its seam, and
/// has none. (In floats the seam is within rounding of where w' is -w: the step there is
/// the slope times that rounding, a point's own.)
pub(crate) fn slope(p: &Program, lo: [f64; 3], hi: [f64; 3]) -> f64 {
    if p.code.iter().any(|n| n.op == 4 || n.op == 25) {
        return f64::INFINITY;
    }
    let own = p.lipschitz(lo, hi);
    let bounded = |l: f64| l.is_finite() && l > 0.0;
    if bounded(own) || !p.code.iter().any(|n| n.op == 14) {
        return own;
    }
    let code: Vec<Step> = p.code.iter().map(|n| Step { op: n.op, a: n.a as u32, b: n.b as u32, c: n.c as u32, v: n.v }).collect();
    let roots = [code.len() as u32 - 1];
    let n = code.len();
    let need = vec![true; n];
    let outcomes = |decide: bool| {
        let mut m = Maker {
            code: &code,
            roots: &roots,
            need: &need,
            lo,
            hi,
            out: Vec::new(),
            seen: HashMap::default(),
            ang: Vec::new(),
            turns: Vec::new(),
            shared: false,
            decide,
            left: 4,
            wide: false,
            prove_seams: false,
            max_leaves: None,
            leaf_set: Vec::new(),
            aborted: false,
            changed: false,
        };
        let mut st = State { id: vec![0; n], val: Vec::new() };
        let tree = m.run(&mut st, 0);
        let mut found = Vec::new();
        tree.leaves(&mut found);
        let found: Vec<u32> = found.iter().map(|r| r[0]).collect();
        (m, tree, found)
    };
    let (m, _, found) = outcomes(true);
    if let &[one] = &found[..] {
        let l = m.program(one).lipschitz(lo, hi);
        return if bounded(l) { l } else { own };
    }
    // (Each copy whole, nothing decided: the two are then the same steps but for their index.)
    let (mut m, tree, found) = outcomes(false);
    let across = match (&tree, &found[..]) {
        (Tree::Floor { arg, first, kids, .. }, &[a, b]) if kids.len() == 2 && kids.iter().all(|k| matches!(k, Tree::Leaf(..))) => {
            m.parted(a, b).into_iter().find_map(|(wa, wb)| {
                let (g, ga, gb) = (m.ang[*arg as usize], m.ang[wa as usize], m.ang[wb as usize]);
                // (The step a's value on the seam, and each copy's step's there.)
                let seam = (first + 1.0 - g.q) / g.p;
                let (va, vb) = (ga.p * seam + ga.q, gb.p * seam + gb.q);
                let seam_err = g.error_at(seam.abs()) / g.p.abs();
                let sum_err = (ga.p.abs() + gb.p.abs()) * seam_err + ga.error_at(seam.abs()) + gb.error_at(seam.abs());
                let mirrored =
                    g.at == ga.at && g.at == gb.at && g.p != 0.0 && va != 0.0 && sum_err <= TURN * va.abs() && (va + vb).abs() <= sum_err + f64::EPSILON * (va.abs() + vb.abs());
                let none = &mut State { id: Vec::new(), val: Vec::new() };
                let flipped = m.node(none, 5, wa, 0, 0);
                (mirrored && m.with(a, wa, wb) == b && m.with(a, wa, flipped) == a).then(|| m.program(a).lipschitz(lo, hi).max(m.program(b).lipschitz(lo, hi)))
            })
        }
        _ => None,
    };
    across.filter(|&l| bounded(l)).unwrap_or(own)
}
