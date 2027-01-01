use super::*;
use std::collections::HashMap;

pub type ItemBox = (Option<(V3, V3, f64)>, bool, Vec<((f64, f64), (V3, V3))>);

const SWEPT_PIECES: usize = 64;

/// The pieces of a span a shape that reads t is boxed over, each a search of its own.
const OWN_PIECES: usize = 16;

// A derivative can look still on both sides of a jump without defining a placement at it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FieldMotion {
    Still,
    Moving,
    UnboundedSpeed,
}

impl FieldMotion {
    pub(crate) fn of(v: &mut ModelView, f: u32) -> Self {
        let tol = crate::interfere::accuracy(v);
        if jumps(v, &Claim::Empty(f), &[f], tol).is_some() {
            Self::UnboundedSpeed
        } else if v.motion.is_some_and(|span| claims::moves(v, &[f], span)) {
            Self::Moving
        } else {
            Self::Still
        }
    }

    pub(crate) fn of_item(v: &mut ModelView, it: &crate::Item) -> Self {
        let f = v.doc.placed_field(it);
        Self::of(v, f)
    }
}

pub fn item_boxes(v: &mut ModelView, items: &[crate::Item]) -> Vec<ItemBox> {
    let motions: Vec<FieldMotion> = items.iter().map(|it| FieldMotion::of_item(v, it)).collect();
    boxes_of(v, items, &motions)
}

// Sample a time-only expression once at this instant. Keep the point value
// and its outward enclosure. Even a singleton must still do real arithmetic
// next to a fixed parameter. Two expressions can round alike without being
// equal, so identify the enclosed number by the expression and its input.
fn sampled(v: &mut ModelView, n: u32) -> Option<u32> {
    *v.per_body("moment-scalar", n, &[], None, |v| {
        if v.inexact(&[n], &[]).any() {
            return None;
        }
        let (x, b) = v.placement_entry(n);
        if !b.is_finite() || !b.contains(x) || [b.lo, b.hi, x].into_iter().any(ink_core::graph::wild) {
            return None;
        }
        let mut fp = ink_core::graph::Fingerprint::default();
        v.doc.g.fingerprint(&[n], &[], true, fp.str("time-only").f64(v.ctx.t));
        let c = v.doc.g.within(b.lo, b.hi, x, fp.value() as u64);
        Some(v.doc.g.real(c))
    })
}

// Cut the curve where it first meets space or a parameter. Every cell of
// the search and every value of a manufacturing allowance share this t.
pub(crate) fn at_moment(v: &mut ModelView, f: u32) -> u32 {
    // Rewritten nodes live as long as the graph. Specialize only the load
    // instant so stepping through time cannot retain a graph per pose.
    if v.motion.is_some() || v.ctx.t_span.is_some() || v.ctx.t.to_bits() != v.loaded_t.to_bits() {
        return f;
    }
    if !v.doc.g.depends_on_t(f) || needs_speed(&v.doc, f) || ink_kernel::stop::reached() {
        return f;
    }
    *v.per_body("moment-field", f, &[], None, |v| {
        let g = &v.doc.g;
        let scalar = |n| g.depends_on_t(n) && g.motion_reads(n).is_empty() && !g.depends_on(n, |w| w != Var::T);
        let mut roots = Vec::new();
        for i in g.reachable(&[f]) {
            if g.depends_on_t(i) && !scalar(i) {
                let (args, count) = g.nodes[i as usize].children();
                roots.extend(args[..count].iter().copied().filter(|&n| scalar(n) && matches!(g.nodes[n as usize], Node::Un(..) | Node::Bin(..) | Node::Select(..))));
            }
        }
        roots.sort_unstable();
        roots.dedup();
        let same: HashMap<_, _> = roots.into_iter().take_while(|_| !ink_kernel::stop::reached()).filter_map(|n| Some((n, sampled(v, n)?))).collect();
        if same.is_empty() { f } else { v.doc.g.replace_equal(f, &same) }
    })
}

pub(crate) fn boxes_of(v: &mut ModelView, items: &[crate::Item], motions: &[FieldMotion]) -> Vec<ItemBox> {
    use rayon::prelude::*;
    let mut out: Vec<Option<ItemBox>> = vec![None; items.len()];
    let over = v.motion.map(|span| Ctx { t: ink_core::eval::span_mid(span), t_span: Some(span), ..v.ctx.clone() });
    // Prefetch all unique still body shapes in parallel so `v.local(it)` and `v.item_bounds_checked(it)`
    // hit the view's reach/bounds cache instead of bounding bodies sequentially on one thread.
    let still_shapes: Vec<u32> =
        items.iter().zip(motions).filter(|&(_, &m)| m == FieldMotion::Still).filter_map(|(it, _)| it.instance.as_ref().and_then(|(b, _)| v.doc.body(b)).map(|b| b.shape)).collect();
    if !still_shapes.is_empty() {
        v.bounds_all(&still_shapes);
    }
    let mut moving: Vec<(usize, u32, Option<(u32, Sweep)>)> = Vec::new();
    let mut world = Vec::new();
    let mut local_banded: Vec<(usize, crate::view::Local)> = Vec::new();
    // Those that read params with bands, by which: one question of the machine for each such set, and not for each item.
    let mut banded: std::collections::BTreeMap<Vec<(usize, u64)>, Vec<Banded>> = std::collections::BTreeMap::new();
    let mut turns: HashMap<Xf, Option<TurnBounds>> = HashMap::new();
    if over.is_none() && !v.ctx.p_spans.is_empty() {
        ranged_boxes(v, items, motions, &mut out);
    }
    for (k, (it, &motion)) in items.iter().zip(motions).enumerate() {
        if out[k].is_some() {
            continue;
        }
        // A nominal box can discard a pair before the claim sees its
        // allowance. Bound affected fields in the world over the full band.
        if !v.doc.allowances.is_empty() || !v.doc.solves.is_empty() {
            let f = v.doc.placed_field(it);
            // Still or moving, nothing is boxed on a condition that an allowance breaks.
            let at = over.as_ref().unwrap_or(&v.ctx);
            if v.doc.solves_read(&[f]).into_iter().any(|i| matches!(v.doc.guard_within_allowances(i, at), Some(Err(_)))) {
                out[k] = Some((None, false, Vec::new()));
                continue;
            }
            let bands = claims::banded_reads(v, &[f]);
            if !bands.is_empty() {
                let at = at_moment(v, f);
                // Independent allowances can share one context. A solve's
                // error and guard still belong to its own set of inputs.
                if motion == FieldMotion::Still && over.is_none() && bands.iter().all(|b| b.1.is_finite()) && v.doc.solves_read(&[f]).is_empty() {
                    // When the placement itself reads no banded parameter and is
                    // verified rigid, bound the axis-aligned local shape once per
                    // unique body over the band and carry its box to world space.
                    if let Some((_, xf)) = it.instance.as_ref()
                        && claims::banded_reads(v, &xf.entries()).is_empty()
                        && let Some(local) = v.local(it)
                        && v.doc.placed.get(&f).is_some_and(|p| p.shape == local.shape && p.at == *xf)
                    {
                        local_banded.push((k, local));
                        continue;
                    }
                    world.push((k, at));
                    continue;
                }
                if motion == FieldMotion::UnboundedSpeed || v.doc.solves_read(&[f]).iter().any(|&i| v.doc.solves[i].on_t) {
                    out[k] = Some((None, false, Vec::new()));
                } else {
                    let mut same: Vec<(usize, u64)> = bands.iter().map(|b| (b.0, b.1.to_bits())).collect();
                    same.sort_unstable();
                    banded.entry(same).or_default().push(Banded { k, f, at, moving: motion == FieldMotion::Moving });
                }
                continue;
            }
        }
        out[k] = match motion {
            FieldMotion::Still => match v.item_bounds_checked(it) {
                Ok((b, whole)) => Some((b, whole, Vec::new())),
                Err(_) => return out.into_iter().map(|b| b.unwrap_or((None, false, Vec::new()))).collect(),
            },
            FieldMotion::UnboundedSpeed => Some((None, false, Vec::new())),
            FieldMotion::Moving => {
                let over = over.as_ref().expect("a moving item spans time");
                let f = v.doc.placed_field(it);
                if v.inexact(&[f], &[]).inexact_geometry() {
                    Some(shown_over(v, f, over).then(|| room(v, f, over)).flatten().unwrap_or((None, false, Vec::new())))
                } else {
                    // A shape drawn where it stands (a belt, a rope) is its own shape at the identity.
                    let stands = (f, v.doc.identity());
                    let (s, at) = v.doc.placed.get(&f).map_or(stands, |p| (p.shape, p.at));
                    let sweep = sweep(v, it, &at, over, &mut turns).map(|w| (s, w));
                    moving.push((k, f, sweep));
                    None
                }
            }
        };
    }
    for asked in banded.into_values() {
        let boxed = over_bands(v, &[asked[0].f], |v, _| Some(boxed_over_band(v, items, &asked)));
        for (n, a) in asked.iter().enumerate() {
            out[a.k] = Some(boxed.as_ref().map_or((None, false, Vec::new()), |b| b[n].clone()));
        }
    }
    if let Some(over) = over.as_ref().filter(|_| !moving.is_empty()) {
        let span = over.t_span.expect("over a span");
        let mut bodies: Vec<u32> = moving.iter().filter_map(|m| m.2.as_ref().map(|(s, _)| *s)).collect();
        bodies.sort_unstable();
        bodies.dedup();
        // A shape that reads t itself (a belt whose route follows a carriage) has one box over the whole
        // span only as wide as everywhere it goes, and its height found no closer than that width lets a
        // search tell: it is boxed over each of a few pieces of the span instead, each its own search.
        let spans = |reads_t: bool| -> Vec<(f64, f64)> {
            // A span of one moment is one piece: none is left out, and none is empty.
            let n = if reads_t && span.0 < span.1 { OWN_PIECES } else { 1 };
            let at = |i: usize| if i == n { span.1 } else { span.0 + (span.1 - span.0) * i as f64 / n as f64 };
            (0..n).map(|i| (at(i), at(i + 1))).filter(|s| s.0 < s.1 || n == 1).collect()
        };
        let mut own: HashMap<u32, Vec<((f64, f64), Option<(V3, V3)>)>> = HashMap::new();
        let (moving_bodies, static_bodies): (Vec<u32>, Vec<u32>) = bodies.into_iter().partition(|&s| v.doc.g.depends_on_t(s));
        if !static_bodies.is_empty() {
            let static_boxes = v.at_point(over.clone(), |v| found(v, &static_bodies));
            for (s, (w, b)) in static_bodies.into_iter().zip(static_boxes) {
                own.insert(s, vec![(span, b.filter(|_| w).map(|b| (b.0, b.1)))]);
            }
        }
        if !moving_bodies.is_empty() {
            let domain = v.doc.domain();
            let limit = ink_kernel::stop::Limit::current();
            let g = &v.doc.g;
            let moving_spans = spans(true);
            let tapes: Vec<(u32, std::sync::Arc<Tape>)> = moving_bodies.par_iter().map(|&s| (s, std::sync::Arc::new(Tape::new(g, s)))).collect();
            let jobs: Vec<(usize, (f64, f64))> = (0..tapes.len()).flat_map(|ti| moving_spans.iter().copied().map(move |piece| (ti, piece))).collect();
            let computed: Vec<(usize, (f64, f64), Option<(V3, V3)>)> = jobs
                .par_iter()
                .map(|&(ti, piece)| {
                    if limit.reached() {
                        return (ti, piece, None);
                    }
                    let tape = &tapes[ti].1;
                    let ctx = Ctx { t: ink_core::eval::span_mid(piece), t_span: Some(piece), ..over.clone() };
                    let r = crate::reach_of(tape, domain, &ctx);
                    if !r.whole || r.stopped || limit.reached() {
                        return (ti, piece, None);
                    }
                    let focused = ink_kernel::query::focus(tape, &ctx, r.lo, r.hi);
                    let b = ink_kernel::query::bounds_with_limit(&focused, &ctx, r.lo, r.hi, limit).ok().flatten().map(|b| (b.0, b.1));
                    (ti, piece, b)
                })
                .collect();
            let mut per_body: Vec<Vec<((f64, f64), Option<(V3, V3)>)>> = (0..tapes.len()).map(|_| Vec::with_capacity(moving_spans.len())).collect();
            for (ti, piece, b) in computed {
                per_body[ti].push((piece, b));
            }
            for ((s, _), boxes) in tapes.into_iter().zip(per_body) {
                own.insert(s, boxes);
            }
        }
        let (g, ctx) = (&v.doc.g, &v.ctx);
        let pieces: Vec<Option<Vec<((f64, f64), (V3, V3))>>> = moving
            .par_iter()
            .map(|(_, _, sweep)| {
                let (s, sweep) = sweep.as_ref()?;
                let mut all = Vec::new();
                for &(piece, b) in &own[s] {
                    all.extend(swept(g, ctx, sweep, b?, piece, true)?);
                }
                Some(all)
            })
            .collect();
        for ((k, f, _), pieces) in moving.iter().zip(pieces) {
            match pieces {
                Some(pieces) => {
                    let (lo, hi) = pieces.iter().map(|p| p.1).reduce(ink_core::v3::box_union).expect("pieces");
                    out[*k] = Some((Some((lo, hi, 0.0)), true, pieces));
                }
                None => world.push((*k, *f)),
            }
        }
    }
    if !local_banded.is_empty() {
        let mut shapes: Vec<u32> = local_banded.iter().map(|(_, local)| local.shape).collect();
        shapes.sort_unstable();
        shapes.dedup();
        let at_shapes: Vec<u32> = shapes.iter().map(|&s| at_moment(v, s)).collect();
        let boxes = over_bands(v, &shapes, |v, _| Some(found(v, &at_shapes))).unwrap_or_else(|| vec![(false, None); shapes.len()]);
        let by_shape: HashMap<u32, (bool, Option<(V3, V3, f64)>)> = shapes.into_iter().zip(boxes).collect();
        for (k, local) in local_banded {
            let (whole, b) = by_shape[&local.shape];
            let bounds = b.map(|(lo, hi, h)| {
                let (wlo, whi) = local.world_box(lo, hi);
                (wlo, whi, h)
            });
            out[k] = Some((bounds, whole, Vec::new()));
        }
    }
    if !world.is_empty() {
        let fields: Vec<u32> = world.iter().map(|w| w.1).collect();
        let boxes = match over {
            Some(over) => v.at_point(over, |v| found(v, &fields)),
            None => over_bands(v, &fields, |v, _| Some(found(v, &fields))).unwrap_or_else(|| vec![(false, None); fields.len()]),
        };
        for ((k, _), (w, b)) in world.into_iter().zip(boxes) {
            out[k] = Some((b, w, Vec::new()));
        }
    }
    out.into_iter().map(|b| b.expect("every item boxed")).collect()
}

/// Whether all `f` reads that is no exact number is conditional estimates, each shown to apply at every moment of `over`
/// and value of its allowances: the field is then the one written, and is boxed as it is searched. What it says of the thing
/// itself stays an estimate.
fn shown_over(v: &ModelView, f: u32, over: &Ctx) -> bool {
    let x = v.inexact(&[f], &[]);
    let solves = v.doc.solves_read(&[f]);
    if !(x.samples.is_empty() && x.typical.is_empty() && x.offsets.is_empty()) || solves.is_empty() {
        return false;
    }
    solves.iter().all(|&i| matches!(v.doc.guard_within_allowances(i, over), Some(Ok(()))))
}

/// The box of a shape drawn along points that move (a wire, whose field reads each coordinate less where a point of it is),
/// over each of some pieces of the motion. The points say about where it is. That it is nowhere past each side of a box
/// about them is then shown of its own field, over all of the piece and all of space on that side.
fn room(v: &ModelView, f: u32, over: &Ctx) -> Option<ItemBox> {
    use ink_core::interval::I;
    use ink_core::tape::Op;
    use rayon::prelude::*;
    let tape = Tape::new(&v.doc.g, f);
    let points: Vec<(usize, u32)> = (tape.ssa.iter())
        .filter_map(|ins| match ins.op {
            Op::Bin(BinOp::Sub) if tape.axes_read(ins.b as usize) == 0 => match tape.ssa[ins.a as usize].op {
                Op::Var(x) => Some((x.axis()?, ins.b)),
                _ => None,
            },
            _ => None,
        })
        .collect();
    if points.is_empty() {
        return None;
    }
    let limit = ink_kernel::stop::Limit::current();
    let piece = |s: (f64, f64)| -> Option<(V3, V3)> {
        let ctx = Ctx { t: ink_core::eval::span_mid(s), t_span: Some(s), ..over.clone() };
        let at = ink_core::eval::eval_interval_by_rates(&tape, &ctx, [I::point(0.0); 3]);
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for &(k, n) in &points {
            let x = at[n as usize];
            (lo[k], hi[k]) = (lo[k].min(x.lo), hi[k].max(x.hi));
        }
        // (A coordinate every point has 0 of is read as itself.)
        for k in 0..3 {
            if lo[k] > hi[k] {
                (lo[k], hi[k]) = (0.0, 0.0);
            }
        }
        let width = (0..3).map(|k| hi[k] - lo[k]).fold(0.0, f64::max);
        if !(width > 0.0 && width.is_finite()) {
            return None;
        }
        let held = tape.held_in(&ctx);
        let still = Ctx::new(ctx.t, ctx.params.clone());
        let out = |k: usize, x: I| {
            let mut side = [I::ENTIRE; 3];
            side[k] = x;
            ink_core::eval::eval_interval(&held, &still, side, None).none_inside()
        };
        if !held.stands(&ctx) {
            return None;
        }
        [0.02, 0.05, 0.1, 0.2].into_iter().map(|r| r * width).find_map(|pad| {
            let (a, b) = (lo.map(|x| x - pad), hi.map(|x| x + pad));
            (0..3).all(|k| out(k, I::new(f64::NEG_INFINITY, a[k])) && out(k, I::new(b[k], f64::INFINITY))).then_some((a, b))
        })
    };
    // Halved where its points move too far within a piece for its field to be told from what is past them.
    fn over_pieces(
        piece: &(dyn Fn((f64, f64)) -> Option<(V3, V3)> + Sync),
        stopped: &(dyn Fn() -> bool + Sync),
        s: (f64, f64),
        halvings: u32,
    ) -> Option<Vec<((f64, f64), (V3, V3))>> {
        if stopped() {
            return None;
        }
        if let Some(b) = piece(s) {
            return Some(vec![(s, b)]);
        }
        let m = ink_core::eval::span_mid(s);
        if halvings == 0 || !(s.0 < m && m < s.1) {
            return None;
        }
        let mut first = over_pieces(piece, stopped, (s.0, m), halvings - 1)?;
        first.extend(over_pieces(piece, stopped, (m, s.1), halvings - 1)?);
        Some(first)
    }
    let span = over.t_span?;
    let end = |k: usize| if k == ROOMS { span.1 } else { span.0 + (span.1 - span.0) * k as f64 / ROOMS as f64 };
    let pieces: Option<Vec<Vec<_>>> = (0..ROOMS).into_par_iter().map(|k| over_pieces(&piece, &|| limit.reached(), (end(k), end(k + 1)), 5)).collect();
    let pieces: Vec<_> = pieces?.into_iter().flatten().collect();
    let (lo, hi) = pieces.iter().map(|p| p.1).reduce(ink_core::v3::box_union)?;
    Some((Some((lo, hi, 0.0)), true, pieces))
}

/// Pieces a motion is cut into at first for that.
const ROOMS: usize = 64;

/// An item that reads params with bands: its placed field, and that at the moment asked.
struct Banded {
    k: usize,
    f: u32,
    at: u32,
    moving: bool,
}

/// The boxes of items that read the same params with bands, each of those ranged over its band (`over_bands`: `v.ctx` holds
/// them).
fn boxed_over_band(v: &mut ModelView, items: &[crate::Item], asked: &[Banded]) -> Vec<ItemBox> {
    let ctx = Ctx { t_span: v.motion.or(v.ctx.t_span), ..v.ctx.clone() };
    let mut out: Vec<Option<ItemBox>> = swept_over_band(v, items, asked, &ctx)
        .into_iter()
        .map(|pieces| {
            let pieces = pieces?;
            let (lo, hi) = pieces.iter().map(|p| p.1).reduce(ink_core::v3::box_union)?;
            Some((Some((lo, hi, 0.0)), true, pieces))
        })
        .collect();
    let left: Vec<usize> = (0..asked.len()).filter(|&n| out[n].is_none()).collect();
    let fields: Vec<u32> = left.iter().map(|&n| asked[n].at).collect();
    for (n, (whole, bounds)) in left.into_iter().zip(v.at_point(ctx, |v| found(v, &fields))) {
        out[n] = Some((bounds, whole, Vec::new()));
    }
    out.into_iter().map(|b| b.expect("every item boxed")).collect()
}

/// Each moving item's boxes over the pieces of its span. A rigid placement carries the shape's own box, bounded once over
/// the bands: a search in the world ranges every tooth of a turning wheel over the whole span.
fn swept_over_band(v: &mut ModelView, items: &[crate::Item], asked: &[Banded], over: &Ctx) -> Vec<Option<Vec<((f64, f64), (V3, V3))>>> {
    use rayon::prelude::*;
    let Some(span) = over.t_span else { return vec![None; asked.len()] };
    let mut turns = HashMap::new();
    let sweeps: Vec<Option<(u32, Sweep)>> = asked
        .iter()
        .map(|a| {
            let (shape, at) = v.doc.placed.get(&a.f).filter(|_| a.moving).map(|p| (p.shape, p.at))?;
            if v.inexact(&[a.f], &[]).inexact_geometry() {
                return None;
            }
            Some((shape, sweep(v, &items[a.k], &at, over, &mut turns)?))
        })
        .collect();
    let mut shapes: Vec<u32> = sweeps.iter().flatten().map(|s| s.0).collect();
    shapes.sort_unstable();
    shapes.dedup();
    let boxes = v.at_point(over.clone(), |v| found(v, &shapes));
    let own: HashMap<u32, (V3, V3)> = shapes.into_iter().zip(boxes).filter_map(|(s, (whole, b))| Some((s, b.filter(|_| whole).map(|b| (b.0, b.1))?))).collect();
    let g = &v.doc.g;
    sweeps
        .into_par_iter()
        .map(|s| {
            let (shape, sweep) = s?;
            swept(g, over, &sweep, *own.get(&shape)?, span, true)
        })
        .collect()
}

// Placed field reads R^T(p - T), so its solid lies in T + R(q + d) with |d| <= slack * max|q|.
pub(super) struct Sweep {
    pub r: [[u32; 3]; 3],
    pub t: [u32; 3],
    /// None where the algebra shows no turn over the whole span (a part held by one frame and then
    /// another): each piece of it is then read as near a turn as its own bounds are.
    pub slack: Option<f64>,
}

impl From<&Isometry> for Sweep {
    fn from(iso: &Isometry) -> Self {
        Sweep { r: *iso.r(), t: *iso.t(), slack: Some(0.0) }
    }
}

fn sweep(v: &mut ModelView, it: &crate::Item, at: &Xf, over: &Ctx, turns: &mut HashMap<Xf, Option<TurnBounds>>) -> Option<Sweep> {
    if let Some(iso) = Isometry::over(&v.doc.g, &at.r, &at.t, over) {
        return Some(Sweep::from(&iso));
    }
    let entries: Vec<u32> = at.r.iter().flatten().chain(&at.t).copied().collect();
    if entries.iter().any(|&n| v.doc.g.depends_on_spatial(n)) {
        return None;
    }
    Some(Sweep { r: at.r, t: at.t, slack: composed_slack(v, it, at, over, turns) })
}

/// How near a turn a placement is, by the links it is composed of.
fn composed_slack(v: &mut ModelView, it: &crate::Item, at: &Xf, over: &Ctx, turns: &mut HashMap<Xf, Option<TurnBounds>>) -> Option<f64> {
    let id = v.doc.identity();
    if it.links.is_empty() || it.links.iter().fold(id, |x, l| v.doc.compose(&l.at, &x)) != *at {
        return None;
    }
    linked_turn(v, &it.links, over, turns)?.slack()
}

/// How near a turn a run of links comes to, by each of them.
pub(crate) fn linked_turn(v: &mut ModelView, links: &[crate::Link], over: &Ctx, turns: &mut HashMap<Xf, Option<TurnBounds>>) -> Option<TurnBounds> {
    let mut factors = Vec::with_capacity(3 * links.len());
    for l in links {
        match &l.joint {
            Some(j) => {
                let moved = v.doc.compose(&j.below, &j.motion);
                if v.doc.compose(&moved, &j.anchor) != l.at {
                    return None;
                }
                factors.extend([j.anchor, j.motion, j.below]);
            }
            None => factors.push(l.at),
        }
    }
    let g = &v.doc.g;
    let read = |f: &Xf| ink_kernel::rigid::finite_over(g, f.r.iter().flatten().chain(&f.t), over).then(|| ink_kernel::rigid::turn_bounds(g, &f.r, over)).flatten();
    let bounds: Vec<TurnBounds> = factors.iter().map(|f| *turns.entry(*f).or_insert_with(|| read(f))).collect::<Option<_>>()?;
    Some(TurnBounds::composed(&bounds))
}

fn found(v: &mut ModelView, fs: &[u32]) -> Vec<(bool, Option<(V3, V3, f64)>)> {
    v.reach_all(fs);
    let whole: Vec<u32> = fs.iter().copied().filter(|&f| v.whole(f)).collect();
    v.bounds_all(&whole);
    fs.iter().map(|&f| if v.whole(f) { v.bounds_checked(f).map_or((false, None), |b| (true, b)) } else { (false, None) }).collect()
}

// Even at one instant a slider can turn a joint. Searching the placed field
// directly loses the fact that the axes turn together. Carry each body's own
// box over the slider and every independent allowance in one shared scope.
fn ranged_boxes(v: &mut ModelView, items: &[crate::Item], motions: &[FieldMotion], out: &mut [Option<ItemBox>]) {
    let (mut placements, mut shapes, mut roots) = (Vec::new(), Vec::new(), Vec::new());
    for (k, (it, &motion)) in items.iter().zip(motions).enumerate() {
        let Some((_, at)) = &it.instance else { continue };
        let entries = at.entries();
        if motion != FieldMotion::Still || entries.iter().any(|&n| v.doc.g.depends_on_spatial(n)) {
            continue;
        }
        // Split a turn before a translation. All other inputs retain their full intervals.
        let varies = |nodes: &[u32]| v.ranged_reads(nodes).into_iter().find(|&(_, (a, b))| a < b);
        let Some(slider) = varies(at.r.as_flattened()).or_else(|| varies(&at.t)) else { continue };
        let fields = v.doc.placed_reads(std::slice::from_ref(it));
        if !v.doc.solves_read(&fields).is_empty() || v.inexact(&fields, &[]).inexact_geometry() {
            continue;
        }
        placements.push((k, at, slider));
        shapes.push(it.shape);
        roots.extend(fields);
    }
    if !placements.is_empty() {
        over_bands(v, &roots, |v, _| {
            use rayon::prelude::*;
            let bodies = found(v, &shapes);
            // Use the same enclosure for composed turns as for motion over time.
            let mut turns = HashMap::new();
            let scope = v.ctx.clone();
            let sweeps: Vec<_> = placements.into_iter().map(|(k, at, slider)| (k, sweep(v, &items[k], at, &scope, &mut turns), slider)).collect();
            let (g, ctx) = (&v.doc.g, &v.ctx);
            let limit = ink_kernel::stop::Limit::current();
            let carried: Vec<_> = sweeps
                .into_par_iter()
                .zip(bodies)
                .filter_map(|((k, at, (slider, span)), (whole, b))| {
                    if !whole || limit.reached() {
                        return None;
                    }
                    let (lo, hi, h) = b?;
                    let pieces = swept_by(g, ctx, &at?, (lo, hi), span, true, Some(slider))?;
                    let (lo, hi) = pieces.into_iter().map(|p| p.1).reduce(ink_core::v3::box_union)?;
                    Some((k, (lo, hi, h)))
                })
                .collect();
            for (k, bounds) in carried {
                out[k] = Some((Some(bounds), true, Vec::new()));
            }
            Some(())
        });
    }
}

pub(super) fn swept(g: &ink_core::graph::Graph, ctx: &Ctx, at: &Sweep, bounds: (V3, V3), span: (f64, f64), refine: bool) -> Option<Vec<((f64, f64), (V3, V3))>> {
    swept_by(g, ctx, at, bounds, span, refine, None)
}

fn swept_by(g: &ink_core::graph::Graph, ctx: &Ctx, at: &Sweep, (lo, hi): (V3, V3), span: (f64, f64), refine: bool, slider: Option<u32>) -> Option<Vec<((f64, f64), (V3, V3))>> {
    use interval::I;
    let entry = |n: u32| Tape::new(g, n);
    let r: Vec<Tape> = at.r.iter().flatten().map(|&n| entry(n)).collect();
    let t: Vec<Tape> = at.t.iter().map(|&n| entry(n)).collect();
    // Narrowing a slider updates derived parameters. Only recompute the ones this placement needs.
    let slider = slider.map(|k| (k, ctx.project(&r.iter().chain(&t).collect::<Vec<_>>())));
    let far = lo.into_iter().chain(hi).map(f64::abs).fold(0.0, f64::max);
    let o = [I::point(0.0); 3];
    let size = |b: &(V3, V3)| (0..3).map(|k| b.1[k] - b.0[k]).fold(0.0, f64::max);
    let own = size(&(lo, hi));
    let finest = (span.1 - span.0) / SWEPT_FINEST as f64;
    // None where the piece is too wide to bound: its entries have no finite range over it, or are no turn within theirs.
    // `last`, for a piece halved no further: an angle that passes 180 reads as any over it, and the algebra still shows a turn.
    let boxed = |s: (f64, f64), last: bool| -> Option<(V3, V3)> {
        let c = match &slider {
            Some((k, ctx)) => ctx.with_param(*k, s),
            None => Ctx { t: ink_core::eval::span_mid(s), t_span: Some(s), ..ctx.clone() },
        };
        let read = |t: &Tape| Some(ink_core::eval::eval_interval(t, &c, o, None)).filter(|x| x.lo.is_finite() && x.hi.is_finite());
        let r: Vec<I> = r.iter().map(read).collect::<Option<_>>()?;
        let algebra = || last.then(|| ink_kernel::rigid::turn_bounds(g, &at.r, &c)).flatten().and_then(|b| b.slack());
        let slack = at.slack.or_else(|| ink_kernel::rigid::turn_within(&r).slack()).or_else(algebra)?;
        let d = interval::mul_up(slack, far);
        let p: [I; 3] = std::array::from_fn(|k| match d == 0.0 {
            true => I::new(lo[k], hi[k]),
            false => I::new(interval::sub_o(I::point(lo[k]), I::point(d)).lo, interval::add_o(I::point(hi[k]), I::point(d)).hi),
        });
        let mut b = ([0.0; 3], [0.0; 3]);
        for j in 0..3 {
            let x = (0..3).fold(read(&t[j])?, |x, k| interval::add_o(x, interval::mul_o(r[3 * j + k], p[k])));
            if !(x.lo.is_finite() && x.hi.is_finite()) {
                return None;
            }
            (b.0[j], b.1[j]) = (x.lo, x.hi);
        }
        Some(b)
    };
    let n = SWEPT_PIECES;
    let mut todo: Vec<(f64, f64)> = (0..n)
        .rev()
        .map(|i| (span.0 + (span.1 - span.0) * i as f64 / n as f64, if i + 1 == n { span.1 } else { span.0 + (span.1 - span.0) * (i + 1) as f64 / n as f64 }))
        .collect();
    let mut out = Vec::new();
    while let Some(s) = todo.pop() {
        let b = boxed(s, false);
        let m = ink_core::eval::span_mid(s);
        let halves = s.1 - s.0 > finest && s.0 < m && m < s.1;
        match b {
            Some(b) if !(refine && halves && size(&b) > own * (1.0 + BLUR_SHARE)) => out.push((s, b)),
            _ if halves => todo.extend([(m, s.1), (s.0, m)]),
            _ => out.push((s, boxed(s, true)?)),
        }
    }
    Some(out)
}

const BLUR_SHARE: f64 = 1.0 / 8.0;

const SWEPT_FINEST: usize = 1 << 10;

pub fn apart_over(a: &[((f64, f64), (V3, V3))], b: &[((f64, f64), (V3, V3))]) -> bool {
    meets(a, b).next().is_none()
}

/// Each stretch of time two items' boxes meet over, in order, with the box they share there.
pub(crate) fn meets<'a>(a: &'a [((f64, f64), (V3, V3))], b: &'a [((f64, f64), (V3, V3))]) -> impl Iterator<Item = ((f64, f64), (V3, V3))> + 'a {
    let (mut i, mut j) = (0, 0);
    std::iter::from_fn(move || {
        while i < a.len() && j < b.len() {
            let ((sa, ba), (sb, bb)) = (&a[i], &b[j]);
            // Closed intervals: on a tie, advance one so the other still checks the next sharing its end.
            if sa.1 <= sb.1 {
                i += 1
            } else {
                j += 1
            }
            let s = (sa.0.max(sb.0), sa.1.min(sb.1));
            let (lo, hi): (V3, V3) = (std::array::from_fn(|k| ba.0[k].max(bb.0[k])), std::array::from_fn(|k| ba.1[k].min(bb.1[k])));
            if s.0 <= s.1 && (0..3).all(|k| lo[k] <= hi[k]) {
                return Some((s, (lo, hi)));
            }
        }
        None
    })
}
