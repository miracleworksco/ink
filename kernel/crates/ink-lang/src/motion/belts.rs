//! Two ways to cover a moving belt. For contact, keep all angles of the
//! wheel outside the declared zone. For tooth probes, follow the actual
//! phase of each wheel and the belt separately.
use super::*;
use crate::Placed;
use ink_core::eval::{eval_interval, eval_interval_clamped, eval_interval_scope};
use ink_core::interval::{I, add_o, mul_o, sub_o};
use ink_core::tape::Op;

mod probes;

type Box3 = [I; 3];
const ORIGIN: Box3 = [I { lo: 0., hi: 0. }; 3];

pub(super) fn clear(v: &mut ModelView, claim: &Claim, span: (f64, f64)) -> Option<Check> {
    let Claim::Subset(a, b) = *claim else { return None };
    let note = if let Node::Bin(BinOp::Max, i, j) = v.doc.g.nodes[a as usize] {
        let at = v.doc.identity();
        let placed = |n: u32| v.doc.placement_of(n).unwrap_or(Placed { shape: n, at });
        let (p, q, z) = (placed(i), placed(j), placed(b));
        // The wheel stands still in its own frame, turning or not; the belt's shape is what moves.
        let g = &v.doc.g;
        let (wheel, belt) = match (g.depends_on_t(p.shape), g.depends_on_t(q.shape)) {
            (false, true) => (p, q),
            (true, false) => (q, p),
            _ => return None,
        };
        // Frames, the zone's symmetry and the cover are each shown over every band the claim ranges.
        over_bands(v, &[a, b], |v, _| {
            let zone = zone_about(v, wheel, z, span)?;
            if v.doc.g.depends_on_t(zone.shape) || !supported(v, [a, b], [wheel, belt, z, zone]) {
                return None;
            }
            contacts(v, wheel, belt, zone.shape, span)
        })?;
        "covered the moving belt outside the permitted contact band at every pulley angle"
    } else {
        probes::check(v, a, b, span)?;
        "covered each probe throughout the drive in the coordinates of the moving material and the wheels"
    };
    Some(proven(span, note))
}

fn supported(v: &ModelView, roots: [u32; 2], parts: impl IntoIterator<Item = Placed>) -> bool {
    let g = &v.doc.g;
    !roots.iter().any(|&n| g.motion_reads(n).iter().any(|m| matches!(m, MotionRead::Drive(_))))
        && !g.motion_sensitive_fractions(&roots)
        && parts.into_iter().all(|p| {
            !p.at.motion_sensitive_fractions(&v.doc) && !g.motion_sensitive_fractions(&[p.shape]) && !p.at.t.iter().chain(p.at.r.iter().flatten()).any(|&n| g.depends_on_spatial(n))
        })
}

/// How far n = p_axis + d is from the coordinate it reads, d reading no coordinate: a
/// shape moved (`(move f dx dy dz)` reads x - dx) is read so. The offsets are summed
/// as real numbers (`Graph::bin_real`): ((x + 1e18) + 10) - 1e18 is x + 10, where
/// floats make it x, and a sum no float holds is no one number for an origin.
fn shift(g: &mut ink_core::graph::Graph, n: u32, axis: usize) -> Option<u32> {
    match g.nodes[n as usize] {
        Node::Var(v) if v.axis() == Some(axis) => Some(g.constant(0.0)),
        Node::Bin(BinOp::Sub, a, k) if !g.depends_on_spatial(k) => {
            let d = shift(g, a, axis)?;
            Some(g.bin_real(BinOp::Sub, d, k))
        }
        Node::Bin(BinOp::Add, a, k) | Node::Bin(BinOp::Add, k, a) if !g.depends_on_spatial(k) => {
            let d = shift(g, a, axis)?;
            Some(g.bin_real(BinOp::Add, d, k))
        }
        _ => None,
    }
}

/// The zone as a shape in the wheel's own frame. It is the zone's own shape where
/// the two are placed alike (a zone that turns with the wheel). A zone declared in
/// another frame (the belt's, the assembly's) is its shape there, read through any
/// moves it is written with, where that frame keeps the wheel's origin and axis at
/// every moment and the shape is unchanged by every turn about that axis: the two
/// frames then differ by a turn about it, which such a shape does not see. None
/// where neither is shown.
fn zone_about(v: &mut ModelView, wheel: Placed, zone: Placed, span: (f64, f64)) -> Option<Placed> {
    use ink_core::symmetry::{Order, turn_symmetry};
    if zone.at == wheel.at {
        return Some(zone);
    }
    if zone.at == v.doc.identity()
        && let Node::Bin(BinOp::Min, a, b) = v.doc.g.nodes[zone.shape as usize]
    {
        let id = v.doc.identity();
        let pa = v.doc.placement_of(a).unwrap_or(Placed { shape: a, at: id });
        let pb = v.doc.placement_of(b).unwrap_or(Placed { shape: b, at: id });
        // One of two zones is the whole of what is allowed, and less: what keeps to it keeps to both. A zone set down
        // away from the wheel (in the wrong part's frame, say) is left out, not a reason to decline.
        return match (zone_about(v, wheel, pa, span), zone_about(v, wheel, pb, span)) {
            (Some(a), Some(b)) => Some(Placed { shape: v.doc.g.min(a.shape, b.shape), at: wheel.at }),
            (a, b) => a.or(b),
        };
    }
    let ctx = Ctx { t_span: Some(span), ..v.ctx.clone() };
    let mut at = zone;
    for _ in 0..8 {
        let g = &v.doc.g;
        let read = |n| eval_interval_scope(&Tape::new(g, n), &ctx, ORIGIN, None);
        // One origin: the same node, or the same number, on each axis.
        let origin = (0..3).all(|i| {
            let (w, z) = (wheel.at.t[i], at.at.t[i]);
            w == z || {
                let (w, z) = (read(w), read(z));
                w.lo == w.hi && z.lo == z.hi && w.lo == z.lo
            }
        });
        let axis = sum(|i| mul_o(read(at.at.r[i][2]), read(wheel.at.r[i][2])));
        let turns = turn_symmetry(g, at.shape);
        if origin
            && axis.lo == 1.
            && axis.hi == 1.
            && turns.order == Order::Every
            && turns.slack == 0.
            && Isometry::over(g, &at.at.r, &at.at.t, &ctx).is_some()
            && Isometry::over(g, &wheel.at.r, &wheel.at.t, &ctx).is_some()
        {
            return Some(Placed { shape: at.shape, at: wheel.at });
        }
        // Read the shape through its names and one move more.
        let mut shape = at.shape;
        let (inner, map) = loop {
            if let Some(&found) = v.doc.warps.get(&shape) {
                break found;
            }
            let Node::Tag(_, a) = v.doc.g.nodes[shape as usize] else { return None };
            shape = a;
        };
        let g = &mut v.doc.g;
        let by = [shift(g, map[0], 0)?, shift(g, map[1], 1)?, shift(g, map[2], 2)?];
        // The shape reads p + d: it sits at -d in the frame it is written in.
        let mut moved = v.doc.identity();
        moved.t = by.map(|d| v.doc.g.un_real(UnOp::Neg, d));
        at = Placed { shape: inner, at: v.doc.compose(&moved, &at.at) };
    }
    None
}

fn sum(f: impl Fn(usize) -> I) -> I {
    (0..3).fold(I::point(0.), |s, j| add_o(s, f(j)))
}

fn halves(x: I) -> [I; 2] {
    let m = x.mid();
    [I::new(x.lo, m), I::new(m, x.hi)]
}

// Trim only slabs proven empty. Any unresolved strip stays in the box.
fn trim(b: &mut Box3, i: usize, empty: impl Fn(Box3) -> bool) {
    for low in [true, false] {
        let mut side = b[i];
        for _ in 0..12 {
            let [l, h] = halves(side);
            let mut slice = *b;
            if low {
                slice[i].hi = l.hi;
            } else {
                slice[i].lo = h.lo;
            }
            if empty(slice) {
                if low {
                    b[i].lo = l.hi;
                    side = h;
                } else {
                    b[i].hi = h.lo;
                    side = l;
                }
            } else {
                side = if low { l } else { h };
            }
        }
    }
}

// Both children are closed. A depth or work limit only declines the proof.
fn cover(b: Box3, depth: usize, test: &mut impl FnMut(Box3) -> bool) -> bool {
    if ink_kernel::stop::reached() {
        return false;
    }
    if test(b) {
        return true;
    }
    let i = depth % 2;
    depth > 0
        && halves(b[i]).into_iter().all(|x| {
            let mut part = b;
            part[i] = x;
            cover(part, depth - 1, test)
        })
}

/// How many times a span is halved for [`contacts`]: 8192 pieces at most, each a cover of its own.
const HALVINGS: usize = 13;

/// Whether the belt stays out of the wheel everywhere outside the band at every moment of the span: shown over
/// the whole span, or over each of its halves in turn. A belt whose route changes with the drive (a run to a
/// wheel on a carriage, turning and lengthening as the carriage travels) is bounded loosely over a long span
/// and closely over a short one, and the pieces together are the span. A piece not shown at the last halving
/// declines the proof, at the cost of one cover a halving.
fn contacts(v: &mut ModelView, wheel: Placed, belt: Placed, zone: u32, span: (f64, f64)) -> Option<()> {
    fn halved(v: &mut ModelView, wheel: Placed, belt: Placed, zone: u32, span: (f64, f64), left: usize) -> Option<()> {
        if contacts_over(v, wheel, belt, zone, span).is_some() {
            return Some(());
        }
        let mid = 0.5 * (span.0 + span.1);
        if left == 0 || !(span.0 < mid && mid < span.1) || ink_kernel::stop::reached() {
            return None;
        }
        halved(v, wheel, belt, zone, (span.0, mid), left - 1)?;
        halved(v, wheel, belt, zone, (mid, span.1), left - 1)
    }
    if contacts_over(v, wheel, belt, zone, span).is_some() {
        return Some(());
    }
    // If the left endpoint alone cannot be covered, no shrinking left sub-span can be either.
    contacts_over(v, wheel, belt, zone, (span.0, span.0))?;
    let mid = 0.5 * (span.0 + span.1);
    if !(span.0 < mid && mid < span.1) || ink_kernel::stop::reached() {
        return None;
    }
    halved(v, wheel, belt, zone, (span.0, mid), HALVINGS - 1)?;
    halved(v, wheel, belt, zone, (mid, span.1), HALVINGS - 1)
}

fn contacts_over(v: &mut ModelView, wheel: Placed, belt: Placed, zone: u32, span: (f64, f64)) -> Option<()> {
    let ctx = Ctx { t_span: Some(span), ..v.ctx.clone() };
    let g = &mut v.doc.g;
    for f in [wheel.at, belt.at] {
        Isometry::over(g, &f.r, &f.t, &ctx)?;
    }
    // Proper rotations whose axial columns have dot product +/-1 preserve
    // the same radius. Only the sign of the axial coordinate can change.
    let read = |n| eval_interval_scope(&Tape::new(g, n), &ctx, ORIGIN, None);
    let axis = sum(|i| mul_o(read(belt.at.r[i][2]), read(wheel.at.r[i][2])));
    if axis.lo != axis.hi || axis.lo.abs() != 1. {
        return None;
    }
    let delta: Box3 = std::array::from_fn(|i| sub_o(read(wheel.at.t[i]), read(belt.at.t[i])));
    let center: Box3 = std::array::from_fn(|j| sum(|i| mul_o(read(belt.at.r[i][j]), delta[i])));
    if !center.into_iter().all(I::is_finite) {
        return None;
    }
    let outside = g.neg(zone);
    let cut = g.max(wheel.shape, outside);
    let obstacle = Tape::new(g, cut);
    let r = radius(&obstacle)?;
    if !v.whole(wheel.shape) {
        return None;
    }
    let (lo, hi, _) = v.bounds_checked(wheel.shape).ok()??;
    let max = interval::norm([lo[0].abs().max(hi[0].abs()), lo[1].abs().max(hi[1].abs()), 0.]);
    let square = |r: f64| I::new(-r, r);
    let mut region = [square(max), square(max), I::new(lo[2], hi[2])];
    if !region.into_iter().all(I::is_finite) {
        return None;
    }
    // The belt is read two ways, and a cell either shows empty is empty. As it is written, at a centre that is
    // one number: a centre that travels (a wheel on a carriage) is a range as wide as its travel over the
    // span, read apart from a route that travels with it. And read again in the frame that rides the centre
    // (`combined::riding`), what the route and the centre share cancelled: there a run's ends bound it
    // closely over a long span, whichever of the wheels it joins travels.
    let direct = center.iter().all(|c| c.lo == c.hi).then(|| Tape::new(&v.doc.g, belt.shape));
    let ridden = {
        let g = &mut v.doc.g;
        let apart: [u32; 3] = std::array::from_fn(|i| g.sub(wheel.at.t[i], belt.at.t[i]));
        let at: [u32; 3] = std::array::from_fn(|j| {
            let terms: [u32; 3] = std::array::from_fn(|i| g.mul(belt.at.r[i][j], apart[i]));
            let sum = g.add(terms[0], terms[1]);
            g.add(sum, terms[2])
        });
        combined::riding(v, belt.shape, at, axis.lo < 0., region, span).map(|f| Tape::new(&v.doc.g, f))
    };
    if direct.is_none() && ridden.is_none() {
        return None;
    }
    let empty = |[x, y, z]: Box3| {
        ridden.as_ref().is_some_and(|f| eval_interval(f, &ctx, [x, y, z], None).none_inside())
            || direct.as_ref().is_some_and(|f| eval_interval(f, &ctx, [add_o(center[0], x), add_o(center[1], y), add_o(center[2], mul_o(axis, z))], None).none_inside())
    };
    trim(&mut region, 2, empty);

    // Search annuli from the outside in. Beyond the first unresolved
    // annulus every point is air or strictly in the allowed zone. Clamping
    // the radius keeps this true even for a wheel with holes or loose balls.
    let mut vals = vec![];
    let mut work = 1usize << 20;
    let mut rings = vec![(I::new(0., max), 0)];
    while let Some((radial, depth)) = rings.pop() {
        if ink_kernel::stop::reached() {
            return None;
        }
        let xy = square(radial.hi);
        let slab = [xy, xy, region[2]];
        // A wheel traced from an outline (a polygon's teeth) is no function of the radius: its
        // cells are told from the ring only once they are small beside the gap between them.
        // Past the rings' share of work a ring stands unresolved, which only declines the proof.
        if cover(slab, 16, &mut |cell| {
            work = work.saturating_sub(1);
            work > 0 && eval_interval_clamped(&obstacle, &ctx, cell, &[(r, radial)], &mut vals).is_none_or(I::clear_of_surface)
        }) {
            continue;
        }
        if depth < 12 {
            rings.extend(halves(radial).map(|piece| (piece, depth + 1)));
            continue;
        }
        // Enclose everything still at risk by a disk and exclude the belt
        // from it for the entire span, including tooth and path seams.
        let mut left = 1 << 15;
        return cover(slab, 36, &mut |cell| {
            left -= 1;
            let squared = |x| interval::un(UnOp::Square, x);
            let rho = interval::un(UnOp::Sqrt, add_o(squared(cell[0]), squared(cell[1])));
            left > 0 && (rho.lo > radial.hi || empty(cell))
        })
        .then_some(());
    }
    Some(())
}

fn radius(t: &Tape) -> Option<usize> {
    let node = |i: u32| t.ssa[i as usize];
    let square = |i, v| matches!(node(i).op, Op::Un(UnOp::Square)) && matches!(node(node(i).a).op, Op::Var(w) if w == v);
    t.ssa.iter().position(|ins| {
        if !matches!(ins.op, Op::Un(UnOp::Sqrt)) {
            return false;
        }
        let s = node(ins.a);
        matches!(s.op, Op::Bin(BinOp::Add)) && [(s.a, s.b), (s.b, s.a)].into_iter().any(|(x, y)| square(x, Var::X) && square(y, Var::Y))
    })
}
