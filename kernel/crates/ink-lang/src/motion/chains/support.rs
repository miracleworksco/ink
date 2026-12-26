//! Look for a plane between a rolling link and its support. In the support's frame the floor may
//! have holes and raised sides. Only the strip the link can reach has to be flat.
use super::*;
use ink_core::eval::{Inputs, eval_interval, eval_interval_scope_every};
use ink_core::interval::{add_o, dot_o, mag, sub_o};

type Cell = [I; 3];

// Search limits only. Exhausting any of them leaves the pair to the ordinary proof.
const TIME_CELLS: usize = 8192;
const SHAPE_CELLS: usize = 2048;
const HALVINGS: u32 = 32;

pub(in crate::motion) fn supported(v: &mut ModelView, claim: &Claim, span: (f64, f64), tol: f64) -> Option<Check> {
    if !(tol >= 0.0 && tol.is_finite()) {
        return None;
    }
    let (a, b, zone) = match *claim {
        Claim::Disjoint(a, b) => (a, b, None),
        Claim::Subset(both, z) => {
            let Node::Bin(BinOp::Max, a, b) = v.doc.g.nodes[both as usize] else { return None };
            (a, b, Some(z))
        }
        _ => return None,
    };
    // A name selects the search. The placed fields, including every allowance, supply its proof.
    let link = |n| v.doc.placed_labels.get(&n).is_some_and(|s| s.rsplit_once("/link-").is_some_and(|(path, _)| chain_at(&v.doc, path).is_some()));
    let (l, s) = match (link(a), link(b)) {
        (true, false) => (a, b),
        (false, true) => (b, a),
        _ => return None,
    };
    let id = v.doc.identity();
    let placed = |n| v.doc.placement_of(n).unwrap_or(crate::Placed { shape: n, at: id });
    let (part, base) = (v.doc.placement_of(l)?, placed(s));
    let roots = claim.fields();
    let g = &v.doc.g;
    if !v.ctx.p_spans.is_empty()
        || !v.doc.solves_read(&roots).is_empty()
        || roots.iter().any(|&n| g.motion_reads(n).iter().any(|m| !matches!(m, MotionRead::Param(_))))
        || [part, base].iter().any(|p| g.depends_on_t(p.shape) || g.motion_sensitive_fractions(&[p.shape]) || p.at.motion_sensitive_fractions(&v.doc))
    {
        return None;
    }
    let zone = if let Some(z) = zone {
        let zone = placed(z);
        if zone.at != base.at || g.depends_on_t(zone.shape) || g.motion_sensitive_fractions(&[zone.shape]) {
            return None;
        }
        Some(Tape::new(&v.doc.g, zone.shape))
    } else {
        None
    };
    over_bands(v, &roots, |v, _| {
        let ctx = Ctx { t_span: Some(span), ..v.ctx.clone() };
        // The obstacle field reads Bᵀ(x - t), exactly the coordinates used here. Only
        // the link needs an inverse. The length of each column of B bounds how
        // far a ball projects along that coordinate, even for a rounded frame.
        let g = &v.doc.g;
        let read = base.at.entries();
        if !part.at.preserves_distances(g, &ctx) || read.iter().any(|&n| g.depends_on_spatial(n)) || !ink_kernel::rigid::finite_over(g, read.iter(), &ctx) {
            return None;
        }
        let skew = ink_kernel::rigid::turn_bounds(g, &base.at.r, &ctx)?.skew;
        if skew >= 1. || !v.whole(part.shape) {
            return None;
        }
        // 1 - skew <= sqrt(1 - skew). Round the allowance down.
        let tol = interval::mul_o(I::point(tol), sub_o(I::point(1.), I::point(skew))).lo.max(0.);
        let (lo, hi, _) = v.bounds_checked(part.shape).ok()??;
        let body = std::array::from_fn(|i| I::new(lo[i], hi[i]));
        let pose = frames::relative_pose(&mut v.doc.g, base.at, part.at).0;
        let path = Tape::from_roots(&v.doc.g, &pose.entries());
        let other = Tape::new(&v.doc.g, base.shape);
        let shape = Tape::new(&v.doc.g, part.shape);
        let mut c = proven(span, "the swept link stays clear of the support outside any allowed contact throughout the move");
        if !separate(&path, &shape, &other, zone.as_ref(), &ctx, body, span, tol)? {
            c.held = Some(claims::Held::ToAccuracy { near: None });
            c.note = Some("the link stays on its side of the supporting plane to the requested accuracy throughout the move");
        }
        Some(c)
    })
}

// Bound the highest point (in the chosen direction) by cutting off only
// whole slabs. A loose bound can cost more splits but never rules out a hit.
fn cap(axis: I, up: bool, tol: f64, mut discard: impl FnMut(I) -> bool) -> f64 {
    let sign = |x: I| if up { x } else { -x };
    let mut search = sign(axis);
    for _ in 0..40 {
        let mid = search.mid();
        if discard(sign(I::new(mid, search.hi))) {
            search.hi = mid
        } else {
            search.lo = mid
        }
        if search.hi - search.lo <= tol * 0.125 {
            break;
        }
    }
    search.hi
}

/// Some(true) for outright separation, Some(false) when it needed the requested accuracy.
fn separate(path: &Tape, shape: &Tape, other: &Tape, zone: Option<&Tape>, ctx: &Ctx, mut body: Cell, span: (f64, f64), tol: f64) -> Option<bool> {
    let slots = path.output_ids();
    let rows = |at: &dyn Fn(usize) -> I| std::array::from_fn::<_, 3, _>(|i| (std::array::from_fn(|j| at(3 * i + j)), at(9 + i)));
    let pose = |s| {
        let ctx = Ctx { t: ink_core::eval::span_mid(s), t_span: Some(s), ..ctx.clone() };
        let w = interval::add_up(s.1, -ctx.t).max(interval::add_up(ctx.t, -s.0));
        let inputs = Inputs::of([path], &ctx);
        let rolling = zone.is_some() && inputs.t && inputs.params.is_empty();
        let values = eval_interval_scope_every(path, &ctx, &inputs, [I::point(0.); 3], rolling);
        let at = rows(&|k| values.v[slots[k]]);
        // When a link rolls about one hinge, its turn and shift cancel there.
        // For fixed rates each point's height is linear in the time offset.
        // Bound both ends with all possible rates, or use plain intervals at jumps.
        let ends = (rolling && slots.iter().all(|&i| values.rate(i, 1, 0).is_finite())).then(|| {
            [-w, w].map(|d| {
                rows(&|k| {
                    let i = slots[k];
                    add_o(values.m[i], interval::mul_o(I::point(d), values.rate(i, 1, 0)))
                })
            })
        });
        (at, ends)
    };
    // A contact zone can be only a fraction wider than a link. Tighten its
    // local box first so a rounding in the box does not put it over the edge.
    if zone.is_some() {
        for k in 0..3 {
            for up in [true, false] {
                let mut strip = body;
                let edge = cap(body[k], up, tol, |x| {
                    strip[k] = x;
                    eval_interval(shape, ctx, strip, None).none_inside()
                });
                if up { body[k].hi = edge } else { body[k].lo = -edge }
            }
        }
    }
    let swept = |p: [(Cell, I); 3]| p.map(|(row, t)| add_o(t, dot_o(&row, &body)));
    let sweep = swept(pose(span).0);
    if !sweep.into_iter().all(I::is_finite) {
        return None;
    }
    if eval_interval(other, ctx, sweep, None).clear_of_surface() {
        return Some(true);
    }
    for k in 0..3 {
        'side: for up in [true, false] {
            let sign = |x: I| if up { x } else { -x };
            let mut strip = sweep;
            let face = cap(sweep[k], up, tol, |x| {
                strip[k] = x;
                eval_interval(other, ctx, strip, None).clear_of_surface()
            });
            if face == sign(sweep[k]).hi {
                continue;
            }
            let mut todo = vec![(span, 0)];
            let mut exact = true;
            let mut work = 0;
            while let Some((s, depth)) = todo.pop() {
                if ink_kernel::stop::reached() {
                    return None;
                }
                work += 1;
                if work > TIME_CELLS {
                    continue 'side;
                }
                let (at, ends) = pose(s);
                let clear = |limit, radius| {
                    let side = |(r, t): (Cell, I)| {
                        let row = r.map(sign);
                        let d = add_o(sub_o(sign(t), I::point(limit)), I::point(radius));
                        let mut left = SHAPE_CELLS;
                        add_o(d, dot_o(&row, &body)).lo >= 0. || above(shape, ctx, body, row, d, &mut left, 0)
                    };
                    ends.map_or_else(|| side(at[k]), |ends| ends.into_iter().all(|end| side(end[k])))
                };
                // Keep an outright proof when even the rolling ends clear the face.
                if exact && clear(face, 0.) {
                    continue;
                }
                // A violation would contain a ball. Its centre sits at least one
                // projected radius below the support's face. Discard only slabs
                // proven strictly inside the zone over this interval's full width.
                let mut limit = face;
                if let Some(z) = zone {
                    limit = sub_o(I::point(face), I::point(tol)).hi;
                    let mut strip = swept(at);
                    if !strip.into_iter().all(I::is_finite) {
                        return None;
                    }
                    let low = sign(strip[k]).lo;
                    if low < limit {
                        limit = cap(sign(I::new(low, limit)), up, tol, |x| {
                            strip[k] = x;
                            eval_interval(z, ctx, strip, None).all_inside()
                        });
                    }
                }
                // The centre also sits a radius above the link's lowest point.
                if clear(limit, tol) {
                    exact &= tol == 0.;
                    continue;
                }
                let m = s.0.midpoint(s.1);
                if !(s.0 < m && m < s.1) || depth == HALVINGS {
                    continue 'side;
                }
                todo.extend([((s.0, m), depth + 1), ((m, s.1), depth + 1)]);
            }
            return Some(exact);
        }
    }
    None
}

// Clip the local cell to the part that might pass through the plane. On a rounding at
// the end of a link the corner of its box may cross even when the material does not.
fn above(shape: &Tape, ctx: &Ctx, mut cell: Cell, row: Cell, d: I, budget: &mut usize, depth: u32) -> bool {
    if *budget == 0 || depth == HALVINGS || ink_kernel::stop::reached() {
        return false;
    }
    *budget -= 1;
    for i in 0..3 {
        if row[i].contains(0.) {
            continue;
        }
        let mut rest = row;
        rest[i] = I::point(0.);
        let cut = interval::div_o(-add_o(d, dot_o(&rest, &cell)), row[i]);
        if row[i].lo > 0. {
            cell[i].hi = cell[i].hi.min(cut.hi)
        } else {
            cell[i].lo = cell[i].lo.max(cut.lo)
        }
        if cell[i].lo > cell[i].hi {
            return true;
        }
    }
    let f = eval_interval(shape, ctx, cell, None);
    if f.none_inside() {
        return true;
    }
    if f.all_inside() {
        return false;
    }
    let width = |i: usize| (cell[i].hi - cell[i].lo) * mag(row[i]);
    let k = (0..3).max_by(|&i, &j| width(i).total_cmp(&width(j))).unwrap();
    let mid = cell[k].mid();
    if !(cell[k].lo < mid && mid < cell[k].hi) {
        return false;
    }
    let mut left = cell;
    left[k].hi = mid;
    cell[k].lo = mid;
    above(shape, ctx, left, row, d, budget, depth + 1) && above(shape, ctx, cell, row, d, budget, depth + 1)
}
