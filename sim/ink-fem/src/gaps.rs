//! Which of the material about a cell is one piece, and which the part holds apart.
//!
//! Two samples side by side that both hold material read as joined. Where a gap runs between them, or
//! through one of them, they are not, and nodes shared there weld what the part keeps apart. So each cut
//! cell's samples are asked (`screen`): two are joined where the way between their material lies in it
//! (`ways`), and apart where bounds show the two do not meet. Where neither is shown, the field's bounds
//! say what about the cell is solid and what is air (`Blocks`). A contact shown to join nothing carries no
//! nodes (`Gap::apart`). A sample that holds two pieces cannot be parted: its cell is split, and one at the
//! floor is told (`Gap::bridge`).

use crate::cells::{K, MAX_DEPTH, Placed, lattice};
use crate::eval::{Ctx, eval_interval, eval_points};
use crate::slivers::{Found, material_found};
use crate::tape::Tape;
use ink_core::{V3, interval, v3};
use ink_kernel::mesh::find;
use std::sync::Arc;

mod enclosed;
mod screen;
mod ways;

pub(crate) use enclosed::{KeptPiece, Shape};
use screen::Screen;
use ways::{MOST, Point, Way, clear, held_apart, steepness, ways};

type Box3 = [interval::I; 3];
/// `classify::key`: a cell's grid cell, level and place in it.
type Key = ([i64; 3], u8, [u16; 3]);

/// Blocks a side a sample is bounded on, and again where those do not say whether two pieces join.
const FINE: [usize; 2] = [4, 8];
/// A sample holds a second piece where the middles of this much of its blocks lie in it. Less (a slice under an
/// eighth of a sample thick, or a crumb), its volume goes with the piece the sample is mostly of, and the two
/// stay apart.
const SHARE: f64 = 1.0 / 64.0;

/// What a cut cell's surroundings hold, where that is not one piece.
#[derive(Clone, Default)]
pub(crate) struct Gap {
    /// What the cells about it are still to be asked by (`Gap::ask`).
    asks: Asks,
    /// Till then, a point of each piece each of its samples holds, by which they were told apart: of two pieces the
    /// lesser may be let go, and is then not to join the sample to others either.
    points: Vec<(u8, V3)>,
    /// The width of a gap one of the cell's samples holds both sides of, and where.
    pub(crate) bridge: Option<(f64, V3)>,
    /// Samples that touch and share no piece: the other's cell, this cell's sample, the other's.
    pub(crate) apart: Vec<(Key, u8, u8)>,
}

/// How a cell's samples were told apart, and so how those of the cells about it are.
#[derive(Clone, Copy, Default)]
enum Asks {
    /// They have been.
    Done,
    /// By the ways between them.
    #[default]
    Ways,
    /// By blocks so many to a sample's side (made again then: all the cells' at once would not fit).
    Blocks(usize),
}

/// A piece of material in a sample, by a point of it: what its block may be joined with (0: not known), and the
/// solid it is shown joined with.
#[derive(Clone, Copy)]
struct Piece {
    may: u32,
    sure: Option<u32>,
    at: V3,
}

/// A box of equal blocks, each with the piece it is of (0: air).
pub(crate) struct Blocks {
    lo: V3,
    side: f64,
    n: usize,
    /// The material its bounds do not show apart.
    may: Vec<u32>,
    /// The solid its bounds show joined (0: none).
    sure: Vec<u32>,
    /// How far the block is known: 0 its middle in air, 1 its middle in the material, 2 solid.
    known: Vec<u8>,
}

impl Blocks {
    /// The cube of `n` blocks of side `side` from `lo`, `n` a multiple of `top`, itself a power of two. `seams`:
    /// whether to show solid the blocks two pieces meet flush in.
    #[allow(clippy::too_many_arguments)]
    fn of(tape: &Arc<Tape>, ctx: &Ctx, lo: V3, side: f64, n: usize, top: usize, seams: bool) -> Blocks {
        const AIR: u8 = 0;
        const SOLID: u8 = 1;
        const EITHER: u8 = 2;
        let mut kind = vec![AIR; n * n * n];
        let index = |i: [usize; 3]| i[0] + n * (i[1] + n * i[2]);
        let bounds = |i: [usize; 3], m: usize| -> Box3 { std::array::from_fn(|a| interval::I::new(lo[a] + i[a] as f64 * side, lo[a] + (i[a] + m) as f64 * side)) };
        let per = n / top;
        let mut stack: Vec<([usize; 3], usize, Arc<Tape>)> =
            (0..per * per * per).map(|k| ([k % per, k / per % per, k / (per * per)].map(|v| v * top), top, tape.clone())).collect();
        let mut ch: Vec<u8> = Vec::new();
        let mut either: Vec<([usize; 3], Arc<Tape>)> = Vec::new();
        while let Some((i, m, t)) = stack.pop() {
            let narrow = m >= 4 && t.len() > 24;
            let r = if narrow {
                ch.clear();
                ch.resize(t.len(), ink_core::tape::BOTH);
                eval_interval(&t, ctx, bounds(i, m), Some(&mut ch))
            } else {
                eval_interval(&t, ctx, bounds(i, m), None)
            };
            if r.lo >= 0.0 {
                continue;
            }
            if r.hi < 0.0 {
                for z in i[2]..i[2] + m {
                    for y in i[1]..i[1] + m {
                        kind[index([i[0], y, z])..index([i[0], y, z]) + m].fill(SOLID);
                    }
                }
            } else if m > 1 {
                let child = if narrow { t.narrowed(&ch) } else { t };
                stack.extend((0..8).map(|k| (std::array::from_fn(|a| i[a] + (k >> a & 1) * m / 2), m / 2, child.clone())));
            } else {
                either.push((i, t));
            }
        }
        let mid = |i: [usize; 3]| -> V3 { std::array::from_fn(|a| lo[a] + side * (i[a] as f64 + 0.5)) };
        let mut f = Vec::new();
        eval_points(tape, ctx, &either.iter().map(|e| mid(e.0)).collect::<Vec<V3>>(), &mut f);
        let mut known: Vec<u8> = kind.iter().map(|k| if *k == SOLID { 2 } else { 0 }).collect();
        for ((i, t), v) in either.iter().zip(&f) {
            // Two pieces that meet flush read 0 where they meet: solid, as its cuts show it.
            kind[index(*i)] = if seams && *v <= 0.0 && ink_core::sign::solid(t, ctx, bounds(*i, 1)) { SOLID } else { EITHER };
            known[index(*i)] = if kind[index(*i)] == SOLID { 2 } else { u8::from(*v < 0.0) };
        }
        let beside = |k: usize| {
            let at = [k % n, k / n % n, k / (n * n)];
            (0..6).filter_map(move |f| {
                let (a, up) = (f / 2, f % 2 == 1);
                let step = [1, n, n * n][a];
                if up { (at[a] + 1 < n).then(|| k + step) } else { (at[a] > 0).then(|| k - step) }
            })
        };
        let flood = |of: &dyn Fn(u8) -> bool| -> Vec<u32> {
            let (mut piece, mut next) = (vec![0u32; kind.len()], 0);
            for start in 0..kind.len() {
                if piece[start] != 0 || !of(kind[start]) {
                    continue;
                }
                next += 1;
                piece[start] = next;
                let mut todo = vec![start];
                while let Some(k) = todo.pop() {
                    for j in beside(k).filter(|&j| of(kind[j])) {
                        if piece[j] == 0 {
                            piece[j] = next;
                            todo.push(j);
                        }
                    }
                }
            }
            piece
        };
        let may = flood(&|k| k != AIR);
        let sure = flood(&|k| k == SOLID);
        Blocks { lo, side, n, may, sure, known }
    }

    /// The blocks whose middles `b` holds; along an axis it is thinner than a block on, the one it lies in.
    fn within(&self, b: &Box3) -> impl Iterator<Item = usize> + '_ {
        let range = |a: usize| {
            let at = |v: f64| ((v - self.lo[a]) / self.side - 0.5).ceil().clamp(0.0, self.n as f64) as usize;
            let (lo, hi) = (at(b[a].lo), at(b[a].hi));
            let in_one = (((b[a].mid() - self.lo[a]) / self.side).floor().max(0.0) as usize).min(self.n - 1);
            if lo < hi { lo..hi } else { in_one..in_one + 1 }
        };
        let (x, y, z) = (range(0), range(1), range(2));
        let n = self.n;
        z.flat_map(move |z| {
            let x = x.clone();
            y.clone().flat_map(move |y| x.clone().map(move |x| x + n * (y + n * z)))
        })
    }

    fn middle(&self, k: usize) -> V3 {
        let i = [k % self.n, k / self.n % self.n, k / (self.n * self.n)];
        std::array::from_fn(|a| self.lo[a] + self.side * (i[a] as f64 + 0.5))
    }

    fn block_at(&self, p: V3) -> Option<[usize; 3]> {
        let i: [i64; 3] = std::array::from_fn(|a| ((p[a] - self.lo[a]) / self.side).floor() as i64);
        i.iter().all(|v| (0..self.n as i64).contains(v)).then(|| i.map(|v| v as usize))
    }

    /// The piece `at`, a point of the material, is of: joined with the nearest solid a clear way leads to.
    fn piece_at(&self, tape: &Tape, ctx: &Ctx, at: V3) -> Piece {
        /// Blocks about it looked in, and the nearest solid ones tried.
        const ABOUT: usize = 2;
        const NEAREST: usize = 8;
        let Some(i) = self.block_at(at) else { return Piece { may: 0, sure: None, at } };
        let index = |i: [usize; 3]| i[0] + self.n * (i[1] + self.n * i[2]);
        let k = index(i);
        if self.sure[k] != 0 {
            return Piece { may: self.may[k], sure: Some(self.sure[k]), at };
        }
        let range = |a: usize| i[a].saturating_sub(ABOUT)..(i[a] + ABOUT + 1).min(self.n);
        let mut near: Vec<(f64, usize)> = range(2)
            .flat_map(|z| range(1).flat_map(move |y| range(0).map(move |x| index([x, y, z]))))
            .filter(|&j| self.sure[j] != 0 && self.may[j] == self.may[k])
            .map(|j| (v3::norm(v3::sub(self.middle(j), at)), j))
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let sure = near.iter().take(NEAREST).find(|x| clear(tape, ctx, at, self.middle(x.1))).map(|x| self.sure[x.1]);
        Piece { may: self.may[k], sure, at }
    }

    /// What most of the sample box `x`'s material may be joined with.
    fn most_in(&self, tape: &Tape, ctx: &Ctx, x: &Box3) -> Option<u32> {
        let mut count: Vec<(u32, usize)> = Vec::new();
        for k in self.within(x).filter(|&k| self.known[k] > 0) {
            match count.iter_mut().find(|c| c.0 == self.may[k]) {
                Some(c) => c.1 += 1,
                None => count.push((self.may[k], 1)),
            }
        }
        count.into_iter().max_by_key(|c| c.1).map(|c| c.0).or_else(|| {
            let i = self.block_at(deepest(tape, ctx, &[*x])[0]?.0)?;
            Some(self.may[i[0] + self.n * (i[1] + self.n * i[2])]).filter(|p| *p != 0)
        })
    }

    /// The pieces the sample box `x` holds, those too small to count left out; none where no point of any is found.
    fn pieces_in(&self, tape: &Tape, ctx: &Ctx, x: &Box3) -> Vec<Piece> {
        let mut found: Vec<(Piece, usize)> = Vec::new();
        let (mut all, mut loose) = (0, Vec::new());
        for k in self.within(x) {
            all += 1;
            match self.known[k] {
                2 => match found.iter_mut().find(|q| q.0.sure == Some(self.sure[k])) {
                    Some(q) => q.1 += 1,
                    None => found.push((Piece { may: self.may[k], sure: Some(self.sure[k]), at: self.middle(k) }, 1)),
                },
                1 => loose.push(self.middle(k)),
                _ => {}
            }
        }
        if found.is_empty() && loose.is_empty() {
            loose.extend(deepest(tape, ctx, &[*x])[0].map(|p| p.0));
        }
        for at in loose {
            // With a piece already found where a clear way leads to it.
            let same = found.iter().position(|q| clear(tape, ctx, at, q.0.at)).or_else(|| {
                let p = self.piece_at(tape, ctx, at);
                found.iter().position(|q| p.sure.is_some() && q.0.sure == p.sure).or_else(|| {
                    found.push((p, 0));
                    Some(found.len() - 1)
                })
            });
            found[same.expect("a piece")].1 += 1;
        }
        let most = found.iter().map(|q| q.1).max().unwrap_or(0);
        found.into_iter().filter(|q| q.1 == most || q.1 as f64 >= SHARE * all as f64).map(|q| q.0).collect()
    }
}

/// The deepest point found in each of `boxes` of the material there: of eight, a quarter in from its sides; else of
/// their feet on the nearest face, a hair inside it (a skin on a side of the box holds none of the eight); else of
/// points an eighth in from its sides and a quarter apart; else of a corner of it, by halving what bounds do not show
/// clear.
fn deepest(tape: &Tape, ctx: &Ctx, boxes: &[Box3]) -> Vec<Option<Point>> {
    const FEW: usize = 9;
    let side = |x: &Box3| (0..3).map(|a| x[a].hi - x[a].lo).fold(0.0, f64::max);
    // (a hair off its sides, where another's face may lie)
    let off = |x: &Box3, p: V3| -> V3 { std::array::from_fn(|a| p[a].clamp(x[a].lo + 1e-6 * side(x), x[a].hi - 1e-6 * side(x))) };
    let even = |x: Box3, n: usize| {
        (0..n * n * n).map(move |k| -> V3 { std::array::from_fn(|a| x[a].lo + (x[a].hi - x[a].lo) * ([k % n, k / n % n, k / (n * n)][a] as f64 + 0.5) / n as f64) })
    };
    let mut found: Vec<Option<Point>> = vec![None; boxes.len()];
    let mut f = Vec::new();
    let mut take = |found: &mut Vec<Option<Point>>, pts: &[V3], of: &[usize], each: usize| {
        eval_points(tape, ctx, pts, &mut f);
        for (n, &i) in of.iter().enumerate() {
            found[i] = (n * each..(n + 1) * each).map(|k| (pts[k], f[k])).min_by(|x, y| x.1.total_cmp(&y.1)).filter(|x| x.1 < 0.0);
        }
    };
    let left = |found: &[Option<Point>]| -> Vec<usize> { (0..boxes.len()).filter(|&i| found[i].is_none()).collect() };
    let mut pts: Vec<V3> = boxes.iter().flat_map(|x| even(*x, 2).chain(even(*x, 1))).collect();
    take(&mut found, &pts, &left(&vec![None; boxes.len()]), FEW);
    let of = left(&found);
    pts = of.iter().flat_map(|&i| even(boxes[i], 2).chain(even(boxes[i], 1))).collect();
    // Twice, for a foot off the box, brought back to it, is off the face.
    for _ in 0..2 {
        let g = crate::eval::eval_grads(tape, ctx, &pts);
        for (n, (p, g)) in pts.iter_mut().zip(&g).enumerate() {
            let x = &boxes[of[n / FEW]];
            if let Some((n, d)) = crate::occupancy::unit_plane(g) {
                *p = off(x, std::array::from_fn(|a| p[a] + (d - 1e-3 * side(x)) * n[a]));
            }
        }
    }
    take(&mut found, &pts, &of, FEW);
    let of = left(&found);
    pts = of.iter().flat_map(|&i| even(boxes[i], 4)).collect();
    take(&mut found, &pts, &of, 64);
    for i in left(&found) {
        if let Found::At(p) = found_in(tape, ctx, &boxes[i]) {
            let mut f = Vec::new();
            eval_points(tape, ctx, &[p], &mut f);
            found[i] = Some((p, f[0])).filter(|p| p.1 < 0.0);
        }
    }
    found
}

/// A point of the material in `x`, a hair off its sides, or whether bounds show none there.
fn found_in(tape: &Tape, ctx: &Ctx, x: &Box3) -> Found {
    /// The least part it is halved to, of its side, and the most parts.
    const FLOOR: f64 = 1.0 / 128.0;
    const MOST: usize = 512;
    let side = (0..3).map(|a| x[a].hi - x[a].lo).fold(0.0, f64::max);
    let inner = x.map(|v| interval::I::new(v.lo + 1e-6 * side, v.hi - 1e-6 * side));
    material_found(tape, ctx, inner, FLOOR * side, true, MOST)
}

/// As `deepest`, of whole samples: one whose material is only a film on one of its sides, too thin for a point of its
/// own, is by that of the material past it, whose face lies a hair over the side.
fn deepest_or_past(tape: &Tape, ctx: &Ctx, boxes: &[Box3]) -> Vec<Option<Point>> {
    let mut found = deepest(tape, ctx, boxes);
    let films: Vec<usize> = (0..boxes.len()).filter(|&i| found[i].is_none()).collect();
    let ways: Vec<V3> = (0..27usize).filter(|&o| o != 13).map(|o| std::array::from_fn(|a| (o / 3usize.pow(a as u32) % 3) as f64 - 1.0)).collect();
    let side = |i: usize, a: usize| boxes[i][a].hi - boxes[i][a].lo;
    let on: Vec<V3> = films.iter().flat_map(|&i| ways.iter().map(move |w| -> V3 { std::array::from_fn(|a| boxes[i][a].mid() + 0.5 * w[a] * side(i, a)) })).collect();
    let mut f = Vec::new();
    eval_points(tape, ctx, &on, &mut f);
    // The sample past the side the film is thickest on.
    let past: Vec<(usize, Point, Box3)> = films
        .iter()
        .enumerate()
        .filter_map(|(n, &i)| {
            let k = (0..ways.len()).min_by(|&a, &b| f[n * ways.len() + a].total_cmp(&f[n * ways.len() + b]))?;
            let at = n * ways.len() + k;
            let next = std::array::from_fn(|a| interval::I::new(boxes[i][a].lo + ways[k][a] * side(i, a), boxes[i][a].hi + ways[k][a] * side(i, a)));
            (f[at] < 0.0).then_some((i, (on[at], f[at]), next))
        })
        .collect();
    let points = deepest(tape, ctx, &past.iter().map(|p| p.2).collect::<Vec<_>>());
    past.iter().zip(points).for_each(|(&(i, on, _), p)| found[i] = Some(p.unwrap_or(on)));
    found
}

/// The part's field over `b`.
fn field(shape: &Arc<Tape>, local: Option<&crate::octree::Local>, ctx: &Ctx, b: Box3) -> Arc<Tape> {
    crate::cells::narrow_over(shape, local, ctx, b)
}

fn grown(ctr: V3, half: f64) -> Box3 {
    ctr.map(|c| interval::I::new(c - half, c + half))
}

fn sample_box(ctr: V3, size: f64, i: usize) -> Box3 {
    let s = size / K as f64;
    let p = [i % K, i / K % K, i / (K * K)];
    std::array::from_fn(|a| {
        let lo = ctr[a] - 0.5 * size + s * p[a] as f64;
        interval::I::new(lo, lo + s)
    })
}

/// The field a cell's pieces are read off, and its place.
pub(crate) struct Around<'a> {
    pub(crate) shape: &'a Arc<Tape>,
    pub(crate) local: Option<&'a crate::octree::Local<'a>>,
    pub(crate) ctx: &'a Ctx,
    pub(crate) ctr: V3,
    pub(crate) size: f64,
}

impl Around<'_> {
    /// The pieces the cell's samples `material` make, and what holds them apart where the material about
    /// the cell is not one piece. `at`: a point of each sample's material, where one is known.
    pub(crate) fn pieces(&self, material: u64, at: &[Option<V3>]) -> (Vec<u64>, Option<Arc<Gap>>) {
        let Around { shape, local, ctx, ctr, size } = *self;
        let tape = field(shape, local, ctx, self.about());
        let holds = |i: usize| material >> i & 1 == 1;
        let pairs = || (0..K * K * K).filter(|&i| holds(i)).flat_map(|i| beside(i).filter(move |&j| j > i && holds(j)).map(move |j| (i, j)));
        match screen::read(&tape, ctx, ctr, size, material, at) {
            Screen::One => return (crate::cells::pieces(material), None),
            Screen::Apart(apart, points) => {
                let masks = joined_masks(material, pairs().filter(|p| !apart.contains(p)));
                return (masks, Some(Arc::new(Gap { asks: Asks::Ways, points, bridge: None, apart: Vec::new() })));
            }
            Screen::Unshown => {}
        }
        let mut found = None;
        for fine in FINE {
            let (_, held) = self.blocks(&tape, fine, material);
            let unshown = |a: &[Piece], c: &[Piece]| matches!(self.meet(&tape, a, c), Meet::Unshown(..));
            let unsaid = held.iter().any(|h| (1..h.len()).any(|i| unshown(&h[..i], &h[i..=i]))) || pairs().any(|(i, j)| unshown(&held[i], &held[j]));
            found = Some((fine, held));
            if !unsaid {
                break;
            }
        }
        let (fine, held) = found.expect("the blocks");
        let round = std::cell::OnceCell::new();
        let mut bridge: Option<(f64, V3)> = None;
        let mut told = |a: &Piece, c: &Piece| {
            if !self.joined_round(&round, a, c) {
                let gap = self.gap(&tape, a.at, c.at);
                bridge = Some(bridge.filter(|b| b.0 <= gap.0).unwrap_or(gap));
            }
        };
        for h in &held {
            for (i, a) in h.iter().enumerate() {
                h[i + 1..].iter().filter(|c| !matches!(self.meet(&tape, &[*a], &[**c]), Meet::Joined)).for_each(|c| told(a, c));
            }
        }
        // Samples joined where they share a piece, or what is not shown to be two. One no point of whose material is
        // found (its share is a face's rounding) goes with one beside it, joining no others.
        let mut joins: Vec<(usize, usize)> = Vec::new();
        for (i, j) in pairs().filter(|&(i, j)| !held[i].is_empty() && !held[j].is_empty()) {
            match self.meet(&tape, &held[i], &held[j]) {
                Meet::Apart => continue,
                Meet::Unshown(a, c) => told(&a, &c),
                Meet::Joined => {}
            }
            joins.push((i, j));
        }
        let points = held.iter().enumerate().flat_map(|(i, h)| h.iter().map(move |p| (i as u8, p.at))).collect();
        joins.extend((0..K * K * K).filter(|&i| holds(i) && held[i].is_empty()).filter_map(|i| Some((i, beside(i).find(|&j| holds(j) && !held[j].is_empty())?))));
        (joined_masks(material, joins.into_iter()), Some(Arc::new(Gap { asks: Asks::Blocks(fine), points, bridge, apart: Vec::new() })))
    }

    /// The cell and a sample round it on blocks `fine` to a sample's side, and what each of its samples `material` holds.
    fn blocks(&self, tape: &Arc<Tape>, fine: usize, material: u64) -> (Blocks, Vec<Vec<Piece>>) {
        let s = self.size / K as f64;
        let blocks = Blocks::of(tape, self.ctx, self.about().map(|x| x.lo), s / fine as f64, (K + 2) * fine, fine * 2, true);
        let mut held: Vec<Vec<Piece>> = vec![Vec::new(); K * K * K];
        for i in (0..K * K * K).filter(|i| material >> i & 1 == 1) {
            let x = sample_box(self.ctr, self.size, i);
            held[i] = blocks.pieces_in(tape, self.ctx, &x);
            if held[i].is_empty() {
                held[i].extend(deepest_or_past(tape, self.ctx, &[x])[0].map(|p| blocks.piece_at(tape, self.ctx, p.0)));
            }
        }
        (blocks, held)
    }

    /// The field about the cell, where, and its blocks.
    fn near(&self, fine: usize) -> (Arc<Tape>, Box3, Blocks) {
        let near = self.about();
        let tape = field(self.shape, self.local, self.ctx, near);
        let blocks = self.blocks(&tape, fine, 0).0;
        (tape, near, blocks)
    }

    /// The cell and a sample round it.
    fn about(&self) -> Box3 {
        grown(self.ctr, 0.5 * self.size + self.size / K as f64)
    }

    /// Whether what two samples hold is joined: by one solid, or a clear way between them.
    fn meet(&self, tape: &Tape, a: &[Piece], c: &[Piece]) -> Meet {
        if a.iter().any(|p| p.sure.is_some() && c.iter().any(|q| q.sure == p.sure)) {
            return Meet::Joined;
        }
        let mut unshown = Meet::Apart;
        for (p, q) in a.iter().flat_map(|p| c.iter().map(move |q| (p, q))).filter(|(p, q)| p.may == 0 || q.may == 0 || p.may == q.may) {
            if clear(tape, self.ctx, p.at, q.at) {
                return Meet::Joined;
            }
            if matches!(unshown, Meet::Apart) {
                unshown = Meet::Unshown(*p, *q);
            }
        }
        unshown
    }

    /// Whether two pieces join within a cell and a half of the cell's middle, as the sides of a slit do about its
    /// root: a notch narrower than a sample there is the cells' to round off, as a corner is.
    fn joined_round(&self, round: &std::cell::OnceCell<Round>, a: &Piece, c: &Piece) -> bool {
        let Around { shape, local, ctx, ctr, size } = *self;
        let b = grown(ctr, 1.5 * size);
        let Round { tape, blocks, reach } = round.get_or_init(|| {
            let tape = field(shape, local, ctx, b);
            Round { blocks: Blocks::of(&tape, ctx, b.map(|x| x.lo), 3.0 * size / 32.0, 32, 32, true), tape, reach: Default::default() }
        });
        let sure = blocks.piece_at(tape, ctx, a.at).sure;
        // (a throat thinner than the blocks, as at a fillet's root, by the ways through it)
        sure.is_some() && sure == blocks.piece_at(tape, ctx, c.at).sure || reach.get_or_init(|| ways::Reach::of(tape, ctx, b)).joins(tape, ctx, a.at, c.at)
    }

    /// The air between two points of material a gap parts: how wide, and its middle. 0 wide where none is found.
    fn gap(&self, tape: &Arc<Tape>, a: V3, c: V3) -> (f64, V3) {
        const ALONG: usize = 256;
        let (s, ctx) = (self.size / K as f64, self.ctx);
        let between = v3::sub(c, a);
        let mid = v3::scale(v3::add(a, c), 0.5);
        let g = crate::eval::eval_grads(tape, ctx, &[a, c]);
        let normal = |g: &[f64; 4], way: f64| crate::occupancy::unit_normal(g).map(|n| v3::scale(n, if v3::dot(n, between) * way < 0.0 { -1.0 } else { 1.0 }));
        let lines = [v3::direction(between).map(|d| (a, d)), normal(&g[0], 1.0).map(|d| (a, d)), normal(&g[1], -1.0).map(|d| (c, d))];
        // Air finer than the lines' steps is where the way between them is first found in it.
        let first = match ways::way(tape, ctx, a, c) {
            Way::Air(at) => self.air_across(tape, &[at]),
            _ => None,
        };
        let mut best = first.unwrap_or((0.0, mid));
        for (from, d) in lines.into_iter().flatten() {
            let at = |t: f64| v3::add(from, v3::scale(d, t));
            let step = 2.0 * 3f64.sqrt() * s / ALONG as f64;
            let line: Vec<V3> = (0..=ALONG).map(|k| at(k as f64 * step)).collect();
            let mut f = Vec::new();
            eval_points(tape, ctx, &line, &mut f);
            let Some(out) = f.iter().position(|v| *v > 0.0).filter(|&k| k > 0) else { continue };
            let Some(back) = f[out..].iter().position(|v| *v < 0.0).map(|k| out + k) else { continue };
            // Each wall between two steps, halved to a hundredth of a step.
            let wall = |mut air: f64, mut solid: f64| {
                for _ in 0..8 {
                    let m = 0.5 * (air + solid);
                    let mut v = Vec::new();
                    eval_points(tape, ctx, &[at(m)], &mut v);
                    if v[0] > 0.0 { air = m } else { solid = m }
                }
                0.5 * (air + solid)
            };
            let (from, to) = (wall(out as f64 * step, (out - 1) as f64 * step), wall((back - 1) as f64 * step, back as f64 * step));
            if best.0 == 0.0 || to - from < best.0 {
                best = (to - from, at(0.5 * (from + to)));
            }
        }
        // Square across, where that is narrower than the way it was met.
        self.air_across(tape, &[best.1]).filter(|w| best.0 > 0.0 && w.0 < best.0).unwrap_or(best)
    }

    /// The narrowest air through any of `pts` square to the nearest wall, with its middle: only where a wall lies
    /// within two cells either way.
    fn air_across(&self, tape: &Tape, pts: &[V3]) -> Option<(f64, V3)> {
        const ALONG: usize = 128;
        let (ctx, step) = (self.ctx, 2.0 * self.size / ALONG as f64);
        let ways: Vec<(V3, V3)> =
            pts.iter().zip(crate::eval::eval_grads(tape, ctx, pts)).filter(|(_, g)| g[0] > 0.0).filter_map(|(p, g)| Some((*p, crate::occupancy::unit_normal(&g)?))).collect();
        ways.into_iter()
            .filter_map(|(p, n)| {
                let wall = |way: f64| -> Option<f64> {
                    let at = |t: f64| v3::add(p, v3::scale(n, way * t));
                    let mut f = Vec::new();
                    eval_points(tape, ctx, &(1..=ALONG).map(|k| at(k as f64 * step)).collect::<Vec<V3>>(), &mut f);
                    let k = f.iter().position(|v| *v < 0.0)?;
                    let (mut air, mut solid) = (k as f64 * step, (k + 1) as f64 * step);
                    for _ in 0..12 {
                        let m = 0.5 * (air + solid);
                        eval_points(tape, ctx, &[at(m)], &mut f);
                        if f[0] < 0.0 { solid = m } else { air = m }
                    }
                    Some(solid)
                };
                let (up, down) = (wall(1.0)?, wall(-1.0)?);
                Some((up + down, v3::add(p, v3::scale(n, 0.5 * (up - down)))))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
    }

    /// The gap `width` wide about `at` where it is narrowest within a cell of there, by sliding along it: a cell's own
    /// is read at its first sample that holds both sides, and a gap that opens is narrower beside it.
    pub(crate) fn narrowest(&self, (width, at): (f64, V3)) -> (f64, V3) {
        const MOST: usize = 96;
        let tape = field(self.shape, self.local, self.ctx, grown(at, 3.5 * self.size));
        let (mut best, mut stride) = ((width, at), 0.25 * self.size);
        let off = |p: V3, by: f64| v3::add(p, v3::scale([0.0618, -0.0414, 0.0732], by));
        // (square across first: it may have been met aslant)
        best = self.air_across(&tape, &[off(at, width)]).unwrap_or(best);
        for _ in 0..MOST {
            if !(stride > 1e-3 * best.0.max(1e-6 * self.size)) {
                break;
            }
            // (off the middle, where the two faces' slopes cancel)
            let aside = |p: V3| off(p, best.0);
            let Some(n) = crate::occupancy::unit_normal(&crate::eval::eval_grads(&tape, self.ctx, &[aside(best.1)])[0]) else { break };
            let least = (0..3).min_by(|&a, &b| n[a].abs().total_cmp(&n[b].abs())).unwrap_or(0);
            let u = v3::unit(v3::cross(n, std::array::from_fn(|a| f64::from(u8::from(a == least)))));
            let w = v3::cross(n, u);
            let round: Vec<V3> = [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)]
                .iter()
                .map(|&(a, b)| aside(v3::add(best.1, v3::add(v3::scale(u, a * stride), v3::scale(w, b * stride)))))
                .filter(|p| v3::norm(v3::sub(*p, at)) <= self.size)
                .collect();
            // (a hundredth narrower at least, or it creeps on what the reading rounds to)
            match self.air_across(&tape, &round).filter(|x| x.0 < 0.99 * best.0) {
                Some(x) => (best, stride) = (x, 2.0 * stride),
                None => stride *= 0.5,
            }
        }
        best
    }

    /// How wide the narrowest air in the cell is, square across it.
    pub(crate) fn air_width(&self) -> Option<f64> {
        let tape = field(self.shape, self.local, self.ctx, grown(self.ctr, 2.5 * self.size));
        let mut pts: Vec<V3> = (0..K * K * K).map(|i| sample_box(self.ctr, self.size, i).map(|x| x.mid())).collect();
        // And just past the wall nearest each: a gap between them.
        let past = 1e-3 * self.size / K as f64;
        let feet: Vec<V3> = pts
            .iter()
            .zip(crate::eval::eval_grads(&tape, self.ctx, &pts))
            .filter_map(|(p, g)| crate::occupancy::unit_plane(&g).map(|(n, d)| v3::add(*p, v3::scale(n, d + past))))
            .collect();
        pts.extend(feet);
        self.air_across(&tape, &pts).map(|w| w.0)
    }
}

/// What lies within a cell and a half of a cell's middle, made once for all its samples ask of it
/// (`Around::joined_round`): each pair along a gap asks, and they were a hairline's 30 s.
struct Round {
    tape: Arc<Tape>,
    blocks: Blocks,
    reach: std::cell::OnceCell<ways::Reach>,
}

/// The samples of a cell beside its sample `i`, at a face, an edge or a corner.
fn beside(i: usize) -> impl Iterator<Item = usize> {
    let p = [i % K, i / K % K, i / (K * K)].map(|v| v as i64);
    (0..27i64).filter(|&o| o != 13).filter_map(move |o| {
        let q: [i64; 3] = std::array::from_fn(|a| p[a] + o / 3i64.pow(a as u32) % 3 - 1);
        q.iter().all(|v| (0..K as i64).contains(v)).then(|| (q[0] + K as i64 * (q[1] + K as i64 * q[2])) as usize)
    })
}

enum Meet {
    Joined,
    Apart,
    /// One piece of each, not shown to be joined nor apart.
    Unshown(Piece, Piece),
}

/// The samples `material` as the pieces `joins` make them.
fn joined_masks(material: u64, joins: impl Iterator<Item = (usize, usize)>) -> Vec<u64> {
    let mut parent: Vec<u32> = (0..(K * K * K) as u32).collect();
    for (i, j) in joins {
        let (a, c) = (find(&mut parent, i as u32), find(&mut parent, j as u32));
        parent[a.max(c) as usize] = a.min(c);
    }
    let mut masks: Vec<(u32, u64)> = Vec::new();
    for i in (0..K * K * K).filter(|i| material >> i & 1 == 1) {
        let r = find(&mut parent, i as u32);
        match masks.iter_mut().find(|m| m.0 == r) {
            Some(m) => m.1 |= 1 << i,
            None => masks.push((r, 1 << i)),
        }
    }
    masks.into_iter().map(|m| m.1).collect()
}

/// The samples of `a` and `b` that touch.
fn contacts(a: &impl Placed, b: &impl Placed) -> Vec<(u8, u8)> {
    let (k, (alo, au), (blo, bu)) = (K as i64, lattice(a, MAX_DEPTH), lattice(b, MAX_DEPTH));
    let (alo, blo) = (alo.map(|v| v * k), blo.map(|v| v * k));
    let place = |i: i64| [i % k, i / k % k, i / (k * k)];
    let mut out = Vec::new();
    for i in (0..k * k * k).filter(|i| a.mask() >> i & 1 == 1) {
        let p: [i64; 3] = std::array::from_fn(|x| alo[x] + place(i)[x] * au);
        if (0..3).any(|x| p[x] > blo[x] + k * bu || blo[x] > p[x] + au) {
            continue;
        }
        for j in (0..k * k * k).filter(|j| b.mask() >> j & 1 == 1) {
            let q: [i64; 3] = std::array::from_fn(|x| blo[x] + place(j)[x] * bu);
            if (0..3).all(|x| p[x] <= q[x] + bu && q[x] <= p[x] + au) {
                out.push((i as u8, j as u8));
            }
        }
    }
    out
}

fn key(c: &impl Placed) -> Key {
    (c.idx(), c.level(), c.sub())
}

/// Whether `a` and `b` touch only where a gap keeps their material apart.
pub(crate) fn parted(a: &impl Placed, b: &impl Placed) -> bool {
    let of = |x: &Option<Arc<Gap>>| x.as_ref().is_some_and(|g| !g.apart.is_empty());
    if !of(a.gap()) && !of(b.gap()) {
        return false;
    }
    let (ka, kb) = (key(a), key(b));
    let told = |x: &Option<Arc<Gap>>, other: &Key| -> Vec<(u8, u8)> { x.iter().flat_map(|g| g.apart.iter().filter(|c| c.0 == *other).map(|c| (c.1, c.2))).collect() };
    let (by_a, by_b) = (told(a.gap(), &kb), told(b.gap(), &ka));
    if by_a.is_empty() && by_b.is_empty() {
        return false;
    }
    let mut touch = contacts(a, b).into_iter().peekable();
    touch.peek().is_some() && touch.all(|(i, j)| by_a.contains(&(i, j)) || by_b.contains(&(j, i)))
}

impl Gap {
    /// The gap as the cell keeps it once the `others` touching it are asked: which of their samples share no
    /// piece with its own, where none does.
    pub(crate) fn ask<'a, C: Placed + 'a>(&self, around: &Around, c: &C, others: impl Iterator<Item = &'a C>, place: &dyn Fn(&C) -> (V3, f64)) -> Gap {
        if matches!(self.asks, Asks::Done) {
            return self.clone();
        }
        let (mut apart, mut bridge) = (Vec::new(), self.bridge);
        let round = std::cell::OnceCell::new();
        // What the ways leave unshown, by blocks.
        let blocks = std::cell::OnceCell::new();
        for o in others {
            let touch = contacts(c, o);
            if touch.is_empty() {
                continue;
            }
            let by = Around { ctr: place(o).0, size: place(o).1, ..*around };
            let (ours, theirs) = (|i: u8| sample_box(around.ctr, around.size, i as usize), |j: u8| sample_box(by.ctr, by.size, j as usize));
            let whole = touch
                .iter()
                .flat_map(|&(i, j)| [ours(i), theirs(j)])
                .reduce(|a, b| std::array::from_fn(|k| interval::I::new(a[k].lo.min(b[k].lo), a[k].hi.max(b[k].hi))))
                .expect("a contact");
            // (with what lies past a sample whose material is a film on its side)
            let past = around.size.max(by.size) / K as f64;
            let whole: Box3 = whole.map(|x| interval::I::new(x.lo - past, x.hi + past));
            let tape = field(around.shape, around.local, around.ctx, whole);
            // Bounds may show all their material apart at once.
            let cell = |c: V3, size: f64| grown(c, 0.5 * size);
            if held_apart(&tape, around.ctx, &cell(around.ctr, around.size), &cell(by.ctr, by.size)) {
                apart.extend(touch.into_iter().map(|(i, j)| (key(o), i, j)));
                continue;
            }
            // Points of what each sample holds: those its cell was told apart by, else its deepest found.
            let told = o.gap().as_ref().map_or(&[][..], |g| &g.points);
            let mut points: ink_core::hash::FxMap<(bool, u8), Vec<Point>> = Default::default();
            let mut find_points = |of: &[(u8, u8)]| {
                let mut lost: Vec<((bool, u8), Box3)> = Vec::new();
                for (at, by, x) in of.iter().flat_map(|&(i, j)| [((true, i), &self.points[..], ours(i)), ((false, j), told, theirs(j))]) {
                    if points.contains_key(&at) {
                        continue;
                    }
                    let pts: Vec<V3> = by.iter().filter(|p| p.0 == at.1).map(|p| p.1).collect();
                    if pts.is_empty() {
                        lost.push((at, x));
                    }
                    let mut f = Vec::new();
                    eval_points(&tape, around.ctx, &pts, &mut f);
                    points.insert(at, pts.into_iter().zip(f).collect());
                }
                let found = deepest_or_past(&tape, around.ctx, &lost.iter().map(|l| l.1).collect::<Vec<_>>());
                lost.iter().zip(found).for_each(|(l, p)| _ = points.insert(l.0, p.into_iter().collect()));
                of.iter()
                    .flat_map(|&(i, j)| points[&(true, i)].iter().flat_map(|p| points[&(false, j)].iter().map(move |q| (*p, *q))).collect::<Vec<(Point, Point)>>())
                    .collect::<Vec<_>>()
            };
            // One contact shown joined joins the two cells: a few spread over them first, then all.
            const FIRST: usize = 8;
            let spread: Vec<(u8, u8)> = touch.iter().step_by(touch.len().div_ceil(FIRST)).copied().collect();
            let steep = steepness(&tape, around.ctx, whole, &touch.iter().take(FIRST).map(|&(i, _)| ours(i).map(|x| x.mid())).collect::<Vec<V3>>());
            let mut any_clear = |of: &[(u8, u8)]| ways(&tape, around.ctx, &find_points(of), steep, MOST).contains(&Way::Clear);
            if any_clear(&spread) || touch.len() > spread.len() && any_clear(&touch) {
                continue;
            }
            let closer = std::cell::OnceCell::new();
            for &(i, j) in &touch {
                // (one no point is found of, a face's rounding, joins nothing here)
                if points[&(true, i)].is_empty() || points[&(false, j)].is_empty() || held_apart(&tape, around.ctx, &ours(i), &theirs(j)) {
                    apart.push((key(o), i, j));
                    continue;
                }
                // On the finer cell's blocks, about which both their samples lie.
                let small = by.size < around.size;
                let (at, near, blocks) = if small {
                    closer.get_or_init(|| by.near(FINE[1]))
                } else {
                    blocks.get_or_init(|| around.near(if let Asks::Blocks(fine) = self.asks { fine } else { FINE[1] }))
                };
                // What of the sample lies there, of the pieces its cell was told apart by.
                let held = |x: Box3, told: &[(u8, V3)], k: u8| -> Vec<Piece> {
                    let both: Box3 = std::array::from_fn(|a| interval::I { lo: x[a].lo.max(near[a].lo), hi: x[a].hi.min(near[a].hi) });
                    let mut held = blocks.pieces_in(at, around.ctx, &both);
                    let by: Vec<V3> = told.iter().filter(|p| p.0 == k).map(|p| p.1).collect();
                    let of = |q: &Piece, p: V3| clear(&tape, around.ctx, q.at, p) || q.sure.is_some() && blocks.piece_at(at, around.ctx, p).sure == q.sure;
                    held.retain(|q| by.is_empty() || by.iter().any(|&p| of(q, p)));
                    held
                };
                let met = around.meet(at, &held(ours(i), &self.points, i), &held(theirs(j), told, j));
                match met {
                    Meet::Apart => apart.push((key(o), i, j)),
                    Meet::Unshown(a, b) if !around.joined_round(&round, &a, &b) => {
                        let gap = around.gap(at, a.at, b.at);
                        bridge = Some(bridge.filter(|b| b.0 <= gap.0).unwrap_or(gap));
                    }
                    _ => {}
                }
            }
        }
        Gap { asks: Asks::Done, points: Vec::new(), bridge, apart }
    }
}

#[cfg(test)]
mod tests;
