use super::*;

pub(super) fn point_status(c: Comparison, x: f64) -> Status {
    let p = I::point(x);
    if c.holds_on(p) {
        Status::Holds
    } else if c.fails_on(p) {
        Status::Fails
    } else {
        Status::Unknown
    }
}

pub(crate) fn subset_field(g: &mut ink_core::graph::Graph, a: u32, b: u32) -> u32 {
    let nb = g.neg(b);
    g.max(a, nb)
}

/// `f` without the pieces of it that `zone` is made of too: what is inside one of those is inside the zone, so what
/// lies outside the zone is the same without them. A contact zone is most often a piece of its own part.
pub(crate) fn beyond(g: &mut ink_core::graph::Graph, f: u32, zone: u32) -> u32 {
    use ink_core::graph::{BinOp, Node};
    let mut pieces = std::collections::HashSet::new();
    let mut stack = vec![zone];
    while let Some(n) = stack.pop() {
        let n = g.peel_tags(n);
        if pieces.insert(n)
            && let Node::Bin(BinOp::Min, a, b) = g.nodes[n as usize]
        {
            stack.extend([a, b]);
        }
    }
    let mut known = std::collections::HashMap::new();
    // Holding nothing at all, it lies nowhere.
    rest(g, f, &pieces, &mut known).unwrap_or_else(|| g.constant(1.0))
}

/// What is left of `n` once `pieces` are gone from it: none where they are all of it.
fn rest(g: &mut ink_core::graph::Graph, n: u32, pieces: &std::collections::HashSet<u32>, known: &mut std::collections::HashMap<u32, Option<u32>>) -> Option<u32> {
    use ink_core::graph::{BinOp, Node};
    let at = g.peel_tags(n);
    if pieces.contains(&at) {
        return None;
    }
    if let Some(&r) = known.get(&at) {
        return r;
    }
    let r = match g.nodes[at as usize] {
        Node::Bin(op @ (BinOp::Min | BinOp::Max), a, b) => match (rest(g, a, pieces, known), rest(g, b, pieces, known)) {
            (Some(x), Some(y)) if (x, y) == (a, b) => Some(n),
            (Some(x), Some(y)) => Some(if op == BinOp::Min { g.min(x, y) } else { g.max(x, y) }),
            (x, y) if op == BinOp::Min => x.or(y),
            _ => None,
        },
        _ => Some(n),
    };
    known.insert(at, r);
    r
}

pub(crate) fn subset_reach(a: u32, _b: u32) -> u32 {
    a
}

pub(super) fn shallow(v: &mut ModelView, f: u32, tol: f64, res: Option<f64>) -> Check {
    shallow_except(v, f, None, tol, res)
}

pub(super) fn shallow_except(v: &mut ModelView, f: u32, except: Option<(u32, u32)>, tol: f64, res: Option<f64>) -> Check {
    let (mut p, whole, tape) = v.prove_except(f, except, res, tol);
    if except.is_none() && matches!(p.verdict, Verdict::Unknown { .. }) {
        let r = v.reach(f);
        try_ball(&mut p, &tape, &v.ctx, (r.lo, r.hi));
    }
    let points = if p.exact { Vec::new() } else { Held::scoped(&p, &tape, &v.ctx) };
    let held = Some(Held::confirmed_at(p.exact, points, &tape, &v.ctx));
    Check { held, ..emptied(p, whole) }
}

pub(super) fn check_print(v: &mut ModelView, p: &crate::PrintRegion, res: Option<f64>, tol: f64) -> Check {
    if !(tol > 0.0 && tol.is_finite()) {
        return checked(Status::Unknown, Evidence::NotCovered("printability checking requires a finite positive accuracy".into()));
    }
    let shape_id = match p.region {
        Some(r) => v.doc.g.max(p.shape, r),
        None => p.shape,
    };
    let reach = v.reach(shape_id);
    if reach.stopped || ink_kernel::stop::reached() {
        return checked(Status::Unknown, Evidence::Stopped);
    }
    let whole = reach.whole;
    let tape = |id| Arc::new(Tape::new(&v.doc.g, id));
    let spec = ink_kernel::query::PrintSpec {
        shape: tape(p.shape),
        region: p.region.map(tape),
        exclude: p.exclude.map(tape),
        bed: tape(p.bed),
        slope: tape(p.slope),
        height: tape(p.height),
        bridge: p.bridge.as_ref().map(|b| ink_kernel::query::BridgeQuery {
            dirs: b.dirs.iter().map(|[x, y]| [tape(*x), tape(*y)]).collect(),
            span: tape(b.span),
            step: tape(b.step),
            fail_on_unbridged: b.fail_on_unbridged,
        }),
    };
    let root_box = std::array::from_fn(|k| I::new(reach.lo[k].min(reach.hi[k]), reach.lo[k].max(reach.hi[k])));
    let h_iv = ink_core::eval::eval_interval(&spec.height, &v.ctx.into_scope(), root_box, None);
    if h_iv.lo.is_nan() || h_iv.hi.is_nan() || h_iv.hi <= 0.0 || h_iv.lo == f64::INFINITY {
        return checked(Status::Unknown, Evidence::NotCovered("printability lookdown height h must be finite and positive".into()));
    }
    if h_iv.hi <= tol {
        return checked(
            Status::Unknown,
            Evidence::NotCovered(format!("printability lookdown height h ({}) must exceed accuracy ({tol}); use a smaller (accuracy ...) or larger h", h_iv.hi)),
        );
    }
    let proof = ink_kernel::query::prove_print(&spec, &v.ctx, reach.lo, reach.hi, res, tol, ink_kernel::query::BOXES);
    let status = Status::of(proof.status());
    let held = (status == Status::Holds && whole).then_some(if proof.exact { Held::Outright } else { Held::ToAccuracy { near: None } });
    let note = if status == Status::Unknown && p.bridge.as_ref().is_some_and(|b| !b.fail_on_unbridged) {
        Some(
            "a ceiling may lack support: no row along x or y was shown to bridge it, but a bridge may run another way. (unbridged-along part z0 a h l w dx dy) checks along the direction its bridges run",
        )
    } else {
        None
    };
    Check { held, note, ..in_window(status, whole, Evidence::Print(proof)) }
}

pub(crate) fn emptied(p: Proof, whole: bool) -> Check {
    in_window(Status::of(p.status()), whole, Evidence::Empty(p))
}

pub(crate) const NOT_TOUCHING: &str = "they come no nearer each other than the accuracy: not touching";

pub(super) fn touches(v: &mut ModelView, a: u32, b: u32, tol: f64, res: Option<f64>) -> Check {
    let f = v.doc.g.max(a, b);
    let over = shallow(v, f, tol, res);
    let overlap = Box::new(over.evidence.clone());
    if over.status != Status::Holds {
        return Check { evidence: Evidence::Touches { overlap, gap: Box::new(Evidence::Unexamined) }, ..over };
    }
    let gap = contact(v, a, b, tol, res);
    // What overlap the accuracy let pass. That they meet is shown only to the accuracy, so never outright.
    let held = over.held.filter(|h| *h != Held::Outright);
    let mut c = Check { note: gap.note, held, ..checked(gap.status, Evidence::Touches { overlap, gap: Box::new(gap.evidence) }) };
    if c.status == Status::Fails {
        c.note = Some(NOT_TOUCHING);
    }
    if gap.unbounded {
        (c.unbounded, c.in_window) = (true, gap.in_window);
    }
    c
}

pub(crate) fn contact(v: &mut ModelView, a: u32, b: u32, d: f64, res: Option<f64>) -> Check {
    let finest = if d > 0.0 { 0.5 * d } else { v.finest() };
    let mut c = clearance(v, a, b, d, res, finest);
    c.status = match c.status {
        Status::Fails => Status::Holds,
        Status::Holds => Status::Fails,
        s => s,
    };
    if c.status == Status::Holds && !v.ranged_reads(&[a, b]).is_empty() {
        if let Evidence::ClearanceSearch { verdict: Verdict::Disproven { witness, value, .. }, pair: Some((q, p)), .. } = &mut c.evidence
            && let Some((x, y)) = supported_pair(v, a, b, d, *p, *q)
        {
            (*witness, *value, *p, *q) = (y, query::distance_up(x, y), x, y);
            return c;
        }
        (c.status, c.note) = (Status::Unknown, Some(AT_ONE_VALUE));
    }
    c
}

// The overlap check covers the entire scope. A clearance witness only
// proposes a pair. Keep the points fixed in the search frame and enclose
// a neighbourhood inside each solid, including every shape allowance.
// A discontinuous field can be negative on a sheet with no interior.
fn supported_pair(v: &ModelView, a: u32, b: u32, d: f64, p: V3, q: V3) -> Option<(V3, V3)> {
    use ink_core::v3;
    let room = (d - query::distance_up(p, q)) / 4.0;
    let supported = |n, x: V3| {
        let tape = Tape::new(&v.doc.g, n);
        let inside = |x: V3| x.iter().all(|a| a.is_finite()) && eval_interval(&tape, &v.ctx, ink_core::sign::at_box(x), None).all_inside();
        if inside(x) {
            return Some(x);
        }
        // A point just inside a face may have no usable margin.
        let g = ink_core::eval::eval_grad(&tape, &v.ctx, x);
        let y = v3::sub(x, v3::scale(v3::unit([g[1], g[2], g[3]]), room));
        inside(y).then_some(y)
    };
    let (p, q) = (supported(a, p)?, supported(b, q)?);
    (query::distance_up(p, q) < d).then_some((p, q))
}

pub(crate) const AT_ONE_VALUE: &str = "over ranged params, a point or pair found shows it at one value of them, not every value. Only apart at every value fails";

pub(super) fn point(v: &mut ModelView, f: u32, at: [u32; 3], inside: bool) -> Check {
    let cmp = if inside { Cmp::Lt } else { Cmp::Ge };
    let p = at.map(|n| v.doc.scalar(n, &v.ctx));
    let coords = at.map(|n| ink_core::eval::eval_interval_scope(&Tape::new(&v.doc.g, n), &v.ctx, [I::point(0.0); 3], None));
    if coords.iter().any(|c| !(c.lo.is_finite() && c.hi.is_finite())) {
        return checked(Status::Unknown, Evidence::Point { at: p, bounds: (f64::NEG_INFINITY, f64::INFINITY) });
    }
    let reads_t = |v: &ModelView, ns: &[u32]| ns.iter().any(|&n| v.doc.g.depends_on_t(n));
    let moves: Vec<(Var, u32)> = [Var::X, Var::Y, Var::Z]
        .into_iter()
        .zip(at)
        .enumerate()
        .filter_map(|(i, (axis, n))| (coords[i] != I::point(p[i]) || !v.ranged_reads(&[n]).is_empty() || reads_t(v, &[n])).then_some((axis, n)))
        .collect();
    let p = std::array::from_fn(|i| if coords[i].contains(p[i]) { p[i] } else { coords[i].mid() });
    let ranged = !v.ranged_reads(&at).is_empty() || !v.ranged_reads(&[f]).is_empty() || (v.ctx.t_span.is_some() && (reads_t(v, &at) || reads_t(v, &[f])));
    let tape = if !moves.is_empty() {
        let w = v.doc.g.subst(f, &moves);
        Tape::new(&v.doc.g, w)
    } else {
        Tape::new(&v.doc.g, f)
    };
    let iv = ink_core::eval::eval_interval_scope(&tape, &v.ctx, p.map(I::point), None);
    let evidence = Evidence::Point { at: p, bounds: (iv.lo, iv.hi) };
    if !ranged && iv == I::point(0.0) {
        return match ink_core::sign::at(&tape, &v.ctx, p, 0.0) {
            Some(i) => checked(if i == inside { Status::Holds } else { Status::Fails }, evidence),
            None => checked(Status::Unknown, evidence),
        };
    }
    let c = Comparison::exact(cmp, 0.0);
    if c.holds_on(iv) {
        return checked(Status::Holds, evidence);
    }
    if !ranged {
        return checked(if c.fails_on(iv) { Status::Fails } else { Status::Unknown }, evidence);
    }
    let result = ranged::value_span(&tape, &v.ctx, p, c, &v.proof_options(None, 0.0));
    checked(Status::of(result.status), Evidence::ValueSpan(result))
}

pub(super) fn all_of(each: impl Iterator<Item = Status>) -> Status {
    each.fold(Status::Holds, |all, s| match (all, s) {
        (Status::Fails, _) | (_, Status::Fails) => Status::Fails,
        (Status::Holds, Status::Holds) => Status::Holds,
        _ => Status::Unknown,
    })
}

/// A direct STL read with unchanged X and Y. Its Z coordinate may vary
/// arbitrarily throughout the scope: the radial enclosure covers every Z.
fn axial_mesh(v: &ModelView, f: u32) -> Option<(&ink_core::grid::GridData, f64)> {
    use ink_core::graph::Node;
    let g = &v.doc.g;
    let f = g.peel_tags(f);
    let Node::Read(id, path, _, frame) = g.nodes[f as usize] else { return None };
    let Node::Frame([x, y, _]) = g.nodes[frame as usize] else { return None };
    if !g.paths[path as usize].is_empty() || x != g.var_node(Var::X)? || y != g.var_node(Var::Y)? {
        return None;
    }
    let grid = &g.grids[id as usize];
    let source = grid.source().filter(|s| s.kind == "mesh")?;
    Some((grid, source.measured?.0))
}

pub(super) fn apart(v: &mut ModelView, a: u32, b: u32, d: f64, res: Option<f64>, tol: f64) -> Check {
    use ink_core::interval::{add_up, sub_o};
    let search = |v: &mut ModelView, gap: f64| {
        if gap > 0.0 {
            clearance(v, a, b, gap, res, (if tol > 0.0 { 0.5 * tol } else { v.finest() }).min(gap / 16.0))
        } else {
            let f = v.doc.g.max(a, b);
            let check = shallow(v, f, tol, res);
            if f != a && f != b {
                v.forget_clipped(f);
            }
            check
        }
    };
    let Some(((ga, ea), (gb, eb))) = axial_mesh(v, a).zip(axial_mesh(v, b)) else { return search(v, d) };
    let Some((ra, rb)) = ga.radial_bounds().zip(gb.radial_bounds()) else { return search(v, d) };
    // Reverse triangle inequality in XY. The probe deviations only make
    // acceptance stricter. They are estimates, never bounds on the STL.
    let gap = sub_o(ra, rb);
    let lower = gap.lo.max(-gap.hi);
    let guarded = add_up(d, add_up(ea, eb));
    if lower > guarded {
        return checked(Status::Holds, Evidence::Vacuous("the radial bounds of the sampled shapes are farther apart than the clearance"));
    }
    // Overlapping projections say nothing about contact. Keep the original
    // search for a witness, and allow separation in Z or around the axis.
    if lower <= d {
        let nominal = search(v, d);
        if nominal.status != Status::Holds {
            return nominal;
        }
    }
    let wider = search(v, guarded);
    if wider.status == Status::Holds || wider.stopped() {
        return wider;
    }
    checked(Status::Unknown, Evidence::Unproven("the clearance could not be established with both imports' measured deviations included. Import at a finer resolution".into()))
}

/// Of two shapes, the one that is less to read first.
pub(crate) fn simpler_first(g: &ink_core::graph::Graph, a: u32, b: u32) -> [u32; 2] {
    if Tape::new(g, b).len() < Tape::new(g, a).len() { [b, a] } else { [a, b] }
}

/// Steps to read, from which on a shape may be a whole machine: how far it goes is asked only where nothing else settles.
const MACHINE: usize = 1 << 12;

pub(super) fn clearance(v: &mut ModelView, pa: u32, pb: u32, d: f64, res: Option<f64>, finest: f64) -> Check {
    let finest = res.map_or(finest, |r| r.min(finest));
    // The boxes of the two may tell by themselves. Beside a whole machine, the other's says where to look.
    let [one, other] = simpler_first(&v.doc.g, pa, pb);
    if Tape::new(&v.doc.g, other).len() > MACHINE && v.whole(one) && !v.flat(other) {
        let c = clearance_by(v, (pa, pb), d, finest, Some(one));
        if c.status != Status::Unknown || ink_kernel::stop::reached() {
            return c;
        }
    }
    clearance_by(v, (pa, pb), d, finest, None)
}

/// `about`: the one of the two whose box says where to look; else both do.
fn clearance_by(v: &mut ModelView, (pa, pb): (u32, u32), d: f64, finest: f64, about: Option<u32>) -> Check {
    let (ta, tb) = (Arc::new(Tape::new(&v.doc.g, pa)), Arc::new(Tape::new(&v.doc.g, pb)));
    for f in about.map_or(vec![pa, pb], |one| vec![one]) {
        if v.reach(f).stopped {
            return checked(Status::Unknown, Evidence::Stopped);
        }
        if v.whole(f) && v.bounds(f).is_none() {
            return checked(Status::Holds, Evidence::Vacuous("one of the shapes is empty"));
        }
    }
    let whole = about.is_some() || v.whole(pa) || v.whole(pb);
    if !whole {
        let all = query::Way { grown: ta.clone(), covered: tb.clone(), lo: [f64::NEG_INFINITY; 3], hi: [f64::INFINITY; 3], swapped: false };
        if let (verdict @ Verdict::Proven, pair, h) = query::clearance(&[all], &v.ctx, d, finest, v.search_boxes) {
            return checked(Status::Holds, Evidence::ClearanceSearch { verdict, pair, res: h });
        }
    }
    let ways = match about {
        Some(one) if one == pa => ways_about(v, (one, &ta), &tb, d, true),
        Some(one) => ways_about(v, (one, &tb), &ta, d, false),
        None => clearance_ways(v, (pa, &ta), (pb, &tb), d),
    };
    let Some(ways) = ways else {
        return checked(Status::Holds, Evidence::Vacuous("the shapes' boxes are farther apart than the clearance"));
    };
    if ways.is_empty() {
        return Check { unbounded: true, ..checked(Status::Unknown, Evidence::Unexamined) };
    }
    let (verdict, pair, h) = query::clearance(&ways, &v.ctx, d, finest, v.search_boxes);
    let status = match verdict {
        Verdict::Proven => Status::Holds,
        Verdict::Disproven { .. } => Status::Fails,
        Verdict::Unknown { .. } => Status::Unknown,
    };
    let mut c = checked(status, Evidence::ClearanceSearch { verdict, pair, res: h });
    if !whole && status != Status::Fails {
        if status == Status::Holds {
            (c.status, c.in_window) = (Status::Unknown, Some(Status::Holds));
        }
        c.unbounded = true;
    }
    c
}

/// The same where one is bounded, by its box and what of the other is within the clearance of that. `first`: it is the first of the pair.
fn ways_about(v: &mut ModelView, (one, tape): (u32, &Arc<Tape>), other: &Arc<Tape>, d: f64, first: bool) -> Option<Vec<query::Way>> {
    let grown = |(lo, hi): (V3, V3)| (lo.map(|x| (x - d).next_down()), hi.map(|x| (x + d).next_up()));
    let (lo, hi, _) = v.bounds(one)?;
    let (from, to) = grown((lo, hi));
    let near = query::focus(other, &v.ctx, from, to);
    let (from, to, _) = query::bounds(&near, &v.ctx, from, to)?;
    let within = grown((from, to));
    let (lo, hi): (V3, V3) = (std::array::from_fn(|k| lo[k].max(within.0[k])), std::array::from_fn(|k| hi[k].min(within.1[k])));
    if (0..3).any(|k| lo[k] > hi[k]) {
        return None;
    }
    let mine = query::Way { grown: other.clone(), covered: v.clipped(one), lo, hi, swapped: first };
    Some(vec![query::Way { grown: tape.clone(), covered: near, lo: from, hi: to, swapped: !first }, mine])
}

fn clearance_ways(v: &mut ModelView, (pa, ta): (u32, &Arc<Tape>), (pb, tb): (u32, &Arc<Tape>), d: f64) -> Option<Vec<query::Way>> {
    let whole = v.whole(pa) || v.whole(pb);
    let mut ways = Vec::new();
    for (cov, grown, swapped) in [(pb, pa, false), (pa, pb, true)] {
        if !(v.whole(cov) || !whole && !swapped) {
            continue;
        }
        let Some((mut lo, mut hi, _)) = v.bounds(cov) else { continue };
        if v.whole(grown) {
            let (glo, ghi, _) = v.bounds(grown).expect("not proven empty");
            for k in 0..3 {
                lo[k] = lo[k].max((glo[k] - d).next_down());
                hi[k] = hi[k].min((ghi[k] + d).next_up());
            }
        }
        if (0..3).any(|k| lo[k] > hi[k]) {
            return None;
        }
        let grown = if swapped { tb.clone() } else { ta.clone() };
        ways.push(query::Way { grown, covered: v.clipped(cov), lo, hi, swapped });
    }
    Some(ways)
}

pub struct Distance {
    pub lower: f64,
    pub upper: Option<(f64, V3, V3)>,
    pub undecided: Option<f64>,
    pub boxes: usize,
    pub stopped: bool,
}

pub fn distance(v: &mut ModelView, fa: u32, fb: u32, opts: ClaimOptions) -> Result<Distance, InkError> {
    let (Some((alo, ahi, _)), Some((blo, bhi, _))) = (v.bounds(fa), v.bounds(fb)) else { return Err(InkError::msg("a target is empty")) };
    let far = ink_core::interval::norm(std::array::from_fn(|k| (ahi[k] - blo[k]).max(bhi[k] - alo[k]).next_up()));
    let (ta, tb) = (Arc::new(Tape::new(&v.doc.g, fa)), Arc::new(Tape::new(&v.doc.g, fb)));
    let tol = opts.accuracy.unwrap_or_else(|| v.accuracy());
    let finest = opts.res.map_or(v.finest(), |r| r.min(v.finest())).min(if tol > 0.0 { 0.5 * tol } else { f64::INFINITY });
    let ways = clearance_ways(v, (fa, &ta), (fb, &tb), far).unwrap_or_default();
    let mut found = query::min_distance(&ways, &v.ctx, far, None, tol, finest, query::BOXES);
    if found.upper.is_none()
        && matches!(found.ended, Some(query::Ended::Finest | query::Ended::Limit))
        && let Some(seed) = query::inside_pair(&ta, &tb, &v.ctx, (alo, ahi), (blo, bhi), finest)
    {
        let ways = clearance_ways(v, (fa, &ta), (fb, &tb), seed.0).unwrap_or_default();
        let again = query::min_distance(&ways, &v.ctx, far, Some(seed), tol, finest, query::BOXES);
        found = query::MinDistance { lower: again.lower.max(found.lower), tested: found.tested + again.tested, ..again };
    }
    let proven = (v.whole(fa) || v.whole(fb)) && !v.inexact(&[fa, fb], &v.certified()).any();
    let stopped = found.ended == Some(query::Ended::Stopped);
    let undecided = matches!(found.ended, Some(query::Ended::Finest | query::Ended::Limit)).then(|| found.upper.map_or(far, |u| u.0) - tol);
    Ok(Distance { lower: if proven { found.lower } else { 0.0 }, upper: found.upper, undecided, boxes: found.tested, stopped })
}

/// Search only up to the requested gap. None means no closer pair exists.
/// Keep the certified lower bound distinct from the distance of the witness.
pub(super) fn distance_below(v: &mut ModelView, a: u32, b: u32, margin: f64) -> Option<(f64, Option<(f64, V3, V3)>)> {
    if v.reach(a).stopped || v.reach(b).stopped || !v.whole(a) || !v.whole(b) {
        return Some((0., None));
    }
    let (Some((al, ah, _)), Some((bl, bh, _))) = (v.bounds(a), v.bounds(b)) else { return None };
    if (0..3).any(|k| (al[k] - bh[k]).next_down() >= margin || (bl[k] - ah[k]).next_down() >= margin) {
        return None;
    }
    let (ta, tb) = (v.clipped(a), v.clipped(b));
    let ways = clearance_ways(v, (a, &ta), (b, &tb), margin)?;
    let tol = 0.0005_f64.min(margin / 16.);
    let found = query::min_distance(&ways, &v.ctx, margin, None, tol, tol / 4., v.search_boxes);
    (found.lower < margin).then_some((found.lower, found.upper))
}
