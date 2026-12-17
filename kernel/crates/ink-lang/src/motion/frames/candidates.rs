use super::*;

/// Each instance's placement under a frame tried, and whether it is exact there.
pub(super) type Hints = HashMap<u32, (Xf, bool)>;

fn signed_perm_term(g: &mut ink_core::graph::Graph, terms: impl IntoIterator<Item = (f64, u32)>) -> u32 {
    let (s, n) = terms.into_iter().find(|(s, _)| *s != 0.0).expect("a signed permutation has one term a row");
    if s > 0.0 { n } else { g.neg(n) }
}

/// The frames worth trying: a moving instance's own placement, each moving prefix
/// of its links (and of their exact projections), and a winding near a z turn.
pub(super) fn candidate_frames(v: &mut ModelView, sides: [u32; 2], placements: &[(u32, crate::Placed)], span: (f64, f64), over: &Ctx) -> Vec<(Xf, Hints, bool)> {
    let mut out: Vec<(Xf, Hints, bool)> = Vec::new();
    let mut push = |xf: Xf, hint: Option<(u32, Xf, bool)>, exact_full: bool| {
        if let Some((_, hints, ef)) = out.iter_mut().find(|(f, _, _)| *f == xf) {
            *ef |= exact_full;
            if let Some((w, h, exact)) = hint {
                hints
                    .entry(w)
                    .and_modify(|e| {
                        if exact && !e.1 {
                            *e = (h, true);
                        }
                    })
                    .or_insert((h, exact));
            }
            return;
        }
        let mut hints = HashMap::new();
        if let Some((w, h, exact)) = hint {
            hints.insert(w, (h, exact));
        }
        out.push((xf, hints, exact_full));
    };
    let id = v.doc.identity();
    let mut cached_links: HashMap<(u32, Xf), Option<Vec<crate::Link>>> = HashMap::new();
    let mut checked_full: HashSet<Xf> = HashSet::new();
    for s in sides {
        let within: HashSet<u32> = v.doc.g.reachable(&[s]).into_iter().collect();
        let mut moving_placed: Vec<(u32, Xf)> = placements.iter().filter(|(w, p)| within.contains(w) && moving(&v.doc.g, &p.at)).map(|(w, p)| (*w, p.at)).collect();
        moving_placed.sort_by_key(|(w, _)| !v.doc.placed_labels.contains_key(w));
        for (w, xf) in moving_placed {
            let links = cached_links.entry((w, xf)).or_insert_with(|| links_of(v, w, xf, over));
            if !checked_full.insert(xf) {
                continue;
            }
            let skip = links.as_ref().is_some_and(|ls| ls.len() > 1 && ls.iter().any(|l| crooked(&v.doc.g, l, over)));
            if !skip && let Some(iso) = Isometry::over(&v.doc.g, &xf.r, &xf.t, over) {
                push(Xf { r: *iso.r(), t: *iso.t() }, None, true);
                break;
            }
        }
    }
    let k = v.t_param();
    let t_mid = ink_core::eval::span_mid(span);
    let mut linked_ats: HashSet<Xf> = HashSet::new();
    let mut unlinked_ats: Vec<Xf> = Vec::new();
    for s in sides {
        let within: HashSet<u32> = v.doc.g.reachable(&[s]).into_iter().collect();
        let moving_placed: Vec<(u32, Xf)> = placements.iter().filter(|(w, p)| within.contains(w) && moving(&v.doc.g, &p.at)).map(|(w, p)| (*w, p.at)).collect();
        for (w, at) in moving_placed {
            if let Some(links) = cached_links.remove(&(w, at)).flatten().or_else(|| links_of(v, w, at, over)) {
                linked_ats.insert(at);
                // Composing exact-isometry factors via `frame_bin` stays an exact isometry
                // when finite, avoiding polynomial blowup in `Isometry::over`.
                let mut prefix = id;
                let mut prefix_iso = true;
                let mut proj_prefix = id;
                let mut proj_iso = true;
                let mut projected = false;
                let is_iso = |g: &ink_core::graph::Graph, xf: &Xf| Isometry::over(g, &xf.r, &xf.t, over).is_some();
                let is_finite = |g: &ink_core::graph::Graph, xf: &Xf| ink_kernel::rigid::finite_over(g, xf.r.iter().flatten().chain(&xf.t), over);
                for (idx, l) in links.iter().enumerate() {
                    let rest_moves = links[idx + 1..].iter().any(|lk| moving(&v.doc.g, &lk.at));
                    if !moving(&v.doc.g, &l.at) && !rest_moves {
                        break;
                    }
                    let tail = |v: &mut ModelView, start: usize, seed: Xf| -> Xf { links[start..].iter().fold(seed, |acc, lk| v.doc.compose(&lk.at, &acc)) };
                    let project_const = |v: &mut ModelView, xf: &Xf| -> Option<Xf> {
                        if moving(&v.doc.g, xf) {
                            return None;
                        }
                        if Isometry::over(&v.doc.g, &xf.r, &xf.t, over).is_some() {
                            return Some(*xf);
                        }
                        let (rm, _) = eval_xf_at(&v.doc.g, xf, &v.ctx, k, t_mid);
                        let r = exact_const_rotation(&mut v.doc.g, rm)?;
                        let cand = Xf { r, t: xf.t };
                        Isometry::over(&v.doc.g, &cand.r, &cand.t, over).map(|_| cand)
                    };
                    let joint_ok = l.joint.as_ref().is_some_and(|j| {
                        let moved = v.doc.compose(&j.below, &j.motion);
                        v.doc.compose(&moved, &j.anchor) == l.at
                    });
                    if let Some(j) = l.joint.as_ref().filter(|_| joint_ok) {
                        let below_before = {
                            let m = v.doc.compose(&j.below, &j.motion);
                            links[idx + 1..].iter().fold(m, |acc, lk| v.doc.compose(&lk.at, &acc))
                        };
                        let below_after = links[idx + 1..].iter().fold(j.below, |acc, lk| v.doc.compose(&lk.at, &acc));
                        let anc_iso = is_iso(&v.doc.g, &j.anchor);
                        let mot_iso = is_iso(&v.doc.g, &j.motion);
                        let bel_iso = is_iso(&v.doc.g, &j.below);
                        let before = v.doc.compose(&j.anchor, &prefix);
                        let before_iso = prefix_iso && anc_iso && is_finite(&v.doc.g, &before);
                        if before_iso && moving(&v.doc.g, &before) {
                            push(before, Some((w, below_before, true)), false);
                        }
                        let after = v.doc.compose(&j.motion, &before);
                        let after_iso = before_iso && mot_iso && is_finite(&v.doc.g, &after);
                        if after_iso && moving(&v.doc.g, &after) {
                            push(after, Some((w, below_after, true)), false);
                        }
                        prefix = v.doc.compose(&l.at, &prefix);
                        prefix_iso = after_iso && bel_iso && is_finite(&v.doc.g, &prefix);
                        if let Some(p_anc) = project_const(v, &j.anchor) {
                            if p_anc != j.anchor {
                                projected = true;
                            }
                            let p_before = v.doc.compose(&p_anc, &proj_prefix);
                            let p_before_iso = proj_iso && is_finite(&v.doc.g, &p_before);
                            if projected && p_before_iso && moving(&v.doc.g, &p_before) {
                                push(p_before, Some((w, below_before, false)), false);
                            }
                            let p_after = v.doc.compose(&j.motion, &p_before);
                            let p_after_iso = p_before_iso && mot_iso && is_finite(&v.doc.g, &p_after);
                            if projected && p_after_iso && moving(&v.doc.g, &p_after) {
                                push(p_after, Some((w, below_after, false)), false);
                            }
                            let (p_below, p_bel_iso) = if rest_moves {
                                match project_const(v, &j.below) {
                                    Some(pb) => (pb, true),
                                    None => (j.below, bel_iso),
                                }
                            } else {
                                (j.below, bel_iso)
                            };
                            if p_below != j.below {
                                projected = true;
                            }
                            proj_prefix = v.doc.compose(&p_below, &p_after);
                            proj_iso = p_after_iso && p_bel_iso && is_finite(&v.doc.g, &proj_prefix);
                        } else {
                            let l_iso = anc_iso && mot_iso && bel_iso;
                            proj_prefix = v.doc.compose(&l.at, &proj_prefix);
                            proj_iso = proj_iso && l_iso && is_finite(&v.doc.g, &proj_prefix);
                        }
                    } else {
                        let l_iso = is_iso(&v.doc.g, &l.at);
                        if let Some(p_l) = project_const(v, &l.at) {
                            if p_l != l.at {
                                projected = true;
                            }
                            proj_prefix = v.doc.compose(&p_l, &proj_prefix);
                            proj_iso = proj_iso && is_finite(&v.doc.g, &proj_prefix);
                        } else {
                            proj_prefix = v.doc.compose(&l.at, &proj_prefix);
                            proj_iso = proj_iso && l_iso && is_finite(&v.doc.g, &proj_prefix);
                        }
                        prefix = v.doc.compose(&l.at, &prefix);
                        prefix_iso = prefix_iso && l_iso && is_finite(&v.doc.g, &prefix);
                    }
                    let below = tail(v, idx + 1, id);
                    if prefix != at && prefix_iso && moving(&v.doc.g, &prefix) {
                        push(prefix, Some((w, below, true)), false);
                    }
                    if projected && proj_iso && moving(&v.doc.g, &proj_prefix) {
                        push(proj_prefix, Some((w, below, false)), false);
                    }
                }
            } else {
                unlinked_ats.push(at);
            }
        }
    }
    let mut seen_unlinked: HashSet<Xf> = HashSet::new();
    for at in unlinked_ats {
        if linked_ats.contains(&at) || !seen_unlinked.insert(at) {
            continue;
        }
        if Isometry::over(&v.doc.g, &at.r, &at.t, over).is_none()
            && let Some(axes) = Axes::near(v, &at, span)
        {
            let zero = v.doc.g.constant(0.0);
            let (_, rel_seen) = axes.seen(&mut v.doc.g, zero, &at);
            if let Some(wound) = propose_winding(&mut v.doc.g, rel_seen.r[0][0], rel_seen.r[1][0], over) {
                let tk = v.doc.g.var(Var::Param(k));
                let r_spin_0 = exact_z_turn(&mut v.doc.g, &wound, 0.0);
                let r_spin_k = Xf { r: r_spin_0.map(|row| row.map(|n| v.doc.g.subst(n, &[(Var::T, tk)]))), t: [v.doc.g.constant(0.0); 3] };
                let at_k = Xf { r: rel_seen.r.map(|row| row.map(|n| v.doc.g.subst(n, &[(Var::T, tk)]))), t: rel_seen.t.map(|n| v.doc.g.subst(n, &[(Var::T, tk)])) };
                let (rs, _) = eval_xf_at(&v.doc.g, &r_spin_k, &v.ctx, k, t_mid);
                let (ra, _) = eval_xf_at(&v.doc.g, &at_k, &v.ctx, k, t_mid);
                let r_z = exact_z_turn(&mut v.doc.g, &wound, phase_deg(&rs, &ra));
                let (m, p) = (axes.frame, axes.own);
                let r_world =
                    std::array::from_fn(|i| std::array::from_fn(|j| signed_perm_term(&mut v.doc.g, (0..3).flat_map(|a| (0..3).map(move |b| (m[i][a] * p[j][b], r_z[a][b]))))));
                let cand = Xf { r: r_world, t: at.t };
                if moving(&v.doc.g, &cand) && Isometry::over(&v.doc.g, &cand.r, &cand.t, over).is_some() {
                    push(cand, None, false);
                }
            }
        }
    }
    out
}

// Signed permutations P (own) and M (frame) with det = +1 map R*e_k = s*e_j to a z-turn:
// f(R^T(p - T)) = (f o P)((M^T R P)^T(M^T p - M^T T)).
#[derive(Clone, Copy)]
pub(super) struct Axes {
    pub(super) own: [[f64; 3]; 3],
    pub(super) frame: [[f64; 3]; 3],
}

impl Axes {
    fn cycle(k: usize) -> [[f64; 3]; 3] {
        std::array::from_fn(|i| std::array::from_fn(|j| if j == (i + 2 - k) % 3 { 1.0 } else { 0.0 }))
    }

    /// Own axis k, carried to the frame's axis j with sign s.
    fn to(k: usize, j: usize, s: f64) -> Axes {
        let frame = Self::cycle(j).map(|row| std::array::from_fn(|c| row[c] * if c == 0 { 1.0 } else { s }));
        Axes { own: Self::cycle(k), frame }
    }

    pub(super) fn of(g: &ink_core::graph::Graph, rel: &Xf, over: &Ctx) -> Option<Axes> {
        let sample = match over.t_span {
            Some((a, b)) => Ctx { t: a + 0.37 * (b - a), t_span: None, ..over.clone() },
            None => over.clone(),
        };
        [2, 0, 1].into_iter().find_map(|k| {
            let ivs: [interval::I; 3] = std::array::from_fn(|i| ink_core::eval::eval_interval_scope(&Tape::new(g, rel.r[i][k]), &sample, [interval::I::point(0.0); 3], None));
            let axis_possible = (0..3).any(|j| (ivs[j].contains(1.0) || ivs[j].contains(-1.0)) && (0..3).all(|i| i == j || ivs[i].contains(0.0)));
            if !axis_possible {
                return None;
            }
            let col: Vec<f64> = (0..3).map(|i| ink_kernel::rigid::constant_over(g, rel.r[i][k], over)).collect::<Option<_>>()?;
            let j = (0..3).find(|&j| col[j].abs() == 1.0 && (0..3).all(|i| i == j || col[i] == 0.0))?;
            Some(Self::to(k, j, col[j]))
        })
    }

    pub(super) fn near(v: &mut ModelView, rel: &Xf, span: (f64, f64)) -> Option<Axes> {
        const NEAR: f64 = 0.05;
        let k_t = v.t_param();
        let tk = v.doc.g.var(Var::Param(k_t));
        let rel_k = Xf { r: rel.r.map(|row| row.map(|n| v.doc.g.subst(n, &[(Var::T, tk)]))), t: [v.doc.g.constant(0.0); 3] };
        let scope = v.ctx.clone();
        let samples: Vec<[[f64; 3]; 3]> = [0.0, 0.17, 0.41, 0.73, 1.0].into_iter().map(|u| eval_xf_at(&v.doc.g, &rel_k, &scope, k_t, span.0 + (span.1 - span.0) * u).0).collect();
        let mut best: Option<(f64, Axes)> = None;
        for k in [2, 0, 1] {
            let col: [(f64, f64); 3] = std::array::from_fn(|i| {
                let (lo, hi) = samples.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), r| (a.min(r[i][k]), b.max(r[i][k])));
                (0.5 * (lo + hi), 0.5 * (hi - lo))
            });
            if !col.iter().all(|(c, d)| c.is_finite() && d.is_finite()) {
                continue;
            }
            for j in 0..3 {
                let diag = (col[j].0.abs() - 1.0).abs() + col[j].1;
                if !(diag < NEAR) {
                    continue;
                }
                let mut offs = col.iter().enumerate().filter(|&(i, _)| i != j).map(|(_, &(c, d))| c.abs() + d);
                let Some(err) = offs.try_fold(diag, |err, off| (off < NEAR).then_some(err + off)) else { continue };
                if best.as_ref().is_some_and(|(be, _)| *be <= err) {
                    continue;
                }
                best = Some((err, Self::to(k, j, col[j].0.signum())));
            }
        }
        best.map(|(_, a)| a)
    }

    pub(super) fn identity(&self) -> bool {
        let i: [[f64; 3]; 3] = std::array::from_fn(|a| std::array::from_fn(|b| if a == b { 1.0 } else { 0.0 }));
        self.own == i && self.frame == i
    }

    pub(super) fn seen(&self, g: &mut ink_core::graph::Graph, f: u32, rel: &Xf) -> (u32, Xf) {
        if self.identity() {
            return (f, *rel);
        }
        let (p, m) = (self.own, self.frame);
        let r = std::array::from_fn(|a| std::array::from_fn(|b| signed_perm_term(g, (0..3).flat_map(|i| (0..3).map(move |c| (m[i][a] * p[c][b], rel.r[i][c]))))));
        let t = std::array::from_fn(|a| signed_perm_term(g, (0..3).map(|i| (m[i][a], rel.t[i]))));
        (relabel(g, f, &p), Xf { r, t })
    }

    pub(super) fn back(&self, g: &mut ink_core::graph::Graph, f: u32) -> u32 {
        if self.identity() {
            return f;
        }
        let mt = std::array::from_fn(|a| std::array::from_fn(|b| self.frame[b][a]));
        relabel(g, f, &mt)
    }
}
