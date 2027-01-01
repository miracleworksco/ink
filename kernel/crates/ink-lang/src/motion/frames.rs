use super::*;
use std::collections::{HashMap, HashSet};

mod candidates;
use candidates::*;

/// The sides in a frame: what each instance placed is there, the world's point
/// read in it, and the charge the frame takes.
pub(super) type Framed = (HashMap<u32, u32>, [u32; 3], f64);

pub(super) fn exact_moving_frame(v: &mut ModelView, claim: &Claim, span: (f64, f64), tol: Option<f64>) -> Option<Framed> {
    let (Claim::Disjoint(a, b) | Claim::Clearance(a, b, _) | Claim::Touches(a, b) | Claim::Subset(a, b) | Claim::Overlaps(a, b)) = *claim else { return None };
    let over = Ctx { t_span: Some(span), ..v.ctx.clone() };
    let placements = v.doc.placements();
    let id = v.doc.identity();
    let world = moving_sides(&v.doc.g, &[a, b]);
    let mut frames: Vec<Xf> = Vec::new();
    let mut checked_xf: HashSet<Xf> = HashSet::new();
    for s in [a, b] {
        let within: HashSet<u32> = v.doc.g.reachable(&[s]).into_iter().collect();
        let mut moving_placed: Vec<(u32, Xf)> = placements.iter().filter(|(w, p)| within.contains(w) && moving(&v.doc.g, &p.at)).map(|(w, p)| (*w, p.at)).collect();
        moving_placed.sort_by_key(|(w, _)| !v.doc.placed_labels.contains_key(w));
        for (w, xf) in moving_placed {
            if frames.contains(&xf) {
                break;
            }
            if !checked_xf.insert(xf) || links_of(v, w, xf, &over).is_some_and(|ls| ls.iter().any(|l| crooked(&v.doc.g, l, &over))) {
                continue;
            }
            // A reflection can remove shared motion. Against a stationary
            // object it would instead make that object sweep in a left-handed
            // frame where the proper-turn symmetry reductions do not apply.
            let usable = match world {
                2 => xf.preserves_distances(&v.doc.g, &over),
                _ => Isometry::over(&v.doc.g, &xf.r, &xf.t, &over).is_some(),
            };
            if let Some(at) = if usable { Some(xf) } else { carrier(v, &xf, &placements, &over) } {
                frames.push(at);
                break;
            }
        }
    }
    // Prefer the slide for a partial turn or when the rotor's axis stays
    // put in the sliding frame. Even with axial travel, splitting off the
    // round shaft then leaves only its eccentric features turning.
    if let [first, second] = frames.as_slice() {
        let g = &v.doc.g;
        let turn = |xf: &Xf| motion_travel(g, xf.r.as_flattened(), &over).1;
        let prefer_slide = |slide: &Xf, rotor: &Xf, angle: f64| {
            angle < std::f64::consts::TAU
                || (0..3).all(|i| {
                    // Only relative travel across the axis makes the round seat sweep.
                    let fixed_axis = !rotor.r[i].iter().any(|&n| g.depends_on_t(n));
                    fixed_axis || slide.t[i] == rotor.t[i] || (!g.depends_on_t(slide.t[i]) && !g.depends_on_t(rotor.t[i]))
                })
        };
        let (a, b) = (turn(first), turn(second));
        if (a > 0.0 && b == 0.0 && prefer_slide(second, first, a)) || (a == 0.0 && b > 0.0 && !prefer_slide(first, second, b)) {
            frames.swap(0, 1);
        }
    }
    frames.dedup();
    if frames.is_empty() {
        return None;
    }
    let placed = placed_sides(v, &placements, [a, b], &over)?;
    frames.push(id);
    let (own, static_own) = own_reads(&v.doc, &placed);
    let empty_hints = Hints::new();
    let axle = if world == 1 { axle_frame(&mut v.doc.g, &frames[0], &over) } else { None };
    // Normally avoid setting more sides in motion. What stands still in the
    // world (a box, an assembly's fixed parts) would
    // sweep with t there, and a box search reads two shapes sweeping together as each
    // sweeping the whole span on its own, so a gap between them closes only once t
    // is cut finer than the gap.
    let mut best: Option<(_, usize, bool)> = None;
    for (i, fa) in frames.into_iter().chain(axle).enumerate() {
        if static_own && wide_turn(&v.doc.g, &fa, &over) {
            continue;
        }
        let rels = relative(v, fa, &placed, &empty_hints, &over);
        let axes_map = axes_of_rels(&v.doc.g, &rels, &over);
        let may = !own && read_by_axes(&v.doc.g, &rels, &axes_map);
        if i > 0 && !may && Some(fa) != axle {
            continue;
        }
        let (m, split_hit) = in_frame(v, claim, fa, rels, &axes_map, &empty_hints, span, tol, &over, false);
        // In the axle frame only the eccentric features still turn. Prefer
        // this split even though both sides may still read time.
        if Some(fa) == axle {
            if split_hit && m.2 == 0.0 {
                return Some(m);
            }
            continue;
        }
        let g = &mut v.doc.g;
        let mapped = [g.replace(a, &m.0), g.replace(b, &m.0)];
        let moving = moving_sides(g, &mapped);
        if may && moving == 0 {
            return Some(m);
        }
        let useful = fa != id || split_hit;
        if useful && moving <= world && best.as_ref().is_none_or(|(_, bm, bs)| moving < *bm || (moving == *bm && split_hit && !*bs)) {
            best = Some((m, moving, split_hit));
        }
    }
    best.map(|(m, _, _)| m)
}

/// Where what is placed by `xf` stands still, by the placement of something else that is a true turn and move: a tie round a wire
/// is put on the arm it rides by numbers, whose rounding makes its own no such frame.
fn carrier(v: &mut ModelView, xf: &Xf, placements: &[(u32, crate::Placed)], over: &Ctx) -> Option<Xf> {
    let mut asked: HashSet<Xf> = HashSet::from([*xf]);
    placements.iter().map(|(_, p)| p.at).find(|at| {
        moving(&v.doc.g, at) && asked.insert(*at) && Isometry::over(&v.doc.g, &at.r, &at.t, over).is_some() && {
            let (Xf { r, t }, _) = relative_pose(&mut v.doc.g, *at, *xf);
            let entries: Vec<u32> = r.iter().flatten().copied().chain(t).collect();
            ink_kernel::rigid::simplified(&mut v.doc.g, &entries, over).is_some_and(|e| !e.iter().any(|&n| v.doc.g.depends_on_t(n)))
        }
    })
}

/// Follow the translation without wrapping a stationary neighbour around
/// the axle. Two proper rotations with the same third column differ by a
/// local z turn. The initial orientation only chooses a basis. The search
/// still proves the relative motion and each invariant over the whole span.
fn axle_frame(g: &mut ink_core::graph::Graph, xf: &Xf, over: &Ctx) -> Option<Xf> {
    let slides = xf.t.iter().any(|&n| g.depends_on_t(n));
    let turns = xf.r.as_flattened().iter().any(|&n| g.depends_on_t(n));
    if !slides || !turns || xf.r.iter().any(|row| g.depends_on_t(row[2])) {
        return None;
    }
    let t = g.constant(over.t_span?.0);
    let r = xf.r.map(|[x, y, z]| [g.subst(x, &[(Var::T, t)]), g.subst(y, &[(Var::T, t)]), z]);
    Isometry::over(g, &r, &xf.t, over)?;
    Some(Xf { r, t: xf.t })
}

pub(super) fn moving_frame(v: &mut ModelView, claim: &Claim, span: (f64, f64), tol: Option<f64>) -> Option<Framed> {
    let (Claim::Disjoint(a, b) | Claim::Clearance(a, b, _) | Claim::Touches(a, b) | Claim::Subset(a, b) | Claim::Overlaps(a, b)) = *claim else { return None };
    let over = Ctx { t_span: Some(span), ..v.ctx.clone() };
    let placements = v.doc.placements();
    // A side standing as itself is placed at the identity, which never moves.
    let placed = placed_sides(v, &placements, [a, b], &over)?;
    let mut candidates = candidate_frames(v, [a, b], &placements, span, &over);
    let identity = v.doc.identity();
    if !candidates.iter().any(|(fa, _, _)| *fa == identity) {
        candidates.push((identity, HashMap::new(), false));
    }
    let (own, static_own) = own_reads(&v.doc, &placed);
    let world_score = motion_travel(&v.doc.g, &[a, b], &over);
    let mut best: Option<(Framed, (usize, f64))> = None;
    for (i, (fa, hints, exact_full)) in candidates.into_iter().enumerate() {
        if static_own && wide_turn(&v.doc.g, &fa, &over) {
            continue;
        }
        let rels = relative(v, fa, &placed, &hints, &over);
        let axes_map = axes_of_rels(&v.doc.g, &rels, &over);
        let exact_may = !own && read_by_axes(&v.doc.g, &rels, &axes_map);
        let near_may = !own
            && tol.is_some()
            && rels
                .iter()
                .any(|(_, _, rel, _)| rel.as_ref().is_some_and(|rel| moving(&v.doc.g, rel) && (Axes::near(v, rel, span).is_some() || !hints.is_empty() || fa != identity)));
        if (i > 0 || !exact_full) && !exact_may && !near_may {
            continue;
        }
        let (m, _) = in_frame(v, claim, fa, rels, &axes_map, &hints, span, tol, &over, true);
        let g = &mut v.doc.g;
        let mapped = [g.replace(a, &m.0), g.replace(b, &m.0)];
        let score = motion_travel(g, &mapped, &over);
        let still = score.0 == 0;
        if still && m.2 == 0.0 {
            return Some(m);
        }
        let improves_world = score.0 < world_score.0 || (score.0 == world_score.0 && score.1.is_finite() && score.1 < 0.9 * world_score.1);
        if !exact_full && !improves_world {
            continue;
        }
        let better = match &best {
            None => true,
            Some((bm, bs)) => {
                let b_still = bs.0 == 0;
                if still != b_still {
                    still
                } else if still {
                    m.2 < bm.2
                } else if score.1.is_finite() && score.1 < 0.5 * bs.1 {
                    true
                } else if bs.1.is_finite() && bs.1 < 0.5 * score.1 {
                    false
                } else if score.0 != bs.0 {
                    score.0 < bs.0
                } else if (m.2 == 0.0) != (bm.2 == 0.0) {
                    m.2 == 0.0
                } else {
                    m.2 < bm.2
                }
            }
        };
        if better {
            best = Some((m, score));
        }
    }
    best.map(|(m, _)| m)
}

/// An instance's links, where it is the one item of its label and they compose to
/// its placement, each finite over the span.
fn links_of(v: &mut ModelView, w: u32, at: Xf, over: &Ctx) -> Option<Vec<crate::Link>> {
    let label = v.doc.placed_labels.get(&w)?.clone();
    let items = v.doc.items(&label).ok()?;
    if items.len() != 1 {
        return None;
    }
    let links = items[0].links.clone();
    let id = v.doc.identity();
    let composed = !links.is_empty()
        && links.iter().all(|l| ink_kernel::rigid::finite_over(&v.doc.g, l.at.r.iter().flatten().chain(&l.at.t), over))
        && links.iter().fold(id, |x, l| v.doc.compose(&l.at, &x)) == at;
    composed.then_some(links)
}

/// A link standing still that is no isometry, or a joint's anchor that is none.
fn crooked(g: &ink_core::graph::Graph, l: &crate::Link, over: &Ctx) -> bool {
    (!moving(g, &l.at) && !l.at.preserves_distances(g, over)) || l.joint.as_ref().is_some_and(|j| !moving(g, &j.anchor) && !j.anchor.preserves_distances(g, over))
}

/// The instances the sides read placed (shape and placement, and the instance),
/// each side no instance of which is read standing as itself where it reads space.
/// None where a placement has no finite bounds over the span.
fn placed_sides(v: &mut ModelView, placements: &[(u32, crate::Placed)], sides: [u32; 2], over: &Ctx) -> Option<Vec<((u32, Xf), u32)>> {
    let read: HashSet<u32> = v.doc.g.reachable(&sides).into_iter().collect();
    let mut placed: Vec<((u32, Xf), u32)> = placements.iter().filter(|(w, _)| read.contains(w)).map(|(w, p)| ((p.shape, p.at), *w)).collect();
    if !placed.iter().all(|((_, xf), _)| ink_kernel::rigid::finite_over(&v.doc.g, xf.r.iter().flatten().chain(&xf.t), over)) {
        return None;
    }
    if !placed.iter().any(|((_, xf), _)| moving(&v.doc.g, xf)) {
        return None;
    }
    let id = v.doc.identity();
    let g = &v.doc.g;
    for s in sides {
        let within: HashSet<u32> = g.reachable(&[s]).into_iter().collect();
        if !placed.iter().any(|(_, w)| within.contains(w)) && g.depends_on_spatial(s) {
            placed.push(((s, id), s));
        }
    }
    Some(placed)
}

/// Whether a shape placed reads t of its own, and whether one placed still does: but a wire, that is drawn anew in any frame.
fn own_reads(doc: &crate::Doc, placed: &[((u32, Xf), u32)]) -> (bool, bool) {
    let g = &doc.g;
    (placed.iter().any(|((f, _), _)| g.depends_on_t(*f)), placed.iter().any(|((f, xf), _)| g.depends_on_t(*f) && !moving(g, xf) && doc.wires_in(&[*f]).is_empty()))
}

/// A frame whose turn sweeps over a quarter of its range across the span.
fn wide_turn(g: &ink_core::graph::Graph, xf: &Xf, over: &Ctx) -> bool {
    xf.r.iter().flatten().any(|&n| {
        g.depends_on_t(n) && {
            let iv = ink_core::eval::eval_interval_scope(&Tape::new(g, n), over, [interval::I::point(0.0); 3], None);
            !(iv.hi - iv.lo <= 0.25)
        }
    })
}

/// Every placement relative to the frame that moves is read through axes.
fn read_by_axes(g: &ink_core::graph::Graph, rels: &[Rel], axes_map: &HashMap<Xf, Option<Axes>>) -> bool {
    rels.iter().all(|(_, _, rel, _)| rel.as_ref().is_none_or(|rel| !moving(g, rel) || axes_map.get(rel).copied().flatten().is_some()))
}

fn axes_of_rels(g: &ink_core::graph::Graph, rels: &[Rel], over: &Ctx) -> HashMap<Xf, Option<Axes>> {
    let mut map = HashMap::new();
    for (_, _, rel, _) in rels {
        if let Some(rel) = rel.filter(|r| moving(g, r)) {
            map.entry(rel).or_insert_with(|| Axes::of(g, &rel, over));
        }
    }
    map
}

fn moving_sides(g: &ink_core::graph::Graph, roots: &[u32]) -> usize {
    roots.iter().filter(|&&r| g.depends_on_t(r)).count()
}

fn motion_travel(g: &ink_core::graph::Graph, roots: &[u32], over: &Ctx) -> (usize, f64) {
    let moving_sides = moving_sides(g, roots);
    if moving_sides == 0 {
        return (0, 0.0);
    }
    let mut angles = HashSet::new();
    for n in g.reachable(roots) {
        if let Node::Un(UnOp::Sin | UnOp::Cos, a) = g.nodes[n as usize]
            && g.depends_on_t(a)
        {
            angles.insert(a);
        }
    }
    let travel: f64 = angles
        .into_iter()
        .map(|a| {
            let iv = ink_core::eval::eval_interval(&Tape::new(g, a), over, [interval::I::point(0.0); 3], None);
            if iv.lo.is_finite() && iv.hi.is_finite() { (iv.hi - iv.lo).max(0.0) } else { f64::INFINITY }
        })
        .sum();
    (moving_sides, travel)
}

type Rel = (u32, u32, Option<Xf>, Option<[u32; 3]>);

fn dot(g: &mut ink_core::graph::Graph, u: [u32; 3], w: [u32; 3]) -> u32 {
    let p: Vec<u32> = (0..3).map(|k| g.bin_real(BinOp::Mul, u[k], w[k])).collect();
    let s = g.bin_real(BinOp::Add, p[0], p[1]);
    g.bin_real(BinOp::Add, s, p[2])
}

fn col(m: &[[u32; 3]; 3], j: usize) -> [u32; 3] {
    [m[0][j], m[1][j], m[2][j]]
}

pub(super) fn relative_pose(g: &mut ink_core::graph::Graph, fa: Xf, xf: Xf) -> (Xf, [u32; 3]) {
    let d: [u32; 3] = std::array::from_fn(|k| g.bin_real(BinOp::Sub, xf.t[k], fa.t[k]));
    let r: [[u32; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|j| dot(g, col(&fa.r, i), col(&xf.r, j))));
    let t: [u32; 3] = std::array::from_fn(|i| dot(g, col(&fa.r, i), d));
    (Xf { r, t }, d)
}

fn relative(v: &mut ModelView, fa: Xf, placed: &[((u32, Xf), u32)], hints: &Hints, over: &Ctx) -> Vec<Rel> {
    let over = over.clone();
    let identity = v.doc.identity();
    let mut rels: Vec<Rel> = Vec::with_capacity(placed.len());
    for &((f, xf), w) in placed {
        if xf == fa {
            rels.push((w, f, None, None));
            continue;
        }
        if fa == identity {
            rels.push((w, f, Some(xf), None));
            continue;
        }
        if let Some(&(below, true)) = hints.get(&w) {
            let rel = if below == identity { None } else { Some(below) };
            rels.push((w, f, rel, None));
            continue;
        }
        let g = &mut v.doc.g;
        let (Xf { r, t }, d) = relative_pose(g, fa, xf);
        let is_projected = hints.values().any(|&(_, exact)| !exact);
        let rel = if is_projected {
            Xf { r, t }
        } else {
            let entries: Vec<u32> = r.iter().flatten().copied().chain(t).collect();
            match ink_kernel::rigid::simplified(g, &entries, &over) {
                Some(e) => Xf { r: std::array::from_fn(|i| std::array::from_fn(|j| e[3 * i + j])), t: [e[9], e[10], e[11]] },
                None => Xf { r, t },
            }
        };
        let own = xf.r.iter().flatten().chain(&d).all(|&n| fixed(g, n, &over)).then(|| {
            let zero = g.constant(0.0);
            std::array::from_fn(|i| {
                let s = dot(g, col(&xf.r, i), d);
                g.bin_real(BinOp::Sub, zero, s)
            })
        });
        rels.push((w, f, Some(rel), own));
    }
    rels
}

/// A number throughout the span: a constant, or one enclosed as one.
fn fixed(g: &ink_core::graph::Graph, n: u32, over: &Ctx) -> bool {
    g.enclosed_constant(n).is_some() || ink_kernel::rigid::constant_over(g, n, over).is_some()
}

fn moving(g: &ink_core::graph::Graph, xf: &Xf) -> bool {
    xf.r.iter().flatten().chain(&xf.t).any(|&n| g.depends_on_t(n))
}

// Internal frame-rewriting helper taking precomputed relative placements, axes, hints, and tolerance.
#[allow(clippy::too_many_arguments)]
fn in_frame(
    v: &mut ModelView,
    claim: &Claim,
    fa: Xf,
    rels: Vec<Rel>,
    axes_map: &HashMap<Xf, Option<Axes>>,
    hints: &Hints,
    span: (f64, f64),
    tol: Option<f64>,
    over: &Ctx,
    allow_near: bool,
) -> ((HashMap<u32, u32>, [u32; 3], f64), bool) {
    let over = over.clone();
    let moves = |v: &ModelView, xf: &Xf| moving(&v.doc.g, xf);
    let about_z = |v: &ModelView, rel: &Xf| Isometry::over(&v.doc.g, &rel.r, &rel.t, &over).filter(|_| ink_kernel::rigid::constant_over(&v.doc.g, rel.r[2][2], &over) == Some(1.0));
    // A wire is drawn anew where it is seen from, and takes no part in what follows.
    let mut map: HashMap<u32, u32> = HashMap::new();
    for (w, f, rel, _) in &rels {
        if let Some(rel) = rel.filter(|rel| moves(v, rel))
            && let Some(wire) = v.doc.wire_seen(*f, &rel, &over)
        {
            map.insert(*w, wire);
        }
    }
    let rels: Vec<Rel> = rels.into_iter().filter(|r| !map.contains_key(&r.0)).collect();
    // One beside what is placed, in what a contact leaves of the two, stands as the world does.
    let id = v.doc.identity();
    let (world, _) = relative_pose(&mut v.doc.g, fa, id);
    if moves(v, &world) {
        let read = v.doc.claim_roots(claim);
        for w in v.doc.wires_in(&read) {
            if let (false, Some(wire)) = (map.contains_key(&w), v.doc.wire_seen(w, &world, &over)) {
                map.insert(w, wire);
            }
        }
    }
    let mut seen: HashMap<u32, (Axes, u32, Xf, Xf)> = HashMap::new();
    for (w, f, rel, _) in &rels {
        let Some(rel) = rel.filter(|rel| moves(v, rel)) else { continue };
        let Some(axes) = axes_map.get(&rel).copied().flatten() else { continue };
        let (f, rel) = axes.seen(&mut v.doc.g, *f, &rel);
        if let Some(turn) = about_z(v, &rel) {
            seen.insert(*w, (axes, f, rel, Xf { r: *turn.r(), t: *turn.t() }));
        }
    }
    let exact: HashMap<u32, [u32; 3]> = rels
        .iter()
        .filter_map(|(w, _, rel, own)| {
            let rel = rel.as_ref().filter(|rel| moving(&v.doc.g, rel))?;
            let unfixed = !rel.t.iter().all(|&n| fixed(&v.doc.g, n, &over));
            own.filter(|_| unfixed).map(|k| (*w, k))
        })
        .collect();
    let mut pivots: HashMap<u32, Pivot> = HashMap::new();
    for (w, (_, f, rel, _)) in &seen {
        if !exact.contains_key(w)
            && !rel.t.iter().all(|&n| fixed(&v.doc.g, n, &over))
            && let Some(p) = tol.and_then(|tol| pivot(v, *f, rel, span, tol))
        {
            pivots.insert(*w, p);
        }
    }
    let mut near_turns: HashMap<u32, (Axes, u32, NearTurn)> = HashMap::new();
    let mut near_statics: HashMap<u32, (u32, Xf, f64)> = HashMap::new();
    if allow_near && let Some(tol) = tol.filter(|&t| t > 0.0 && t.is_finite()) {
        let mut static_cache: HashMap<(u32, Xf), Option<(Xf, f64)>> = HashMap::new();
        let mut turn_cache: HashMap<(u32, Xf, Option<Xf>), Option<(Axes, u32, NearTurn)>> = HashMap::new();
        for &(w, f, rel, _) in &rels {
            let Some(rel) = rel.filter(|rel| moves(v, rel)) else { continue };
            if exact.contains_key(&w) || seen.contains_key(&w) {
                continue;
            }
            if let Some((ideal, delta)) = *static_cache.entry((f, rel)).or_insert_with(|| near_static(v, f, &rel, span, &over, tol)) {
                near_statics.insert(w, (f, ideal, delta));
                continue;
            }
            let hint_xf = hints.get(&w).map(|(h, _)| *h);
            let found = turn_cache
                .entry((f, rel, hint_xf))
                .or_insert_with(|| {
                    let try_turn = |v: &mut ModelView, orig_f: u32, rel: &Xf, hint: Option<&Xf>| -> Option<(Axes, u32, NearTurn)> {
                        let axes = Axes::near(v, rel, span)?;
                        let (f_seen, rel_seen) = axes.seen(&mut v.doc.g, orig_f, rel);
                        let hint_r = hint.map(|h| {
                            let zero = v.doc.g.constant(0.0);
                            axes.seen(&mut v.doc.g, zero, h).1.r
                        });
                        let nt = near_turn_about_z(v, orig_f, &axes.own, f_seen, &rel_seen, hint_r.as_ref(), span, &over, tol)?;
                        Some((axes, f_seen, nt))
                    };
                    let mut res = try_turn(v, f, &rel, hint_xf.as_ref());
                    if res.is_none()
                        && let Some(inner) = v.doc.placement_of(f)
                        && !moving(&v.doc.g, &inner.at)
                        && inner.at.t.iter().all(|&n| v.doc.g.constant_value(n) == Some(0.0))
                        && v.doc.warped(inner.shape, &inner.at) == f
                    {
                        let rel_inner = v.doc.compose(&inner.at, &rel);
                        let hint_inner = hint_xf.as_ref().map(|h| v.doc.compose(&inner.at, h));
                        res = try_turn(v, inner.shape, &rel_inner, hint_inner.as_ref());
                    }
                    res
                })
                .clone();
            if let Some(found) = found {
                near_turns.insert(w, found);
            }
        }
    }
    let charge = match pivots.is_empty() && near_turns.is_empty() && near_statics.is_empty() {
        true => 0.0,
        false => {
            let mut moved: HashMap<u32, f64> = pivots.iter().map(|(w, p)| (*w, p.delta)).collect();
            for (w, (_, _, nt)) in &near_turns {
                moved.insert(*w, nt.delta);
            }
            for (w, (_, _, d)) in &near_statics {
                moved.insert(*w, *d);
            }
            match self::charge(&v.doc.g, claim, &moved) {
                Some(c) if tol.is_none_or(|t| c < t) => c,
                _ => {
                    pivots.clear();
                    near_turns.clear();
                    near_statics.clear();
                    0.0
                }
            }
        }
    };
    // Keep `c - l` as an exact real expression (`Graph::real`) rather than folding to float.
    let pivot_shift = |g: &mut ink_core::graph::Graph, c: [f64; 3], l: [u32; 2]| -> [u32; 3] {
        std::array::from_fn(|k| {
            let ck = g.constant(c[k]);
            if k < 2 {
                let ck = g.real(ck);
                g.sub(ck, l[k])
            } else {
                ck
            }
        })
    };
    let mut split_hit = false;
    for (w, f, rel, _) in rels {
        let to = match rel {
            None => f,
            Some(rel) if exact.contains_key(&w) => about_own(v, f, &rel, exact[&w], seen.get(&w).is_some_and(|s| s.0.identity())),
            Some(_) if near_statics.contains_key(&w) => {
                let (nf, ideal, _) = near_statics[&w];
                v.doc.warped(nf, &ideal)
            }
            Some(_) if near_turns.contains_key(&w) => {
                let (axes, f_seen, nt) = &near_turns[&w];
                let l = [v.doc.g.constant(nt.l[0]), v.doc.g.constant(nt.l[1])];
                let moved = pivot_shift(&mut v.doc.g, nt.c, l);
                let placed = split_about(v, *f_seen, &nt.ideal, nt.l, moved).inspect(|_| split_hit = true).unwrap_or_else(|| v.doc.warped(*f_seen, &nt.ideal));
                axes.back(&mut v.doc.g, placed)
            }
            Some(rel) => match (seen.get(&w).cloned(), pivots.get(&w)) {
                (Some((axes, f, rel, _)), Some(p)) => {
                    let g = &mut v.doc.g;
                    let l = [g.constant(p.l[0]), g.constant(p.l[1])];
                    let t: [u32; 3] = std::array::from_fn(|k| {
                        let (a, b) = (g.bin_real(BinOp::Mul, rel.r[k][0], l[0]), g.bin_real(BinOp::Mul, rel.r[k][1], l[1]));
                        let rl = g.bin_real(BinOp::Add, a, b);
                        let c = g.constant(p.c[k]);
                        g.bin_real(BinOp::Sub, c, rl)
                    });
                    let turn = Xf { r: rel.r, t };
                    let moved = pivot_shift(g, p.c, l);
                    let placed = split_about(v, f, &turn, p.l, moved).inspect(|_| split_hit = true).unwrap_or_else(|| v.doc.warped(f, &turn));
                    axes.back(&mut v.doc.g, placed)
                }
                (Some((axes, seen_f, _, turn)), None) => match split_about(v, seen_f, &turn, [0.0; 2], turn.t) {
                    Some(placed) => {
                        if charge == 0.0 && turn.t.iter().all(|&n| !v.doc.g.depends_on_t(n)) {
                            split_hit = true;
                        }
                        axes.back(&mut v.doc.g, placed)
                    }
                    None => v.doc.warped(f, &rel),
                },
                (None, _) => v.doc.warped(f, &rel),
            },
        };
        map.insert(w, to);
    }
    let g = &mut v.doc.g;
    let p = [Var::X, Var::Y, Var::Z].map(|x| g.var(x));
    let world: [u32; 3] = std::array::from_fn(|i| {
        let terms: Vec<u32> = (0..3).map(|k| g.mul(fa.r[i][k], p[k])).collect();
        let s = g.add(terms[0], terms[1]);
        let s = g.add(s, terms[2]);
        g.add(s, fa.t[i])
    });
    for i in 0..3 {
        map.entry(p[i]).or_insert(world[i]);
    }
    ((map, world, charge), split_hit)
}

/// Put a ranged placement's axis along z before reusing the same exact
/// radial split as for a time-driven joint.
pub(crate) fn split_turn(v: &mut ModelView, f: u32, rel: &Xf) -> Option<u32> {
    let axes = Axes::of(&v.doc.g, rel, &v.ctx)?;
    let (f, turn) = axes.seen(&mut v.doc.g, f, rel);
    Isometry::over(&v.doc.g, &turn.r, &turn.t, &v.ctx)?;
    if ink_kernel::rigid::constant_over(&v.doc.g, turn.r[2][2], &v.ctx) != Some(1.0) {
        return None;
    }
    // Keep the original parameters. Substituting constants here could
    // fold a new fraction before applying the moving coordinate map.
    let placed = split_field(v, f, &turn, [0.0; 2], turn.t)?;
    Some(axes.back(&mut v.doc.g, placed))
}
