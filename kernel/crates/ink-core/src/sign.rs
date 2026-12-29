//! A shape is a regular solid: the interior of the closure of where its field is
//! below 0. A 0 with the shape on every side (faces meeting flush) is inside; one
//! with air beside it is the surface; a region where the field is 0 is air.

use crate::V3;
use crate::eval::Ctx;
use crate::interval::{I, octant};
use crate::tape::{Op, Tape};

#[inline]
pub fn inside(f: f64) -> bool {
    f < 0.0
}

impl I {
    #[inline]
    pub fn all_inside(self) -> bool {
        self.hi < 0.0
    }

    #[inline]
    pub fn none_inside(self) -> bool {
        self.lo >= 0.0
    }

    #[inline]
    pub fn may_be_inside(self) -> bool {
        !self.none_inside()
    }

    /// A surface point, the limit of points inside but not inside itself, reads 0.
    #[inline]
    pub fn clear_of_surface(self) -> bool {
        self.lo > 0.0
    }
}

/// Nearer, the field's rounding may give a 0 either sign.
fn least(p: V3) -> f64 {
    1e-9 * p.iter().fold(1.0f64, |m, x| m.max(x.abs()))
}

/// The symmetric box `at` reads around `p` (covers both `cube(4 * near)` and `next_down..next_up`).
pub fn at_box(p: V3) -> [I; 3] {
    let d = 4.0 * least(p);
    p.map(|x| I::new((x - d).min(x.next_down()), (x + d).max(x.next_up())))
}

pub fn at(tape: &Tape, ctx: &Ctx, p: V3, v: f64) -> Option<bool> {
    if v != 0.0 {
        return Some(inside(v));
    }
    let near = least(p);
    let cube = |d: f64| p.map(|x| I::new(x - d, x + d));
    let b = cube(4.0 * near);
    let full_b = at_box(p);
    let mut ch = vec![crate::tape::BOTH; tape.len()];
    let _ = crate::eval::eval_interval(tape, ctx, full_b, Some(&mut ch));
    let narrowed = ch.iter().any(|&c| c != crate::tape::BOTH).then(|| tape.simplify(&ch));
    let tape = narrowed.as_ref().unwrap_or(tape);
    // At an exact zero a strictly one-signed partial gives positive values
    // arbitrarily close. Continuity gives those positive values volume.
    let grad = crate::eval::eval_interval_grad(tape, ctx, b);
    let point = crate::eval::eval_interval(tape, ctx, p.map(I::point), None);
    if grad.l.is_finite() && grad.d.iter().any(|d| d.lo > 0.0 || d.hi < 0.0) && point == I::point(0.0) {
        return Some(false);
    }
    if solid(tape, ctx, cube(near)) {
        return Some(true);
    }
    if point != I::point(0.0) {
        // A rounded cancellation can read zero just inside a translated face.
        // Collect the linear terms before bounding an open box about the point.
        let b = p.map(|x| I::new(x.next_down(), x.next_up()));
        let r = crate::eval::eval_interval_linear(tape, ctx, &crate::eval::Region::Box(b), None);
        if r.all_inside() || r.none_inside() {
            return Some(r.all_inside());
        }
    }
    air_beside(tape, ctx, p, b, AIR_DEPTH).then_some(false)
}

const AIR_DEPTH: u32 = 2;

fn air_beside(tape: &Tape, ctx: &Ctx, p: V3, b: [I; 3], depth: u32) -> bool {
    if air(tape, ctx, b) {
        if (0..3).all(|k| b[k].lo < b[k].hi && b[k].contains(p[k])) {
            return true;
        }
        // A detached box of air may lie across another surface. Prove an
        // open cone of air with its tip at p, directed into that box.
        let q = std::array::from_fn(|k| I::new(b[k].lo - p[k], b[k].hi - p[k]));
        return (0..8).any(|o| {
            let q = octant(q, o);
            let cone = crate::eval::Region::Sector { c: p, r: [1.0; 3], q, s: I::new(0.0, 1.0) };
            q.iter().all(|i| i.lo < i.hi) && crate::eval::eval_interval_linear(tape, ctx, &cone, None).none_inside()
        });
    }
    if depth == 0 || crate::eval::eval_interval(tape, ctx, b, None).all_inside() {
        return false;
    }
    (0..8).any(|o| air_beside(tape, ctx, p, octant(b, o), depth - 1))
}

pub const SOLID: f64 = -f64::MIN_POSITIVE;

/// Mark exact zeros inside regular material. Zeros whose occupancy the local
/// bounds leave undecided are drawn as air and returned for reporting.
pub fn drawn(tape: &Tape, ctx: &Ctx, pts: &[V3], vals: &mut [f64], within: Option<([I; 3], &Tape)>) -> Vec<V3> {
    // A grid corner belongs to every brick meeting there. Use the same
    // field and symmetric neighbourhood whichever brick asks.
    let tape = within.map_or(tape, |(_, whole)| whole);
    let mut open = Vec::new();
    for (&p, v) in pts.iter().zip(vals).filter(|(_, v)| **v == 0.0) {
        match at(tape, ctx, p, *v) {
            Some(true) => *v = SOLID,
            Some(false) => {}
            None => open.push(p),
        }
    }
    open
}

/// Quick sound counterexample check at the 8 corners of a finite box `b`:
/// if any corner is provably positive (`eval_interval(corner).lo > 0`), `solid` cannot hold;
/// if any corner is provably negative (`eval_interval(corner).hi < 0`), `air` cannot hold.
fn corner_refutes(tape: &Tape, ctx: &Ctx, b: [I; 3], want_positive: bool) -> bool {
    if !b.iter().all(|iv| iv.is_finite()) {
        return false;
    }
    let corners = crate::v3::box_corners(b.map(|x| x.lo), b.map(|x| x.hi));
    let mut vals = Vec::with_capacity(8);
    crate::eval::eval_points(tape, ctx, &corners, &mut vals);
    for (c, &v) in corners.iter().zip(&vals) {
        if want_positive {
            if v > 0.0 && crate::eval::eval_interval(tape, ctx, c.map(I::point), None).lo > 0.0 {
                return true;
            }
        } else if v < 0.0 && crate::eval::eval_interval(tape, ctx, c.map(I::point), None).hi < 0.0 {
            return true;
        }
    }
    false
}

pub fn solid(tape: &Tape, ctx: &Ctx, b: [I; 3]) -> bool {
    solid_in(tape, ctx, b, None, false)
}

/// As `solid`, for a box whose 8 corners are already known to be inside and optionally with a
/// precomputed sound interval enclosure `bound` (skipping redundant `eval_interval_sign` and
/// `corner_refutes`).
pub fn solid_uncrossed(tape: &Tape, ctx: &Ctx, b: [I; 3], bound: Option<I>) -> bool {
    solid_in(tape, ctx, b, bound, true)
}

fn solid_in(tape: &Tape, ctx: &Ctx, b: [I; 3], bound: Option<I>, skip_corners: bool) -> bool {
    let r = bound.unwrap_or_else(|| crate::eval::eval_interval_sign(tape, ctx, b));
    if r.all_inside() {
        return true;
    }
    if !r.may_be_inside() {
        return false;
    }
    let ok = if r.hi <= 0.0 {
        true
    } else {
        if !skip_corners && corner_refutes(tape, ctx, b, true) {
            return false;
        }
        holds_by_cuts_levels(tape, ctx, b, &[], &|r: I| r.hi <= 0.0, Some(&|r: I| r.clear_of_surface()))
    };
    ok && tape.zeros_thin(&crate::eval::eval_interval_grad_every(tape, ctx, b))
}

/// A cell's obstacle bound and the plain range obtained on the way to it.
pub struct ObstacleCell<'a> {
    pub bound: I,
    tape: &'a Tape,
    ctx: &'a Ctx,
    b: [I; 3],
    plain: I,
}

pub fn obstacle_cells<'a>(tape: &'a Tape, ctx: &'a Ctx) -> impl Fn([I; 3]) -> ObstacleCell<'a> {
    let ranges = crate::eval::obstacle_ranges(tape, ctx);
    move |b| {
        let (bound, plain) = ranges(b);
        ObstacleCell { bound, tape, ctx, b, plain }
    }
}

impl ObstacleCell<'_> {
    /// As air or none_inside_where_faces_meet, sharing the plain range and corner test.
    pub fn air(&self) -> bool {
        let r = crate::eval::sign_from_plain(self.tape, self.ctx, self.b, Some(self.plain));
        air_in(self.tape, self.ctx, self.b, Some(r), Air::Meeting)
    }
}

enum Air {
    Ordinary,
    Uncrossed,
    Meeting,
}

pub fn air(tape: &Tape, ctx: &Ctx, b: [I; 3]) -> bool {
    air_in(tape, ctx, b, None, Air::Ordinary)
}

/// As `air`, for a box whose 8 corners are already known to be air and optionally with a
/// precomputed sound interval enclosure `bound`.
pub fn air_uncrossed(tape: &Tape, ctx: &Ctx, b: [I; 3], bound: Option<I>) -> bool {
    air_in(tape, ctx, b, bound, Air::Uncrossed)
}

fn air_in(tape: &Tape, ctx: &Ctx, b: [I; 3], bound: Option<I>, mode: Air) -> bool {
    let r = bound.unwrap_or_else(|| crate::eval::eval_interval_sign(tape, ctx, b));
    if r.none_inside() {
        return true;
    }
    let meeting = matches!(mode, Air::Meeting);
    if r.all_inside() && !meeting {
        return false;
    }
    if !matches!(mode, Air::Uncrossed) && corner_refutes(tape, ctx, b, false) {
        return false;
    }
    (!r.all_inside() && holds_by_cuts_levels(tape, ctx, b, &[], &|r: I| r.none_inside(), Some(&|r: I| r.all_inside()))) || meeting && air_at_faces(tape, ctx, b, true)
}

/// No point of the box is inside, shown where its bounds alone cannot: a cut's side on the outline's edge
/// leaves the field 0 on their plane and above 0 either side of it, and a bound over a box the plane crosses
/// reads below 0 for both. Cut where two faces meet so (`meeting`), each part's bound is its own side's. The
/// parts cover the box, so the field is at least 0 over all of it; a sliver of material between two faces a
/// hair apart is in one of the parts, and keeps that part's bound below 0.
pub fn none_inside_where_faces_meet(tape: &Tape, ctx: &Ctx, b: [I; 3]) -> bool {
    air_at_faces(tape, ctx, b, false)
}

fn air_at_faces(tape: &Tape, ctx: &Ctx, b: [I; 3], checked: bool) -> bool {
    let ls = meeting_cuts(tape, ctx, b);
    !ls.is_empty() && (checked || !corner_refutes(tape, ctx, b, false)) && holds_by_cuts_at(tape, ctx, b, &ls, &[], &|r: I| r.none_inside(), Some(&|r: I| r.all_inside()))
}

/// Candidate cut planes `(ssa_idx, value)` where two opposite faces of `tape` meet in `b`.
pub fn meeting_cuts(tape: &Tape, ctx: &Ctx, b: [I; 3]) -> Vec<(u32, f64)> {
    if faces(tape).len() < 2 || !b.iter().all(|x| x.is_finite()) {
        return Vec::new();
    }
    thread_local! {
        static VALS: std::cell::Cell<Vec<I>> = const { std::cell::Cell::new(Vec::new()) };
    }
    let mut vals = VALS.with(std::cell::Cell::take);
    let ls = meeting(tape, ctx, b, &mut vals);
    if vals.capacity() <= 65536 {
        VALS.with(|c| c.set(vals));
    }
    ls
}

/// The faces of the shapes the field's maxes and mins join: each value they read that is no max or min itself,
/// with 1 where the field rises as it does and -1 where it falls (read under one negation, of it or of a max
/// or min over it). The field is 0 on a face that bounds it.
pub fn faces(tape: &Tape) -> &[(u32, f64)] {
    use crate::graph::{BinOp, UnOp};
    const UP: u8 = 1;
    const DOWN: u8 = 2;
    tape.meets.get_or_init(|| {
        let ssa = &tape.ssa;
        let Some(root) = ssa.len().checked_sub(1) else { return Vec::new() };
        let mut ways = vec![0u8; ssa.len()];
        ways[root] = UP;
        let mut found = Vec::new();
        for (i, ins) in ssa.iter().enumerate().rev() {
            let way = ways[i];
            match ins.op {
                _ if way == 0 => {}
                Op::Bin(BinOp::Max | BinOp::Min | BinOp::Emax) => {
                    ways[ins.a as usize] |= way;
                    ways[ins.b as usize] |= way;
                }
                Op::Tag(_) | Op::Lipschitz | Op::Real | Op::Read => ways[ins.a as usize] |= way,
                Op::Un(UnOp::Neg) => ways[ins.a as usize] |= (way & UP) << 1 | (way & DOWN) >> 1,
                Op::Const(_) => {}
                _ => {
                    found.extend((way & UP != 0).then_some((i as u32, 1.0)));
                    found.extend((way & DOWN != 0).then_some((i as u32, -1.0)));
                }
            }
        }
        found
    })
}

/// Candidate cuts only. Nearly opposite readings at four corners at one moment can also come from
/// separated or independently moving faces. Only interval bounds over both parts with the original
/// time and parameter ranges can prove the box empty. Try each face at zero and follow constant
/// offsets back to shared coordinates. Cut earlier instructions first to bound their dependents.
fn meeting(tape: &Tape, ctx: &Ctx, b: [I; 3], vals: &mut Vec<I>) -> Vec<(u32, f64)> {
    use crate::graph::{BinOp, UnOp};
    if crate::eval::eval_interval_clamped(tape, ctx, b, &[], vals).is_none() {
        return Vec::new();
    }
    let crossing: Vec<(u32, f64)> = faces(tape).iter().copied().filter(|&(s, _)| vals[s as usize].lo <= 0.0 && 0.0 <= vals[s as usize].hi).collect();
    if crossing.len() < 2 {
        return Vec::new();
    }
    let box_vals = vals.clone();
    let at = Ctx { t_span: None, p_spans: Default::default(), ..ctx.clone() };
    let mut read: Vec<[f64; 4]> = vec![[0.0; 4]; crossing.len()];
    for k in 0..4 {
        let p: [I; 3] = std::array::from_fn(|j| I::point(if k == j + 1 { b[j].hi } else { b[j].lo }));
        if crate::eval::eval_interval_clamped(tape, &at, p, &[], vals).is_none() {
            return Vec::new();
        }
        for (r, &(s, way)) in read.iter_mut().zip(&crossing) {
            r[k] = way * vals[s as usize].mid();
        }
    }
    let size = b.iter().fold(1.0f64, |m, x| m.max(x.lo.abs()).max(x.hi.abs()));
    let opposite = |x: &[f64; 4], y: &[f64; 4]| (0..4).all(|k| (x[k] + y[k]).abs() <= 1e-9 * size) && (0..4).any(|k| x[k] != 0.0);
    let ssa = &tape.ssa;
    fn const_of(ssa: &[crate::tape::Ins], j: u32, depth: u8) -> Option<f64> {
        use crate::graph::{BinOp, UnOp};
        if depth == 0 {
            return None;
        }
        let ins = &ssa[j as usize];
        let v = match ins.op {
            Op::Const(k) => k,
            Op::Real | Op::Tag(_) | Op::Lipschitz | Op::Read => const_of(ssa, ins.a, depth - 1)?,
            Op::Un(UnOp::Neg) => -const_of(ssa, ins.a, depth - 1)?,
            Op::Bin(BinOp::Add) => const_of(ssa, ins.a, depth - 1)? + const_of(ssa, ins.b, depth - 1)?,
            Op::Bin(BinOp::Sub) => const_of(ssa, ins.a, depth - 1)? - const_of(ssa, ins.b, depth - 1)?,
            Op::Bin(BinOp::Mul) => const_of(ssa, ins.a, depth - 1)? * const_of(ssa, ins.b, depth - 1)?,
            Op::Bin(BinOp::Div) => const_of(ssa, ins.a, depth - 1)? / const_of(ssa, ins.b, depth - 1)?,
            _ => return None,
        };
        v.is_finite().then_some(v)
    }
    let mut out: Vec<(u32, f64)> = Vec::new();
    for (i, &(s, _)) in crossing.iter().enumerate() {
        if !(0..crossing.len()).any(|j| j != i && opposite(&read[i], &read[j])) {
            continue;
        }
        let (mut j, mut c) = (s, 0.0f64);
        loop {
            if c.is_finite() && !out.iter().any(|&(v, at)| v == j && at == c) {
                out.push((j, c));
            }
            let ins = &ssa[j as usize];
            (j, c) = match ins.op {
                Op::Bin(BinOp::Sub) => {
                    if let Some(k) = const_of(ssa, ins.b, 8) {
                        (ins.a, c + k)
                    } else if let Some(k) = const_of(ssa, ins.a, 8) {
                        (ins.b, k - c)
                    } else {
                        break;
                    }
                }
                Op::Bin(BinOp::Add) => {
                    if let Some(k) = const_of(ssa, ins.b, 8) {
                        (ins.a, c - k)
                    } else if let Some(k) = const_of(ssa, ins.a, 8) {
                        (ins.b, c - k)
                    } else {
                        break;
                    }
                }
                Op::Un(UnOp::Neg) => (ins.a, -c),
                Op::Un(UnOp::Abs) if c > 0.0 => {
                    let av = box_vals[ins.a as usize];
                    if av.lo >= 0.0 {
                        (ins.a, c)
                    } else if av.hi <= 0.0 {
                        (ins.a, -c)
                    } else {
                        break;
                    }
                }
                Op::Tag(_) | Op::Real | Op::Lipschitz | Op::Read => (ins.a, c),
                _ => break,
            };
        }
    }
    out.sort_by(|x, y| x.0.cmp(&y.0).then(x.1.total_cmp(&y.1)));
    out
}

/// A face at an angle is no box's side: the part of a box on one side of it is
/// where a value the field reads keeps to one side of the face's (`clamps`,
/// each an instruction and the bounds it keeps within). `solid` over that part
/// alone: each of its points off the box's sides is in the closure of the
/// material. A part no point is in is solid.
///
/// The field at most 0 in the part, its zeros there of no volume, shows that
/// only of a part with room (`has_room`): the part where x - y and y - x are
/// both at most 0 is the plane x = y, all of it zeros of their max.
pub fn solid_where(tape: &Tape, ctx: &Ctx, b: [I; 3], clamps: &[(usize, I)]) -> bool {
    if clamps.is_empty() {
        return solid(tape, ctx, b);
    }
    let mut vals = Vec::new();
    let Some(r) = crate::eval::eval_interval_clamped(tape, ctx, b, clamps, &mut vals) else { return true };
    if !(r.may_be_inside() && (r.hi <= 0.0 || holds_by_cuts_levels(tape, ctx, b, clamps, &|r: I| r.hi <= 0.0, None))) {
        return false;
    }
    let mut g = crate::eval::eval_interval_grad_every(tape, ctx, b);
    has_room(tape, &g, clamps)
        && (r.all_inside() || {
            within(&mut g, &vals, None);
            tape.zeros_thin(&g)
        })
}

/// Whether the part has room about its points: a direction e that every
/// bounded value changes along all over the box (`g`'s rates), rising where
/// the value is kept under a bound and falling where it is kept over one. A
/// step back along e from any point of the part is then strictly within every
/// bound, and, each value continuous, so is a ball about where it lands: all
/// of it in the part. Each point of the part off the box's sides is a limit of
/// such balls, where a field at most 0 with zeros of no volume is below 0 as
/// near to the point as wanted. Two bounds whose ways out are opposite have
/// no such e. A value's rates are read only where it and all it is computed
/// from keep within bounds that end (`Tape::bounded`): past an undefined
/// operation they are another value's.
fn has_room(tape: &Tape, g: &[crate::interval::G], clamps: &[(usize, I)]) -> bool {
    use crate::interval::{add_o, mul_o};
    let every = vec![crate::tape::BOTH; tape.len()];
    // The way out of the part across each bound.
    let mut out: Vec<[I; 3]> = Vec::new();
    for &(i, c) in clamps {
        if !(tape.continuous(i, &every) && tape.bounded(i, &|j| g[j].v)) {
            return false;
        }
        if c.hi < f64::INFINITY {
            out.push(g[i].d);
        }
        if c.lo > f64::NEG_INFINITY {
            out.push(g[i].d.map(|x| -x));
        }
    }
    if out.is_empty() {
        return true;
    }
    let unit = |v: V3| {
        let n = crate::v3::norm(v);
        (n > 0.0 && n.is_finite()).then(|| v.map(|x| x / n))
    };
    let Some(ways) = out.iter().map(|n| unit(n.map(|x| x.mid()))).collect::<Option<Vec<V3>>>() else { return false };
    let Some(e) = unit(ways.iter().fold([0.0; 3], |e, u| std::array::from_fn(|k| e[k] + u[k]))) else { return false };
    out.iter().all(|n| (0..3).fold(I::point(0.0), |r, k| add_o(r, mul_o(n[k], I::point(e[k])))).lo > 0.0)
}

/// Bounds over a box, their values narrowed to a part's: both hold there, so
/// their meet does.
pub fn within(g: &mut [crate::interval::G], vals: &[I], live: Option<&[bool]>) {
    for (i, (g, v)) in g.iter_mut().zip(vals).enumerate() {
        let (lo, hi) = (g.v.lo.max(v.lo), g.v.hi.min(v.hi));
        if live.is_none_or(|l| l[i]) && lo <= hi {
            g.v = I { lo, hi };
        }
    }
}

/// An instruction is the same in the SSA form and the slot code.
pub fn levels(tape: &Tape) -> &[(u32, f64)] {
    tape.levels.get_or_init(|| found_levels(tape, None))
}

pub fn levels_in(tape: &Tape, choices: &[u8]) -> Vec<(u32, f64)> {
    found_levels(tape, Some(choices))
}

fn found_levels(tape: &Tape, choices: Option<&[u8]>) -> Vec<(u32, f64)> {
    use crate::graph::{BinOp, UnOp, Var};
    let ssa = &tape.ssa;
    let live = choices.map(|c| tape.live(c));
    let kept = |i: usize| live.as_ref().is_none_or(|l| l[i]) && choices.is_none_or(|c| tape.picked(c, i) == i);
    let at = |j: u32| choices.map_or(j, |c| tape.picked(c, j as usize) as u32);
    let mut reads = vec![0usize; ssa.len()];
    let constant = |j: u32| match ssa[at(j) as usize].op {
        Op::Const(c) => Some(c),
        _ => None,
    };
    let mut found: Vec<(u32, f64)> = Vec::new();
    for (i, ins) in ssa.iter().enumerate() {
        if !kept(i) {
            continue;
        }
        let (args, n) = Tape::reads(ssa, i);
        for &x in &args[..n] {
            reads[at(x) as usize] += 1;
        }
        match ins.op {
            Op::Bin(BinOp::Sub) => {
                if let Some(c) = constant(ins.b) {
                    found.push((at(ins.a), c));
                    let abs = &ssa[at(ins.a) as usize];
                    if let Op::Un(UnOp::Abs) = abs.op
                        && let inner = &ssa[at(abs.a) as usize]
                        && let (Op::Bin(BinOp::Sub), Some(c1)) = (inner.op, constant(inner.b))
                    {
                        for v in [c1 - c, c1 + c] {
                            // Exact: the face is that float.
                            if (v - c1).abs() == c.abs() {
                                found.push((at(inner.a), v));
                            }
                        }
                    }
                } else if let Some(c) = constant(ins.a) {
                    found.push((at(ins.b), c));
                }
            }
            Op::Bin(BinOp::Add) => {
                for (v, k) in [(ins.a, ins.b), (ins.b, ins.a)] {
                    if let Some(c) = constant(k) {
                        found.push((at(v), -c));
                    }
                }
            }
            _ => {}
        }
    }
    let shared = |i: usize| match ssa[i].op {
        Op::Var(Var::X | Var::Y | Var::Z) => true,
        Op::Const(_) | Op::Var(_) => false,
        _ => reads[i] >= 2,
    };
    found.extend((0..ssa.len()).filter(|&i| kept(i) && shared(i)).map(|i| (i as u32, 0.0)));
    let mut out: Vec<(u32, f64)> = Vec::new();
    let mut seen: rustc_hash::FxHashSet<(u32, u64)> = rustc_hash::FxHashSet::default();
    for (i, c) in found {
        if shared(i as usize) && c.is_finite() {
            let bits = if c == 0.0 { 0.0f64.to_bits() } else { c.to_bits() };
            if seen.insert((i, bits)) {
                out.push((i, c));
            }
        }
    }
    out
}

pub fn axis(tape: &Tape, i: usize) -> Option<usize> {
    match tape.ssa[i].op {
        Op::Var(v) => v.axis(),
        _ => None,
    }
}

pub const SPLITS: usize = 3;

/// Where pieces meet on a face the field is exactly 0 across it, and the box's
/// bounds alone can never show which side of 0 it keeps; split by the face, each
/// part is within one piece or the other.
pub fn holds_by_cuts(tape: &Tape, ctx: &Ctx, b: [I; 3], test: &dyn Fn(I) -> bool) -> bool {
    let r = crate::eval::eval_interval(tape, ctx, b, None);
    test(r) || holds_by_cuts_levels(tape, ctx, b, &[], test, None)
}

fn holds_by_cuts_levels(tape: &Tape, ctx: &Ctx, b: [I; 3], clamps: &[(usize, I)], test: &dyn Fn(I) -> bool, refute: Option<&dyn Fn(I) -> bool>) -> bool {
    holds_by_cuts_at(tape, ctx, b, levels(tape), clamps, test, refute)
}

/// Compute which SSA instructions can affect the root or any clamped instruction given
/// per-instruction interval bounds `vals`. Dead branches of decided `Min`/`Max`/`Emax`/`Select`
/// nodes cannot change the root under any sub-box or clamp.
pub fn live_from_vals(tape: &Tape, vals: &[I], clamps: &[(usize, I)], live: &mut Vec<bool>) {
    use crate::graph::BinOp;
    let ssa = &tape.ssa;
    live.clear();
    live.resize(ssa.len(), false);
    if ssa.is_empty() {
        return;
    }
    live[ssa.len() - 1] = true;
    for &(k, _) in clamps {
        if k < live.len() {
            live[k] = true;
        }
    }
    for i in (0..ssa.len()).rev() {
        if !live[i] {
            continue;
        }
        let ins = &ssa[i];
        match ins.op {
            Op::Bin(BinOp::Min) => {
                let (a, b) = (vals[ins.a as usize], vals[ins.b as usize]);
                let ok = !a.lo.is_nan() && !b.hi.is_nan() && !b.lo.is_nan() && !a.hi.is_nan();
                if ok && a.hi < b.lo {
                    live[ins.a as usize] = true;
                } else if ok && b.hi < a.lo {
                    live[ins.b as usize] = true;
                } else {
                    live[ins.a as usize] = true;
                    live[ins.b as usize] = true;
                }
            }
            Op::Bin(BinOp::Max) => {
                let (a, b) = (vals[ins.a as usize], vals[ins.b as usize]);
                let ok = !a.lo.is_nan() && !b.hi.is_nan() && !b.lo.is_nan() && !a.hi.is_nan();
                if ok && a.lo > b.hi {
                    live[ins.a as usize] = true;
                } else if ok && b.lo > a.hi {
                    live[ins.b as usize] = true;
                } else {
                    live[ins.a as usize] = true;
                    live[ins.b as usize] = true;
                }
            }
            Op::Bin(BinOp::Emax) => {
                let (a, b) = (vals[ins.a as usize], vals[ins.b as usize]);
                let ok = !a.lo.is_nan() && !b.hi.is_nan() && !b.lo.is_nan() && !a.hi.is_nan();
                if ok && b.hi <= 0.0 && a.lo > b.hi {
                    live[ins.a as usize] = true;
                } else if ok && a.hi <= 0.0 && b.lo > a.hi {
                    live[ins.b as usize] = true;
                } else {
                    live[ins.a as usize] = true;
                    live[ins.b as usize] = true;
                }
            }
            Op::Select => {
                let c = vals[ins.a as usize];
                live[ins.a as usize] = true;
                if c.hi < 0.0 {
                    live[ins.b as usize] = true;
                } else if c.lo >= 0.0 {
                    live[ins.c as usize] = true;
                } else {
                    live[ins.b as usize] = true;
                    live[ins.c as usize] = true;
                }
            }
            _ => {
                let (args, n) = Tape::reads(ssa, i);
                for &a in &args[..n] {
                    live[a as usize] = true;
                }
                if matches!(ins.op, Op::Bin(BinOp::Sub)) && ins.c != 0 {
                    live[(ins.c - 1) as usize] = true;
                }
            }
        }
    }
}

fn holds_by_cuts_at(tape: &Tape, ctx: &Ctx, b: [I; 3], ls: &[(u32, f64)], clamps: &[(usize, I)], test: &dyn Fn(I) -> bool, refute: Option<&dyn Fn(I) -> bool>) -> bool {
    #[allow(clippy::too_many_arguments)]
    fn split_cuts(
        tape: &Tape,
        ctx: &Ctx,
        b: [I; 3],
        ls: &[(u32, f64)],
        live: &[bool],
        rot_tight: &[I],
        clamps: &mut Vec<(usize, I)>,
        depth: usize,
        test: &dyn Fn(I) -> bool,
        refute: Option<&dyn Fn(I) -> bool>,
        refuted: &mut bool,
        vals: &mut Vec<I>,
    ) -> bool {
        if depth == SPLITS {
            return false;
        }
        let Some(&(i, c)) = ls.iter().find(|&&(i, c)| live[i as usize] && vals[i as usize].lo < c && c < vals[i as usize].hi) else { return false };
        let i = i as usize;
        match axis(tape, i) {
            Some(k) => {
                let (mut lo, mut hi) = (b, b);
                lo[k] = I::new(b[k].lo, c);
                hi[k] = I::new(c, b[k].hi);
                all(tape, ctx, lo, ls, live, None, clamps, depth + 1, 0, test, refute, refuted, vals)
                    && all(tape, ctx, hi, ls, live, None, clamps, depth + 1, 0, test, refute, refuted, vals)
            }
            None => {
                let v = vals[i];
                let saved = vals.clone();
                for (side_idx, part) in [I { lo: v.lo, hi: c }, I { lo: c, hi: v.hi }].into_iter().enumerate() {
                    if side_idx == 1 {
                        vals.copy_from_slice(&saved);
                    }
                    clamps.push((i, part));
                    let ok = all(tape, ctx, b, ls, live, Some(rot_tight), clamps, depth + 1, i, test, refute, refuted, vals);
                    clamps.pop();
                    if !ok {
                        return false;
                    }
                }
                true
            }
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn all(
        tape: &Tape,
        ctx: &Ctx,
        b: [I; 3],
        ls: &[(u32, f64)],
        live: &[bool],
        rot_tight: Option<&[I]>,
        clamps: &mut Vec<(usize, I)>,
        depth: usize,
        start: usize,
        test: &dyn Fn(I) -> bool,
        refute: Option<&dyn Fn(I) -> bool>,
        refuted: &mut bool,
        vals: &mut Vec<I>,
    ) -> bool {
        let owned_rot;
        let rot = match rot_tight {
            Some(r) => r,
            None => {
                owned_rot = crate::eval::rotation_tights(tape, ctx, b);
                &owned_rot
            }
        };
        let Some(r) = crate::eval::eval_interval_clamped_ssa(tape, ctx, b, clamps, rot, start, Some(live), vals) else { return true };
        if test(r) {
            return true;
        }
        // On a non-empty pure axis sub-box (`clamps.is_empty()`), a proven-opposite enclosure
        // certifies a counterexample inside the original box so no other cut can succeed either.
        if clamps.is_empty() && refute.is_some_and(|rf| rf(r)) {
            *refuted = true;
            return false;
        }
        split_cuts(tape, ctx, b, ls, live, rot, clamps, depth, test, refute, refuted, vals)
    }
    if ls.is_empty() {
        return false;
    }
    thread_local! {
        static CUT_SCRATCH: std::cell::Cell<(Vec<I>, Vec<I>, Vec<bool>)> = const { std::cell::Cell::new((Vec::new(), Vec::new(), Vec::new())) };
    }
    let (mut vals, mut base_vals, mut live) = CUT_SCRATCH.with(std::cell::Cell::take);
    let res = (|| {
        let rot_tight = crate::eval::rotation_tights(tape, ctx, b);
        let Some(r) = crate::eval::eval_interval_clamped_ssa(tape, ctx, b, clamps, &rot_tight, 0, None, &mut base_vals) else { return true };
        if test(r) {
            return true;
        }
        live_from_vals(tape, &base_vals, clamps, &mut live);
        // Snapshot candidate fallback cuts from live instructions only, using a fixed stack buffer.
        let mut others = [(0usize, 0.0f64, I::point(0.0)); CUTS];
        let mut n_others = 0usize;
        for &(i, c) in ls.iter() {
            let iu = i as usize;
            if !live[iu] {
                continue;
            }
            let v = base_vals[iu];
            if v.lo < c && c < v.hi {
                if n_others == 0 {
                    // First crossing live level is tried by `split_cuts`.
                    n_others = 1;
                } else {
                    others[n_others - 1] = (iu, c, v);
                    n_others += 1;
                    if n_others > CUTS {
                        break;
                    }
                }
            }
        }
        if n_others == 0 {
            return false;
        }
        let other_len = n_others - 1;
        vals.clear();
        vals.extend_from_slice(&base_vals);
        let mut clamps_vec = clamps.to_vec();
        let mut refuted = false;
        if split_cuts(tape, ctx, b, ls, &live, &rot_tight, &mut clamps_vec, 0, test, refute, &mut refuted, &mut vals) {
            return true;
        }
        if refuted {
            return false;
        }
        others[..other_len].iter().any(|&(i, c, v)| {
            [I { lo: v.lo, hi: c }, I { lo: c, hi: v.hi }].into_iter().all(|side| {
                let (mut h, n) = (b, clamps_vec.len());
                let held = match axis(tape, i) {
                    Some(k) => {
                        h[k] = I::new(b[k].lo.max(side.lo), b[k].hi.min(side.hi));
                        let r_sub = crate::eval::rotation_tights(tape, ctx, h);
                        crate::eval::eval_interval_clamped_ssa(tape, ctx, h, &clamps_vec, &r_sub, 0, Some(&live), &mut vals).is_none_or(test)
                    }
                    None => {
                        clamps_vec.push((i, side));
                        vals.clear();
                        vals.extend_from_slice(&base_vals);
                        crate::eval::eval_interval_clamped_ssa(tape, ctx, h, &clamps_vec, &rot_tight, i, Some(&live), &mut vals).is_none_or(test)
                    }
                };
                clamps_vec.truncate(n);
                held
            })
        })
    })();
    if vals.capacity() <= 65536 && base_vals.capacity() <= 65536 && live.capacity() <= 65536 {
        CUT_SCRATCH.with(|c| c.set((vals, base_vals, live)));
    }
    res
}

/// The levels past the first that `holds_by_cuts` tries a part's cut at.
const CUTS: usize = 8;

pub fn crossing(tape: &Tape, ctx: &Ctx, p: V3, n: V3, d: f64, tol: f64) -> Option<V3> {
    use crate::interval::{add_o, mul_dir, mul_o};
    let bounds = |t: f64| std::array::from_fn(|k| add_o(I::point(p[k]), mul_o(I::point(t), I::point(n[k]))));
    let side = |t: f64| {
        let b = bounds(t);
        let r = crate::eval::eval_interval(tape, ctx, b, None);
        if r.all_inside() || r.lo > 0.0 {
            Some(r.all_inside())
        } else if r == I::point(0.0) && b.iter().all(|q| q.lo == q.hi) {
            at(tape, ctx, b.map(|q| q.lo), 0.0)
        } else {
            None
        }
    };
    // Round the radius down so the exact line segment fits within the tolerance,
    // including when halving a subnormal tolerance is inexact.
    let radius = mul_dir(0.5, tol, false).min(d);
    if radius > 0.0 {
        let sides = [-radius, radius].map(|t| crate::eval::eval_interval(tape, ctx, bounds(t), None));
        if (sides[0].all_inside() && sides[1].lo > 0.0) || (sides[1].all_inside() && sides[0].lo > 0.0) {
            return Some(p);
        }
    }
    let least = least(p);
    let mut s = d;
    loop {
        let (mut a, mut b) = (-s, s);
        if let (Some(ia), Some(ib)) = (side(a), side(b))
            && ia != ib
        {
            let mut shown = true;
            while b - a > tol {
                let m = 0.5 * (a + b);
                if m == a || m == b {
                    break;
                }
                match side(m) {
                    Some(i) if i == ia => a = m,
                    Some(_) => b = m,
                    None => {
                        shown = false;
                        break;
                    }
                }
            }
            if shown && a <= tol && b >= -tol {
                let t = 0.5 * (a + b);
                return Some(std::array::from_fn(|k| t.mul_add(n[k], p[k])));
            }
        }
        if s <= least {
            return None;
        }
        s = (0.25 * s).max(least);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eval::eval_points;
    use crate::graph::{Graph, UnOp, Var};

    #[test]
    fn a_zero_probe_at_another_material_join_is_not_exterior() {
        let mut g = Graph::new();
        let x = g.var(Var::X);
        let two = g.constant(2.0);
        let d = g.constant(4e-9);
        let shifted = g.sub(x, d);
        let [a, b] = [x, shifted].map(|u| {
            let (rising, falling) = (g.mul(two, u), g.neg(u));
            g.min(rising, falling)
        });
        let f = g.max(a, b);
        let t = Tape::new(&g, f);
        let mut v = [0.0];
        assert!(drawn(&t, &Ctx::new(0.0, vec![]), &[[0.0; 3]], &mut v, None).is_empty());
        assert_eq!(v[0], SOLID);
    }

    #[test]
    fn a_positive_probe_confined_to_a_plane_has_no_exterior_volume() {
        let mut g = Graph::new();
        let (x, y) = (g.var(Var::X), g.var(Var::Y));
        let ay = g.un(UnOp::Abs, y);
        let guard = g.neg(ay);
        let (minus_one, zero) = (g.constant(-1.0), g.constant(0.0));
        let offset = g.select(guard, minus_one, zero);
        let f = g.add(x, offset);
        let t = Tape::new(&g, f);
        let ctx = Ctx::new(0.0, vec![]);
        assert_ne!(at(&t, &ctx, [0.0; 3], 0.0), Some(false));
    }

    #[test]
    fn adjacent_bricks_agree_on_a_double_root_inside_material() {
        let mut g = Graph::new();
        let x = g.var(Var::X);
        let xx = g.un(UnOp::Square, x);
        let ctx = Ctx::new(0.0, vec![]);
        for h in [2f64.powi(-30), 2f64.powi(-34)] {
            let two_h = g.constant(2.0 * h);
            let wall = g.sub(x, two_h);
            let f = g.mul(xx, wall);
            let t = Tape::new(&g, f);
            let readings = [(-8.5, 0.5), (-0.5, 8.5)].map(|(lo, hi)| {
                let held = [I::new(lo * h, hi * h), I::new(-1.0, 1.0), I::new(-1.0, 1.0)];
                let mut v = [0.0];
                let open = drawn(&t, &ctx, &[[0.0; 3]], &mut v, Some((held, &t)));
                open.is_empty().then_some(v[0])
            });
            assert_eq!(readings[0], readings[1]);
            // The nearer wall crosses even the smaller cube. Air beyond it
            // cannot certify this double root as exterior.
            assert_ne!(readings[0], Some(0.0));
            if h == 2f64.powi(-30) {
                assert_eq!(readings[0], Some(SOLID));
            }
        }
    }

    #[test]
    fn a_0_inside_the_material_is_drawn_as_material_and_one_beside_air_as_air() {
        let mut g = Graph::new();
        let x = g.var(Var::X);
        let ax = g.un(UnOp::Abs, x);
        let nax = g.neg(ax);
        let w = g.constant(0.75);
        let cut = g.sub(w, ax);
        let zero = g.constant(0.0);
        let slit = g.min(zero, cut);
        let ctx = Ctx::new(0.0, vec![]);
        for (f, drawn_as) in [(nax, SOLID), (slit, 0.0)] {
            let t = Tape::new(&g, f);
            let mut v = [0.0];
            assert!(drawn(&t, &ctx, &[[0.0; 3]], &mut v, None).is_empty());
            assert_eq!(v[0], drawn_as);
        }
    }

    #[test]
    fn faces_meeting_flush_are_cut_where_they_meet_off_the_axes() {
        let mut g = Graph::new();
        let (x, y) = (g.var(Var::X), g.var(Var::Y));
        let s = g.add(x, y);
        let k = g.constant(std::f64::consts::FRAC_1_SQRT_2);
        let u = g.mul(s, k);
        let (one, two) = (g.constant(1.0), g.constant(2.0));
        let slab = g.sub(u, one);
        let hole = g.sub(one, u);
        let mouth = g.max(slab, hole);
        let (below, above) = (g.sub(u, one), g.sub(u, two));
        let above = g.max(above, hole);
        let joined = g.min(below, above);
        let ctx = Ctx::new(0.0, vec![]);
        let at = std::f64::consts::FRAC_1_SQRT_2;
        let b = [I::new(at - 0.1, at + 0.1), I::new(at - 0.1, at + 0.1), I::new(-1.0, 1.0)];
        let (m, j) = (Tape::new(&g, mouth), Tape::new(&g, joined));
        assert!(!crate::eval::eval_interval(&m, &ctx, b, None).none_inside(), "the box alone leaves it open");
        assert!(air(&m, &ctx, b));
        assert!(!crate::eval::eval_interval(&j, &ctx, b, None).all_inside());
        assert!(solid(&j, &ctx, b));
    }

    /// A plane at an angle through the origin, where each axis's 0 cuts the box too.
    fn turned(g: &mut Graph) -> crate::graph::NodeId {
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let [kx, ky, kz] = [0.5539736496920533, -0.3907311284892738, 0.7351478631379983].map(|v| g.constant(v));
        let (ax, ay, az) = (g.mul(x, kx), g.mul(y, ky), g.mul(z, kz));
        let s = g.add(ax, ay);
        g.add(s, az)
    }

    #[test]
    fn a_face_at_an_angle_is_cut_though_every_axis_cuts_the_box_first() {
        let ctx = Ctx::new(0.0, vec![]);
        let b = [I::new(-0.015, 0.067), I::new(-0.074, 0.008), I::new(-0.027, 0.055)];
        let field = |f: &dyn Fn(&mut Graph, crate::graph::NodeId, crate::graph::NodeId) -> crate::graph::NodeId| {
            let mut g = Graph::new();
            let w = turned(&mut g);
            let hair = g.constant(1e-4);
            let past = g.add(w, hair);
            let f = f(&mut g, w, past);
            Tape::new(&g, f)
        };
        // Air either side of a face no material is on, and material either side of a flush join.
        let (bare, join) = (
            field(&|g, w, _| {
                let n = g.neg(w);
                g.max(w, n)
            }),
            field(&|g, w, _| {
                let n = g.neg(w);
                g.min(w, n)
            }),
        );
        assert!(levels(&bare).iter().take(SPLITS).all(|&(i, _)| axis(&bare, i as usize).is_some()), "the axes' cuts come first: {:?}", levels(&bare));
        assert!(air(&bare, &ctx, b) && !solid(&bare, &ctx, b));
        assert!(solid(&join, &ctx, b) && !air(&join, &ctx, b));
        // A plate a hair thick on the face is no air, and a gap a hair wide in the join no material.
        let (plate, gap) = (
            field(&|g, w, past| {
                let n = g.neg(past);
                g.max(w, n)
            }),
            field(&|g, w, past| {
                let n = g.neg(w);
                g.min(past, n)
            }),
        );
        assert!(!air(&plate, &ctx, b) && !solid(&plate, &ctx, b));
        assert!(!solid(&gap, &ctx, b) && !air(&gap, &ctx, b));
    }

    #[test]
    fn a_side_of_a_face_at_an_angle_is_solid_where_the_box_is_not() {
        let mut g = Graph::new();
        let w = turned(&mut g);
        // Material under the face w = 1 and past a slit a hair wide over it.
        let (one, hair) = (g.constant(1.0), g.constant(1.0001));
        let (under, past) = (g.sub(w, one), g.sub(hair, w));
        let f = g.min(under, past);
        let (t, ctx) = (Tape::new(&g, f), Ctx::new(0.0, vec![]));
        let at = [0.5539736496920533, -0.3907311284892738, 0.7351478631379983];
        let b: [I; 3] = std::array::from_fn(|k| I::new(at[k] - 0.1, at[k] + 0.1));
        let i = levels(&t).iter().find(|&&(i, c)| c == 1.0 && axis(&t, i as usize).is_none()).expect("the face's value is a level").0 as usize;
        assert!(!solid(&t, &ctx, b) && !air(&t, &ctx, b));
        assert!(solid_where(&t, &ctx, b, &[(i, I::new(f64::NEG_INFINITY, 1.0))]));
        assert!(solid_where(&t, &ctx, b, &[(i, I::new(1.0001, f64::INFINITY))]));
        for slit in [I::new(1.0, 1.0001), I::new(0.9, 1.00005), I::new(1.00005, 1.2)] {
            assert!(!solid_where(&t, &ctx, b, &[(i, slit)]), "{slit:?}");
        }
        // No point of the box is that far along.
        assert!(solid_where(&t, &ctx, b, &[(i, I::new(9.0, 10.0))]));
    }

    /// Two bounds can leave a part no room: x - y and y - x both at most 0 is the plane x = y, where their max
    /// is 0, in a field that is below 0 nowhere. Each one's zeros have no volume in the box, which shows
    /// nothing of a part with none: it is solid only where a line can be followed out of every bound at once.
    #[test]
    fn a_part_its_bounds_leave_no_room_is_not_solid() {
        let ctx = Ctx::new(0.0, vec![]);
        let b = [I::new(-1.0, 1.0); 3];
        let field = |second: &dyn Fn(&mut Graph, crate::graph::NodeId, crate::graph::NodeId) -> crate::graph::NodeId| {
            let mut g = Graph::new();
            let (x, y) = (g.var(Var::X), g.var(Var::Y));
            let (a, b) = (g.sub(x, y), second(&mut g, x, y));
            let f = g.max(a, b);
            let t = Tape::new(&g, f);
            let root = &t.ssa[t.len() - 1];
            assert!(matches!(root.op, Op::Bin(crate::graph::BinOp::Max)), "{:?}", root.op);
            let (under, read) = (I::new(f64::NEG_INFINITY, 0.0), [root.a as usize, root.b as usize]);
            (t, read.map(|i| (i, under)))
        };
        let (pinched, clamps) = field(&|g, x, y| g.sub(y, x));
        assert!(eval_points_of(&pinched, &ctx, &[[0.3, 0.3, 0.0], [0.3, 0.2, 0.0], [0.2, 0.3, 0.0]]).iter().all(|&v| v >= 0.0));
        assert!(!solid_where(&pinched, &ctx, b, &clamps), "the plane x = y, in no material");
        assert!(!solid_where(&pinched, &ctx, b, &clamps[..1]) && !solid_where(&pinched, &ctx, b, &clamps[1..]));
        // A wedge between two faces at an angle has room: under x - y and x + y both, their max is below 0.
        let (wedge, clamps) = field(&|g, x, y| g.add(x, y));
        assert!(solid_where(&wedge, &ctx, b, &clamps) && !solid(&wedge, &ctx, b));
        // The same face from both sides is the face alone.
        let (i, _) = clamps[0];
        assert!(!solid_where(&wedge, &ctx, b, &[(i, I::new(f64::NEG_INFINITY, 0.0)), (i, I::new(0.0, f64::INFINITY))]));
    }

    /// inf - inf is undefined, so 0 (docs/IR.md, Value rules): -x + ((inf + 2 x) - inf) is -x, and its max with
    /// x is |x|, below 0 nowhere, the part under both the plane x = 0. Read term by term the sum rises along x
    /// as x does, which would leave the part room. A value's rates are its own only where every value it is
    /// computed from keeps within bounds that end.
    #[test]
    fn a_part_bounded_through_an_undefined_value_is_not_solid() {
        let ctx = Ctx::new(0.0, vec![]);
        let b = [I::new(-1.0, 1.0); 3];
        let field = |far: f64| {
            let mut g = Graph::new();
            let x = g.var(Var::X);
            let (far, two) = (g.constant(far), g.constant(2.0));
            let tx = g.mul(two, x);
            let up = g.add(far, tx);
            let back = g.sub(up, far);
            let nx = g.neg(x);
            let second = g.add(nx, back);
            let f = g.max(x, second);
            let t = Tape::new(&g, f);
            let root = &t.ssa[t.len() - 1];
            assert!(matches!(root.op, Op::Bin(crate::graph::BinOp::Max)), "{:?}", root.op);
            let (under, read) = (I::new(f64::NEG_INFINITY, 0.0), [root.a as usize, root.b as usize]);
            (t, read.map(|i| (i, under)))
        };
        let (pinched, clamps) = field(f64::INFINITY);
        assert_eq!(eval_points_of(&pinched, &ctx, &[[-0.5, 0.0, 0.0], [0.0; 3], [0.25, 0.0, 0.0]]), [0.5, 0.0, 0.25]);
        assert!(!solid_where(&pinched, &ctx, b, &clamps), "the plane x = 0, in no material");
        // The same sum about a number that ends is x, as its rates say: under it the field is below 0.
        let (plain, clamps) = field(8.0);
        assert_eq!(eval_points_of(&plain, &ctx, &[[-0.5, 0.0, 0.0], [0.25, 0.0, 0.0]]), [-0.5, 0.25]);
        assert!(solid_where(&plain, &ctx, b, &clamps));
    }

    /// x over an infinity is 0: under the face s = 0 the field max(s, -|x / inf|) is 0 throughout, air with
    /// volume, though x's own zeros have none.
    #[test]
    fn a_part_where_a_quotient_by_infinity_is_0_is_not_solid() {
        let ctx = Ctx::new(0.0, vec![]);
        let mut g = Graph::new();
        let (x, y, inf) = (g.var(Var::X), g.var(Var::Y), g.constant(f64::INFINITY));
        let s = g.add(x, y);
        let q = g.bin(crate::graph::BinOp::Div, x, inf);
        let aq = g.un(UnOp::Abs, q);
        let under = g.neg(aq);
        let f = g.max(s, under);
        let t = Tape::new(&g, f);
        let root = &t.ssa[t.len() - 1];
        let i = [root.a, root.b].into_iter().find(|&j| matches!(t.ssa[j as usize].op, Op::Bin(crate::graph::BinOp::Add))).expect("s is read by the max") as usize;
        assert!(eval_points_of(&t, &ctx, &[[-0.5, -0.25, 0.0], [0.25, -0.5, 0.0], [-0.1, 0.0, 0.3]]).iter().all(|&v| v == 0.0));
        let b = [I::new(-1.0, 1.0); 3];
        assert!(!solid_where(&t, &ctx, b, &[(i, I::new(f64::NEG_INFINITY, 0.0))]));
        assert!(!solid(&t, &ctx, [I::new(-1.0, -0.1), I::new(-1.0, -0.1), I::new(-1.0, 1.0)]));
    }

    fn eval_points_of(t: &Tape, ctx: &Ctx, pts: &[V3]) -> Vec<f64> {
        let mut v = Vec::new();
        eval_points(t, ctx, pts, &mut v);
        v
    }

    #[test]
    fn a_line_entirely_in_air_cannot_cross_at_a_rounded_probe() {
        let mut g = Graph::new();
        let (x, y) = (g.var(Var::X), g.var(Var::Y));
        let eps = 2f64.powi(-54);
        let [two, three, offset, quarter] = [2.0, 3.0, eps, 0.25].map(|v| g.constant(v));
        let (xx, yyy) = (g.mul(two, x), g.mul(three, y));
        let difference = g.sub(xx, yyy);
        let plane = g.sub(difference, offset);
        let ax = g.un(UnOp::Abs, x);
        let strip = g.sub(ax, quarter);
        let field = g.max(plane, strip);
        let t = Tape::new(&g, field);
        let r = 1.0 + 4.0 * eps;
        let p = [0.75 + 4.0 * eps, 0.5 + 2.0 * eps, 0.0];
        let n = [0.75, 0.5, 3f64.sqrt() / 4.0];
        // 2x - 3y - eps is +eps along the line. At -r, x rounds from eps to zero.
        for d in [2.0 * r, r] {
            assert_eq!(crossing(&t, &Ctx::new(0.0, vec![]), p, n, d, 2.0 * r), None);
        }
    }

    #[test]
    fn a_zero_beside_a_surface_is_no_crossing() {
        let mut g = Graph::new();
        let x = g.var(Var::X);
        let ax = g.un(UnOp::Abs, x);
        let half = g.constant(0.5);
        let wall = g.add(x, half);
        let f = g.min(ax, wall);
        let t = Tape::new(&g, f);
        let ctx = Ctx::new(0.0, vec![]);
        assert_eq!(crossing(&t, &ctx, [0.0; 3], [1.0, 0.0, 0.0], 1.0, 1e-8), None);
        let c = crossing(&t, &ctx, [-0.5, 0.0, 0.0], [1.0, 0.0, 0.0], 1.0, 1e-8).expect("the surface");
        assert!((c[0] + 0.5).abs() <= 1e-8, "{c:?}");
    }

    #[test]
    fn shifted_abs_flush_faces_prove_none_inside_while_a_real_film_does_not() {
        let build = |half_h: f64| {
            let mut g = Graph::new();
            let z = g.var(Var::Z);
            let az = g.un(UnOp::Abs, z);
            let c2 = g.constant(2.0);
            let outer = g.sub(az, c2);
            let shift = g.constant(0.125);
            let zs = g.sub(z, shift);
            let azs = g.un(UnOp::Abs, zs);
            let ch = g.constant(half_h);
            let cutter = g.sub(azs, ch);
            let neg_cut = g.neg(cutter);
            let f = g.max(outer, neg_cut);
            Tape::new(&g, f)
        };
        let ctx = Ctx::new(0.0, vec![]);
        let b = [I::new(-0.1, 0.1), I::new(-0.1, 0.1), I::new(1.75, 2.25)];
        // Exact flush face at z = 2.0 (0.125 + 1.875 = 2.0): proved air across the plane.
        assert!(none_inside_where_faces_meet(&build(1.875), &ctx, b));
        // Adversarial: 0.001 mm real film at z in (1.999, 2.0) must NOT be proved air.
        assert!(!none_inside_where_faces_meet(&build(1.874), &ctx, b));
        assert!(obstacle_cells(&build(1.875), &ctx)(b).air());
        assert!(!obstacle_cells(&build(1.874), &ctx)(b).air());
    }
}
