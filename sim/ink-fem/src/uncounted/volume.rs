//! The volume a set expression holds in a cube, and what a cube holds beyond the terms its
//! sample's centre follows.

use super::read::{Mode, Read};
use super::sets::{Ids, Key, Set};
use super::{BOXES, CUTS, DEPTH, EXACT, GENTLE};
use crate::cells::cell_box;
use crate::eval::Ctx;
use crate::tape::Tape;
use ink_core::interval::{I, add_dir, add_o, add_up, mul_dir, mul_o, mul_up};
use ink_core::{V3, eval, v3};

/// Each cube is cut into six of these, and they by each half-space: every piece's volume is
/// above 0, and their sum loses nothing to cancelling.
type Tet = [V3; 4];

pub(super) const UNIT: [V3; 2] = [[-0.5; 3], [0.5; 3]];

pub(super) fn cube() -> [Tet; 6] {
    const ORDERS: [[usize; 3]; 6] = [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]];
    ORDERS.map(|order| {
        let mut p = UNIT[0];
        let mut t = [p; 4];
        for (k, a) in order.into_iter().enumerate() {
            p[a] = 0.5;
            t[k + 1] = p;
        }
        t
    })
}

/// The parts of `tets` where `p[0] + p[1..] . x <= 0`, by each corner's own side of it.
#[cfg(test)]
pub(super) fn clip(tets: &[Tet], p: &[f64; 4]) -> Vec<Tet> {
    let mut out = Vec::with_capacity(tets.len() + 8);
    clip_into(tets, p, &mut out);
    out
}

fn clip_into(tets: &[Tet], p: &[f64; 4], out: &mut Vec<Tet>) {
    out.clear();
    out.reserve(tets.len() + 8);
    for t in tets {
        let f: [f64; 4] = std::array::from_fn(|k| p[0] + p[1] * t[k][0] + p[2] * t[k][1] + p[3] * t[k][2]);
        let (mut ins, mut outs, mut n) = ([0usize; 4], [0usize; 4], 0);
        for k in 0..4 {
            if f[k] <= 0.0 {
                ins[n] = k;
                n += 1;
            } else {
                outs[k - n] = k;
            }
        }
        // Where the edge from a corner within to one without crosses.
        let cut = |i: usize, o: usize| -> V3 {
            let s = (f[i] / (f[i] - f[o])).clamp(0.0, 1.0);
            std::array::from_fn(|a| t[i][a] + s * (t[o][a] - t[i][a]))
        };
        match n {
            4 => out.push(*t),
            1 => out.push([t[ins[0]], cut(ins[0], outs[0]), cut(ins[0], outs[1]), cut(ins[0], outs[2])]),
            // A prism between two triangles, as three.
            2 => {
                let (a, b) = (ins[0], ins[1]);
                let (ac, ad, bc, bd) = (cut(a, outs[0]), cut(a, outs[1]), cut(b, outs[0]), cut(b, outs[1]));
                out.extend([[t[a], ac, ad, t[b]], [ac, ad, t[b], bc], [ad, t[b], bc, bd]]);
            }
            3 => {
                let (a, b, c) = (ins[0], ins[1], ins[2]);
                let (ad, bd, cd) = (cut(a, outs[0]), cut(b, outs[0]), cut(c, outs[0]));
                out.extend([[t[a], t[b], t[c], ad], [t[b], t[c], ad, bd], [t[c], ad, bd, cd]]);
            }
            _ => {}
        }
    }
}

/// A volume, its first moment about the cube's centre, and the most its rounding is off by.
#[derive(Clone, Copy)]
pub(super) struct Vol {
    pub(super) v: f64,
    m: V3,
    pub(super) err: f64,
    /// The box its parts lie in, about the cube's centre.
    pub(super) span: [V3; 2],
}

pub(super) const NONE: Vol = Vol { v: 0.0, m: [0.0; 3], err: 0.0, span: [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]] };

impl Vol {
    fn accumulate(self, term: Vol, sign: f64) -> Vol {
        let v = self.v + sign * term.v;
        let error = if self.v == 0.0 || term.v == 0.0 { 0.0 } else { v.abs().next_up() - v.abs() };
        Vol { v, m: v3::add(self.m, v3::scale(term.m, sign)), err: add_up(add_up(self.err, term.err), error), span: spanned(self.span, term.span) }
    }
}

/// The least box about two.
pub(super) fn spanned(a: [V3; 2], b: [V3; 2]) -> [V3; 2] {
    [std::array::from_fn(|x| a[0][x].min(b[0][x])), std::array::from_fn(|x| a[1][x].max(b[1][x]))]
}

/// What a cut's rounding moves, as a share of the cube: a corner within rounding of the plane
/// may fall either side of it, and each crossing is placed to rounding.
const CUT: f64 = 64.0 * f64::EPSILON;

/// Enclose the true intersection independently of the rounded edge crossings.
/// On each axis the extreme is bounded by minimizing the other two plane terms.
fn clip_span(within: &mut [V3; 2], p: &[f64; 4]) {
    for a in 0..3 {
        let n = p[a + 1];
        if n == 0.0 {
            continue;
        }
        let mut rest = p[0];
        for b in (0..3).filter(|&b| b != a) {
            let k = p[b + 1];
            rest = add_dir(rest, mul_dir(k, within[usize::from(k < 0.0)][b], false), false);
        }
        let end = -rest / n;
        let hi = n > 0.0;
        within[usize::from(hi)][a] = (if hi { end.next_up() } else { end.next_down() }).clamp(within[0][a], within[1][a]);
    }
}

pub(super) fn measure(tets: &[Tet], cuts: u32, within: [V3; 2]) -> Vol {
    let (mut v, mut m, mut err) = (0.0, [0.0; 3], 0.0);
    let span = |e: V3| e[0].abs().max(e[1].abs()).max(e[2].abs());
    for t in tets {
        let e: [V3; 3] = std::array::from_fn(|k| v3::sub(t[k + 1], t[0]));
        let w = v3::dot(e[0], v3::cross(e[1], e[2])).abs() / 6.0;
        v += w;
        (0..3).for_each(|a| m[a] += w * 0.25 * (t[0][a] + t[1][a] + t[2][a] + t[3][a]));
        let det = mul_up(mul_up(span(e[0]), span(e[1])), span(e[2]));
        // In unit coordinates the last edge scales cross-product underflow by at most one.
        let tiny = 32.0 * f64::from_bits(1);
        err = add_up(err, add_up(mul_up(16.0 * f64::EPSILON, det), tiny));
    }
    let clipping = f64::from(cuts) * CUT;
    let summation = mul_up(4.0 * f64::EPSILON * tets.len() as f64, v);
    Vol { v, m, err: add_up(err, add_up(clipping, summation)), span: within }
}

/// Each branch clips its own copy of the unit cube, retaining the sample's world side.
#[derive(Clone, Copy)]
struct Clip {
    side: f64,
    cuts: u32,
    span: [V3; 2],
}

impl Clip {
    fn new(side: f64) -> Self {
        Self { side, cuts: 0, span: UNIT }
    }
}

thread_local! {
    static TET_POOL: std::cell::RefCell<Vec<Vec<Tet>>> = const { std::cell::RefCell::new(Vec::new()) };
}

struct Buffer(Vec<Tet>);

impl Buffer {
    fn take() -> Self {
        Self(TET_POOL.try_with(|p| p.borrow_mut().pop()).ok().flatten().unwrap_or_default())
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        if self.0.capacity() <= 2048 {
            self.0.clear();
            let _ = TET_POOL.try_with(|p| {
                let mut pool = p.borrow_mut();
                if pool.len() < 16 {
                    pool.push(std::mem::take(&mut self.0));
                }
            });
        }
    }
}

/// Intersect the sets with the current region, leaving any unions for the caller.
/// Pending unions come first to preserve clipping order and the cut budget.
/// Err means out of cuts, Ok(None) means empty, and a missing buffer means reuse `tets`.
fn common<'s>(
    sets: &[&'s Set],
    unions: &[&'s [Set]],
    upper: bool,
    tets: &[Tet],
    region: &mut Clip,
    keys: &mut Vec<Key>,
    left: &mut usize,
) -> Result<Option<(Option<Buffer>, Vec<&'s [Set]>)>, ()> {
    // Its half-spaces are cut by only once every part is known to exclude none of the others.
    let mut planes_stack: [&[f64; 4]; 16] = [&[0.0; 4]; 16];
    let mut n_planes = 0usize;
    let mut planes_overflow: Vec<&[f64; 4]> = Vec::new();
    let mut ors = unions.to_vec();
    let mut work_stack: [&Set; 32] = [&Set::All; 32];
    let mut n_work = 0usize;
    let mut work_overflow: Vec<&Set> = Vec::new();
    macro_rules! push_work {
        ($s:expr) => {{
            let s = $s;
            if n_work < work_stack.len() && work_overflow.is_empty() {
                work_stack[n_work] = s;
                n_work += 1;
            } else {
                work_overflow.push(s);
            }
        }};
    }
    macro_rules! pop_work {
        () => {{
            if !work_overflow.is_empty() {
                work_overflow.pop()
            } else if n_work > 0 {
                n_work -= 1;
                Some(work_stack[n_work])
            } else {
                None
            }
        }};
    }
    for &s in sets {
        push_work!(s);
    }
    // One term's values on both sides of a level are no values.
    let known = |k: &Key, keys: &mut Vec<Key>| {
        let none = keys.iter().any(|o| o.excludes(k));
        keys.push(*k);
        none
    };
    while let Some(x) = pop_work!() {
        let none = match x {
            Set::All => false,
            Set::No => true,
            Set::Open => !upper,
            Set::Known(k, s) => {
                push_work!(s);
                known(k, keys)
            }
            Set::Half { sure, may, key } => {
                let none = key.as_ref().is_some_and(|k| known(k, keys));
                match if upper { may } else { sure } {
                    Some(p) => {
                        let dup = planes_stack[..n_planes].iter().any(|&q| *q == *p) || planes_overflow.iter().any(|&q| *q == *p);
                        if !dup {
                            if n_planes < planes_stack.len() {
                                planes_stack[n_planes] = p;
                                n_planes += 1;
                            } else {
                                planes_overflow.push(p);
                            }
                        }
                        none
                    }
                    None => none || !upper,
                }
            }
            Set::Between(least, most) => {
                push_work!(if upper { most } else { least });
                false
            }
            Set::And(xs) => {
                for s in xs {
                    push_work!(s);
                }
                false
            }
            Set::Or(ys) => {
                ors.push(ys);
                false
            }
        };
        if none {
            return Ok(None);
        }
    }
    if n_planes == 0 {
        return Ok(Some((None, ors)));
    }
    // Cheap arithmetic span pre-check across all planes before clipping any tetrahedra:
    // if the half-spaces' intersection is already empty (and fits within `*left`), skip `clip_into`.
    let total_planes = n_planes + planes_overflow.len();
    if total_planes > 1 && total_planes <= *left {
        let mut test_span = region.span;
        let mut planes_checked = 0usize;
        for p in planes_stack[..n_planes].iter().copied().chain(planes_overflow.iter().copied()) {
            planes_checked += 1;
            let offset = p[0] / region.side;
            let plane = [if upper { offset.next_down() } else { offset.next_up() }, p[1], p[2], p[3]];
            let span_iv = add_o(
                I::point(plane[0]),
                add_o(
                    add_o(mul_o(I::point(plane[1]), I::new(test_span[0][0], test_span[1][0])), mul_o(I::point(plane[2]), I::new(test_span[0][1], test_span[1][1]))),
                    mul_o(I::point(plane[3]), I::new(test_span[0][2], test_span[1][2])),
                ),
            );
            if span_iv.lo > 0.0 {
                *left -= planes_checked;
                return Ok(None);
            }
            if span_iv.hi > 0.0 {
                clip_span(&mut test_span, &plane);
            }
        }
    }
    let mut cur: Option<Buffer> = None;
    let mut next: Option<Buffer> = None;
    for p in planes_stack[..n_planes].iter().copied().chain(planes_overflow) {
        *left = left.checked_sub(1).ok_or(())?;
        // Vertices are in units of the sample side. Round the plane offset
        // out for a possible piece and in for a proven one.
        let offset = p[0] / region.side;
        let plane = [if upper { offset.next_down() } else { offset.next_up() }, p[1], p[2], p[3]];
        let span_iv = add_o(
            I::point(plane[0]),
            add_o(
                add_o(mul_o(I::point(plane[1]), I::new(region.span[0][0], region.span[1][0])), mul_o(I::point(plane[2]), I::new(region.span[0][1], region.span[1][1]))),
                mul_o(I::point(plane[3]), I::new(region.span[0][2], region.span[1][2])),
            ),
        );
        if span_iv.lo > 0.0 {
            return Ok(None);
        }
        if span_iv.hi <= 0.0 {
            continue;
        }
        clip_span(&mut region.span, &plane);
        let dst = next.get_or_insert_with(Buffer::take);
        clip_into(cur.as_ref().map_or(tets, |b| &b.0), &plane, &mut dst.0);
        region.cuts += 1;
        if dst.0.is_empty() {
            // The cuts can round a thin intersection away. It is bounded by
            // the same accumulated clipping error as a surviving intersection.
            return Ok(Some((next, Vec::new())));
        }
        std::mem::swap(&mut cur, &mut next);
    }
    Ok(Some((cur, ors)))
}

/// Incremental inclusion-exclusion over `first`: clips each `first[j]` once and passes the
/// clipped polyhedron into supersets `first[j+1..]`, pruning all supersets when empty.
fn incl_excl(first: &[Set], rest: &[&[Set]], upper: bool, tets: &[Tet], region: Clip, keys: &mut Vec<Key>, left: &mut usize, sign: f64, acc: &mut Vol) -> Option<()> {
    for (j, y) in first.iter().enumerate() {
        *left = left.checked_sub(1)?;
        let mark = keys.len();
        let mut reg_j = region;
        let res = match common(&[y], &[], upper, tets, &mut reg_j, keys, left) {
            Err(()) => None,
            Ok(None) => Some(()),
            Ok(Some((own, ors_j))) => {
                let tets_j = own.as_ref().map_or(tets, |b| &b.0);
                let mut combined_stack: [&[Set]; 8] = [&[]; 8];
                let combined_vec;
                let total_ors = rest.len() + ors_j.len();
                let combined: &[&[Set]] = if total_ors <= combined_stack.len() {
                    combined_stack[..rest.len()].copy_from_slice(rest);
                    combined_stack[rest.len()..total_ors].copy_from_slice(&ors_j);
                    &combined_stack[..total_ors]
                } else {
                    combined_vec = rest.iter().copied().chain(ors_j.iter().copied()).collect::<Vec<_>>();
                    &combined_vec
                };
                let term = if combined.is_empty() { Some(measure(tets_j, reg_j.cuts, reg_j.span)) } else { volume(&[], combined, upper, false, tets_j, reg_j, keys, left) };
                if let Some(tv) = term {
                    *acc = acc.accumulate(tv, sign);
                    if j + 1 < first.len() && !tets_j.is_empty() { incl_excl(&first[j + 1..], combined, upper, tets_j, reg_j, keys, left, -sign, acc) } else { Some(()) }
                } else {
                    None
                }
            }
        };
        keys.truncate(mark);
        res?;
    }
    Some(())
}

/// Volume and first moment of the possible (`upper`) or proven intersection.
/// For an upper bound, `most` can retry with `sum` to count overlaps more than once.
/// Return None if a union is too wide or the cut budget runs out.
fn volume(sets: &[&Set], unions: &[&[Set]], upper: bool, sum: bool, tets: &[Tet], mut region: Clip, keys: &mut Vec<Key>, left: &mut usize) -> Option<Vol> {
    // Each part of a union's sum counts as a cut: one that holds nothing costs no clipping, and
    // unions of unions have parts without number.
    *left = left.checked_sub(1)?;
    let mark = keys.len();
    let out = match common(sets, unions, upper, tets, &mut region, keys, left) {
        Err(()) => None,
        Ok(None) => Some(NONE),
        Ok(Some((own, ors))) => {
            let tets = own.as_ref().map_or(tets, |b| &b.0);
            match ors.split_first() {
                None => Some(measure(tets, region.cuts, region.span)),
                Some((first, _)) if first.len() > 6 => None,
                // At most its parts' volumes' sum: what two of them share is counted twice.
                Some((first, rest)) if sum => first.iter().try_fold(NONE, |all, y| {
                    let term = volume(&[y], rest, upper, sum, tets, region, keys, left)?;
                    Some(all.accumulate(term, 1.0))
                }),
                // A union's volume by incremental inclusion and exclusion of its parts.
                Some((first, rest)) => {
                    let mut acc = NONE;
                    incl_excl(first, rest, upper, tets, region, keys, left, 1.0, &mut acc).map(|()| acc)
                }
            }
        }
    };
    keys.truncate(mark);
    out
}

/// Collect each proven piece's volume and centre. The centre lies inside the
/// piece because it is an intersection of half-spaces.
fn pieces(sets: &[&Set], unions: &[&[Set]], tets: &[Tet], mut region: Clip, keys: &mut Vec<Key>, left: &mut usize, out: &mut Vec<(f64, V3)>) {
    let Some(rest) = left.checked_sub(1) else { return };
    *left = rest;
    let mark = keys.len();
    if let Ok(Some((own, ors))) = common(sets, unions, false, tets, &mut region, keys, left) {
        let tets = own.as_ref().map_or(tets, |b| &b.0);
        match ors.split_first() {
            None => {
                let part = measure(tets, region.cuts, region.span);
                let q = region.side;
                if part.v > part.err {
                    out.push((part.v * q * q * q, part.m.map(|m| (m / part.v) * q)));
                }
            }
            Some((first, rest)) => {
                for y in first.iter() {
                    pieces(&[y], rest, tets, region, keys, left, out);
                }
            }
        }
    }
    keys.truncate(mark);
}

/// Convert a share of the unit cube to a bound in world units.
fn world_volume(share: f64, q: f64, upper: bool) -> f64 {
    mul_dir(mul_dir(mul_dir(share, q, upper), q, upper), q, upper).max(0.0)
}

/// The most the sets may hold of the cube, the estimated centre of that material
/// relative to the cube's centre, and the box it lies in, all in world units.
pub(super) fn most(sets: &[&Set], q: f64) -> (f64, V3, [V3; 2]) {
    let tets = cube();
    let mut keys = Vec::new();
    // Each union's parts taken together and apart, where few cuts do it; else their sum.
    let mut of = |sum: bool, cuts: usize| {
        keys.clear();
        volume(sets, &[], true, sum, &tets, Clip::new(q), &mut keys, &mut { cuts })
    };
    let Some(x) = of(false, EXACT).or_else(|| of(true, CUTS)) else {
        return (world_volume(1.0, q, true), [0.0; 3], UNIT.map(|p| v3::scale(p, q)));
    };
    let share = add_dir(x.v, x.err, true).clamp(0.0, 1.0);
    let middle = if share > 0.0 { x.m.map(|m| (m / share) * q) } else { [0.0; 3] };
    let span = std::array::from_fn(|i| x.span[i].map(|v| mul_dir(v, q, i == 1)));
    (world_volume(share, q, true), middle, span)
}

/// The least the set that is all of `sets` surely holds of the cube of side `q`, and where asked
/// the middles of the parts it surely holds.
pub(super) fn least(sets: &[&Set], q: f64, parts: Option<&mut Vec<(f64, V3)>>) -> f64 {
    let tets = cube();
    let mut keys = Vec::new();
    let least = volume(sets, &[], false, false, &tets, Clip::new(q), &mut keys, &mut { CUTS }).map_or(0.0, |x| world_volume(add_dir(x.v, -x.err, false).max(0.0), q, false));
    if let Some(out) = parts.filter(|_| least > 0.0) {
        keys.clear();
        // The successful volume proof visited every one of these paths and all
        // their overlaps within CUTS. A separate witness limit could only lose parts.
        pieces(sets, &[], &tets, Clip::new(q), &mut keys, &mut { usize::MAX }, out);
    }
    least
}

/// What a cube holds beyond the material of the field with only the terms its sample's centre
/// follows (`chosen`): (at least, at most) `all` of it, and `beside`, of that within `reach` of
/// that field's faces.
pub(super) struct Excess {
    pub(super) all: [f64; 2],
    pub(super) beside: [f64; 2],
    /// The middles of the parts the bounds are sure of, with their volumes: of all, and of that beside.
    pub(super) sure: Vec<(f64, V3)>,
    pub(super) near: Vec<(f64, V3)>,
    /// The middle of what may lie beside in each cube, with its volume and the box it lies in,
    /// by the whole field's own bounds.
    pub(super) maybe: Vec<(f64, V3, [V3; 2])>,
    /// At least this much is the centre's own terms' material.
    pub(super) rest: f64,
    /// The most a term's gradient turns across the cube, as a share of its slope; infinite where one has no bounds.
    pub(super) turn: f64,
}

/// What a sample's centre follows, for its cubes: the field's choices as the centre has them
/// (`chosen`), the choices among them that could add material where they fall the other way
/// (`cover`), and each term's steepest slope within `reach` of the sample's box.
pub(super) struct Follows<'a> {
    pub(super) tape: &'a Tape,
    pub(super) ctx: &'a Ctx,
    /// The choices that can add material (`adds`).
    pub(super) adds: &'a [bool],
    pub(super) chosen: &'a [u8],
    pub(super) none: &'a [u8],
    pub(super) cover: &'a [usize],
    pub(super) lip: &'a dyn Fn() -> &'a [f64],
    pub(super) reach: f64,
}

impl Follows<'_> {
    /// A shared choice can occur under several different sums. Bound the field
    /// with that choice taken the other way, then check the centre of its
    /// possible material against the original, unconditioned field.
    pub(super) fn fallen_point(&self, mid: V3, step: f64, exclusive: impl Fn(&V3) -> bool) -> Option<V3> {
        let vals = eval::eval_interval_every(self.tape, self.ctx, cell_box(mid, step));
        self.cover.iter().find_map(|&j| {
            let (ch, within) = Read::falls(self, mid, step, &vals, j)?;
            let other = Read::new(self.tape, self.ctx, mid, step, Some(&ch), Some(&within), self.adds, &mut Ids::default(), None)?;
            let material = other.set(self.tape.len() - 1, I::point(0.0), true, true, 0.0);
            let (v, middle, _) = most(&[&material], step);
            if v <= 0.0 {
                return None;
            }
            let p = v3::add(mid, middle);
            exclusive(&p).then_some(p)
        })
    }
}

impl Excess {
    /// Compute the branch-fall cases for cube `(c, q)` once so callers can short-circuit before
    /// compiling `bare` or calling `occupied_spread`.
    pub(super) fn falls_for(f: &Follows, c: V3, q: f64, vals_buf: &mut Vec<I>) -> Vec<(Vec<u8>, Vec<I>)> {
        eval::eval_interval_every_in(f.tape, f.ctx, cell_box(c, q), vals_buf);
        f.cover.iter().filter_map(|&j| Read::falls(f, c, q, vals_buf, j)).collect()
    }

    /// A cube's. `rests`: with the least of the centre's own terms' material in it even where
    /// nothing may lie outside them. `sure`: only what it surely holds, the most left as all the
    /// cube: where only that is asked, which takes a third of the work.
    pub(super) fn of(f: &Follows, c: V3, q: f64, rests: bool, sure: bool) -> Excess {
        let mut vals = Vec::new();
        let falls = Self::falls_for(f, c, q, &mut vals);
        Self::of_with_falls(f, c, q, rests, sure, &falls)
    }

    pub(super) fn of_with_falls(f: &Follows, c: V3, q: f64, rests: bool, sure: bool, falls: &[(Vec<u8>, Vec<I>)]) -> Excess {
        let Follows { tape, ctx, adds, chosen, lip, reach, .. } = *f;
        let mut ids = Ids::default();
        let (root, zero) = (tape.len() - 1, I::point(0.0));
        let none = |rest: f64, turn: f64| Excess { all: [0.0; 2], beside: [0.0; 2], sure: Vec::new(), near: Vec::new(), maybe: Vec::new(), rest, turn };
        if falls.is_empty() && !rests {
            return none(0.0, 0.0);
        }
        thread_local! {
            static CUBE_CACHE: std::cell::Cell<eval::CubeEvalCache> = std::cell::Cell::new(eval::CubeEvalCache::default());
        }
        let mut cache = CUBE_CACHE.try_with(std::cell::Cell::take).unwrap_or_default();
        cache.reset(tape.len());
        let out = (|| {
            let mut own = Read::new(tape, ctx, c, q, Some(chosen), None, adds, &mut ids, Some(&mut cache)).expect("a reading of the whole cube");
            own.lip = Some(lip);
            // Each of the centre's own sets with a full count of terms to follow.
            let own_set = |below: bool, grow: f64, mode: Mode| {
                own.fresh();
                own.set_mode(root, zero, below, below, grow, mode)
            };
            let rest = || least(&[&own_set(true, 0.0, Mode::Lower)], q, None);
            if own.root_hi() < 0.0 {
                return none(if rests { rest() } else { 0.0 }, 0.0);
            }
            let past = own_set(false, 0.0, if sure { Mode::Lower } else { Mode::Both });
            let mut turn = if own.open.get() { f64::INFINITY } else { own.turn.get() };
            if sure {
                let (cube, about) = (mul_dir(mul_dir(q, q, true), q, true), |p: &(f64, V3)| (p.0, v3::add(p.1, c)));
                if matches!(past, Set::No) && turn > GENTLE {
                    return Excess { all: [0.0, cube], beside: [0.0, cube], sure: Vec::new(), near: Vec::new(), maybe: Vec::new(), rest: if rests { rest() } else { 0.0 }, turn };
                }
                let whole = Read::new(tape, ctx, c, q, None, None, adds, &mut ids, Some(&mut cache)).expect("a reading of the whole cube");
                let material = whole.set_mode(root, zero, true, true, 0.0, Mode::Lower);
                let (mut parts, mut close) = (Vec::new(), Vec::new());
                let all = if matches!(past, Set::No) || matches!(material, Set::No) { 0.0 } else { least(&[&material, &past], q, Some(&mut parts)) };
                let beside = if all > 0.0 { least(&[&material, &past, &own_set(true, reach, Mode::Lower)], q, Some(&mut close)) } else { 0.0 };
                return Excess {
                    all: [all, cube],
                    beside: [beside, cube],
                    sure: parts.iter().map(about).collect(),
                    near: close.iter().map(about).collect(),
                    maybe: Vec::new(),
                    rest: if rests || beside > 0.0 { rest() } else { 0.0 },
                    turn: turn.max(if whole.open.get() { f64::INFINITY } else { whole.turn.get() }),
                };
            }
            if matches!(past, Set::No) {
                return none(if rests { rest() } else { 0.0 }, turn);
            }
            let (mut fallen, mut all_most) = (Vec::new(), 0.0);
            for (ch, within) in falls {
                let Some(other) = Read::new(tape, ctx, c, q, Some(ch), Some(within), adds, &mut ids, Some(&mut cache)) else {
                    continue;
                };
                let material = other.set_mode(root, zero, true, true, 0.0, Mode::Upper);
                let may = if matches!(material, Set::No) { 0.0 } else { most(&[&material, &past], q).0 };
                if may > 0.0 {
                    all_most += may;
                    fallen.push(material);
                    turn = turn.max(if other.open.get() { f64::INFINITY } else { other.turn.get() });
                }
            }
            if fallen.is_empty() {
                return none(if rests { rest() } else { 0.0 }, turn);
            }
            let near = own_set(true, reach, Mode::Both);
            let beside_most: f64 = fallen.iter().map(|material| most(&[material, &past, &near], q).0).sum();
            // And by the field as it is written: what it surely holds there, and what it may.
            let whole = Read::new(tape, ctx, c, q, None, None, adds, &mut ids, Some(&mut cache)).expect("a reading of the whole cube");
            let material = whole.set(root, zero, true, true, 0.0);
            let (all_set, beside_set) = ([&material, &past], [&material, &past, &near]);
            let (mut sure, mut close) = (Vec::new(), Vec::new());
            let all_hi = most(&all_set, q).0.min(all_most);
            let all_lo = if all_hi > 0.0 { least(&all_set, q, Some(&mut sure)) } else { 0.0 };
            let (beside_hi, maybe, beside_lo) = if beside_most > 0.0 {
                let (bhi, middle, span) = most(&beside_set, q);
                let maybe: Vec<(f64, V3, [V3; 2])> =
                    (bhi > 0.0).then(|| (bhi, v3::add(c, middle), std::array::from_fn(|i| std::array::from_fn(|a| add_dir(c[a], span[i][a], i == 1))))).into_iter().collect();
                let bhi = bhi.min(beside_most);
                let blo = if bhi > 0.0 && all_lo > 0.0 { least(&beside_set, q, Some(&mut close)) } else { 0.0 };
                (bhi, maybe, blo)
            } else {
                (0.0, Vec::new(), 0.0)
            };
            let (all, beside) = ([all_lo, all_hi.max(all_lo)], [beside_lo, beside_hi.max(beside_lo)]);
            let about = |p: &(f64, V3)| (p.0, v3::add(p.1, c));
            Excess {
                all,
                beside,
                sure: sure.iter().map(about).collect(),
                near: close.iter().map(about).collect(),
                maybe,
                rest: rest(),
                turn: turn.max(if whole.open.get() { f64::INFINITY } else { whole.turn.get() }),
            }
        })();
        if cache.capacity() <= 8192 {
            let _ = CUBE_CACHE.try_with(|cell| cell.set(cache));
        }
        out
    }

    /// A sample box's, from its whole box's (`whole`): its cubes halved, widest first, until the
    /// part beside the centre's terms is known to be under `least` or to reach it. A cube is
    /// halved only where its terms curve gently (a blend's crease, or a curve tighter than
    /// `GENTLE`, no halving straightens), and not at all where the middle of what may lie beside
    /// is a `body`: no layer, whatever its share.
    pub(super) fn over(f: &Follows, mid: V3, step: f64, least: f64, whole: Excess, body: &dyn Fn(V3) -> bool) -> Excess {
        if whole.beside[0] < least && whole.beside[1] >= least && whole.maybe.first().is_some_and(|m| body(m.1)) {
            return whole;
        }
        let mut parts = vec![(mid, step, whole)];
        let sum = |parts: &[(V3, f64, Excess)]| {
            let none = Excess { all: [0.0; 2], beside: [0.0; 2], sure: Vec::new(), near: Vec::new(), maybe: Vec::new(), rest: 0.0, turn: 0.0 };
            let mut all = parts.iter().fold(none, |s, (_, _, e)| Excess {
                all: [s.all[0] + e.all[0], s.all[1] + e.all[1]],
                beside: [s.beside[0] + e.beside[0], s.beside[1] + e.beside[1]],
                sure: s.sure.iter().chain(&e.sure).copied().collect(),
                near: s.near.iter().chain(&e.near).copied().collect(),
                maybe: s.maybe.iter().chain(&e.maybe).copied().collect(),
                rest: s.rest + e.rest,
                turn: s.turn.max(e.turn),
            });
            all.maybe.sort_by(|a, b| b.0.total_cmp(&a.0));
            all
        };
        loop {
            let all = sum(&parts);
            if all.beside[0] >= least || all.beside[1] < least || parts.len() + 7 > BOXES {
                return all;
            }
            let wide = |e: &Excess| e.beside[1] - e.beside[0];
            let halves = |p: &&(V3, f64, Excess)| p.2.turn <= GENTLE && p.1 > step / f64::from(1u32 << DEPTH) * 1.5 && wide(&p.2) > 0.0;
            let Some(k) = (0..parts.len()).filter(|&k| halves(&&parts[k])).max_by(|&a, &b| wide(&parts[a].2).total_cmp(&wide(&parts[b].2))) else {
                return all;
            };
            let (c, q, whole) = parts.swap_remove(k);
            for o in 0..8 {
                let at: V3 = std::array::from_fn(|a| c[a] + if o >> a & 1 == 1 { 0.25 * q } else { -0.25 * q });
                let mut part = Excess::of(f, at, 0.5 * q, true, false);
                // A curve's turn halves with its cube; one that stays is a crease.
                if part.turn > 0.75 * whole.turn {
                    part.turn = f64::INFINITY;
                }
                parts.push((at, 0.5 * q, part));
            }
        }
    }
}
