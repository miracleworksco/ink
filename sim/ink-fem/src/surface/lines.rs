//! A second count of a region's surface, apart from its facets: lines through the cells.
use super::cut::{SPLIT_BLOCK, finest};
use crate::RegionSel;
use crate::cells::Placed;
use crate::eval::{Ctx, eval_interval, eval_points};
use crate::octree::Grid;
use crate::tape::{self, Op, Tape};
use ink_core::hash::FxMap;
use ink_core::{V3, eval, interval, v3};
use rayon::prelude::*;
use std::sync::Arc;

/// Per axis: the area lines along it cross, the noise of a coarse comparison as a variance, and how far a fine one may be out.
#[derive(Clone, Copy, Default)]
pub(crate) struct Patch {
    pub(crate) lines: V3,
    pub(crate) var: V3,
    pub(crate) rim: V3,
}

/// The share of a square's wall its facets may misread, beside what `flat` finds. Not a bound: sound loads
/// lay within it where a facet bevels a sharp edge, the thin rims that lose their load well outside.
const FACETS: f64 = 1.0 / 256.0;

/// Cauchy-Crofton: over every line along an axis, what it crosses of the surface, by the line's
/// cross-section. A square of lines through a cell crosses it the same number of times on either side of
/// a rim (the region's, the part's outline, the cell's own ends), so each rim is traced and the area
/// within it summed. No line's crossing is looked for beside another's: at a grazing wall it can have
/// left the cell.
pub(crate) fn surface_measure<T: Placed>(
    shape: &Tape,
    local: Option<&crate::octree::Local>,
    ctx: &Ctx,
    grid: &Grid,
    dims: [i64; 3],
    cells: &[T],
    split: &[([i64; 3], u8)],
    region: &RegionSel,
) -> Vec<([i64; 3], Patch)> {
    let h = grid.h;
    let boxed = |i: [i64; 3], n: i64| -> [interval::I; 3] {
        let (lo, hi) = (grid.pos(i.map(|x| x - n)), grid.pos(i.map(|x| x + 1 + n)));
        std::array::from_fn(|a| interval::I::new(lo[a], hi[a]))
    };
    let meets = |b: [interval::I; 3]| {
        if !region.may_touch(ctx, b) {
            return false;
        }
        let f = match local {
            Some(l) => eval_interval(&l.tape_over(&b), ctx, b, None),
            None => eval_interval(shape, ctx, b, None),
        };
        f.lo <= 0.0 && f.hi >= 0.0
    };
    let mut block_level: Vec<([i64; 3], u8)> = split.iter().map(|&(i, l)| (i.map(|x| x.div_euclid(SPLIT_BLOCK)), l)).collect();
    finest(&mut block_level);
    let level_of = |i: [i64; 3]| -> u8 {
        if split.binary_search_by(|c| c.0.cmp(&i)).is_err() {
            return 0;
        }
        let b = i.map(|x| x.div_euclid(SPLIT_BLOCK));
        block_level.binary_search_by(|c| c.0.cmp(&b)).map_or(0, |k| block_level[k].1)
    };
    let mut held: Vec<[i64; 3]> = cells.iter().map(|c| c.idx()).collect();
    held.sort_unstable();
    held.dedup();
    let mut near: Vec<[i64; 3]> = held
        .into_par_iter()
        .filter(|&i| meets(boxed(i, 1)))
        .flat_map_iter(|i| (0..27).map(move |d| [i[0] + d % 3 - 1, i[1] + d / 3 % 3 - 1, i[2] + d / 9 - 1]))
        .filter(|i| (0..3).all(|a| (0..dims[a]).contains(&i[a])))
        .collect();
    near.par_sort_unstable();
    near.dedup();
    // A face on a cell's own side, a rounding past it, is that cell's: it owns what lies this near.
    let owns = |i| boxed(i, 0).map(|r| interval::I::new(r.lo - 2e-6 * h, r.hi + 2e-6 * h));
    let near: Vec<[i64; 3]> = near.into_par_iter().filter(|&i| meets(owns(i))).collect();
    // Lines run through a patch at a time: a cell's end is no rim, and a wall crosses many.
    let mut columns: Vec<(usize, [i64; 3], i64)> =
        (0..3).flat_map(|a| near.iter().map(move |i| (a, std::array::from_fn(|k| if k == a { i[k].div_euclid(SPLIT_BLOCK) } else { i[k] }), i[a]))).collect();
    columns.par_sort_unstable();
    let mut per: Vec<([i64; 3], Patch)> = columns
        .chunk_by(|x, y| (x.0, x.1) == (y.0, y.1))
        .collect::<Vec<_>>()
        .into_par_iter()
        .map(|column| {
            let (axis, key, _) = column[0];
            let cell = |k: i64| -> [i64; 3] { std::array::from_fn(|c| if c == axis { k } else { key[c] }) };
            let ends = [key[axis] * SPLIT_BLOCK, (key[axis] + 1) * SPLIT_BLOCK];
            let window = ends.map(|k| grid.pos(cell(k))[axis]);
            let n = column.iter().map(|c| 2usize << level_of(cell(c.2))).max().unwrap_or(2);
            let s = h / n as f64;
            let beside: Vec<i64> = [ends[0] - 1, ends[1]].into_iter().filter(|&k| near.binary_search(&cell(k)).is_ok()).collect();
            // The lines stay in the column: the part's field is needed nowhere else.
            let along = column.iter().map(|c| c.2).chain(beside.iter().copied());
            let (first, last) = along.fold((i64::MAX, i64::MIN), |(a, b), k| (a.min(k), b.max(k)));
            let (a, b) = (grid.pos(cell(first)), grid.pos(cell(last).map(|x| x + 1)));
            let mut bounds = std::array::from_fn(|c| interval::I::new(a[c] - 1e-5 * h, b[c] + 1e-5 * h));
            let t_arc = local.map(|l| l.tape_over(&bounds));
            let base = t_arc.as_deref().unwrap_or(shape);
            // Resolve branches once for every point read along these lines, including
            // the patch ends beyond the cells in hand. Leave prove its original tapes:
            // simplifying a product into a square can change its interval and the count's uncertainty.
            bounds[axis].lo = bounds[axis].lo.min(window[0]);
            bounds[axis].hi = bounds[axis].hi.max(window[1]);
            let narrow = |t: &Tape| {
                let mut choices = vec![tape::BOTH; t.len()];
                eval::eval_interval_plain_in(t, ctx, bounds, Some(&mut choices), &mut Vec::new());
                choices.iter().any(|&c| c != tape::BOTH).then(|| Arc::new(t.simplify(&choices)))
            };
            let part = narrow(base);
            let points = part.as_deref().unwrap_or(base);
            let block = cell(ends[0]).map(|x| x.div_euclid(SPLIT_BLOCK));
            let mut patch = Patch::default();
            // A field independent of the line coordinate cannot change sign on it.
            if !points.space_read()[axis] {
                return (block, patch);
            }
            let mask = match region {
                RegionSel::Field(t) => narrow(t).map(RegionSel::Field),
                // Reuse the part only when one tag wins the entire column. At a tie
                // the original expression decides which face owns the crossing.
                RegionSel::Face { shape: f, tag, normal, depth } if std::ptr::eq(shape, f.as_ref()) => part
                    .as_ref()
                    .filter(|t| matches!(t.ssa.last().unwrap().op, Op::Tag(id) if id == *tag))
                    .map(|t| RegionSel::Face { shape: t.clone(), tag: *tag, normal: *normal, depth: *depth }),
                _ => None,
            };
            let mut open = [Vec::new(), Vec::new()];
            for q in 0..n * n {
                let mut corner = grid.pos(cell(column[0].2));
                corner[(axis + 1) % 3] += (q / n) as f64 * s;
                corner[(axis + 2) % 3] += (q % n) as f64 * s;
                let mut square = Square { shape: base, region, ctx, axis, corner, s, tie: 1e-9 * h, under: 1e-6 * h, window, open: Vec::new() };
                let span = |k: i64| (grid.pos(cell(k))[axis], grid.pos(cell(k + 1))[axis]);
                patch.lines[axis] += column.iter().map(|c| span(c.2)).map(|(from, to)| square.prove(from, to, 3)).sum::<f64>() * s * s;
                if square.open.is_empty() {
                    continue;
                }
                let cut = square.open.iter().any(|o| square.held(o.from, o.to).is_some_and(|r| !(r.hi <= square.tie)));
                for (from, to) in beside.iter().map(|&k| span(k)) {
                    let g = eval::eval_interval_grad(base, ctx, square.prism(from - 2.0 * square.under, to + 2.0 * square.under));
                    if !(g.v.lo > 0.0 || g.v.hi < 0.0) {
                        square.open.push(Open::new(from, to, &g, axis));
                    }
                }
                square.shape = points;
                square.region = mask.as_ref().unwrap_or(region);
                open[usize::from(cut)].push(square);
            }
            let [whole, cut] = &open;
            for squares in whole.chunks(16) {
                patch.lines[axis] += traced(squares, 1).iter().map(|t| t.0).sum::<f64>();
            }
            // Away from rims the facets are the coarser of the two: hold them to one line a square.
            patch.var = v3::scale(patch.lines, s * s);
            for (area, out) in cut.chunks(16).flat_map(|squares| traced(squares, 8)) {
                patch.lines[axis] += area;
                patch.rim[axis] += out.max(FACETS * area);
            }
            (block, patch)
        })
        .collect();
    per.sort_unstable_by_key(|p| p.0);
    let mut out: Vec<([i64; 3], Patch)> = Vec::new();
    for (k, p) in per {
        match out.last_mut() {
            Some(last) if last.0 == k => {
                last.1.lines = v3::add(last.1.lines, p.lines);
                last.1.var = v3::add(last.1.var, p.var);
                last.1.rim = v3::add(last.1.rim, p.rim);
            }
            _ => out.push((k, p)),
        }
    }
    out.retain(|p| p.1.lines != [0.0; 3] || p.1.rim != [0.0; 3]);
    out
}

/// A square of lines along `axis`, `s` a side.
struct Square<'a> {
    shape: &'a Tape,
    region: &'a RegionSel,
    ctx: &'a Ctx,
    axis: usize,
    corner: V3,
    s: f64,
    tie: f64,
    /// A crossing belongs to the cell this far into the material from it, so one on two cells' border has one owner.
    under: f64,
    /// The patch's ends along the lines, whose crossings alone are counted.
    window: [f64; 2],
    /// Where bounds do not settle what the lines cross, there and in the cells next to it.
    open: Vec<Open>,
}

#[derive(Clone, Copy)]
struct Crossing {
    /// How far outside the region or the window it is, by the region's field or along the line.
    past: f64,
    /// Along the wall there, how fast that changes.
    slope: [f64; 2],
}

impl Crossing {
    const NONE: Self = Crossing { past: f64::NAN, slope: [f64::NAN; 2] };
}

/// A stretch of a square's lines, how fast the shape's field may change along it, and its sign where it only rises or falls.
#[derive(Clone, Copy)]
struct Open {
    from: f64,
    to: f64,
    steep: f64,
    way: i8,
}

impl Open {
    fn new(from: f64, to: f64, g: &interval::G, axis: usize) -> Self {
        let slope = g.d[axis];
        let bounded = g.l.is_finite();
        Open {
            from,
            to,
            steep: if bounded { slope.lo.abs().max(slope.hi.abs()) } else { f64::INFINITY },
            way: if bounded { i8::from(slope.lo > 0.0) - i8::from(slope.hi < 0.0) } else { 0 },
        }
    }
}

/// What a line crosses.
#[derive(Clone, Copy)]
struct Line {
    /// How often within the region and the window.
    held: u32,
    /// The crossing nearest to joining those from outside, and the one within nearest to leaving.
    near: [Crossing; 2],
    /// Whether each end of the window is in the material.
    ends: [bool; 2],
}

impl Square<'_> {
    fn field(&self) -> Option<&Tape> {
        match self.region {
            RegionSel::Field(t) => Some(t),
            RegionSel::Face { .. } => None,
        }
    }

    fn across(&self) -> [usize; 2] {
        [(self.axis + 1) % 3, (self.axis + 2) % 3]
    }

    fn prism(&self, from: f64, to: f64) -> [interval::I; 3] {
        let mut b = self.corner.map(|x| interval::I::new(x, x + self.s));
        b[self.axis] = interval::I::new(from, to);
        b
    }

    /// The region's bounds over every crossing `from..to` can own.
    fn held(&self, from: f64, to: f64) -> Option<interval::I> {
        self.field().map(|t| eval_interval(t, self.ctx, self.prism(from - 2.0 * self.under, to + 2.0 * self.under), None))
    }

    /// The selected crossings each of its lines makes from `from` to `to`, where bounds prove them the
    /// same. The rest of the stretch is left in `open`.
    fn prove(&mut self, from: f64, to: f64, halvings: u8) -> f64 {
        let (axis, under, tie) = (self.axis, self.under, self.tie);
        let held = self.held(from, to);
        if held.is_some_and(|r| r.lo > tie) {
            return 0.0;
        }
        let g = eval::eval_interval_grad(self.shape, self.ctx, self.prism(from - 2.0 * under, to + 2.0 * under));
        if g.v.lo > 0.0 || g.v.hi < 0.0 {
            return 0.0;
        }
        let new = Open::new(from, to, &g, axis);
        if new.way == 0 && halvings > 0 {
            // A thin plate's two faces, or a wall and a kink: take them apart.
            let mid = 0.5 * (from + to);
            return self.prove(from, mid, halvings - 1) + self.prove(mid, to, halvings - 1);
        }
        if new.way != 0
            && let Some(count) = self.once(from, to, held, &g)
        {
            return count;
        }
        match self.open.last_mut() {
            Some(last) if last.to == from => *last = Open { from: last.from, to, steep: last.steep.max(new.steep), way: if last.way == new.way { new.way } else { 0 } },
            _ => self.open.push(new),
        }
        0.0
    }

    /// `prove` where each line crosses once at most.
    fn once(&self, from: f64, to: f64, held: Option<interval::I>, g: &interval::G) -> Option<f64> {
        let Square { shape, ctx, axis, corner, s, tie, under, .. } = *self;
        let slope = g.d[axis];
        let out = if slope.lo > 0.0 { under } else { -under };
        let sign = |at: f64| {
            let f = eval_interval(shape, ctx, self.prism(at, at), None);
            if f.hi < 0.0 { -1 } else { i32::from(f.lo > 0.0) }
        };
        let (a, b) = (from + out, to + out);
        let beyond = sign(a - 0.5 * under);
        if beyond != 0 && beyond == sign(b + 0.5 * under) {
            return Some(0.0);
        }
        let held = held?;
        if sign(a + 0.5 * under) * sign(b - 0.5 * under) >= 0 {
            return None;
        }
        if held.hi <= tie {
            return Some(1.0);
        }
        // Bound the region along the wall alone: a mask a hair off a flat wall straddles the prism, yet
        // cuts none of the wall. A curved wall's own turn across the prism widens the bound well past the
        // facets' chords, so a mask those could cross stays unproven and its rim is traced.
        let at = |x: f64| {
            let mut p = corner.map(|x| x + 0.5 * s);
            p[axis] = x;
            p
        };
        let (inner, outer) = if slope.lo > 0.0 { (at(a), at(b)) } else { (at(b), at(a)) };
        let wall = crossings(shape, ctx, &[(inner, eval::eval_point(shape, ctx, inner), outer, eval::eval_point(shape, ctx, outer))], tie)[0];
        let r = eval::eval_interval_grad(self.field()?, ctx, self.prism(from - 2.0 * under, to + 2.0 * under));
        let middle = eval::eval_point(self.field()?, ctx, wall);
        let reach: f64 = self
            .across()
            .iter()
            .map(|&c| {
                let along = interval::sub_o(r.d[c], interval::mul_o(r.d[axis], interval::div_o(g.d[c], slope)));
                0.5 * s * along.lo.abs().max(along.hi.abs())
            })
            .sum();
        match r.l.is_finite() {
            true if middle + reach <= tie => Some(1.0),
            true if middle - reach > tie => Some(0.0),
            _ => None,
        }
    }

    /// The line at `u`, `v` of the square's `SIDE`s, `x` along it. One on the square's border is taken a
    /// hair inside: a face along the grid lies on it.
    fn at(&self, uv: [f64; 2], x: f64) -> V3 {
        let mut p = self.corner;
        for (c, u) in self.across().into_iter().zip(uv) {
            p[c] += (u / f64::from(SIDE)).clamp(1e-6, 1.0 - 1e-6) * self.s;
        }
        p[self.axis] = x;
        p
    }
}

/// Where between two points a value of one sign would reach zero by its slopes at them.
fn dip([(a, pa, sa), (b, pb, sb)]: [(f64, f64, f64); 2]) -> Option<f64> {
    let t = a + (pb - pa - sb * (b - a)) / (sa - sb);
    (sa < 0.0 && sb > 0.0 && t > a && t < b && pa + sa * (t - a) <= 0.0).then_some(t)
}

/// What each line (its square and where in it) crosses. A stretch is halved until its ends' values and
/// the bound on the slope between them leave no room for a crossing and back. A line a hair beside a face
/// always leaves some: from half a square down, the slopes at the ends say where to look.
fn cross(squares: &[Square], at: &[(u32, [f64; 2])], slopes: bool) -> Vec<Line> {
    if at.is_empty() {
        return Vec::new();
    }
    struct Seg {
        line: usize,
        open: Open,
        a: (f64, f64),
        b: (f64, f64),
    }
    let mut lines = vec![Line { held: 0, near: [Crossing::NONE; 2], ends: [false; 2] }; at.len()];
    let Some(Square { shape, region, ctx, s, tie, under, .. }) = squares.first() else { return lines };
    let place = |line: usize, x: f64| squares[at[line].0 as usize].at(at[line].1, x);
    let mut pts = Vec::new();
    let mut segs: Vec<Seg> = Vec::new();
    for (line, (q, _)) in at.iter().enumerate() {
        for &open in &squares[*q as usize].open {
            let (a, b) = (open.from - 2.0 * under, open.to + 2.0 * under);
            pts.extend([place(line, a), place(line, b)]);
            segs.push(Seg { line, open, a: (a, 0.0), b: (b, 0.0) });
        }
    }
    let mut f = Vec::new();
    if slopes {
        let ends: Vec<V3> = (0..at.len()).flat_map(|line| squares[at[line].0 as usize].window.map(|x| place(line, x))).collect();
        eval_points(shape, ctx, &ends, &mut f);
        for (l, v) in lines.iter_mut().zip(f.chunks(2)) {
            l.ends = [v[0] < 0.0, v[1] < 0.0];
        }
    }
    eval_points(shape, ctx, &pts, &mut f);
    for (g, v) in segs.iter_mut().zip(f.chunks(2)) {
        (g.a.1, g.b.1) = (v[0], v[1]);
    }
    let mut found = Vec::new();
    let mut fine = Vec::new();
    while !segs.is_empty() {
        segs.retain(|g| {
            let ((a, fa), (b, fb)) = (g.a, g.b);
            let known = fa.is_finite() && fb.is_finite();
            let turns = known && (fa < 0.0) != (fb < 0.0);
            let short = b - a <= 0.5 * s;
            let settled = known && (g.open.way != 0 || !turns && fa.abs() + fb.abs() >= g.open.steep * (b - a));
            if turns && (settled || short && g.open.steep.is_finite()) {
                found.push((g.line, g.open, g.a, g.b));
            } else if known && short && !settled {
                fine.push((g.line, g.open, g.a, g.b));
            }
            !settled && !short
        });
        pts.clear();
        pts.extend(segs.iter().map(|g| place(g.line, 0.5 * (g.a.0 + g.b.0))));
        eval_points(shape, ctx, &pts, &mut f);
        segs = segs
            .into_iter()
            .zip(&f)
            .flat_map(|(g, &v)| {
                let mid = (0.5 * (g.a.0 + g.b.0), v);
                [Seg { b: mid, ..g }, Seg { a: mid, ..g }]
            })
            .collect();
    }
    let axial = |line: usize, x: f64, g: &[f64; 4]| (x, g[0], g[1 + squares[at[line].0 as usize].axis]);
    let ends: Vec<V3> = fine.iter().flat_map(|(line, _, a, b)| [place(*line, a.0), place(*line, b.0)]).collect();
    let mut near: Vec<(usize, Open, [(f64, f64, f64); 2])> =
        eval::eval_grads(shape, ctx, &ends).chunks(2).zip(&fine).map(|(g, (line, open, a, b))| (*line, *open, [axial(*line, a.0, &g[0]), axial(*line, b.0, &g[1])])).collect();
    // Across a jump, even parallel slopes can hide two crossings. Split where
    // either end points to a zero inside. For opposite signs we already have
    // one crossing: look for three if the predicted zeros come in order.
    let mut jumps: Vec<_> = near.extract_if(.., |(_, open, _)| !open.steep.is_finite()).collect();
    for left in (0..=10).rev() {
        jumps.retain(|&(line, open, ends)| {
            let [(a, fa, _), (b, fb, _)] = ends;
            let [u, v] = ends.map(|(x, f, d)| x - f / d);
            if !fa.is_finite() || !fb.is_finite() {
                return false;
            }
            let turns = (fa < 0.0) != (fb < 0.0);
            let inside = |x| x > a + tie && x < b - tie;
            if left > 0 && (inside(u) || inside(v)) && (!turns || u + tie < v) {
                return true;
            }
            if turns {
                found.push((line, open, (a, fa), (b, fb)));
            } else if left == 0 {
                near.push((line, open, ends));
            }
            false
        });
        if jumps.is_empty() {
            break;
        }
        let mids: Vec<V3> = jumps.iter().map(|(line, _, [a, b])| place(*line, 0.5 * (a.0 + b.0))).collect();
        jumps = jumps
            .into_iter()
            .zip(eval::eval_grads(shape, ctx, &mids))
            .flat_map(|((line, open, [a, b]), g)| {
                let mid = axial(line, 0.5 * (a.0 + b.0), &g);
                [(line, open, [a, mid]), (line, open, [mid, b])]
            })
            .collect();
    }
    for _ in 0..10 {
        let next: Vec<(usize, f64)> = near
            .iter()
            .enumerate()
            .filter_map(|(k, (_, _, ends))| {
                let way = if ends[0].1 < 0.0 { -1.0 } else { 1.0 };
                dip(ends.map(|(x, v, slope)| (x, way * v, way * slope))).map(|t| (k, t))
            })
            .collect();
        if next.is_empty() {
            break;
        }
        let read = eval::eval_grads(shape, ctx, &next.iter().map(|&(k, t)| place(near[k].0, t)).collect::<Vec<_>>());
        // Two parts drawn flush can lie a rounding apart: a seam no wider than that has no faces.
        let turned = |k: usize, v: f64| v.is_finite() && (v < 0.0) != (near[k].2[0].1 < 0.0);
        let sides: Vec<V3> =
            next.iter().zip(&read).filter(|((k, _), g)| turned(*k, g[0])).flat_map(|(&(k, t), _)| [t - 2.0 * tie, t + 2.0 * tie].map(|x| place(near[k].0, x))).collect();
        eval_points(shape, ctx, &sides, &mut f);
        let mut sides = f.chunks(2);
        near = next
            .into_iter()
            .zip(&read)
            .filter_map(|((k, t), g)| {
                let (line, open, mut ends) = near[k];
                let new = axial(line, t, g);
                let below = ends[0].1 < 0.0;
                if !new.1.is_finite() {
                    return None;
                }
                if (new.1 < 0.0) != below {
                    if sides.next().expect("read beside each").iter().all(|v| (*v < 0.0) == below) {
                        return None;
                    }
                    found.push((line, open, (ends[0].0, ends[0].1), (t, new.1)));
                    found.push((line, open, (t, new.1), (ends[1].0, ends[1].1)));
                    return None;
                }
                ends[usize::from((new.2 > 0.0) != below)] = new;
                Some((line, open, ends))
            })
            .collect();
    }
    // From the material out.
    let found: Vec<(usize, Open, (V3, f64, V3, f64))> = found
        .into_iter()
        .map(|(line, open, a, b)| {
            let (a, b) = if a.1 < 0.0 { (a, b) } else { (b, a) };
            (line, open, (place(line, a.0), a.1, place(line, b.0), b.1))
        })
        .collect();
    let zeros = crossings(shape, ctx, &found.iter().map(|x| x.2).collect::<Vec<_>>(), *tie);
    // A line halved right on a flush join can read air at the midpoint
    // and material on both sides. As for a dip above, discard both
    // crossings if they lie within a rounding of that shared point.
    let mut touching = FxMap::default();
    let mut seam = vec![false; found.len()];
    for (k, ((line, _, seg), z)) in found.iter().zip(&zeros).enumerate() {
        let axis = squares[at[*line].0 as usize].axis;
        let rising = seg.0[axis] < seg.2[axis];
        for end in [seg.0[axis], seg.2[axis]] {
            if (z[axis] - end).abs() <= 2.0 * tie
                && let Some((other, up)) = touching.insert((*line, end.to_bits()), (k, rising))
                && up != rising
            {
                seam[k] = true;
                seam[other] = true;
            }
        }
    }
    // Each crossing, and how far it is past its window's nearer end.
    let mine: Vec<(usize, V3, [f64; 2])> = found
        .iter()
        .zip(zeros)
        .zip(seam)
        .filter_map(|(((line, open, seg), z), seam)| {
            if seam {
                return None;
            }
            let Square { axis, window, .. } = squares[at[*line].0 as usize];
            let owned = z[axis] + under * (seg.0[axis] - z[axis]).signum();
            (owned >= open.from && owned < open.to).then_some((*line, z, [window[0] - owned, owned - window[1]]))
        })
        .collect();
    if mine.is_empty() {
        return lines;
    }
    let on: Vec<V3> = mine.iter().map(|m| m.1).collect();
    let field = match region {
        RegionSel::Field(t) => {
            eval_points(t, ctx, &on, &mut f);
            Some(t)
        }
        RegionSel::Face { .. } => {
            f = region.holds_on_surface(ctx, &on, 2.0 * s).into_iter().map(|held| if held { f64::NEG_INFINITY } else { f64::INFINITY }).collect();
            None
        }
    };
    let mut nearest = if slopes { vec![[None; 2]; at.len()] } else { Vec::new() };
    for (k, ((line, _, ends), &r)) in mine.iter().zip(&f).enumerate() {
        let l = &mut lines[*line];
        let held = r <= *tie && ends[0] <= 0.0 && ends[1] < 0.0;
        l.held += u32::from(held);
        if !slopes {
            continue;
        }
        let (past, near) = (r.max(ends[0]).max(ends[1]), &mut l.near[usize::from(held)].past);
        if near.is_nan() || (past < *near) != held {
            (*near, nearest[*line][usize::from(held)]) = (past, Some(k));
        }
    }
    if slopes {
        let (of, on): (Vec<(usize, usize)>, Vec<V3>) = nearest.iter().flat_map(|k| [0, 1].map(|held| k[held].map(|k| ((k, held), on[k])))).flatten().unzip();
        let wall = eval::eval_grads(shape, ctx, &on);
        let field = field.map(|t| eval::eval_grads(t, ctx, &on));
        for (i, ((k, held), g)) in of.into_iter().zip(wall).enumerate() {
            let (line, _, [low, high]) = mine[k];
            let q = &squares[at[line].0 as usize];
            let near = &mut lines[line].near[held];
            near.slope = q.across().map(|c| {
                let climb = -g[1 + c] / g[1 + q.axis];
                match &field {
                    _ if near.past == low => -climb,
                    _ if near.past == high => climb,
                    Some(r) => r[i][1 + c] + r[i][1 + q.axis] * climb,
                    None => f64::NAN,
                }
            });
        }
    }
    lines
}

/// A square's side, in the units its rims are traced in.
const SIDE: i32 = 4096;

/// Each square's crossed area, and how far it may be out. The square is laid out in `m` x `m` tiles; where
/// the lines at a tile's corners or edges cross differently, a rim is between them. It is found on each
/// edge and taken straight across the tile, a line a hair to each side checks that, and a tile it bends in
/// is quartered.
fn traced(squares: &[Square], m: i32) -> Vec<(f64, f64)> {
    type Point = [f64; 2];
    /// A tile's edge: its square, its lower end and its direction.
    type Edge = (u32, [i32; 2], usize);
    let mut out = vec![(0.0, 0.0); squares.len()];
    let mut d = SIDE / m;
    let mut tiles: Vec<(u32, [i32; 2])> = (0..squares.len() as u32).flat_map(|q| (0..m * m).map(move |k| (q, [k / m * d, k % m * d]))).collect();
    // The first tiles' corners by their place, the quarters' by a map.
    let (whole, row) = (d, m + 1);
    let lattice: Vec<(u32, [i32; 2])> = (0..squares.len() as u32).flat_map(|q| (0..row * row).map(move |k| (q, [k / row * whole, k % row * whole]))).collect();
    let first = cross(squares, &lattice.iter().map(|&(q, p)| (q, p.map(f64::from))).collect::<Vec<_>>(), true);
    let mut later: FxMap<(u32, [i32; 2]), Line> = FxMap::default();
    let real = |p: [i32; 2]| p.map(f64::from);
    let along = |(_, p, c): Edge, t: f64| {
        let mut p = real(p);
        p[c] += t;
        p
    };
    let corners = |[u, v]: [i32; 2], d: i32| [[u, v], [u + d, v], [u + d, v + d], [u, v + d]];
    // Round the tile: each edge, and whether it is walked from its far end.
    let edges = |q: u32, [u, v]: [i32; 2], d: i32| [((q, [u, v], 0), false), ((q, [u + d, v], 1), false), ((q, [u, v + d], 0), true), ((q, [u, v], 1), true)];
    while !tiles.is_empty() {
        let side = f64::from(d);
        let on_first = |p: [i32; 2]| p[0] % whole == 0 && p[1] % whole == 0;
        let mut all: Vec<Edge> = if d == whole {
            let edges = lattice.iter().flat_map(|&(q, p)| [(q, p, 0), (q, p, 1)]);
            edges.filter(|e| e.1[e.2] < SIDE).collect()
        } else {
            let mut new: Vec<(u32, [i32; 2])> = tiles.iter().flat_map(|&(q, p)| corners(p, d).map(|c| (q, c))).filter(|k| !on_first(k.1) && !later.contains_key(k)).collect();
            new.sort_unstable();
            new.dedup();
            let read = cross(squares, &new.iter().map(|&(q, p)| (q, real(p))).collect::<Vec<_>>(), true);
            later.extend(new.into_iter().zip(read));
            tiles.iter().flat_map(|&(q, p)| edges(q, p, d).map(|e| e.0)).collect()
        };
        all.sort_unstable();
        all.dedup();
        let node = |q: u32, p: [i32; 2]| if on_first(p) { &first[(q as i32 * row * row + p[0] / whole * row + p[1] / whole) as usize] } else { &later[&(q, p)] };
        let ends = |e: Edge| {
            let mut far = e.1;
            far[e.2] += d;
            (node(e.0, e.1), node(e.0, far))
        };
        // Between two ends, a strip that crosses more than either, or a gap that crosses less: look where the
        // slopes at them would meet, and again from there. If the wall folds out of sight before one of
        // them, follow it to the fold.
        #[derive(Clone, Copy)]
        struct Dip {
            edge: usize,
            /// Where, how far the nearest crossing is from changing sides, how fast that changes.
            ends: [(f64, f64, f64); 2],
            gap: bool,
            /// What the ends cross at most, or at least about a gap.
            held: u32,
        }
        let look = |d: &Dip| match d.ends.map(|e| e.1.is_finite()) {
            [true, true] => dip(d.ends),
            [true, false] if !d.gap && d.ends[0].2 < 0.0 => Some(0.5 * (d.ends[0].0 + d.ends[1].0)),
            [false, true] if !d.gap && d.ends[1].2 > 0.0 => Some(0.5 * (d.ends[0].0 + d.ends[1].0)),
            _ => None,
        };
        let seen = |edge: usize, t: f64, l: &Line, gap: bool| {
            let (q, _, c) = all[edge];
            let (way, near, q) = (if gap { -1.0 } else { 1.0 }, l.near[usize::from(gap)], &squares[q as usize]);
            (t, way * near.past - q.tie, way * near.slope[c] * q.s / f64::from(SIDE))
        };
        let mut hidden: Vec<(usize, f64, u32)> = Vec::new();
        let mut dips: Vec<Dip> = (0..all.len())
            .flat_map(|edge| {
                let (a, b) = ends(all[edge]);
                [false, true].map(|gap| Dip {
                    edge,
                    ends: [seen(edge, 0.0, a, gap), seen(edge, side, b, gap)],
                    gap,
                    held: if gap { a.held.min(b.held) } else { a.held.max(b.held) },
                })
            })
            .collect();
        for _ in 0..10 {
            let next: Vec<(Dip, f64)> = dips.into_iter().filter_map(|d| look(&d).map(|t| (d, t))).collect();
            let read = cross(squares, &next.iter().map(|(d, t)| (all[d.edge].0, along(all[d.edge], *t))).collect::<Vec<_>>(), true);
            dips = Vec::new();
            for ((mut dip, t), l) in next.into_iter().zip(&read) {
                let new = seen(dip.edge, t, l, dip.gap);
                if if dip.gap { l.held < dip.held } else { l.held > dip.held } {
                    hidden.push((dip.edge, t, l.held));
                    // Another may lie within it.
                    dips.extend([[dip.ends[0], new], [new, dip.ends[1]]].map(|ends| Dip { ends, held: l.held, ..dip }));
                    continue;
                }
                let end = if new.1.is_finite() { usize::from(new.2 > 0.0) } else { usize::from(dip.ends[0].1.is_finite()) };
                dip.ends[end] = new;
                dips.push(dip);
            }
            if dips.is_empty() {
                break;
            }
        }
        // Or a wall so steep that it runs through the whole window between them.
        hidden.sort_unstable_by_key(|h| h.0);
        let steep: Vec<usize> = (0..all.len())
            .filter(|&k| matches!(ends(all[k]), (a, b) if a.ends[0] != b.ends[0] && a.ends[1] != b.ends[1]) && hidden.binary_search_by_key(&k, |h| h.0).is_err())
            .collect();
        if !steep.is_empty() {
            let mut walls: Vec<(usize, usize, [f64; 2])> = steep.iter().flat_map(|&k| [(k, 0, [0.0, side]), (k, 1, [0.0, side])]).collect();
            let mut f = Vec::new();
            for _ in 0..12 {
                let mids: Vec<V3> = walls
                    .iter()
                    .map(|&(k, end, [a, b])| {
                        let q = &squares[all[k].0 as usize];
                        q.at(along(all[k], 0.5 * (a + b)), q.window[end])
                    })
                    .collect();
                eval_points(squares[0].shape, squares[0].ctx, &mids, &mut f);
                for ((k, end, between), &v) in walls.iter_mut().zip(&f) {
                    between[usize::from((v < 0.0) != ends(all[*k]).0.ends[*end])] = 0.5 * (between[0] + between[1]);
                }
            }
            let probes: Vec<(usize, f64)> = walls.chunks(2).map(|w| (w[0].0, 0.25 * (w[0].2[0] + w[0].2[1] + w[1].2[0] + w[1].2[1]))).collect();
            let read = cross(squares, &probes.iter().map(|&(k, t)| (all[k].0, along(all[k], t))).collect::<Vec<_>>(), false);
            hidden.extend(probes.into_iter().zip(read).map(|((k, t), l)| (k, t, l.held)).filter(|h| h.2 > ends(all[h.0]).0.held.max(ends(all[h.0]).1.held)));
        }
        // The nearest rims at the two ends may belong to different strips.
        // If the counts agree, look just across each rim the slopes predict.
        let hair = side / 128.0;
        let mut probes = Vec::new();
        for (k, &e) in all.iter().enumerate() {
            let (a, b) = ends(e);
            if a.held != b.held {
                continue;
            }
            for (from, l, way) in [(0.0, a, 1.0), (side, b, -1.0)] {
                for gap in [false, true] {
                    let (_, past, slope) = seen(k, from, l, gap);
                    let t = from - past / slope;
                    if t > 0.0 && t < side {
                        probes.push((k, t + way * (hair * 0.5).min(t.min(side - t))));
                    }
                }
            }
        }
        let read = cross(squares, &probes.iter().map(|&(k, t)| (all[k].0, along(all[k], t))).collect::<Vec<_>>(), false);
        hidden.extend(probes.into_iter().zip(read).map(|((k, t), l)| (k, t, l.held)).filter(|h| h.2 != ends(all[h.0]).0.held));
        // Every change of count on an edge, one crossing at a time: (edge, which crossing, between, rising).
        let mut turns: Vec<(usize, u32, [f64; 2], bool)> = Vec::new();
        let mut turn = |k: usize, a: (f64, u32), b: (f64, u32)| turns.extend((a.1.min(b.1) + 1..=a.1.max(b.1)).map(|c| (k, c, [a.0, b.0], b.1 > a.1)));
        hidden.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let mut inner = hidden.iter().peekable();
        for (k, &e) in all.iter().enumerate() {
            let (a, b) = ends(e);
            let mut last = (0.0, a.held);
            while let Some(h) = inner.next_if(|h| h.0 == k) {
                turn(k, last, (h.1, h.2));
                last = (h.1, h.2);
            }
            turn(k, last, (side, b.held));
        }
        for _ in 0..8 {
            let mids: Vec<(u32, Point)> = turns.iter().map(|&(k, _, [a, b], _)| (all[k].0, along(all[k], 0.5 * (a + b)))).collect();
            for ((_, c, between, rising), l) in turns.iter_mut().zip(cross(squares, &mids, false)) {
                between[usize::from((l.held >= *c) == *rising)] = 0.5 * (between[0] + between[1]);
            }
        }
        turns.sort_unstable_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)).then(a.2[0].total_cmp(&b.2[0])));
        let on = |k: usize| &turns[turns.partition_point(|t| t.0 < k)..turns.partition_point(|t| t.0 <= k)];
        // Entering or leaving a level twice along a row reveals separate
        // strips. Halve the first spacing throughout that square: a row
        // between strips can miss every one, with no rim to refine there.
        let mut dense = vec![false; squares.len()];
        if d == whole && m > 1 {
            let mut seen = std::collections::HashSet::<_, ink_core::hash::FxHash>::default();
            for &(edge, level, _, up) in &turns {
                let (q, p, c) = all[edge];
                if !seen.insert((q, c, p[1 - c], level, up)) {
                    dense[q as usize] = true;
                }
            }
        }
        let mut next = Vec::new();
        let quarters = |q: u32, [u, v]: [i32; 2]| {
            let h = d / 2;
            [[u, v], [u + h, v], [u, v + h], [u + h, v + h]].map(|p| (q, p))
        };
        // The stretches of each cut tile's border inside each crossing's rim.
        let mut rims: Vec<(usize, u32, Vec<Vec<Point>>)> = Vec::new();
        let mut touched: Vec<(u32, [i32; 2])> = turns
            .iter()
            .flat_map(|t| {
                let (q, p, c) = all[t.0];
                let mut other = p;
                other[1 - c] -= d;
                [(q, p), (q, other)]
            })
            .collect();
        touched.sort_unstable();
        touched.dedup();
        for (i, &(q, p)) in tiles.iter().enumerate() {
            if dense[q as usize] {
                next.extend(quarters(q, p));
                continue;
            }
            if touched.binary_search(&(q, p)).is_err() {
                out[q as usize].0 += f64::from(node(q, p).held) * side * side;
                continue;
            }
            let round = edges(q, p, d).map(|(e, back)| (e, back, on(all.binary_search(&e).expect("every tile's edge"))));
            let held = corners(p, d).map(|c| node(q, c).held);
            let most = round.iter().flat_map(|r| r.2).map(|t| t.1).chain(held).max().unwrap_or(0);
            for c in 1..=most {
                let mut inside = held[0] >= c;
                let mut walk: Vec<(Point, Option<bool>)> = Vec::new();
                for (corner, (e, back, turns)) in corners(p, d).into_iter().zip(&round) {
                    if inside {
                        walk.push((real(corner), None));
                    }
                    let here = walk.len();
                    walk.extend(turns.iter().filter(|t| t.1 == c).map(|t| (along(*e, 0.5 * (t.2[0] + t.2[1])), Some(t.3 != *back))));
                    if *back {
                        walk[here..].reverse();
                    }
                    if let Some((_, Some(rising))) = walk.last()
                        && walk.len() > here
                    {
                        inside = *rising;
                    }
                }
                let Some(start) = walk.iter().position(|w| w.1 == Some(true)) else {
                    if inside {
                        out[q as usize].0 += side * side;
                    }
                    continue;
                };
                walk.rotate_left(start);
                let mut arcs: Vec<Vec<Point>> = Vec::new();
                for (p, turn) in walk {
                    if turn == Some(true) {
                        arcs.push(Vec::new());
                    }
                    arcs.last_mut().expect("starts at a turn").push(p);
                }
                rims.push((i, c, arcs));
            }
        }
        let mid = |a: Point, b: Point| [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
        // Two stretches are one strip across the tile, or two corners of it.
        let pairs: Vec<usize> = (0..rims.len()).filter(|&k| rims[k].2.len() == 2).collect();
        let between: Vec<(u32, Point)> = pairs
            .iter()
            .map(|&k| {
                let [a, b] = [0, 1].map(|j| mid(rims[k].2[j][0], rims[k].2[j][rims[k].2[j].len() - 1]));
                (tiles[rims[k].0].0, mid(a, b))
            })
            .collect();
        let mut joined = vec![false; rims.len()];
        for (&k, l) in pairs.iter().zip(cross(squares, &between, false)) {
            joined[k] = l.held >= rims[k].1;
        }
        // Each straight piece of rim is checked a 128th of the tile to either side.
        let mut good = vec![true; tiles.len()];
        let mut sums = vec![(0.0, 0.0); tiles.len()];
        let (mut checks, mut wants) = (Vec::new(), Vec::new());
        for ((i, c, arcs), &joined) in rims.iter().zip(&joined) {
            good[*i] &= arcs.len() <= 2;
            for loops in arcs.chunks(if joined { 2 } else { 1 }) {
                let points: Vec<Point> = loops.iter().flatten().copied().collect();
                for k in 0..points.len() {
                    let (a, b) = (points[k], points[(k + 1) % points.len()]);
                    sums[*i].0 += 0.5 * (a[0] * b[1] - b[0] * a[1]);
                }
                for (k, arc) in loops.iter().enumerate() {
                    let (a, b) = (arc[arc.len() - 1], loops[(k + 1) % loops.len()][0]);
                    let (du, dv) = (b[0] - a[0], b[1] - a[1]);
                    let len = du.hypot(dv);
                    sums[*i].1 += hair * len;
                    if len < 2.0 * hair {
                        continue;
                    }
                    let m = mid(a, b);
                    for way in [1.0, -1.0] {
                        let p = [m[0] - way * hair * dv / len, m[1] + way * hair * du / len];
                        if p.iter().all(|x| (0.0..=f64::from(SIDE)).contains(x)) {
                            checks.push((tiles[*i].0, p));
                            wants.push((*i, *c, way > 0.0));
                        }
                    }
                }
            }
        }
        for ((i, c, want), l) in wants.into_iter().zip(cross(squares, &checks, false)) {
            good[i] &= (l.held >= c) == want;
        }
        let last = d <= SIDE / 128;
        let cut: Vec<bool> = {
            let mut cut = vec![false; tiles.len()];
            rims.iter().for_each(|r| cut[r.0] = true);
            cut
        };
        for (i, &(q, [u, v])) in tiles.iter().enumerate().filter(|(i, _)| cut[*i]) {
            let o = &mut out[q as usize];
            if good[i] || last {
                o.0 += sums[i].0;
                o.1 += if good[i] { sums[i].1 } else { 0.5 * side * side };
            } else {
                // Its uncut crossings are counted again with its quarters.
                let uncut = (1..=corners([u, v], d).into_iter().map(|c| node(q, c).held).min().unwrap_or(0)).filter(|c| !rims.iter().any(|r| r.0 == i && r.1 == *c)).count();
                o.0 -= uncut as f64 * side * side;
                next.extend(quarters(q, [u, v]));
            }
        }
        tiles = next;
        d /= 2;
    }
    for ((area, off), q) in out.iter_mut().zip(squares) {
        let unit = (q.s / f64::from(SIDE)).powi(2);
        (*area, *off) = (*area * unit, *off * unit);
    }
    out
}

/// False position (Illinois), each segment (inside, its value, outside, its value) to within `tol`.
/// A mask a hair from the wall reads a root left short as off it.
pub(super) fn crossings(shape: &Tape, ctx: &Ctx, segs: &[(V3, f64, V3, f64)], tol: f64) -> Vec<V3> {
    let mut c: Vec<(V3, f64, V3, f64, i8)> = segs.iter().map(|s| (s.0, s.1, s.2, s.3, 0)).collect();
    let mut out: Vec<V3> = segs.iter().map(|s| s.2).collect();
    let mut active: Vec<usize> = (0..c.len()).collect();
    let mut f = Vec::new();
    for step in 0..64 {
        if active.is_empty() {
            break;
        }
        let m: Vec<V3> = active
            .iter()
            .map(|&i| {
                let (a, fa, b, fb, _) = c[i];
                let t = if step >= 32 || fa == fb { 0.5 } else { (fa / (fa - fb)).clamp(0.0, 1.0) };
                std::array::from_fn(|k| a[k] + t * (b[k] - a[k]))
            })
            .collect();
        eval_points(shape, ctx, &m, &mut f);
        let mut next = Vec::new();
        for ((i, m), &v) in active.into_iter().zip(m).zip(&f) {
            let moved = (0..3).map(|k| (m[k] - out[i][k]).abs()).fold(0.0, f64::max);
            out[i] = m;
            if !v.is_finite() || v == 0.0 || moved <= tol {
                continue;
            }
            let c = &mut c[i];
            if v < 0.0 {
                (c.0, c.1) = (m, v);
                if c.4 < 0 {
                    c.3 *= 0.5;
                }
                c.4 = -1;
            } else {
                (c.2, c.3) = (m, v);
                if c.4 > 0 {
                    c.1 *= 0.5;
                }
                c.4 = 1;
            }
            next.push(i);
        }
        active = next;
    }
    out
}
