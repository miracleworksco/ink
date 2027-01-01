//! Edges located between two rays: where the crossings of neighbouring rays stop being one
//! surface seen twice, sought where predicted and else halfway until the rays are `tol.stop` apart.

use super::{EdgePoint, Tol, n64};
use crate::trace::{Camera, ClearParts, Crossing, Hits, Tracer};
use ink_core::sign::inside;
use ink_core::v3::dot;
use std::borrow::Cow;

/// Whether two crossings of neighbouring rays are one surface, the second ray `by` from the first.
fn same_surface(cam: &Camera, x: &Crossing, y: &Crossing, by: [f64; 3], tol: &Tol) -> bool {
    if x.cut != y.cut || x.enter != y.enter {
        return false;
    }
    let (nx, ny) = (n64(x.n), n64(y.n));
    !(dot(nx, ny) < tol.crease) && sloped(cam, nx, ny, by, y.t - x.t, tol.depth)
}

/// How much deeper a plane through a crossing with normal `n` reaches the ray `by` from it.
pub(super) fn slope(cam: &Camera, n: [f64; 3], by: [f64; 3]) -> Option<f64> {
    let nd = dot(n, cam.d);
    (nd.abs() > 1e-4).then(|| -dot(n, by) / nd)
}

/// Whether two crossings with normals `nx` and `ny`, `dt` apart in depth on rays `by` apart, are
/// that far apart as the planes tangent to them say, give or take `depth`.
pub(super) fn sloped(cam: &Camera, nx: [f64; 3], ny: [f64; 3], by: [f64; 3], dt: f64, depth: f64) -> bool {
    match (slope(cam, nx, by), slope(cam, ny, by)) {
        (Some(p), Some(q)) => {
            let (lo, hi) = (p.min(q), p.max(q));
            let slack = 0.5 * (hi - lo) + depth;
            dt >= lo - slack && dt <= hi + slack
        }
        // Seen edge on from one ray, the surface's depth changes without bound there.
        _ => true,
    }
}

/// How two neighbouring rays' crossings differ: the edge between them (whether it is seen, its
/// depth, its part), the crossings that make it (`x` of the first ray, `y` of the second, either
/// missing where the other has a crossing it lacks; or what each sees, where one part gives way
/// to another), and the depth of its part's next crossing behind it in either ray.
#[derive(Clone, Copy, Debug)]
struct Diff {
    visible: bool,
    depth: f64,
    part: u16,
    x: Option<Crossing>,
    y: Option<Crossing>,
    behind: f64,
}

impl Diff {
    /// The edge's point at `p`, between two rays it lies within `tol.stop` of.
    fn at(&self, p: [f64; 2]) -> [Option<EdgePoint>; 2] {
        let e = Some(EdgePoint { p, visible: self.visible, depth: self.depth, part: self.part });
        if self.visible { [e, None] } else { [None, e] }
    }
}

/// The edge between two rays, if their crossings differ, given what each sees (`fa`, `fb`): the
/// crossings may be a depth window of each ray's, those in front of it and behind it alike in
/// both. The seen edge goes before a hidden one, and of two alike the nearer.
fn differ(cam: &Camera, a: &Hits, fa: Option<&Crossing>, pa: [f64; 2], b: &Hits, fb: Option<&Crossing>, pb: [f64; 2], tol: &Tol) -> Option<Diff> {
    let by = cam.point([pb[0] - pa[0], pb[1] - pa[1]], 0.0);
    let seen = |c: &Crossing, first: Option<&Crossing>| first.is_some_and(|f| c.t <= f.t + tol.depth);
    let mut best: Option<Diff> = None;
    let mut take = |found: Diff| {
        let better = match best {
            None => true,
            Some(b) => (found.visible && !b.visible) || (found.visible == b.visible && found.depth < b.depth),
        };
        if better {
            best = Some(found);
        }
    };
    let (mut i, mut j) = (0, 0);
    while i < a.c.len() || j < b.c.len() {
        let part = match (a.c.get(i), b.c.get(j)) {
            (Some(x), Some(y)) => x.part.min(y.part),
            (Some(x), None) => x.part,
            (None, Some(y)) => y.part,
            (None, None) => break,
        };
        let i0 = i;
        while i < a.c.len() && a.c[i].part == part {
            i += 1;
        }
        let j0 = j;
        while j < b.c.len() && b.c[j].part == part {
            j += 1;
        }
        let (la, lb) = (&a.c[i0..i], &b.c[j0..j]);
        for k in 0..la.len().max(lb.len()) {
            let (x, y) = (la.get(k), lb.get(k));
            if let (Some(x), Some(y)) = (x, y)
                && same_surface(cam, x, y, by, tol)
            {
                continue;
            }
            let visible = x.is_some_and(|x| seen(x, fa)) || y.is_some_and(|y| seen(y, fb));
            let depth = x.map_or(f64::INFINITY, |x| x.t).min(y.map_or(f64::INFINITY, |y| y.t));
            let rest = |l: &[Crossing]| l.get(k..).unwrap_or_default().iter().map(|c| c.t).filter(|&t| t > depth).fold(f64::INFINITY, f64::min);
            take(Diff { visible, depth, part, x: x.copied(), y: y.copied(), behind: rest(la).min(rest(lb)) });
            break;
        }
    }
    // One part giving way to another in front, their surfaces meeting.
    if let (Some(x), Some(y)) = (fa, fb)
        && x.part != y.part
    {
        take(Diff { visible: true, depth: x.t.min(y.t), part: if x.t <= y.t { x.part } else { y.part }, x: Some(*x), y: Some(*y), behind: f64::INFINITY });
    }
    best
}

/// Where between two rays an edge they differ by lies, as a fraction of the way from the
/// first. Two faces meeting (a crease, or one part's surface through another's) meet where the
/// planes tangent to them at the two rays do. Else a crossing comes or goes (a silhouette, a
/// limb, a step): the part's field, at a depth in its material on one side and air on the other
/// (mid-chord, where a limb closes), changes sign between the rays, and a Newton step from the
/// nearer to zero says where.
fn predict(tracer: &Tracer, pa: [f64; 2], pb: [f64; 2], e: &Diff) -> Option<f64> {
    let cam = &tracer.cam;
    let by = cam.point([pb[0] - pa[0], pb[1] - pa[1]], 0.0);
    let inside_way = |s: f64| (s > 0.0 && s < 1.0).then_some(s);
    if let (Some(x), Some(y)) = (e.x, e.y)
        && x.enter == y.enter
        && !x.cut
        && !y.cut
    {
        // A plane through a crossing reaches the ray a fraction `s` of the way across this much deeper.
        if let (Some(sa), Some(sb)) = (slope(cam, n64(x.n), by), slope(cam, n64(y.n), by))
            && let Some(s) = inside_way((y.t - x.t - sb) / (sa - sb))
        {
            return Some(s);
        }
        if x.part != y.part {
            return None;
        }
    }
    let step = dot(by, by).sqrt();
    // Smooth silhouette (limb) predictor: on a curved limb, the surface satisfies both
    // `f(p, t) = 0` and `df/dt(p, t) = 0`. Estimate the limb depth `t_limb` along the ray from
    // `df/dt` and `d^2f/dt^2` at the hitting crossing, then take a Newton step across `by` at
    // `t_limb`. Converges superlinearly on curved wires/blades/cylinders instead of linearly.
    let hit_side = if tracer.first_only() {
        match (e.x, e.y) {
            (Some(x), None) if x.enter && !x.cut => Some((pa, x, by, true)),
            (None, Some(y)) if y.enter && !y.cut => Some((pb, y, by.map(|v| -v), false)),
            (Some(x), Some(y)) if x.part == y.part && x.enter && y.enter && !x.cut && !y.cut => {
                if x.t < y.t {
                    Some((pa, x, by, true))
                } else if y.t < x.t {
                    Some((pb, y, by.map(|v| -v), false))
                } else {
                    None
                }
            }
            _ => None,
        }
    } else {
        None
    };
    if let Some((p_hit, c_hit, by_out, hit_is_a)) = hit_side {
        let delta = (0.05 * step).max(1e-6);
        let g0 = tracer.field(e.part, p_hit, c_hit.t);
        let g1 = tracer.field(e.part, p_hit, c_hit.t + delta);
        let gd = |g: [f64; 4]| g[1] * cam.d[0] + g[2] * cam.d[1] + g[3] * cam.d[2];
        let (g0_d, g1_d) = (gd(g0), gd(g1));
        let g_tt = (g1_d - g0_d) / delta;
        if g0_d < 0.0 && g_tt > 0.0 && g_tt.is_finite() {
            let max_dt = (50.0 * step).min(if e.behind.is_finite() { (e.behind - c_hit.t).max(0.0) } else { f64::INFINITY });
            let dt = -g0_d / g_tt;
            if dt > 0.0 && dt < max_dt {
                let gl = tracer.field(e.part, p_hit, c_hit.t + dt);
                if gl[0] < 0.0 && gl[0].is_finite() {
                    let rate = gl[1] * by_out[0] + gl[2] * by_out[1] + gl[3] * by_out[2];
                    if rate > 0.0
                        && let Some(u) = inside_way(-gl[0] / rate)
                    {
                        return Some(if hit_is_a { u } else { 1.0 - u });
                    }
                }
            }
        }
    }
    let t = if e.behind.is_finite() { 0.5 * (e.depth + e.behind) } else { e.depth + step };
    let (fa, fb) = (tracer.field(e.part, pa, t), tracer.field(e.part, pb, t));
    if inside(fa[0]) == inside(fb[0]) {
        return None;
    }
    // The field's rate along the way across.
    let rate = |f: [f64; 4]| f[1] * by[0] + f[2] * by[1] + f[3] * by[2];
    let newton = if fa[0].abs() <= fb[0].abs() { -fa[0] / rate(fa) } else { 1.0 - fb[0] / rate(fb) };
    inside_way(newton).or_else(|| inside_way(fa[0] / (fa[0] - fb[0])))
}

/// How a bracket's edge is sought: the last place predicted for it, and how many more
/// predictions it may take before halving alone.
#[derive(Clone, Copy, Debug)]
pub(super) struct Guess {
    last: Option<[f64; 2]>,
    tries: u8,
}

impl Guess {
    pub(super) const NEW: Guess = Guess { last: None, tries: 8 };
    /// Halving alone.
    #[cfg(test)]
    pub(super) const HALVE: Guess = Guess { last: None, tries: 0 };
}

/// Stack-allocated split result: at most 2 interior cut points and at most 3 sub-brackets.
struct Split {
    cuts: [[f64; 2]; 2],
    ncuts: usize,
    guesses: [Guess; 3],
    nguesses: usize,
}

impl Split {
    fn halve(mid: [f64; 2], g: Guess) -> Self {
        Self { cuts: [mid, [0.0; 2]], ncuts: 1, guesses: [g, g, g], nguesses: 2 }
    }
}

/// Where to cast the rays that split a bracket between two rays that differ by `e`, in order,
/// and how each of the brackets they make (one more) is sought. A first prediction gets one ray
/// beside it, leaving a bracket with an end close to the edge, from which the next is closer
/// still. Once predictions settle, two rays either side of one, twice as far as it last moved
/// (and at least a quarter of `tol.stop`), bracket the edge closely from both sides, or end the
/// search. Where none can be made, or after `tries`, the bracket is halved, so no edge takes
/// more than a few rays over halving's.
fn split(tracer: &Tracer, pa: [f64; 2], pb: [f64; 2], e: &Diff, tol: &Tol, guess: Guess, apart: f64) -> Split {
    let lerp = |s: f64| [pa[0] + s * (pb[0] - pa[0]), pa[1] + s * (pb[1] - pa[1])];
    if guess.tries == 0 {
        return Split::halve(lerp(0.5), guess);
    }
    let next = Guess { last: None, tries: guess.tries - 1 };
    let Some(s) = predict(tracer, pa, pb, e) else { return Split::halve(lerp(0.5), next) };
    let at = lerp(s);
    let near = Guess { last: Some(at), ..next };
    let d = 0.25 * tol.stop / apart;
    let Some(moved) = guess.last.map(|l| (at[0] - l[0]).abs().max((at[1] - l[1]).abs()) / apart) else {
        // Off the prediction itself, which may be exactly on a face seen edge on.
        return Split::halve(lerp((s + 0.618 * d).clamp(d, 1.0 - d)), near);
    };
    // If predictions moved widely (e.g. along a smooth curved surface rather than a settled
    // crease/limb), halve cleanly instead of emitting an empty or near-endpoint cut list.
    if moved >= 0.25 {
        return Split::halve(lerp(0.5), next);
    }
    let w = d.max(2.0 * moved);
    let mut cuts = [[0.0; 2]; 2];
    let mut ncuts = 0;
    let mut guesses = [next; 3];
    let mut nguesses = 0;
    if s - w > 0.0 {
        cuts[ncuts] = lerp(s - w);
        ncuts += 1;
        guesses[nguesses] = next;
        nguesses += 1;
    }
    guesses[nguesses] = near;
    nguesses += 1;
    // Unevenly either side, so no ray halving between them lands on the prediction.
    if s + 1.25 * w < 1.0 {
        cuts[ncuts] = lerp(s + 1.25 * w);
        ncuts += 1;
        guesses[nguesses] = next;
        nguesses += 1;
    }
    if ncuts == 0 {
        return Split::halve(lerp(0.5), next);
    }
    Split { cuts, ncuts, guesses, nguesses }
}

/// Bit-identical specialization of `differ` for `first_only && !hidden` rays (0 or 1 crossing each).
#[inline]
fn differ_first_only(cam: &Camera, fa: Option<Crossing>, pa: [f64; 2], fb: Option<Crossing>, pb: [f64; 2], tol: &Tol) -> Option<Diff> {
    match (fa, fb) {
        (None, None) => None,
        (Some(x), None) => Some(Diff { visible: true, depth: x.t, part: x.part, x: Some(x), y: None, behind: f64::INFINITY }),
        (None, Some(y)) => Some(Diff { visible: true, depth: y.t, part: y.part, x: None, y: Some(y), behind: f64::INFINITY }),
        (Some(x), Some(y)) if x.part == y.part => {
            let by = cam.point([pb[0] - pa[0], pb[1] - pa[1]], 0.0);
            // The deeper of the two is the part's next crossing behind the edge (a step's far face).
            let behind = if x.t == y.t { f64::INFINITY } else { x.t.max(y.t) };
            if same_surface(cam, &x, &y, by, tol) { None } else { Some(Diff { visible: true, depth: x.t.min(y.t), part: x.part, x: Some(x), y: Some(y), behind }) }
        }
        (Some(x), Some(y)) => {
            // Exact match to `differ`'s part-order loop tie-breaking: smaller `part` is visited first
            // and replaced by larger `part` only on strictly smaller depth.
            let take_x = if x.part < y.part { x.t <= y.t } else { x.t < y.t };
            if take_x {
                Some(Diff { visible: true, depth: x.t, part: x.part, x: Some(x), y: None, behind: f64::INFINITY })
            } else {
                Some(Diff { visible: true, depth: y.t, part: y.part, x: None, y: Some(y), behind: f64::INFINITY })
            }
        }
    }
}

/// Whether two `first_only` neighbouring rays differ and require edge location.
#[inline]
pub(super) fn has_diff_first_only(cam: &Camera, fa: Option<Crossing>, pa: [f64; 2], fb: Option<Crossing>, pb: [f64; 2], tol: &Tol) -> bool {
    differ_first_only(cam, fa, pa, fb, pb, tol).is_some()
}

/// Visible-edge search for `first_only && !hidden` views.
pub(super) fn locate_first_only(tracer: &Tracer, pa: [f64; 2], fa: Option<Crossing>, pb: [f64; 2], fb: Option<Crossing>, tol: &Tol, guess: Guess) -> Option<EdgePoint> {
    let e = differ_first_only(&tracer.cam, fa, pa, fb, pb, tol)?;
    let (apart, pm) = between(pa, pb);
    if apart <= tol.stop || pm == pa || pm == pb {
        return Some(EdgePoint { p: pm, visible: true, depth: e.depth, part: e.part });
    }
    let clear = match (fa, fb) {
        (Some(a), Some(b)) => tracer.clear_foreground(pa, pb, [a.part, b.part], a.t.max(b.t) + apart),
        (Some(a), None) | (None, Some(a)) => tracer.clear_foreground(pa, pb, [a.part, u16::MAX], a.t + apart),
        (None, None) => None,
    };
    locate_first_only_in(tracer, pa, fa, pb, fb, e, apart, pm, tol, guess, clear.as_ref())
}

fn locate_first_only_in(
    tracer: &Tracer,
    pa: [f64; 2],
    fa: Option<Crossing>,
    pb: [f64; 2],
    fb: Option<Crossing>,
    e: Diff,
    apart: f64,
    pm: [f64; 2],
    tol: &Tol,
    guess: Guess,
    clear: Option<&ClearParts>,
) -> Option<EdgePoint> {
    if apart <= tol.stop || pm == pa || pm == pb {
        return Some(EdgePoint { p: pm, visible: true, depth: e.depth, part: e.part });
    }
    if let (Some(a), Some(b)) = (e.x, e.y)
        && !a.cut
        && !b.cut
        && dot(n64(a.n), n64(b.n)) >= tol.crease
        && tracer.same_jump(pa, a, pb, b, tol.depth, tol.crease)
    {
        return None;
    }
    let sp = split(tracer, pa, pb, &e, tol, guess, apart);
    let mut mid_p = [[0.0; 2]; 2];
    let mut mid_f: [Option<Crossing>; 2] = [None, None];
    let prefer = match (fa, fb) {
        (Some(a), Some(b)) if b.t < a.t => [b.part, a.part],
        _ => [fa.map_or(u16::MAX, |c| c.part), fb.map_or(u16::MAX, |c| c.part)],
    };
    let margin = (0.25 * apart).max(1e-5);
    let make_hint = |c: Option<Crossing>, cp: [f64; 2], p: [f64; 2]| -> Option<(u16, f64, f64)> {
        let c = c.filter(|c| !c.cut)?;
        let by = tracer.cam.point([p[0] - cp[0], p[1] - cp[1]], 0.0);
        let n = n64(c.n);
        let nd = dot(n, tracer.cam.d);
        (nd.abs() > 0.1).then(|| (c.part, c.t - dot(n, by) / nd, margin))
    };
    for k in 0..sp.nguesses {
        if k < sp.ncuts {
            let p = sp.cuts[k];
            mid_p[k] = p;
            let mut hints = [(0u16, 0.0f64, 0.0f64); 2];
            let mut nh = 0usize;
            let (first_c, first_p, second_c, second_p) = match (fa, fb) {
                (Some(a), Some(b)) if b.t < a.t => (fb, pb, fa, pa),
                _ => (fa, pa, fb, pb),
            };
            if let Some(h) = make_hint(first_c, first_p, p) {
                hints[nh] = h;
                nh += 1;
            }
            if second_c.map(|c| c.part) != first_c.map(|c| c.part)
                && let Some(h) = make_hint(second_c, second_p, p)
            {
                hints[nh] = h;
                nh += 1;
            }
            mid_f[k] = tracer.seen_hinted(p, &prefer, &hints[..nh], clear, f64::INFINITY);
        }
        let (p0, f0) = if k == 0 { (pa, fa) } else { (mid_p[k - 1], mid_f[k - 1]) };
        let (p1, f1) = if k < sp.ncuts { (mid_p[k], mid_f[k]) } else { (pb, fb) };
        if let Some(sub_e) = differ_first_only(&tracer.cam, f0, p0, f1, p1, tol) {
            let (sub_apart, sub_pm) = between(p0, p1);
            if let Some(found) = locate_first_only_in(tracer, p0, f0, p1, f1, sub_e, sub_apart, sub_pm, tol, sp.guesses[k], clear) {
                return Some(found);
            }
        }
    }
    None
}

/// The edges still sought between two rays: the seen one, the hidden one.
type Want = [bool; 2];

/// Whether two rays that differ by `e` may hold an edge sought: a hidden one wherever they
/// differ, a seen one only where what they see does.
fn sought(e: &Diff, want: Want) -> bool {
    want[1] || (want[0] && e.visible)
}

/// What is still sought once `found` is.
fn left(want: Want, found: &[Option<EdgePoint>; 2]) -> Want {
    [want[0] && found[0].is_none(), want[1] && found[1].is_none()]
}

/// The edges between two rays, located: the first seen one and the first hidden one, each
/// searched for (`split`) until its rays are `tol.stop` apart. A part whose difference fades as
/// its rays near (a curved surface, no edge) is left for the rest, so a fillet beside an edge
/// does not hide it, and a hidden edge crossing a seen one within a pixel does not break it.
///
/// What is no longer sought is not searched for (`Want`): once the hidden edge is found, or where
/// hidden edges are not drawn, two rays that differ only behind what they see hold no seen edge
/// but one that comes and goes between them, which a ray's pitch misses anyway. Behind a
/// modelled thread every two rays have a handful of hidden edges between them (its flanks'
/// limbs), each of which was located in turn for a seen edge that is not there: a gearbox plate
/// with nine tapped holes spent half its drawing so.
///
/// Where every ray traces every crossing (hidden edges are drawn), the rays between are traced
/// only over the depths where the two differ (`window`), and for what they see: `windowed`, as
/// every drawing is scanned.
pub(super) fn locate_in(tracer: &Tracer, pa: [f64; 2], ha: &Hits, pb: [f64; 2], hb: &Hits, tol: &Tol, hidden: bool, windowed: bool, guess: Guess) -> [Option<EdgePoint>; 2] {
    let want = [true, hidden];
    let (a, b) = (Ray::whole(pa, ha), Ray::whole(pb, hb));
    // Skip depth-window setup when the two rays already agree on all sought edges.
    if differ(&tracer.cam, &a.hits, a.seen.as_ref(), a.p, &b.hits, b.seen.as_ref(), b.p, tol).filter(|e| sought(e, want)).is_none() {
        return [None, None];
    }
    if windowed
        && hidden
        && !tracer.first_only()
        && let Some((lo, hi)) = window(tracer, pa, ha, pb, hb, tol)
    {
        let within = |r: &Ray| Ray { p: r.p, hits: Cow::Owned(Hits { c: r.hits.c.iter().filter(|c| lo < c.t && c.t < hi).copied().collect() }), seen: r.seen };
        // When both rays already see the same part in front of `lo` (and no other part has a
        // crossing in front of `lo`), `window` proved every crossing inside `(lo, hi)` is
        // strictly behind what is seen (`c.t > lo > seen.t + tol.depth`) and no part-switch
        // occurs on `seen`, so `tracer.seen(p, lo)` does not need to be cast on every ray.
        let front_seen = if lo > f64::NEG_INFINITY {
            match (a.seen, b.seen) {
                (Some(sa), Some(sb)) if sa.part == sb.part && sa.t < lo && sb.t < lo && ha.c.iter().chain(&hb.c).all(|c| c.t >= lo || c.part == sa.part) => {
                    Some(Crossing { t: sa.t.min(sb.t), ..sa })
                }
                _ => None,
            }
        } else {
            None
        };
        // The rays between traced over the window alone, and what each sees: in front of the
        // window where the ends see something there (and then it must be), else the window's
        // nearest, else whatever is behind it.
        let found = search(tracer, &within(&a), &within(&b), tol, want, guess, &|p, _, _| {
            let hits = tracer.cast_between(p, lo, hi);
            let seen = if let Some(s) = front_seen {
                Some(s)
            } else if lo > f64::NEG_INFINITY {
                Some(tracer.seen(p, lo)?)
            } else {
                hits.first().copied().or_else(|| tracer.seen(p, f64::INFINITY))
            };
            Some(Ray { p, hits: Cow::Owned(hits), seen })
        });
        if let Some(found) = found {
            return found;
        }
    }
    // Every ray between traced whole; in a tracer that stops at what is seen, the parts seen
    // beside it tried first.
    search(tracer, &a, &b, tol, want, guess, &|p, a, b| {
        let hits = tracer.cast_preferring(p, &[a.seen, b.seen].map(|c| c.map_or(u16::MAX, |c| c.part)));
        Some(Ray { p, seen: hits.first().copied(), hits: Cow::Owned(hits) })
    })
    .expect("a ray traced whole is always cast")
}

/// The two rays' distance apart (the larger of its two components) and the point midway.
pub(super) fn between(pa: [f64; 2], pb: [f64; 2]) -> (f64, [f64; 2]) {
    ((pb[0] - pa[0]).abs().max((pb[1] - pa[1]).abs()), [0.5 * (pa[0] + pb[0]), 0.5 * (pa[1] + pb[1])])
}

/// A ray as the search sees it: its crossings (all of them, or a depth window's), and what it
/// sees (wherever that is).
struct Ray<'h> {
    p: [f64; 2],
    hits: Cow<'h, Hits>,
    seen: Option<Crossing>,
}

impl<'h> Ray<'h> {
    /// A ray traced whole.
    fn whole(p: [f64; 2], hits: &'h Hits) -> Ray<'h> {
        Ray { p, hits: Cow::Borrowed(hits), seen: hits.first().copied() }
    }
}

/// The edges between rays `a` and `b` (`locate`), each ray between them cast by `cast` (given
/// the two it falls between): None where one is not as `cast` needs it (it finds none).
fn search<'h>(
    tracer: &Tracer,
    a: &Ray<'h>,
    b: &Ray<'h>,
    tol: &Tol,
    want: Want,
    guess: Guess,
    cast: &dyn Fn([f64; 2], &Ray, &Ray) -> Option<Ray<'static>>,
) -> Option<[Option<EdgePoint>; 2]> {
    let Some(e) = differ(&tracer.cam, &a.hits, a.seen.as_ref(), a.p, &b.hits, b.seen.as_ref(), b.p, tol).filter(|e| sought(e, want)) else { return Some([None, None]) };
    let (apart, pm) = between(a.p, b.p);
    if apart <= tol.stop || pm == a.p || pm == b.p {
        return Some(e.at(pm));
    }
    let sp = split(tracer, a.p, b.p, &e, tol, guess, apart);
    let mut rays: [Option<Ray<'h>>; 2] = [None, None];
    let mut found = [None, None];
    for k in 0..sp.nguesses {
        if k < sp.ncuts {
            rays[k] = Some(cast(sp.cuts[k], a, b)?);
        }
        let r0 = if k == 0 { a } else { rays[k - 1].as_ref().unwrap() };
        let r1 = if k < sp.ncuts { rays[k].as_ref().unwrap() } else { b };
        let part = search(tracer, r0, r1, tol, left(want, &found), sp.guesses[k], cast)?;
        found = [found[0].or(part[0]), found[1].or(part[1])];
        if left(want, &found) == [false; 2] {
            break;
        }
    }
    Some(found)
}

/// The depths between which two neighbouring rays' crossings differ, where tracing the rays
/// between over those depths alone finds the same edges: `(lo, hi)`, either open.
///
/// Each part's crossings are alike in the two rays from the front up to some number, and from
/// the back up to some number; the rest differ. `lo` is set in the gap in depth before the
/// first that differ, `hi` in the gap after the last: crossings in front of `lo` are as many in
/// either ray and alike pair by pair, and so are those behind `hi`, and no ray between the two
/// has any part's surface within a quarter of either gap of it (the field's interval over that
/// slab of them is proven all material or all air), so each crossing stays on its side of it
/// along the way. The rays between are then taken to have alike crossings in front and behind
/// too: an edge there would have to come and go again between two rays, which is one a ray's
/// pitch misses anyway.
///
/// With crossings in front of `lo`, each ray sees one of them (`locate_in` checks the
/// rays between), more than `tol.depth` nearer than any in the window: its edges are hidden.
fn window(tracer: &Tracer, pa: [f64; 2], ha: &Hits, pb: [f64; 2], hb: &Hits, tol: &Tol) -> Option<(f64, f64)> {
    if tracer.cut.is_some() {
        return None;
    }
    let cam = &tracer.cam;
    let by = cam.point([pb[0] - pa[0], pb[1] - pa[1]], 0.0);
    // Each part's crossings alike from the front and from the back.
    let mut alike: Vec<(u16, usize, usize)> = Vec::new();
    let (mut first, mut last) = (f64::INFINITY, f64::NEG_INFINITY);
    let mut parts: Vec<u16> = ha.c.iter().chain(&hb.c).map(|c| c.part).collect();
    parts.sort_unstable();
    parts.dedup();
    for part in parts {
        let (la, lb) = (ha.of(part), hb.of(part));
        let n = la.len().min(lb.len());
        let front = (0..n).take_while(|&i| same_surface(cam, &la[i], &lb[i], by, tol)).count();
        let back = (0..n - front).take_while(|&j| same_surface(cam, &la[la.len() - 1 - j], &lb[lb.len() - 1 - j], by, tol)).count();
        for c in la[front..la.len() - back].iter().chain(&lb[front..lb.len() - back]) {
            first = first.min(c.t);
            last = last.max(c.t);
        }
        alike.push((part, front, back));
    }
    if first > last {
        return None;
    }
    let depths = || ha.c.iter().chain(&hb.c).map(|c| c.t);
    // A side of the window: where in the gap beside the crossings that differ it can be, and
    // how far from it every ray's surfaces stay; none where no crossing is beyond it.
    let side = |gap: Option<f64>, edge: f64, before: bool| -> Option<f64> {
        let gap = gap?;
        let at = 0.5 * (gap + edge);
        let clear = 0.25 * (edge - gap).abs();
        let count = |l: &[Crossing]| l.iter().filter(|c| (c.t < at) == before).count();
        let fits = clear > tol.depth
            && alike.iter().all(|&(part, front, back)| {
                let (na, nb) = (count(ha.of(part)), count(hb.of(part)));
                na == nb && na <= if before { front } else { back }
            })
            && tracer.clear(pa, pb, at - clear, at + clear);
        fits.then_some(at)
    };
    let before = depths().filter(|&t| t < first).fold(None, |m: Option<f64>, t| Some(m.map_or(t, |m| m.max(t))));
    let after = depths().filter(|&t| t > last).fold(None, |m: Option<f64>, t| Some(m.map_or(t, |m| m.min(t))));
    let lo = side(before, first, true);
    let hi = side(after, last, false);
    (lo.is_some() || hi.is_some()).then(|| (lo.unwrap_or(f64::NEG_INFINITY), hi.unwrap_or(f64::INFINITY)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repetition_boundary_is_smooth_until_a_lip_hides_it() {
        use crate::model::Model;
        use std::path::Path;
        // The switch at y=x is a plane. Each branch has a gradient along y
        // alone, which would send a slope-based search down both halves.
        let src = r#"(import "std")
            (body step (shape (max (box 10 10 10) (- (+ 0.5 (* 0.001 y)) (floor (+ 1 (- y x)))))))
            (body lip (shape (move (box 0.06 0.1 1) 0.44 -2 0)))
            (body joined (shape (min (move (box 0.06 0.1 1) 0.44 -2 0)
                (max (box 10 10 10) (- (+ 0.5 (* 0.001 y)) (floor (+ 1 (- y x))))))))
            (assembly root (instance back step) (instance front lip))"#;
        for target in [Some("step"), Some("joined"), None] {
            let model = Model::load_str(src, "step", Path::new(env!("CARGO_MANIFEST_DIR")), target).unwrap();
            let cam = Camera::FRONT;
            let (lo, hi, _) = cam.window(model.lo, model.hi);
            let tracer = Tracer::of(&model, cam, (lo, hi), 2.0, None, true, None);
            let tol = Tol::for_extent(model.extent());
            let (a, b) = ([0.38, 0.1], [0.5, 0.1]);
            let (fa, fb) = (tracer.seen(a, f64::INFINITY), tracer.seen(b, f64::INFINITY));
            let edge = locate_first_only(&tracer, a, fa, b, fb, &tol, Guess::NEW);
            if target != Some("step") {
                let e = edge.unwrap();
                assert!((e.p[0] - 0.41).abs() <= tol.stop, "{e:?}");
            } else {
                assert!(edge.is_none());
                let rays = tracer.rays.load(std::sync::atomic::Ordering::Relaxed);
                assert!(rays < 64, "{rays} rays");
            }
        }
    }

    #[test]
    fn nested_floor_step_inside_repetition_argument_is_never_skipped() {
        use crate::model::Model;
        // Inner floors create a 0.25 mm protruding ridge strictly between x=0.38 and x=0.50
        // while leaving both endpoints on the same smooth plane y=x with identical gradients.
        // Because interval gradients set d(floor)=0, same_jump must not trust ins.a's gradient
        // when an inner jump is active on the proof box.
        let src = r#"(import "std")
            (def pulse (- (floor (* 10 (- x 0.43))) (floor (* 10 (- x 0.45)))))
            (body ridged (shape (max (box 10 10 10)
                (- (+ 0.5 (* 0.001 y)) (floor (+ 1 (- y x) (* 0.05 pulse)))))))"#;
        let model = Model::of(src);
        let cam = Camera::FRONT;
        let (lo, hi, _) = cam.window(model.lo, model.hi);
        let tracer = Tracer::of(&model, cam, (lo, hi), 2.0, None, true, None);
        let tol = Tol::for_extent(model.extent());
        let (a, b) = ([0.38, 0.1], [0.50, 0.1]);
        let (fa, fb) = (tracer.seen(a, f64::INFINITY), tracer.seen(b, f64::INFINITY));
        let edge = locate_first_only(&tracer, a, fa, b, fb, &tol, Guess::NEW);
        let e = edge.expect("inner floor ridge between pa and pb must be found");
        assert!((e.p[0] - 0.43).abs() <= tol.stop || (e.p[0] - 0.45).abs() <= tol.stop, "{e:?}");
    }

    /// The first-only shortcut finds what `differ` does on the one crossing a first-only ray
    /// holds, field for field: `predict` reads `behind` (a step's far face) for where to look.
    #[test]
    fn differ_first_only_matches_differ() {
        let tol = Tol::for_extent(100.0);
        let normals = [[0.0, -1.0, 0.0], [0.0, -0.8, 0.6], [0.6, -0.8, 0.0]];
        let mut each = Vec::new();
        for part in [0u16, 1] {
            for t in [1.0, 2.5, 2.5 + 1e-7] {
                for n in normals {
                    for cut in [false, true] {
                        each.push(Some(Crossing { t, n, part, enter: true, cut }));
                    }
                }
            }
        }
        each.push(None);
        let (pa, pb) = ([0.0, 0.0], [0.12, 0.0]);
        for cam in [Camera::FRONT, Camera::iso()] {
            for fa in &each {
                for fb in &each {
                    let hits = |c: &Option<Crossing>| Hits { c: c.iter().copied().collect() };
                    let (ha, hb) = (hits(fa), hits(fb));
                    let whole = differ(&cam, &ha, fa.as_ref(), pa, &hb, fb.as_ref(), pb, &tol);
                    let quick = differ_first_only(&cam, *fa, pa, *fb, pb, &tol);
                    assert_eq!(format!("{quick:?}"), format!("{whole:?}"), "{fa:?} {fb:?}");
                }
            }
        }
    }
}
