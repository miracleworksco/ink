use super::intervals::interval_visit;
use super::names::surface_names;
use super::surface_blocks;
use ink_core::V3;
use ink_core::eval::{Ctx, eval_grads, eval_interval, eval_points};
use ink_core::interval::I;
use ink_core::sign::inside;
use ink_core::tape::{BOTH, Names, Tape};
use ink_core::v3::{scale, sub};
use rayon::prelude::*;
use std::collections::HashSet;
use std::sync::Arc;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Sketch {
    pub area: f64,
    pub ops: f64,
}

impl Sketch {
    fn of(blocks: &[(Vec<(V3, V3, f64)>, usize)], whole: usize) -> Sketch {
        let (mut weighed, mut area) = (0.0, 0.0);
        for (b, len) in blocks {
            for (_, _, a) in b {
                (weighed, area) = (weighed + a * *len as f64, area + a);
            }
        }
        Sketch { area, ops: if area > 0.0 { weighed / area } else { whole as f64 } }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Survey {
    pub h: f64,
    pub formed: Vec<u32>,
    pub unseen: Vec<(u32, usize, usize)>,
    pub loose: Option<Loose>,
    pub undefined: Vec<Case>,
    pub points: usize,
    pub interior: bool,
    pub sketch: Sketch,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Loose {
    pub p90: f64,
    pub share: f64,
    pub max: f64,
    pub at: V3,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Case {
    pub what: String,
    pub name: Option<u32>,
    pub count: usize,
    pub at: V3,
}

pub(super) const SURVEYED: usize = 4000;

pub fn survey(shape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, cells: f64, names: bool) -> Survey {
    surveys(&[(shape, lo, hi, names)], ctx, cells).pop().unwrap()
}

/// Each part surveyed once: instances of one part (one tape and inputs, but naming their own tags and
/// params) have one key, as for the cache, and one answer, kept in the part's own names.
pub fn surveys(asks: &[(&Arc<Tape>, V3, V3, bool)], ctx: &Ctx, cells: f64) -> Vec<Survey> {
    let asks: Vec<Part> = asks.par_iter().map(|&(shape, lo, hi, names)| Part::of(shape, ctx, lo, hi, cells, names)).collect();
    let parts = crate::cache::once_per_key_weighted(&asks.iter().map(|a| a.key).collect::<Vec<_>>(), |i| asks[i].shape.len(), |i| asks[i].part(cells));
    asks.par_iter().zip(parts).map(|(a, p)| p.and_then(|p| p.renamed(|k| a.names.tags().get(k as usize).copied())).unwrap_or_else(|| a.compute(cells))).collect()
}

/// `zero_volume` of each shape, each part once (as `surveys`) and all at once, its answer stored: a
/// part with none spends the whole `work` finding so.
pub fn zero_volumes(shapes: &[Arc<Tape>], ctx: &Ctx, lo: V3, hi: V3, work: usize) -> Vec<Option<V3>> {
    let keys: Vec<_> = shapes.par_iter().map(|t| crate::cache::region_key(crate::code(), "zero-volume", &[t], ctx, (lo, hi), |fp| _ = fp.word(work as u64)).0).collect();
    crate::cache::once_per_key_weighted(&keys, |i| shapes[i].len(), |i| crate::cache::answer(crate::cache::stored(keys[i]), || zero_volume(&shapes[i], ctx, lo, hi, work)))
}

pub(super) struct Part<'a> {
    shape: &'a Arc<Tape>,
    ctx: Ctx,
    lo: V3,
    hi: V3,
    names: Names,
    named: bool,
    key: Option<u128>,
}

impl<'a> Part<'a> {
    pub(super) fn of(shape: &'a Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, cells: f64, named: bool) -> Part<'a> {
        let (key, ctx) = crate::cache::region_key(crate::code(), "survey", &[shape], ctx, (lo, hi), |fp| _ = fp.f64(cells).word(named as u64));
        let names = Names::of(&[shape], &ctx);
        Part { shape, ctx, lo, hi, names, named, key }
    }

    /// In the part's names (`Names::tag`); None where an answer names a tag its tape does not.
    fn part(&self, cells: f64) -> Option<Survey> {
        let own = |t| Some(self.names.tag(t)).filter(|&k| k != u32::MAX);
        crate::cache::answer_if(crate::cache::stored(self.key), || self.compute(cells).renamed(own), Option::is_some)
    }

    pub(super) fn compute(&self, cells: f64) -> Survey {
        let (shape, ctx, lo, hi) = (self.shape, &self.ctx, self.lo, self.hi);
        let ((h, sketch, interior, undefined, points, loose), (formed, unseen)) = rayon::join(
            || {
                let (blocks, h) = samples(shape, ctx, lo, hi, cells);
                let sketch = Sketch::of(&blocks, shape.len());
                let samples: Vec<(V3, V3, f64)> = blocks.into_iter().flat_map(|b| b.0).collect();
                let interior = interior(shape, ctx, &samples, h);
                let pts: Vec<V3> = samples.into_iter().map(|p| p.0).collect();
                let ((undefined, points), loose) = rayon::join(|| undefined(shape, ctx, &pts, lo, hi), || loose(shape, ctx, &pts, crate::query::max_extent(lo, hi) / cells));
                (h, sketch, interior, undefined, points, loose)
            },
            || {
                if self.named { surface_names(shape, ctx, lo, hi, cells) } else { Default::default() }
            },
        );
        Survey { h, formed, unseen, loose, undefined, points, interior, sketch }
    }
}

impl Survey {
    /// Each tag `t` named as `to(t)`; None where one has no name there.
    fn renamed(mut self, to: impl Fn(u32) -> Option<u32>) -> Option<Survey> {
        self.formed = self.formed.into_iter().map(&to).collect::<Option<_>>()?;
        self.unseen = self.unseen.into_iter().map(|(t, n, f)| Some((to(t)?, n, f))).collect::<Option<_>>()?;
        for c in &mut self.undefined {
            c.name = c.name.map(|t| to(t).ok_or(())).transpose().ok()?;
        }
        self.formed.sort_unstable();
        self.unseen.sort_unstable();
        Some(self)
    }
}
pub fn survey_cached(shape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, cells: f64, names: bool) -> Option<Survey> {
    let a = Part::of(shape, ctx, lo, hi, cells, names);
    crate::cache::stored_answer::<Option<Survey>>(a.key)??.renamed(|k| a.names.tags().get(k as usize).copied())
}

pub fn zero_volume(shape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, work: usize) -> Option<V3> {
    let mut queue = std::collections::VecDeque::from([(std::array::from_fn::<_, 3, _>(|k| I::new(lo[k], hi[k])), shape.clone())]);
    let mut spent = 0;
    while let Some((b, t)) = queue.pop_front() {
        spent += t.len();
        if spent > work {
            return None;
        }
        let mut ch = vec![BOTH; t.len()];
        let r = eval_interval(&t, ctx, b, Some(&mut ch));
        if r.lo > 0.0 || r.hi < 0.0 {
            continue;
        }
        if r == I::point(0.0) && b.iter().all(|x| x.hi > x.lo) {
            return Some(b.map(|x| x.mid()));
        }
        let k = (0..3).max_by(|&i, &j| (b[i].hi - b[i].lo).total_cmp(&(b[j].hi - b[j].lo))).unwrap();
        let m = b[k].mid();
        if !(b[k].lo < m && m < b[k].hi) {
            continue;
        }
        let sub = t.narrowed(&ch);
        let (mut a, mut c) = (b, b);
        a[k] = I::new(b[k].lo, m);
        c[k] = I::new(m, b[k].hi);
        queue.extend([(a, sub.clone()), (c, sub)]);
    }
    None
}

pub(super) fn samples(shape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, cells: f64) -> (Vec<(Vec<(V3, V3, f64)>, usize)>, f64) {
    let first = surface_blocks(shape, ctx, lo, hi, cells.min(16.0));
    let n: usize = first.0.iter().map(|b| b.0.len()).sum();
    if n >= SURVEYED || cells <= 16.0 {
        return first;
    }
    surface_blocks(shape, ctx, lo, hi, (16.0 * (SURVEYED as f64 / n.max(1) as f64).sqrt()).min(cells))
}

fn interior(shape: &Tape, ctx: &Ctx, samples: &[(V3, V3, f64)], h: f64) -> bool {
    let mut f = Vec::new();
    samples.chunks(1024).any(|c| {
        let inner: Vec<V3> = c.iter().map(|(p, n, _)| sub(*p, scale(*n, 1e-3 * h))).collect();
        eval_points(shape, ctx, &inner, &mut f);
        f.iter().any(|&v| inside(v))
    })
}

pub(super) fn loose(tape: &Arc<Tape>, ctx: &Ctx, pts: &[V3], h: f64) -> Option<Loose> {
    let step = (pts.len() / 2000).max(1);
    let sample: Vec<V3> = pts.iter().step_by(step).copied().collect();
    if sample.is_empty() {
        return None;
    }
    let batch = |n: usize| ink_core::eval::L * n;
    let grads: Vec<_> = sample.par_chunks(batch(2)).flat_map_iter(|chunk| eval_grads(tape, ctx, chunk)).collect();
    // Small boxes: a coarse box straddling a chain's pieces is loose for a reason refinement removes.
    let r = 0.25 * h;
    // Corner range bounds variation where the gradient says nothing (0 on a crease |x - c|).
    let corners: Vec<V3> = sample.iter().flat_map(|p| (0..8).map(move |k| std::array::from_fn(|a| p[a] + if (k >> a) & 1 == 1 { r } else { -r }))).collect();
    let at: Vec<_> = corners
        .par_chunks(batch(8))
        .flat_map_iter(|chunk| {
            let mut values = Vec::new();
            eval_points(tape, ctx, chunk, &mut values);
            values
        })
        .collect();
    let boxes: Vec<[I; 3]> = sample.iter().map(|p| p.map(|v| I::new(v - r, v + r))).collect();
    let variation: Vec<_> = grads
        .iter()
        .zip(at.chunks(8))
        .map(|(gr, at)| {
            let slope = (gr[1] * gr[1] + gr[2] * gr[2] + gr[3] * gr[3]).sqrt().max(1e-12);
            let (lo, hi) = at.iter().fold((gr[0], gr[0]), |(lo, hi), &v| (lo.min(v), hi.max(v)));
            (2.0 * 3f64.sqrt() * r * slope).max(hi - lo)
        })
        .collect();
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
    let ratios: Vec<_> = (0..sample.len()).map(|_| AtomicU64::new(0)).collect();
    let rank = (sample.len() - 1) * 9 / 10;
    let below = AtomicUsize::new(0);
    // Past this many ratios <= 5 the rest cannot change the verdict, nor put a negative NaN at p90.
    let need = (rank + 1).max(sample.len() - rank);
    let done = || below.load(Relaxed) >= need;
    interval_visit(tape, ctx, &boxes, &done, &|i, w| {
        let ratio = (w.hi - w.lo) / variation[i];
        ratios[i].store(ratio.to_bits(), Relaxed);
        if ratio <= 5.0 {
            below.fetch_add(1, Relaxed);
        }
    });
    if done() {
        return None;
    }
    let ratios: Vec<_> = ratios.into_iter().map(|r| f64::from_bits(r.into_inner())).collect();
    let mut sorted = ratios.clone();
    sorted.sort_by(f64::total_cmp);
    let p90 = sorted[rank];
    if p90 <= 5.0 {
        return None;
    }
    let share = ratios.iter().filter(|&&x| x > 5.0).count() as f64 / ratios.len() as f64;
    let (k, _) = ratios.iter().enumerate().fold((0, 0.0), |b, (k, &x)| if x > b.1 { (k, x) } else { b });
    Some(Loose { p90, share, max: sorted[sorted.len() - 1], at: sample[k] })
}

pub fn undefined(tape: &Tape, ctx: &Ctx, surface: &[V3], lo: V3, hi: V3) -> (Vec<Case>, usize) {
    const N: usize = 16;
    let grid = (0..N * N * N).map(|i| -> V3 {
        let k = ink_core::grid::ijk(i, [N; 3]);
        std::array::from_fn(|a| lo[a] + (hi[a] - lo[a]) * (k[a] as f64 + 0.5) / N as f64)
    });
    let pts: Vec<V3> = surface.iter().step_by((surface.len() / 4000).max(1)).copied().chain(grid).collect();
    let mut cases = ink_core::eval::undefined_cases(tape, ctx, &pts);
    let mut seen = HashSet::new();
    cases.retain(|u| seen.insert((u.what, u.name)));
    (cases.into_iter().map(|u| Case { what: u.what.to_string(), name: u.name, count: u.count, at: u.at }).collect(), pts.len())
}
