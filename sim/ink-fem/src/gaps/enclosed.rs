//! Whether the shape itself keeps apart the pieces the mesh does.

use super::{Blocks, Box3, FINE, sample_box};
use crate::cells::{K, place};
use crate::eval::{Ctx, eval_interval};
use crate::occupancy::Classified;
use crate::octree::{Cell, Grid};
use crate::tape::Tape;
use ink_core::interval;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

/// One piece of the mesh: its cells, by the grid cell each lies in.
#[derive(Default)]
pub(crate) struct KeptPiece {
    pub(crate) cells: BTreeMap<[i64; 3], Vec<u32>>,
}

/// The shape on the grid the pieces lie on.
pub(crate) struct Shape<'a> {
    pub(crate) shape: &'a Arc<Tape>,
    pub(crate) local: Option<&'a crate::octree::Local<'a>>,
    pub(crate) ctx: &'a Ctx,
    pub(crate) grid: &'a Grid,
    pub(crate) cells: &'a [Classified],
}

/// A grid cell more than one of the mesh's pieces, or one beside another's, lies in: by its own pieces (0: air).
struct Shared {
    /// Blocks a side, and on each face (low then high, by axis) the piece at each.
    n: usize,
    faces: [Vec<u16>; 6],
    /// Which of them each of the mesh's is.
    of: Vec<(usize, Vec<u16>)>,
}

/// What of a grid cell is reached: one of its pieces, or all of it.
type Reached = Option<u16>;

impl Shape<'_> {
    fn bounds(&self, i: [i64; 3]) -> Box3 {
        self.grid.cell_box(Cell { i, size: 1 })
    }

    /// Grid cell `i`, on finer blocks where those a quarter of a sample a side do not tell the mesh's pieces apart.
    fn look(&self, i: [i64; 3], pieces: &Pieces) -> Shared {
        let b = self.bounds(i);
        let tape = super::field(self.shape, self.local, self.ctx, b);
        let mut found = None;
        for fine in FINE {
            let n = K * fine;
            let blocks = Blocks::of(&tape, self.ctx, b.map(|x| x.lo), self.grid.h / n as f64, n, n, false);
            // Past what is numbered, pieces are one.
            let name = |p: u32| p.min(u32::from(u16::MAX)) as u16;
            let of: Vec<(usize, Vec<u16>)> = pieces
                .at
                .get(&i)
                .into_iter()
                .flatten()
                .map(|&p| {
                    let samples = pieces.of[p].cells[&i].iter().flat_map(|&c| {
                        let c = &self.cells[c as usize];
                        let (ctr, size) = place(self.grid, c);
                        (0..K * K * K).filter(move |k| c.mask >> k & 1 == 1).map(move |k| sample_box(ctr, size, k))
                    });
                    let mut of: Vec<u16> = samples.filter_map(|x| blocks.most_in(&tape, self.ctx, &x)).map(name).collect();
                    of.sort_unstable();
                    of.dedup();
                    (p, of)
                })
                .collect();
            let faces = std::array::from_fn(|f| {
                let (a, up) = (f / 2, f % 2 == 1);
                let (u, v) = ((a + 1) % 3, (a + 2) % 3);
                (0..n * n)
                    .map(|k| {
                        let mut p = [0; 3];
                        (p[a], p[u], p[v]) = (if up { n - 1 } else { 0 }, k % n, k / n);
                        name(blocks.may[p[0] + n * (p[1] + n * p[2])])
                    })
                    .collect()
            });
            let told = (0..of.len()).all(|a| of[..a].iter().all(|b| !b.1.iter().any(|p| of[a].1.contains(p))));
            found = Some(Shared { n, faces, of });
            if told {
                break;
            }
        }
        found.expect("the blocks")
    }

    /// Flooding from `piece` through every grid cell's face the bounds do not show clear of material, the first
    /// other piece reached of those `asked`; None where the flood ends first, enclosed in air. `shared`: the cells
    /// looked at, for the next flood too.
    fn reaches(&self, pieces: &Pieces, piece: usize, asked: &(dyn Fn(usize) -> bool + Sync), shared: &mut HashMap<[i64; 3], Shared>) -> Option<usize> {
        let mine = &pieces.of[piece];
        let other = |p: usize| p != piece && asked(p);
        let held = |i: &[i64; 3]| pieces.at.get(i).is_some_and(|by| by.iter().any(|&p| other(p)));
        let (lo, hi) = (pieces.lo.map(|v| v - 1), pieces.hi.map(|v| v + 1));
        let look = |i: [i64; 3]| (i, self.look(i, pieces));
        let new: Vec<[i64; 3]> = mine.cells.keys().filter(|i| held(i) && !shared.contains_key(*i)).copied().collect();
        shared.par_extend(new.into_par_iter().map(look));
        let mut todo: Vec<([i64; 3], Reached)> = Vec::new();
        for &i in mine.cells.keys() {
            match shared.get(&i) {
                Some(s) => todo.extend(s.of.iter().filter(|x| x.0 == piece).flat_map(|x| &x.1).map(|&p| (i, Some(p)))),
                None => todo.push((i, None)),
            }
        }
        let mut seen: HashSet<([i64; 3], Reached)> = todo.iter().copied().collect();
        loop {
            let met = |(i, r): &([i64; 3], Reached)| r.and_then(|r| shared[i].of.iter().find(|x| other(x.0) && x.1.contains(&r)).map(|x| x.0));
            if let Some(p) = todo.iter().find_map(met) {
                return Some(p);
            }
            // Past every piece: what lies there is not of the mesh, nor followed.
            if todo.iter().any(|(i, _)| (0..3).any(|d| i[d] < lo[d] || i[d] > hi[d])) {
                return (0..pieces.of.len()).find(|&p| other(p));
            }
            if todo.is_empty() {
                return None;
            }
            // The faces out of what was last reached that bounds do not show clear.
            let faces: Vec<(usize, usize, [i64; 3], Box3)> = todo
                .par_iter()
                .enumerate()
                .flat_map_iter(|(n, (i, _))| {
                    let (b, seen) = (self.bounds(*i), &seen);
                    (0..6).filter_map(move |f| {
                        let (axis, up) = (f / 2, f % 2 == 1);
                        let mut j = *i;
                        j[axis] += if up { 1 } else { -1 };
                        let mut face = b;
                        face[axis] = interval::I::point(if up { b[axis].hi } else { b[axis].lo });
                        (!seen.contains(&(j, None)) && !(eval_interval(self.shape, self.ctx, face, None).lo > 0.0)).then_some((n, f, j, face))
                    })
                })
                .collect();
            let new: BTreeSet<[i64; 3]> = faces.iter().map(|f| f.2).filter(|j| held(j) && !shared.contains_key(j)).collect();
            shared.par_extend(new.into_par_iter().map(look));
            let shared = &*shared;
            let next: BTreeSet<([i64; 3], Reached)> = faces
                .par_iter()
                .flat_map_iter(|&(n, f, j, face)| {
                    let (i, from) = todo[n];
                    let (out, into) = (shared.get(&i), shared.get(&j));
                    let m = out.map_or(0, |s| s.n).max(into.map_or(0, |s| s.n));
                    if m == 0 {
                        return vec![(j, None)];
                    }
                    let (axis, (u, v)) = (f / 2, ((f / 2 + 1) % 3, (f / 2 + 2) % 3));
                    let on = |s: Option<&Shared>, f: usize, k: usize| s.map_or(u16::MAX, |s| s.faces[f][k % m * s.n / m + s.n * (k / m * s.n / m)]);
                    let mut beside = face;
                    beside[axis] = interval::I::new(face[axis].lo - self.grid.h / m as f64, face[axis].lo + self.grid.h / m as f64);
                    let tape = super::field(self.shape, self.local, self.ctx, beside);
                    let mut reached: Vec<([i64; 3], Reached)> = Vec::new();
                    for k in 0..m * m {
                        let (a, c) = (on(out, f, k), on(into, f ^ 1, k));
                        let to = (j, into.map(|_| c));
                        if a == 0 || c == 0 || from.is_some_and(|p| p != a) || reached.contains(&to) {
                            continue;
                        }
                        let mut patch = face;
                        for (d, at) in [(u, k % m), (v, k / m)] {
                            let side = (face[d].hi - face[d].lo) / m as f64;
                            patch[d] = interval::I::new(face[d].lo + side * at as f64, face[d].lo + side * (at + 1) as f64);
                        }
                        let r = eval_interval(&tape, self.ctx, patch, None);
                        // The field is 0 where a face lies on the grid's plane: material crosses only with some on both sides.
                        let holds = |side: interval::I| {
                            let mut block = patch;
                            block[axis] = side;
                            eval_interval(&tape, self.ctx, block, None).lo < 0.0
                        };
                        let plane = face[axis].lo;
                        if r.lo < 0.0 || r.lo == 0.0 && holds(interval::I::new(beside[axis].lo, plane)) && holds(interval::I::new(plane, beside[axis].hi)) {
                            reached.push(to);
                        }
                    }
                    reached
                })
                .collect();
            todo = next.into_iter().filter(|r| seen.insert(*r)).collect();
        }
    }

    /// Two of the pieces the shape is not shown to hold apart. Each but the largest is flooded from.
    pub(crate) fn not_apart(&self, pieces: Vec<KeptPiece>) -> Option<(usize, usize)> {
        let pieces = Pieces::of(pieces);
        let mut by_size: Vec<usize> = (0..pieces.of.len()).collect();
        by_size.sort_by_key(|&p| pieces.of[p].cells.len());
        by_size.pop();
        let mut shared = HashMap::new();
        by_size.into_iter().find_map(|p| {
            let mut apart = HashSet::new();
            // One reached from here may yet be enclosed seen from its own side.
            while let Some(o) = self.reaches(&pieces, p, &|o| !apart.contains(&o), &mut shared) {
                if self.reaches(&pieces, o, &|x| x == p, &mut shared).is_some() {
                    return Some((p.max(o), p.min(o)));
                }
                apart.insert(o);
            }
            None
        })
    }
}

/// The mesh's pieces, which lie in each grid cell, and the cells they span.
struct Pieces {
    of: Vec<KeptPiece>,
    at: HashMap<[i64; 3], Vec<usize>>,
    lo: [i64; 3],
    hi: [i64; 3],
}

impl Pieces {
    fn of(of: Vec<KeptPiece>) -> Pieces {
        let (mut at, mut lo, mut hi): (HashMap<[i64; 3], Vec<usize>>, _, _) = (HashMap::new(), [i64::MAX; 3], [i64::MIN; 3]);
        for (p, piece) in of.iter().enumerate() {
            for &i in piece.cells.keys() {
                at.entry(i).or_default().push(p);
                (lo, hi) = (std::array::from_fn(|d| lo[d].min(i[d])), std::array::from_fn(|d| hi[d].max(i[d])));
            }
        }
        Pieces { of, at, lo, hi }
    }
}
