mod traverse;

pub use traverse::{descend, descend_padded, grid_inside};

use ink_core::V3;
use ink_core::eval::{Ctx, eval_grads, eval_interval, eval_points};
use ink_core::hash::MixHash;
use ink_core::interval::I;
use ink_core::tape::{BOTH, Pass, Tape};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

#[derive(Clone, Copy, Debug)]
pub struct Grid {
    pub origin: V3,
    pub h: f64,
    pub clip: (V3, V3),
}

impl Grid {
    pub fn new(origin: V3, h: f64) -> Grid {
        Grid { origin, h, clip: ([f64::NEG_INFINITY; 3], [f64::INFINITY; 3]) }
    }

    pub fn pos(&self, i: [i64; 3]) -> V3 {
        [self.origin[0] + self.h * i[0] as f64, self.origin[1] + self.h * i[1] as f64, self.origin[2] + self.h * i[2] as f64]
    }

    pub fn cell_bounds(&self, c: Cell) -> (V3, V3) {
        let (lo, hi) = (self.pos(c.i), self.pos([c.i[0] + c.size, c.i[1] + c.size, c.i[2] + c.size]));
        (std::array::from_fn(|k| lo[k].max(self.clip.0[k])), std::array::from_fn(|k| hi[k].min(self.clip.1[k])))
    }

    pub fn cell_sides(&self, c: Cell) -> V3 {
        let (lo, hi) = (self.pos(c.i), self.pos([c.i[0] + c.size, c.i[1] + c.size, c.i[2] + c.size]));
        std::array::from_fn(|k| if lo[k] >= self.clip.0[k] && hi[k] <= self.clip.1[k] { self.h * c.size as f64 } else { hi[k].min(self.clip.1[k]) - lo[k].max(self.clip.0[k]) })
    }

    pub fn meets(&self, c: Cell) -> bool {
        let (lo, hi) = self.cell_bounds(c);
        (0..3).all(|k| lo[k] <= hi[k])
    }

    pub fn cell_box(&self, c: Cell) -> [I; 3] {
        let (lo, hi) = self.cell_bounds(c);
        [I::new(lo[0], hi[0]), I::new(lo[1], hi[1]), I::new(lo[2], hi[2])]
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Cell {
    pub i: [i64; 3],
    pub size: i64,
}

impl Cell {
    pub fn children(&self) -> [Cell; 8] {
        let h = self.size / 2;
        std::array::from_fn(|k| Cell { i: [self.i[0] + h * (k as i64 & 1), self.i[1] + h * ((k as i64 >> 1) & 1), self.i[2] + h * ((k as i64 >> 2) & 1)], size: h })
    }
}

pub fn root_for(lo: V3, hi: V3, h: f64, leaf: i64) -> (Grid, Cell) {
    let (grid, size, _) = grow_root(lo, hi, h, leaf);
    (grid, Cell { i: [0; 3], size })
}

/// The root grows until its far corner, as cells compute it, reaches `hi`: a size estimate alone rounds short.
pub fn try_root_for(lo: V3, hi: V3, h: f64, leaf: i64) -> Option<(Grid, Cell)> {
    let (grid, size, covers) = grow_root(lo, hi, h, leaf);
    covers.then_some((Grid { clip: (lo, hi), ..grid }, Cell { i: [0; 3], size }))
}

fn grow_root(lo: V3, hi: V3, h: f64, leaf: i64) -> (Grid, i64, bool) {
    let ext = crate::query::max_extent(lo, hi);
    let n = ((ext / h).ceil() as i64).max(1);
    let grid = Grid::new(lo, h);
    let covers = |s: i64| (0..3).all(|a| lo[a].is_finite() && grid.pos([s; 3])[a].is_finite() && grid.pos([s; 3])[a] >= hi[a]);
    let mut size = leaf;
    while size < n || !covers(size) {
        match size.checked_mul(2) {
            Some(s) if s <= 1 << 62 => size = s,
            _ => return (grid, size, false),
        }
    }
    (grid, size, true)
}

pub struct Local<'a> {
    tape: &'a Arc<Tape>,
    ctx: &'a Ctx,
    origin: V3,
    size: f64,
    top: i32,
    blocks: RwLock<HashMap<(i32, [i64; 3]), Arc<OnceLock<Arc<Tape>>>, MixHash>>,
    near: Vec<Mutex<HashMap<(i32, [i64; 3]), Arc<Tape>, MixHash>>>,
    /// The level-0 blocks with a finer block made in them (`dense`, `tapes_in`).
    fine: RwLock<HashSet<[i64; 3], MixHash>>,
    /// Cached finiteness of each level-0 block's interval evaluation over its full box.
    finite0: RwLock<HashMap<[i64; 3], bool, MixHash>>,
    has_fine: std::sync::atomic::AtomicBool,
    work: AtomicUsize,
    made: AtomicUsize,
    rays: AtomicUsize,
}

const LEVELS: i32 = 20;

/// A block is halved this many times, each a level below 0, where a caller says its reads are dense
/// (`dense`, `tapes_in`). A sweep's tape of thousands of instructions is still thousands over a block and
/// about a hundred over a quarter of one each way.
const FINER: i32 = 2;

/// A tape of fewer instructions is not narrowed to a finer block: there is little left to drop (a gyroid's
/// 78 over a block are 65 over a quarter of it).
const FINE_OVER: usize = 256;

/// `each` reads up to `EACH_ALONE` points on the asking thread; up to `EACH_RUNS` side by side in runs of
/// `EACH_LEAST` or more, ended where a block's points do; more in chunks of `EACH_MOST`.
const EACH_ALONE: usize = 1024;
const EACH_LEAST: usize = 256;
const EACH_RUNS: usize = 1 << 15;
const EACH_MOST: usize = 4096;

impl<'a> Local<'a> {
    pub fn new(tape: &'a Arc<Tape>, ctx: &'a Ctx, origin: V3, size: f64) -> Local<'a> {
        let near = (0..rayon::current_num_threads()).map(|_| Mutex::new(HashMap::default())).collect();
        Self::with_near(tape, ctx, origin, size, near)
    }

    pub fn whole(tape: &'a Arc<Tape>, ctx: &'a Ctx) -> Local<'a> {
        Self::with_near(tape, ctx, [0.0; 3], f64::INFINITY, Vec::new())
    }

    fn with_near(tape: &'a Arc<Tape>, ctx: &'a Ctx, origin: V3, size: f64, near: Vec<Mutex<HashMap<(i32, [i64; 3]), Arc<Tape>, MixHash>>>) -> Self {
        Local {
            tape,
            ctx,
            origin,
            size,
            top: LEVELS,
            blocks: RwLock::new(HashMap::default()),
            near,
            fine: RwLock::new(HashSet::default()),
            finite0: RwLock::new(HashMap::default()),
            has_fine: Default::default(),
            work: Default::default(),
            made: Default::default(),
            rays: Default::default(),
        }
    }

    /// Cap the octree height to the smallest level covering `origin..=hi`,
    /// avoiding wasted narrowing passes over giant multi-kilometer parent boxes.
    pub fn with_bounds(mut self, hi: V3) -> Self {
        if self.blocked() && hi.iter().all(|x| x.is_finite()) && self.origin.iter().all(|x| x.is_finite()) {
            let ext = (0..3).map(|a| (hi[a] - self.origin[a]).max(0.0)).fold(0.0f64, f64::max);
            let mut level = 1;
            while level < LEVELS && self.size * (1u64 << level) as f64 <= ext {
                level += 1;
            }
            self.top = level;
        }
        self
    }

    pub fn origin(&self) -> V3 {
        self.origin
    }

    pub fn size(&self) -> f64 {
        self.size
    }

    /// Seed an already-narrowed tape for `(level, k)` if it has not been initialized yet.
    /// Caller must guarantee `tape` is sound over `self.block_box(level, k)`.
    pub fn seed_block(&self, level: i32, k: [i64; 3], tape: Arc<Tape>) {
        if level >= self.top || !self.blocked() {
            return;
        }
        let cell = {
            let guard = self.blocks.read().unwrap();
            if let Some(c) = guard.get(&(level, k)) {
                if c.get().is_some() {
                    return;
                }
                c.clone()
            } else {
                drop(guard);
                let mut guard = self.blocks.write().unwrap();
                guard.entry((level, k)).or_insert_with(|| Arc::new(OnceLock::new())).clone()
            }
        };
        let _ = cell.set(tape);
    }

    /// Check whether `domain` covers `self.block_box(level, k)` so a tape narrowed to `domain`
    /// can be soundly seeded into `(level, k)`.
    pub fn domain_covers_block(&self, level: i32, k: [i64; 3], domain: &[I; 3]) -> bool {
        if level >= self.top || !self.blocked() {
            return false;
        }
        let bb = self.block_box(level, k);
        (0..3).all(|a| domain[a].lo <= bb[a].lo && bb[a].hi <= domain[a].hi)
    }

    /// Evaluate `f` on each level-0 block overlapping `b`, passing the block's tape and the
    /// clipped sub-box `b ∩ block`. Returns `false` (without calling `f`) if `b` is non-finite,
    /// `Local` is unblocked, or `b` overlaps more than `max_blocks` level-0 blocks.
    pub fn for_each_block_overlapping(&self, b: &[I; 3], max_blocks: usize, mut f: impl FnMut(&Arc<Tape>, [I; 3])) -> bool {
        if !self.blocked() || !b.iter().all(|i| i.lo.is_finite() && i.hi.is_finite() && i.lo <= i.hi) {
            return false;
        }
        let mut lo_k = [0i64; 3];
        let mut hi_k = [0i64; 3];
        let mut count = 1usize;
        for a in 0..3 {
            lo_k[a] = ((b[a].lo - self.origin[a]) / self.size).floor() as i64;
            hi_k[a] = ((b[a].hi - self.origin[a]) / self.size).floor() as i64;
            let span = (hi_k[a] - lo_k[a] + 1).max(0) as usize;
            count = count.saturating_mul(span);
            if count == 0 || count > max_blocks {
                return false;
            }
        }
        for kz in lo_k[2]..=hi_k[2] {
            for ky in lo_k[1]..=hi_k[1] {
                for kx in lo_k[0]..=hi_k[0] {
                    let k = [kx, ky, kz];
                    let bb = self.block_box(0, k);
                    let sub: [I; 3] = std::array::from_fn(|a| I::new(b[a].lo.max(bb[a].lo), b[a].hi.min(bb[a].hi)));
                    if sub.iter().any(|i| !(i.lo <= i.hi)) {
                        continue;
                    }
                    let tape = self.block(0, k);
                    f(&tape, sub);
                }
            }
        }
        true
    }

    pub fn ctx(&self) -> &'a Ctx {
        self.ctx
    }

    pub fn work(&self) -> usize {
        self.work.load(Relaxed)
    }

    pub fn blocks_work(&self) -> usize {
        self.made.load(Relaxed)
    }

    pub fn ray_evals(&self) -> usize {
        self.rays.load(Relaxed)
    }

    pub(crate) fn count_ray_evals(&self, n: usize) {
        self.rays.fetch_add(n, Relaxed);
    }

    fn blocked(&self) -> bool {
        self.size > 0.0 && self.size.is_finite()
    }

    pub fn tape_over(&self, b: &[I; 3]) -> Arc<Tape> {
        match self.over(b, 0).next() {
            Some((level, k)) => self.block(level, k),
            None => self.tape.clone(),
        }
    }

    /// The blocks that hold `b`, one a level at most, from `least`'s level up.
    fn over(&self, b: &[I; 3], least: i32) -> impl Iterator<Item = (i32, [i64; 3])> + '_ {
        let b = *b;
        let key = |v: f64, a: usize| self.fine_key((v - self.origin[a]) / self.size);
        let (klo, khi): ([i64; 3], [i64; 3]) = (std::array::from_fn(|a| key(b[a].lo, a)), std::array::from_fn(|a| key(b[a].hi, a)));
        let levels = if self.blocked() && b.iter().all(|i| i.lo.is_finite() && i.hi.is_finite()) { least..self.top } else { 0..0 };
        levels.filter_map(move |level| {
            let k = klo.map(|x| x >> (level + FINER));
            let holds = || {
                let bb = self.block_box(level, k);
                (0..3).all(|a| bb[a].lo <= b[a].lo && b[a].hi <= bb[a].hi)
            };
            (k == khi.map(|x| x >> (level + FINER)) && holds()).then_some((level, k))
        })
    }

    /// `tape_over` each box, down to the finer blocks that hold `crowd` of the boxes or more: the same
    /// field over the box on fewer instructions, where enough boxes share the making of the block's
    /// tape. Which blocks are made is the boxes' alone to say, so the tapes are the same each run.
    pub fn tapes_in(&self, boxes: &[[I; 3]], crowd: usize) -> Vec<Arc<Tape>> {
        // Each box's blocks under level 0, finest first, and how many boxes each holds.
        let held: Vec<Vec<(i32, [i64; 3])>> = boxes.par_iter().map(|b| self.over(b, -FINER).take_while(|block| block.0 < 0).collect()).collect();
        let mut boxes_in: HashMap<(i32, [i64; 3]), usize> = HashMap::new();
        for &block in held.iter().flatten() {
            *boxes_in.entry(block).or_default() += 1;
        }
        boxes
            .par_iter()
            .zip(&held)
            .map(|(b, held)| match held.iter().find(|block| boxes_in[*block] >= crowd) {
                Some(&(level, k)) => self.finer_over(level, k, FINE_OVER),
                None => self.tape_over(b),
            })
            .collect()
    }

    /// Makes the finest blocks' tapes where `crowd` or more of these points are, each to be read many
    /// times over (a search along a line through it): `each` then reads on them.
    pub fn dense(&self, pts: &[V3], crowd: usize) {
        self.dense_at(pts, -FINER, crowd, FINE_OVER);
    }

    /// Makes `level` (`-FINER <= level < 0`) block tapes where `crowd` or more of `pts` fall in the
    /// same sub-block and the enclosing level-0 tape has at least `min_len` instructions.
    pub fn dense_at(&self, pts: &[V3], level: i32, crowd: usize, min_len: usize) {
        if !self.blocked() || !(-FINER..0).contains(&level) || pts.len() < crowd {
            return;
        }
        let shift = level + FINER;
        let mut keys: Vec<[i64; 3]> = pts.par_iter().map(|p| std::array::from_fn(|a| self.fine_key((p[a] - self.origin[a]) / self.size) >> shift)).collect();
        keys.par_sort_unstable();
        let crowded: Vec<[i64; 3]> = keys.chunk_by(|a, b| a == b).filter(|k| k.len() >= crowd).map(|k| k[0]).collect();
        crowded.par_iter().for_each(|&k| _ = self.finer_over(level, k, min_len));
    }

    fn finer_over(&self, level: i32, k: [i64; 3], min_len: usize) -> Arc<Tape> {
        let top = k.map(|x| x >> -level);
        let whole = self.block(0, top);
        if whole.len() < min_len {
            return whole;
        }
        let t = self.block(level, k);
        if !self.fine.read().unwrap().contains(&top) {
            self.fine.write().unwrap().insert(top);
            self.has_fine.store(true, Relaxed);
        }
        t
    }

    pub fn eval(&self, pts: &[V3]) -> Vec<f64> {
        self.each(pts, Pass::Point, 1, |tape, p, out| eval_points(tape, self.ctx, p, out))
    }

    /// Each output of a tape of several (`Tape::many`) at each point, a point's together, its blocks narrowed
    /// once for all.
    pub fn eval_many(&self, pts: &[V3]) -> Vec<f64> {
        self.each(pts, Pass::Point, self.tape.outputs().len(), |tape, p, out| ink_core::eval::eval_points_many(tape, self.ctx, p, out))
    }

    pub fn grads(&self, pts: &[V3]) -> Vec<[f64; 4]> {
        self.each(pts, Pass::Gradient, 1, |tape, p, out| *out = eval_grads(tape, self.ctx, p))
    }

    /// The field's range over `b`, on the narrowest block's tape holding it.
    pub fn eval_box(&self, b: [I; 3]) -> I {
        eval_interval(&self.tape_over(&b), self.ctx, b, None)
    }

    /// Batched `eval_box(b).is_finite()` using cached per-level-0-block finiteness: by interval
    /// inclusion isotonicity, if a level-0 block's full box evaluates finite on its narrowed tape,
    /// every sub-box `b` inside it also evaluates finite.
    pub fn boxes_are_finite(&self, boxes: &[[I; 3]]) -> Vec<bool> {
        if boxes.is_empty() {
            return Vec::new();
        }
        if !self.blocked() {
            return boxes.par_iter().map(|&b| self.eval_box(b).is_finite()).collect();
        }
        let inv_size = 1.0 / self.size;
        let origin = self.origin;
        let single_block = |b: &[I; 3]| -> Option<[i64; 3]> {
            if !b.iter().all(|i| i.lo.is_finite() && i.hi.is_finite()) {
                return None;
            }
            let mut k = [0i64; 3];
            for a in 0..3 {
                let klo = ((b[a].lo - origin[a]) * inv_size).floor() as i64;
                let khi = ((b[a].hi - origin[a]) * inv_size).floor() as i64;
                if klo != khi {
                    return None;
                }
                k[a] = klo;
            }
            let bb = self.block_box(0, k);
            (0..3).all(|a| bb[a].lo <= b[a].lo && b[a].hi <= bb[a].hi).then_some(k)
        };
        // Fast path: check cached `finite0` in parallel, collecting only uncached block keys.
        let mut missing: Vec<[i64; 3]> = {
            let guard = self.finite0.read().unwrap();
            boxes
                .par_chunks(4096)
                .fold(Vec::new, |mut acc, chunk| {
                    let mut last: Option<[i64; 3]> = None;
                    for b in chunk {
                        if let Some(k) = single_block(b) {
                            if last == Some(k) {
                                continue;
                            }
                            last = Some(k);
                            if !guard.contains_key(&k) {
                                acc.push(k);
                            }
                        }
                    }
                    acc
                })
                .reduce(Vec::new, |mut a, mut b| {
                    a.append(&mut b);
                    a
                })
        };
        if !missing.is_empty() {
            missing.sort_unstable();
            missing.dedup();
            let computed: Vec<([i64; 3], bool)> = missing.par_iter().map(|&k| (k, eval_interval(&self.block(0, k), self.ctx, self.block_box(0, k), None).is_finite())).collect();
            let mut guard = self.finite0.write().unwrap();
            for (k, ok) in computed {
                guard.insert(k, ok);
            }
        }
        let guard = self.finite0.read().unwrap();
        boxes
            .par_chunks(4096)
            .flat_map_iter(|bs| {
                let mut out = Vec::with_capacity(bs.len());
                let mut last: Option<([i64; 3], bool)> = None;
                for &b in bs {
                    let ok = match single_block(&b) {
                        Some(k) => {
                            let finite_block = match last {
                                Some((lk, lv)) if lk == k => lv,
                                _ => {
                                    let lv = guard.get(&k).copied().unwrap_or(false);
                                    last = Some((k, lv));
                                    lv
                                }
                            };
                            if finite_block { true } else { eval_interval(&self.block(0, k), self.ctx, b, None).is_finite() }
                        }
                        None => self.eval_box(b).is_finite(),
                    };
                    out.push(ok);
                }
                out
            })
            .collect()
    }

    /// A coordinate in blocks, as its block `FINER` levels below 0: its block at a level over that is this
    /// shifted down by the levels between, exactly (halving a block doubles the coordinate, exactly).
    fn fine_key(&self, x: f64) -> i64 {
        (x * (1i64 << FINER) as f64).floor() as i64
    }

    /// `width` values a point. Each is read on its level-0 block's tape, or on a finer block's where one
    /// was made (`dense`, `tapes_in`), and counted as read on the level-0 block's either way (`work`):
    /// the count decides which meshes a view affords. A block's tape drops
    /// only the branches its parent's bounds show no point in it takes, so a point reads the same on both.
    fn each<R: Copy + Default + Send>(&self, pts: &[V3], pass: Pass, width: usize, run: impl Fn(&Tape, &[V3], &mut Vec<R>) + Sync) -> Vec<R> {
        let key = |p: &V3| -> [i64; 3] { std::array::from_fn(|a| ((p[a] - self.origin[a]) / self.size).floor() as i64) };
        let fine_key = |p: &V3| -> [i64; 3] { std::array::from_fn(|a| self.fine_key((p[a] - self.origin[a]) / self.size)) };
        // Points by their blocks, a block's together (`order`, places in `pts`), each run of them read with its
        // values to `got`.
        let read = |pts: &[V3], order: &[([i64; 3], u32)], got: &mut dyn FnMut(&[([i64; 3], u32)], &[R])| {
            let (mut p, mut v, mut fine) = (Vec::new(), Vec::new(), Vec::new());
            let mut on = |tape: &Tape, g: &[([i64; 3], u32)]| {
                p.clear();
                p.extend(g.iter().map(|&(_, i)| pts[i as usize]));
                v.clear();
                run(tape, &p, &mut v);
                got(g, &v);
            };
            let has_fine = self.has_fine.load(Relaxed);
            let fine_guard = has_fine.then(|| self.fine.read().unwrap());
            let mut work_sum = 0usize;
            for g in order.chunk_by(|a, b| a.0 == b.0) {
                let tape = self.block(0, g[0].0);
                work_sum += tape.work(pass) * g.len();
                if !fine_guard.as_ref().is_some_and(|set| set.contains(&g[0].0)) {
                    on(&tape, g);
                    continue;
                }
                fine.clear();
                fine.extend(g.iter().map(|&(_, i)| (fine_key(&pts[i as usize]), i)));
                fine.sort_unstable();
                self.read_in(0, &tape, &fine, &mut on);
            }
            if work_sum != 0 {
                self.work.fetch_add(work_sum, Relaxed);
            }
        };
        // A chunk's points read in place: by their blocks, its values written where they are asked for.
        let read_in_place = |out: &mut [R], pts: &[V3]| {
            let mut order: Vec<([i64; 3], u32)> = pts.iter().enumerate().map(|(i, p)| (key(p), i as u32)).collect();
            order.sort_unstable();
            read(pts, &order, &mut |g: &[([i64; 3], u32)], v: &[R]| {
                for (&(_, i), r) in g.iter().zip(v.chunks(width)) {
                    out[i as usize * width..][..width].copy_from_slice(r);
                }
            });
        };
        // A few points (a collapse's probes, a probe's own) are read where they are asked for; many in chunks
        // side by side.
        if pts.len() <= EACH_ALONE {
            if pts.is_empty() {
                return Vec::new();
            }
            // Fast path: when all points lie in one level-0 block without finer sub-blocks
            // (the common case inside per-block simplification workers), evaluate directly
            // without sorting, gathering, or scattering.
            let k0 = key(&pts[0]);
            if pts[1..].iter().all(|p| key(p) == k0) {
                let has_fine = self.has_fine.load(Relaxed);
                if !has_fine || !self.fine.read().unwrap().contains(&k0) {
                    let tape = self.block(0, k0);
                    let w = tape.work(pass) * pts.len();
                    if w != 0 {
                        self.work.fetch_add(w, Relaxed);
                    }
                    let mut out = Vec::with_capacity(pts.len() * width);
                    run(&tape, pts, &mut out);
                    return out;
                }
            }
            let mut out = vec![R::default(); pts.len() * width];
            read_in_place(&mut out, pts);
            return out;
        }
        let mut out = vec![R::default(); pts.len() * width];
        if pts.len() > EACH_RUNS {
            out.par_chunks_mut(EACH_MOST * width).zip(pts.par_chunks(EACH_MOST)).for_each(|(out, pts)| read_in_place(out, pts));
            return out;
        }
        // Fewer are shared among the threads in runs of whole blocks, a few runs a thread: a block's points are
        // read together, its tape run on as many at once as there are. A point reads the same in any run, and
        // its work is counted alike (a paint cut's bisection reads a few thousand at a time, alone).
        let mut order: Vec<([i64; 3], u32)> = pts.iter().enumerate().map(|(i, p)| (key(p), i as u32)).collect();
        order.sort_unstable();
        let least = pts.len().div_ceil(4 * rayon::current_num_threads()).max(EACH_LEAST);
        let mut runs: Vec<&[([i64; 3], u32)]> = Vec::new();
        let mut rest = &order[..];
        while !rest.is_empty() {
            let mut end = least.min(rest.len());
            while end < rest.len() && rest[end].0 == rest[end - 1].0 {
                end += 1;
            }
            let (run, after) = rest.split_at(end);
            runs.push(run);
            rest = after;
        }
        let read_run = |run: &[([i64; 3], u32)]| {
            let (mut at, mut vals) = (Vec::with_capacity(run.len()), Vec::with_capacity(run.len() * width));
            read(pts, run, &mut |g: &[([i64; 3], u32)], v: &[R]| {
                at.extend(g.iter().map(|&(_, i)| i));
                vals.extend_from_slice(v);
            });
            (at, vals)
        };
        for (at, vals) in runs.par_iter().map(|run| read_run(run)).collect::<Vec<_>>() {
            for (&i, r) in at.iter().zip(vals.chunks(width)) {
                out[i as usize * width..][..width].copy_from_slice(r);
            }
        }
        out
    }

    /// `on` each run of `g`, a block's points by their finest blocks' keys in order, with the tape of the
    /// finest block made that holds the run: `tape`, the block's own, where none finer is.
    fn read_in(&self, level: i32, tape: &Tape, g: &[([i64; 3], u32)], on: &mut impl FnMut(&Tape, &[([i64; 3], u32)])) {
        if level == -FINER {
            return on(tape, g);
        }
        let key = |k: &([i64; 3], u32)| k.0.map(|x| x >> (level - 1 + FINER));
        let mut here = Vec::new();
        for part in g.chunk_by(|a, b| key(a) == key(b)) {
            match self.made(level - 1, key(&part[0])) {
                Some(finer) => self.read_in(level - 1, &finer, part, on),
                None => here.extend_from_slice(part),
            }
        }
        if !here.is_empty() {
            on(tape, &here);
        }
    }

    /// A block's tape if it was made.
    fn made(&self, level: i32, k: [i64; 3]) -> Option<Arc<Tape>> {
        let near = rayon::current_thread_index().and_then(|i| self.near.get(i));
        if let Some(t) = near.and_then(|n| n.lock().unwrap().get(&(level, k)).cloned()) {
            return Some(t);
        }
        let t = self.blocks.read().unwrap().get(&(level, k)).and_then(|c| c.get()).cloned()?;
        if let Some(n) = near {
            n.lock().unwrap().insert((level, k), t.clone());
        }
        Some(t)
    }

    fn block(&self, level: i32, k: [i64; 3]) -> Arc<Tape> {
        if level >= self.top || !self.blocked() {
            return self.tape.clone();
        }
        let near = rayon::current_thread_index().and_then(|i| self.near.get(i));
        if let Some(t) = near.and_then(|n| n.lock().unwrap().get(&(level, k)).cloned()) {
            return t;
        }
        let t = self.shared_block(level, k);
        if let Some(n) = near {
            n.lock().unwrap().insert((level, k), t.clone());
        }
        t
    }

    /// A block under level 0 is its parent's tape where that is short (`FINE_OVER`), and its making is not
    /// counted (`made`): a view is charged for the blocks it was before there were finer ones (`each`).
    /// Each `(level, k)` is narrowed at most once across threads via a per-key `OnceLock` (strictly
    /// increasing `level` guarantees acyclic initialization).
    fn shared_block(&self, level: i32, k: [i64; 3]) -> Arc<Tape> {
        let cell = {
            let guard = self.blocks.read().unwrap();
            guard.get(&(level, k)).cloned()
        };
        if let Some(cell) = cell {
            if let Some(t) = cell.get() {
                return t.clone();
            }
            return self.init_block(&cell, level, k);
        }
        let cell = {
            let mut guard = self.blocks.write().unwrap();
            guard.entry((level, k)).or_insert_with(|| Arc::new(OnceLock::new())).clone()
        };
        self.init_block(&cell, level, k)
    }

    fn init_block(&self, cell: &OnceLock<Arc<Tape>>, level: i32, k: [i64; 3]) -> Arc<Tape> {
        cell.get_or_init(|| {
            let parent = self.block(level + 1, k.map(|x| x.div_euclid(2)));
            if level < 0 && parent.len() < FINE_OVER {
                return parent;
            }
            let mut ch = vec![BOTH; parent.len()];
            eval_interval(&parent, self.ctx, self.block_box(level, k), Some(&mut ch));
            let t = parent.narrowed(&ch);
            if level >= 0 {
                let simplified = if Arc::ptr_eq(&t, &parent) { 0 } else { parent.simplify_work(&t) };
                self.made.fetch_add(parent.work(Pass::Box) + simplified, Relaxed);
            }
            t
        })
        .clone()
    }

    fn block_box(&self, level: i32, k: [i64; 3]) -> [I; 3] {
        let size = if level < 0 { self.size / (1u64 << -level) as f64 } else { self.size * (1u64 << level) as f64 };
        let pad = 1e-9 * size;
        std::array::from_fn(|a| {
            let lo = self.origin[a] + size * k[a] as f64;
            I::new(lo - pad - 1e-15 * lo.abs(), lo + size + pad + 1e-15 * lo.abs())
        })
    }
}

#[cfg(test)]
mod tests;
