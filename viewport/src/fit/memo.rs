//! Per-body caches of fits of boxes whose formula reads fewer than all three coordinates (every
//! interior slice of an extruded gear, pulley, belt, plate or tube): keyed on the coordinates the
//! formula reads and its steps.

use super::Step;
use super::boxes::{Part, apply_dyadic, can_halve, can_halve_exact, locate_dyadic};
use super::tree::Built;
use ink_core::hash::{Fx, MixHash};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

/// 64 locked shards of hash buckets, each bucket of at most 8 entries and each shard of at most
/// `most` buckets (later entries are not kept).
struct Shards<E>([Mutex<HashMap<u64, Vec<E>, MixHash>>; 64]);

impl<E> Shards<E> {
    fn new() -> Self {
        Shards(std::array::from_fn(|_| Mutex::new(HashMap::default())))
    }

    /// What `then` makes of the first entry under `hash` that is `same`.
    fn get<R>(&self, hash: u64, same: impl Fn(&E) -> bool, then: impl FnOnce(&E) -> Option<R>) -> Option<R> {
        let guard = self.0[(hash as usize) & 63].lock().unwrap();
        guard.get(&hash)?.iter().find(|e| same(e)).and_then(then)
    }

    /// Keeps `make`'s entry under `hash`, where there is room and none there is `same`.
    fn put(&self, hash: u64, most: usize, same: impl Fn(&E) -> bool, make: impl FnOnce() -> E) {
        let mut guard = self.0[(hash as usize) & 63].lock().unwrap();
        if guard.len() >= most && !guard.contains_key(&hash) {
            return;
        }
        let bucket = guard.entry(hash).or_default();
        if bucket.len() >= 8 || bucket.iter().any(same) {
            return;
        }
        bucket.push(make());
    }
}

/// The bits of each end the formula reads (`axes`), 0 for the rest.
fn active(axes: u8, lo: [f32; 3], hi: [f32; 3]) -> ([u32; 3], [u32; 3]) {
    let at = |v: [f32; 3]| std::array::from_fn(|a| if (axes & (1 << a)) != 0 { v[a].to_bits() } else { 0 });
    (at(lo), at(hi))
}

fn hash_steps(ssa: &[Step], h: &mut Fx<true>) {
    ssa.len().hash(h);
    for x in ssa {
        (x.op, x.a, x.b, x.c, x.v.to_bits()).hash(h);
    }
}

fn same_steps(a: &[Step], b: &[Step]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.op == b.op && a.a == b.a && a.b == b.b && a.c == b.c && a.v.to_bits() == b.v.to_bits())
}

/// Every axis the formula does not read can be halved as far as a cached part was.
fn halvable(axes: u8, lo: [f32; 3], hi: [f32; 3], depth: [u8; 3]) -> bool {
    (0..3).all(|a| (axes & (1 << a)) != 0 || if axes != 0 { can_halve(lo[a], hi[a], depth[a]) } else { can_halve_exact(lo[a], hi[a], depth[a]) })
}

/// Where a cell's fit is kept: what the formula reads of the cell, and (reading none) its spans.
#[derive(Clone, Copy, PartialEq)]
struct Place {
    axes: u8,
    active_lo: [u32; 3],
    active_hi: [u32; 3],
    spans: [u32; 3],
}

impl Place {
    /// `h` given the place (`spans` only where `axes` is 0: `cell_size` reads only active axes).
    fn new(axes: u8, lo: [f32; 3], hi: [f32; 3], h: &mut Fx<true>) -> Place {
        let (active_lo, active_hi) = active(axes, lo, hi);
        let spans = if axes == 0 { std::array::from_fn(|a| (hi[a] - lo[a]).to_bits()) } else { [0; 3] };
        axes.hash(h);
        active_lo.hash(h);
        active_hi.hash(h);
        if axes == 0 {
            spans.hash(h);
        }
        Place { axes, active_lo, active_hi, spans }
    }
}

/// A cell's fitted parts, each kept on the axes its formula does not read as a dyadic piece of the
/// cell (`locate_dyadic`), so a hit places them bit for bit in another cell of the same `Place`.
pub struct AxisMemo(Shards<CachedFit>);

pub struct CachedPart {
    lo: [f32; 3],
    hi: [f32; 3],
    dyadic: [(u8, u8); 3],
    built: Built,
    hash: u64,
}

struct CachedFit {
    ssa: Box<[Step]>,
    place: Place,
    max_depth: [u8; 3],
    parts: Arc<[CachedPart]>,
}

const FITS_PER_SHARD: usize = 1024;

impl AxisMemo {
    pub fn new() -> Self {
        Self(Shards::new())
    }

    fn key(ssa: &[Step], axes: u8, lo: [f32; 3], hi: [f32; 3]) -> (u64, Place) {
        let mut h = Fx::<true>::default();
        let place = Place::new(axes, lo, hi, &mut h);
        hash_steps(ssa, &mut h);
        (h.finish(), place)
    }

    pub(super) fn get(&self, ssa: &[Step], axes: u8, lo: [f32; 3], hi: [f32; 3]) -> Option<Arc<[CachedPart]>> {
        let (hash, place) = Self::key(ssa, axes, lo, hi);
        self.0.get(hash, |e| e.place == place && same_steps(&e.ssa, ssa), |e| halvable(axes, lo, hi, e.max_depth).then(|| e.parts.clone()))
    }

    /// Keeps a cell's parts, where each is a piece of it halved.
    pub(super) fn put(&self, ssa: &[Step], axes: u8, lo: [f32; 3], hi: [f32; 3], parts: &[Part]) {
        let Some((max_depth, parts)) = Self::build_cached(axes, lo, hi, parts) else { return };
        let (hash, place) = Self::key(ssa, axes, lo, hi);
        self.0.put(hash, FITS_PER_SHARD, |e| e.place == place && e.ssa.len() == ssa.len(), || CachedFit { ssa: ssa.into(), place, max_depth, parts });
    }

    fn build_cached(axes: u8, lo: [f32; 3], hi: [f32; 3], parts: &[Part]) -> Option<([u8; 3], Arc<[CachedPart]>)> {
        let mut max_depth = [0u8; 3];
        let mut cached = Vec::with_capacity(parts.len());
        for p in parts {
            let mut dyadic = [(0u8, 0u8); 3];
            for a in 0..3 {
                if (axes & (1 << a)) == 0 {
                    let d = locate_dyadic(lo[a], hi[a], p.lo[a], p.hi[a])?;
                    dyadic[a] = d;
                    max_depth[a] = max_depth[a].max(d.0);
                }
            }
            cached.push(CachedPart { lo: p.lo, hi: p.hi, dyadic, hash: super::store::built_hash(&p.built), built: p.built.clone() });
        }
        halvable(axes, lo, hi, max_depth).then(|| (max_depth, Arc::from(cached)))
    }
}

/// Each cached part, its inactive axes placed in the box `lo`..`hi`.
pub(super) fn emit_cached(entries: &[CachedPart], axes: u8, lo: [f32; 3], hi: [f32; 3], mut on_part: impl FnMut([f32; 3], [f32; 3], &Built, u64)) {
    for cp in entries {
        let mut plo = cp.lo;
        let mut phi = cp.hi;
        for a in 0..3 {
            if (axes & (1 << a)) == 0 {
                (plo[a], phi[a]) = apply_dyadic(lo[a], hi[a], cp.dyadic[a].0, cp.dyadic[a].1);
            }
        }
        on_part(plo, phi, &cp.built, cp.hash);
    }
}

/// Per-body cache of `fit_exact` above the cell for formulas reading one or two axes: hits,
/// empties and failures alike (those two keep only their `state`, all the caller reads of them).
pub struct ExactAxisMemo(Shards<CachedExact>);

enum CachedExactRes {
    Failed,
    Empty,
    Hit(Built),
}

impl CachedExactRes {
    fn from_built(b: &Built) -> Self {
        match b.state {
            2 => CachedExactRes::Empty,
            1 => CachedExactRes::Hit(b.clone()),
            _ => CachedExactRes::Failed,
        }
    }

    fn to_built(&self) -> Built {
        match self {
            CachedExactRes::Empty => Built { state: 2, ..Built::default() },
            CachedExactRes::Failed => Built::default(),
            CachedExactRes::Hit(b) => b.clone(),
        }
    }
}

/// Where an exact fit is kept: the level it was fitted at, and what the formula reads of the box.
#[derive(Clone, Copy, PartialEq)]
struct Level {
    axes: u8,
    level: u32,
    active_lo: [u32; 3],
    active_hi: [u32; 3],
}

impl Level {
    fn new(axes: u8, level: u32, lo: [f32; 3], hi: [f32; 3], h: &mut Fx<true>) -> Level {
        let (active_lo, active_hi) = active(axes, lo, hi);
        axes.hash(h);
        level.hash(h);
        active_lo.hash(h);
        active_hi.hash(h);
        Level { axes, level, active_lo, active_hi }
    }
}

struct CachedExact {
    ssa: Box<[Step]>,
    at: Level,
    res: CachedExactRes,
}

const EXACT_PER_SHARD: usize = 512;

impl ExactAxisMemo {
    pub fn new() -> Self {
        Self(Shards::new())
    }

    fn key(ssa: &[Step], axes: u8, level: u32, lo: [f32; 3], hi: [f32; 3]) -> (u64, Level) {
        let mut h = Fx::<true>::default();
        let at = Level::new(axes, level, lo, hi, &mut h);
        hash_steps(ssa, &mut h);
        (h.finish(), at)
    }

    pub fn get(&self, ssa: &[Step], axes: u8, level: u32, lo: [f32; 3], hi: [f32; 3]) -> Option<Built> {
        let (hash, at) = Self::key(ssa, axes, level, lo, hi);
        self.0.get(hash, |e| e.at == at && same_steps(&e.ssa, ssa), |e| Some(e.res.to_built()))
    }

    pub fn put(&self, ssa: &[Step], axes: u8, level: u32, lo: [f32; 3], hi: [f32; 3], built: &Built) {
        let (hash, at) = Self::key(ssa, axes, level, lo, hi);
        self.0.put(hash, EXACT_PER_SHARD, |e| e.at == at && e.ssa.len() == ssa.len(), || CachedExact { ssa: ssa.into(), at, res: CachedExactRes::from_built(built) });
    }
}
