//! The tangent planes and regions read about a lattice sample, and what lies near a cell.

use super::walk::{anchors, beyond, clear_past, clear_past_with_grad, on_seam, plane_at_on, region_at_on, tape_for, touched};
use super::{FxMap, Lattice};
use crate::eval::{Ctx, eval_interval_sign, eval_points};
use crate::occupancy::unit_normal;
use crate::tape::Tape;
use ink_core::{V3, eval, interval, v3};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{Arc, RwLock};

#[derive(Clone, Copy)]
pub(super) struct SampleTangent {
    pub(super) plane: [f64; 4],
    pub(super) share: (f64, V3),
    pub(super) g: [f64; 4],
    pub(super) near: bool,
}

pub(crate) struct Planes {
    planes: Shards<Option<SampleTangent>>,
    regions: Shards<Option<Arc<Region>>>,
}

impl Planes {
    pub(crate) fn new() -> Planes {
        Planes { planes: Shards::new(), regions: Shards::new() }
    }
}

struct Shards<T>(Vec<RwLock<FxMap<[i64; 3], T>>>);

impl<T: Clone> Shards<T> {
    fn new() -> Shards<T> {
        Shards((0..64).map(|_| RwLock::new(FxMap::default())).collect())
    }
    fn get_cached(&self, k: [i64; 3]) -> Option<T> {
        let h = (k[0].wrapping_mul(73_856_093) ^ k[1].wrapping_mul(19_349_663) ^ k[2].wrapping_mul(83_492_791)) as u64;
        let shard = &self.0[(h % 64) as usize];
        shard.read().unwrap().get(&k).cloned()
    }
    fn insert(&self, k: [i64; 3], v: T) {
        let h = (k[0].wrapping_mul(73_856_093) ^ k[1].wrapping_mul(19_349_663) ^ k[2].wrapping_mul(83_492_791)) as u64;
        let shard = &self.0[(h % 64) as usize];
        shard.write().unwrap().insert(k, v);
    }
    fn get(&self, k: [i64; 3], read: impl FnOnce() -> T) -> T {
        let h = (k[0].wrapping_mul(73_856_093) ^ k[1].wrapping_mul(19_349_663) ^ k[2].wrapping_mul(83_492_791)) as u64;
        let shard = &self.0[(h % 64) as usize];
        if let Some(v) = shard.read().unwrap().get(&k) {
            return v.clone();
        }
        let v = read();
        shard.write().unwrap().insert(k, v.clone());
        v
    }
}

#[derive(Debug)]
pub(super) struct Region {
    pub(super) planes: Vec<[f64; 4]>,
    pub(super) any: bool,
    pub(super) tangent: Option<[f64; 4]>,
    pub(super) trusted: bool,
    pub(super) band: f64,
    pub(super) whole: bool,
}

fn meets_box(n: V3, v: V3, h: f64) -> bool {
    let (mut lo, mut hi) = (f64::NEG_INFINITY, f64::INFINITY);
    for a in 0..3 {
        if n[a] == 0.0 {
            if v[a].abs() > h {
                return false;
            }
        } else {
            let (t0, t1) = ((-h - v[a]) / n[a], (h - v[a]) / n[a]);
            lo = lo.max(t0.min(t1));
            hi = hi.min(t0.max(t1));
        }
    }
    lo <= hi
}

pub(super) fn beyond_planes(planes: &[[f64; 4]], any: bool, x: V3) -> f64 {
    let d = planes.iter().map(|p| p[0] * x[0] + p[1] * x[1] + p[2] * x[2] - p[3]);
    if any { d.fold(f64::INFINITY, f64::min) } else { d.fold(f64::NEG_INFINITY, f64::max) }
}

impl Region {
    pub(super) fn at(&self, x: V3) -> f64 {
        beyond_planes(&self.planes, self.any, x)
    }
    pub(super) fn placed(&self) -> Vec<[f64; 4]> {
        self.planes.iter().copied().chain(self.tangent).collect()
    }
    /// Counts against the cells' own tangent plane, not the one turned to the gradient at its zero,
    /// which a body set flush on the face turns over.
    pub(super) fn nearest(&self, x: V3) -> Option<(usize, &[f64; 4])> {
        let value = |p: &[f64; 4]| p[0] * x[0] + p[1] * x[1] + p[2] * x[2] - p[3];
        let counted = self.tangent.iter().chain(&self.planes[usize::from(self.tangent.is_some())..]).enumerate();
        if self.any { counted.min_by(|a, b| value(a.1).total_cmp(&value(b.1))) } else { counted.max_by(|a, b| value(a.1).total_cmp(&value(b.1))) }
    }
    /// Uses the box's footprint along the normal, not its section through the centre: on a
    /// face turned from the axes that section is narrower than the box.
    pub(super) fn places(&self, c: V3, x: V3, s: f64) -> bool {
        self.nearest(x).is_some_and(|(_, p)| v3::dot([p[0], p[1], p[2]], x) <= p[3] && meets_box([p[0], p[1], p[2]], v3::sub(x, c), 0.5 * s * (1.0 + 1e-9)))
    }
    pub(super) fn feet(&self, c: V3, inset: f64, s: f64) -> Vec<V3> {
        let onto = |x: V3, p: &[f64; 4], inset: f64| v3::sub(x, v3::scale([p[0], p[1], p[2]], p[0] * x[0] + p[1] * x[1] + p[2] * x[2] - p[3] + inset));
        if self.any {
            return self.planes.iter().map(|p| onto(c, p, inset)).filter(|f| v3::norm(v3::sub(*f, c)) <= s).collect();
        }
        let planes = self.placed();
        let mut x = c;
        for _ in 0..8 {
            for (j, p) in planes.iter().enumerate() {
                // Each plane a quarter deeper, so the point reads one face's gradient, not a tie's.
                let inset = inset * (1.0 + 0.25 * j as f64);
                if p[0] * x[0] + p[1] * x[1] + p[2] * x[2] - p[3] > -inset {
                    x = onto(x, p, inset);
                }
            }
        }
        let within = beyond_planes(&planes, false, x) <= -0.5 * inset && v3::norm(v3::sub(x, c)) <= s * (planes.len().min(3) as f64).sqrt();
        if within { vec![x] } else { Vec::new() }
    }
}

#[derive(Clone)]
pub(super) struct Own {
    planes: Vec<[f64; 4]>,
    any: bool,
    band: f64,
    beside: Vec<(Vec<[f64; 4]>, bool, f64)>,
    plane: [f64; 4],
    depth: f64,
}

impl Own {
    pub(super) fn past(&self, x: &V3) -> bool {
        let p = self.plane;
        beyond_planes(&self.planes, self.any, *x) > self.band
            || self.beside.iter().any(|(q, any, band)| beyond_planes(q, *any, *x) > *band)
            || p[0] * x[0] + p[1] * x[1] + p[2] * x[2] - p[3] < -self.depth
    }
    pub(super) fn empty(&self, tape: &Tape, ctx: &Ctx, b: &[interval::I; 3]) -> bool {
        let clear = |q: Option<[interval::I; 3]>| q.is_none_or(|q| q != *b && eval_interval_sign(tape, ctx, q).lo > 0.0);
        let mut g_b: Option<interval::G> = None;
        let mut last_cf: Option<(V3, f64)> = None;
        let mut past = |planes: &[[f64; 4]], any: bool, tol: f64| {
            if any {
                clear(planes.iter().try_fold(*b, |q, p| beyond(&q, *p, tol)))
            } else {
                planes.iter().all(|p| {
                    beyond(b, *p, tol).is_none_or(|q| {
                        let x_max: V3 = std::array::from_fn(|a| if p[a] >= 0.0 { q[a].hi } else { q[a].lo });
                        if p[0] * x_max[0] + p[1] * x_max[1] + p[2] * x_max[2] - p[3] > tol && eval::eval_point(tape, ctx, x_max) < 0.0 {
                            return false;
                        }
                        if q != *b && eval_interval_sign(tape, ctx, q).lo > 0.0 {
                            return true;
                        }
                        let gb = g_b.get_or_insert_with(|| eval::eval_interval_grad(tape, ctx, *b));
                        if clear_past_with_grad(tape, ctx, &q, *p, tol, gb, &mut last_cf) {
                            return true;
                        }
                        q != *b && clear_past(tape, ctx, &q, *p, tol)
                    })
                })
            }
        };
        let p = self.plane;
        past(&self.planes, self.any, self.band)
            && self.beside.iter().all(|(q, any, band)| past(q, *any, *band))
            && (self.depth.is_infinite() || clear(beyond(b, [-p[0], -p[1], -p[2], -p[3]], self.depth)))
    }
}

pub(super) const OWN: f64 = 0.125;

pub(super) const GENTLE: f64 = 1.0 / 32.0;

pub(super) const FLAT: f64 = 1.0 / 512.0;

pub(super) const CURVE_ON: f64 = 9.0;

pub(super) const CURVE_FROM: f64 = 4.0;

pub(super) const CURVE_TURN: f64 = 0.5;

const UNPLACED_POINTS: usize = 1 << 14;

const UNPLACED_LEAST: f64 = 1.0 / 16.0;

/// Halton points (bases 2, 3, 5), sorted by 6^3 box: box `b`'s run is `starts[b]..starts[b + 1]`.
pub(super) fn spread() -> &'static (Vec<V3>, [usize; 217]) {
    static POINTS: std::sync::OnceLock<(Vec<V3>, [usize; 217])> = std::sync::OnceLock::new();
    POINTS.get_or_init(|| {
        let inverse = |mut i: usize, base: usize| {
            let (mut f, mut r) = (1.0, 0.0);
            while i > 0 {
                f /= base as f64;
                r += f * (i % base) as f64;
                i /= base;
            }
            r
        };
        let of = |u: &V3| (0..3).rev().fold(0, |b, a| 6 * b + (6.0 * u[a]) as usize);
        let mut at: Vec<V3> = (1..=UNPLACED_POINTS).map(|i| [inverse(i, 2), inverse(i, 3), inverse(i, 5)]).collect();
        at.sort_by_key(of);
        let starts = std::array::from_fn(|b| at.partition_point(|u| of(u) < b));
        (at, starts)
    })
}

pub(super) enum Placing {
    All(bool),
    By(Vec<(V3, Arc<Region>)>),
    Seam(Vec<Arc<Region>>),
}

impl Placing {
    pub(super) fn places(&self, x: V3, s: f64) -> bool {
        match self {
            Placing::All(all) => *all,
            Placing::By(by) => by.iter().any(|(c, r)| r.places(*c, x, s)),
            Placing::Seam(by) => by.iter().any(|r| r.nearest(x).is_some_and(|(_, p)| p[0] * x[0] + p[1] * x[1] + p[2] * x[2] <= p[3])),
        }
    }
}

pub(super) enum RefTape<'t> {
    Borrowed(&'t Tape),
    Owned(Arc<Tape>),
}

impl std::ops::Deref for RefTape<'_> {
    type Target = Tape;
    #[inline]
    fn deref(&self) -> &Tape {
        match self {
            RefTape::Borrowed(t) => t,
            RefTape::Owned(t) => t,
        }
    }
}

pub(super) struct Near<'t> {
    pub(super) base: [i64; 3],
    pub(super) cell: [interval::I; 3],
    cell_tape: &'t Arc<Tape>,
    edges: [[f64; 5]; 3],
    bits: [u64; 27],
    pub(super) monotone: bool,
    pub(super) mono_dir: [i8; 3],
    pub(super) can_flush_mouth: bool,
    planes: RefCell<FxMap<usize, Option<SampleTangent>>>,
    regions: RefCell<FxMap<usize, Option<Arc<Region>>>>,
    whole: RefCell<[Option<Option<bool>>; 64]>,
    past: RefCell<[Option<Option<Rc<Own>>>; 64]>,
    anchors: RefCell<FxMap<usize, Rc<Vec<V3>>>>,
    regions_beside: RefCell<FxMap<usize, Option<Rc<Vec<Arc<Region>>>>>>,
    anchors_beside: RefCell<FxMap<usize, Rc<Vec<V3>>>>,
    placing: RefCell<FxMap<usize, Rc<Placing>>>,
    unplaced: Cell<Option<bool>>,
    pub(super) joined: RefCell<Vec<V3>>,
    pub(super) found: RefCell<Vec<V3>>,
    halo: OnceCell<Option<(Arc<Tape>, [interval::I; 3])>>,
    on: bool,
}

impl<'t> Near<'t> {
    pub(super) fn of(lat: &Lattice, i: [i64; 3], cell: [interval::I; 3], cell_tape: &'t Arc<Tape>, on: bool, monotone: bool, mono_dir: [i8; 3], can_flush_mouth: bool) -> Near<'t> {
        let mut bits = [0u64; 27];
        for n in 0..27 {
            let d = [n % 3 - 1, n / 3 % 3 - 1, n / 9 - 1];
            let m = (lat.cell)([i[0] + d[0], i[1] + d[1], i[2] + d[2]]);
            if m == 0 {
                continue;
            }
            let mut rem = m;
            while rem != 0 {
                let k = rem.trailing_zeros() as usize;
                rem &= rem - 1;
                let g = [(d[0] + 1) * 4 + (k % 4) as i64, (d[1] + 1) * 4 + (k / 4 % 4) as i64, (d[2] + 1) * 4 + (k / 16) as i64];
                let idx = (g[0] + 12 * (g[1] + 12 * g[2])) as usize;
                bits[idx >> 6] |= 1u64 << (idx & 63);
            }
        }
        let base = i.map(|v| 4 * v - 4);
        let edges: [[f64; 5]; 3] = std::array::from_fn(|a| {
            let raw = |k: i64| lat.o[a] + (base[a] + 4 + k) as f64 * lat.s;
            let lo = if cell[a].lo.is_finite() { cell[a].lo } else { raw(0) };
            let hi = if cell[a].hi.is_finite() { cell[a].hi } else { raw(4) };
            let (lo, hi) = (lo.min(hi), lo.max(hi));
            let mut e = [lo, raw(1).clamp(lo, hi), raw(2).clamp(lo, hi), raw(3).clamp(lo, hi), hi];
            for k in 1..4 {
                e[k] = e[k].max(e[k - 1]);
            }
            e
        });
        Near {
            base,
            cell,
            cell_tape,
            edges,
            bits,
            monotone,
            mono_dir,
            can_flush_mouth,
            planes: RefCell::new(FxMap::default()),
            regions: RefCell::new(FxMap::default()),
            whole: RefCell::new([None; 64]),
            past: RefCell::new([const { None }; 64]),
            anchors: RefCell::new(FxMap::default()),
            regions_beside: RefCell::new(FxMap::default()),
            anchors_beside: RefCell::new(FxMap::default()),
            placing: RefCell::new(FxMap::default()),
            unplaced: Cell::new(None),
            joined: RefCell::new(Vec::new()),
            found: RefCell::new(Vec::new()),
            halo: OnceCell::new(),
            on,
        }
    }
    fn tape_around(&self, lat: &Lattice, ctx: &Ctx, c: V3, r: f64) -> RefTape<'t> {
        let bx = c.map(|v| interval::I::new(v - r, v + r));
        self.tape_over_box(lat, ctx, &bx)
    }
    fn tape_over_box(&self, lat: &Lattice, ctx: &Ctx, bx: &[interval::I; 3]) -> RefTape<'t> {
        if (0..3).all(|a| bx[a].lo >= self.cell[a].lo && bx[a].hi <= self.cell[a].hi) {
            return match lat.narrow_tape(self.cell_tape, ctx, bx, 32) {
                Some(t) => RefTape::Owned(t),
                None => RefTape::Borrowed(self.cell_tape),
            };
        }
        let halo = self.halo.get_or_init(|| {
            self.cell.iter().all(|iv| iv.lo.is_finite() && iv.hi.is_finite()).then(|| {
                let pad = 4.0 * lat.s;
                let hb = self.cell.map(|iv| interval::I::new(iv.lo - pad, iv.hi + pad));
                (lat.tape_over(ctx, &hb), hb)
            })
        });
        if let Some((ht, hb)) = halo
            && (0..3).all(|a| bx[a].lo >= hb[a].lo && bx[a].hi <= hb[a].hi)
        {
            return RefTape::Owned(lat.narrow_from(ht, ctx, bx, 32));
        }
        RefTape::Owned(lat.tape_over(ctx, bx))
    }
    fn inner_index(&self, g: [i64; 3]) -> usize {
        let l: [i64; 3] = std::array::from_fn(|a| g[a] - (self.base[a] + 4));
        debug_assert!(l.iter().all(|&v| (0..4).contains(&v)));
        (l[0] + 4 * (l[1] + 4 * l[2])) as usize
    }
    pub(super) fn lose(&self, x: V3) -> bool {
        self.found.borrow_mut().push(x);
        !self.on
    }
    fn index(&self, g: [i64; 3]) -> Option<usize> {
        let l: [i64; 3] = std::array::from_fn(|a| g[a] - self.base[a]);
        l.iter().all(|&v| (0..12).contains(&v)).then(|| (l[0] + 12 * (l[1] + 12 * l[2])) as usize)
    }
    pub(super) fn seen(&self, g: [i64; 3]) -> bool {
        self.index(g).is_some_and(|i| (self.bits[i >> 6] >> (i & 63)) & 1 == 1)
    }
    pub(super) fn beside(&self, g: [i64; 3]) -> impl Iterator<Item = [i64; 3]> + '_ {
        (0..27).map(move |n| [g[0] + n % 3 - 1, g[1] + n / 3 % 3 - 1, g[2] + n / 9 - 1]).filter(move |&k| k != g && self.seen(k))
    }
    pub(super) fn edges(&self, _lat: &Lattice, a: usize) -> [f64; 5] {
        self.edges[a]
    }
    /// Anchored to the octree cell's exact faces so 1-ULP reconstruction cannot leave the
    /// box the cell-local tape was simplified over.
    pub(super) fn sample_box(&self, lat: &Lattice, g: [i64; 3]) -> [interval::I; 3] {
        std::array::from_fn(|a| {
            let k = g[a] - (self.base[a] + 4);
            if (0..4).contains(&k) {
                let e = self.edges[a];
                interval::I::new(e[k as usize], e[k as usize + 1])
            } else {
                interval::I::new(lat.o[a] + g[a] as f64 * lat.s, lat.o[a] + (g[a] as f64 + 1.0) * lat.s)
            }
        })
    }
    #[inline]
    pub(super) fn min_box(&self, b: &[interval::I; 3]) -> [interval::I; 3] {
        if self.mono_dir == [0; 3] || !(0..3).all(|a| b[a].lo >= self.cell[a].lo && b[a].hi <= self.cell[a].hi) {
            return *b;
        }
        std::array::from_fn(|a| match self.mono_dir[a] {
            1 => interval::I::point(b[a].lo),
            -1 => interval::I::point(b[a].hi),
            _ => b[a],
        })
    }
    #[inline]
    pub(super) fn max_box(&self, b: &[interval::I; 3]) -> [interval::I; 3] {
        if self.mono_dir == [0; 3] || !(0..3).all(|a| b[a].lo >= self.cell[a].lo && b[a].hi <= self.cell[a].hi) {
            return *b;
        }
        std::array::from_fn(|a| match self.mono_dir[a] {
            1 => interval::I::point(b[a].hi),
            -1 => interval::I::point(b[a].lo),
            _ => b[a],
        })
    }
    pub(super) fn whole(&self, lat: &Lattice, tape: &Tape, ctx: &Ctx, g: [i64; 3]) -> Option<bool> {
        let i = self.inner_index(g);
        if let Some(a) = self.whole.borrow()[i] {
            return a;
        }
        let bx = self.sample_box(lat, g);
        let t = tape_for(tape, lat.shape, &self.cell, &bx);
        let bmin = self.min_box(&bx);
        let rmin = eval_interval_sign(t, ctx, bmin);
        let a = if rmin.lo > 0.0 {
            Some(false)
        } else {
            let r = if bmin == bx { rmin } else { eval_interval_sign(t, ctx, bx) };
            if r.lo > 0.0 || touched(t, lat.shape, lat.local, &self.cell, ctx, &bx, r) {
                Some(false)
            } else if r.hi <= 0.0 || (bmin != bx && eval_interval_sign(t, ctx, self.max_box(&bx)).hi <= 0.0) {
                Some(true)
            } else {
                None
            }
        };
        self.whole.borrow_mut()[i] = Some(a);
        a
    }
    pub(super) fn past(&self, lat: &Lattice, tape: &Tape, ctx: &Ctx, g: [i64; 3]) -> Option<Rc<Own>> {
        if self.monotone {
            return None;
        }
        let i = self.inner_index(g);
        if let Some(p) = &self.past.borrow()[i] {
            return p.clone();
        }
        let bx = self.sample_box(lat, g);
        let t = tape_for(tape, lat.shape, &self.cell, &bx);
        let mut d = None;
        let mut rising = |n: V3| {
            let d = *d.get_or_insert_with(|| eval::eval_interval_grad(t, ctx, bx).d);
            (0..3).map(|a| (n[a] * d[a].lo).min(n[a] * d[a].hi)).sum::<f64>() >= 0.0
        };
        let at = lat.centre(g);
        let p = if self.whole(lat, tape, ctx, g).is_some() {
            None
        } else {
            let at_t = if (0..3).all(|a| self.cell[a].lo <= at[a] && at[a] <= self.cell[a].hi) { None } else { Some(lat.tape_around(ctx, at, 0.0)) };
            let gc = eval::eval_grads(at_t.as_deref().unwrap_or(t), ctx, &[at])[0];
            if unit_normal(&gc).is_some_and(&mut rising) { None } else { self.plane(lat, ctx, g).filter(|p| !rising([p[0], p[1], p[2]])) }
        };
        let region = p.and_then(|_| self.region(lat, ctx, g));
        let p = p.zip(region).map(|(p, region)| {
            let beside: Vec<(Vec<[f64; 4]>, bool, f64)> = if region.trusted {
                Vec::new()
            } else {
                self.beside(g).map(|k| self.region(lat, ctx, k).map_or((Vec::new(), true, 0.0), |r| (r.planes.clone(), r.any, r.band))).collect()
            };
            if region.tangent.is_none() {
                return Own { planes: region.planes.clone(), any: region.any, band: region.band, beside, plane: p, depth: f64::INFINITY };
            }
            let planes = region.placed();
            let own = |depth: f64| Own { planes: planes.clone(), any: false, band: region.band, beside: beside.clone(), plane: p, depth };
            let n = [p[0], p[1], p[2]];
            let foot = v3::sub(at, v3::scale(n, v3::dot(n, at) - p[3]));
            let ray_end = v3::sub(foot, v3::scale(n, 2.0 * lat.s));
            let ray_box: [interval::I; 3] = std::array::from_fn(|a| interval::I::new(foot[a].min(ray_end[a]), foot[a].max(ray_end[a])));
            let ray_tape = self.tape_over_box(lat, ctx, &ray_box);
            if eval_interval_sign(&ray_tape, ctx, ray_box).hi <= 0.0 {
                return own(f64::INFINITY);
            }
            let ts: [f64; 64] = std::array::from_fn(|j| (j + 1) as f64 * lat.s / 32.0);
            let pts: [V3; 64] = std::array::from_fn(|j| v3::sub(foot, v3::scale(n, ts[j])));
            let mut f = Vec::new();
            eval_points(&ray_tape, ctx, &pts, &mut f);
            let start = f.iter().position(|&v| v <= 0.0);
            let Some(j) = start.and_then(|i| f[i..].iter().position(|&v| v > 0.0).map(|j| i + j)) else {
                return own(f64::INFINITY);
            };
            let (mut a, mut b) = (ts[j - 1], ts[j]);
            for _ in 0..6 {
                let m = 0.5 * (a + b);
                if eval::eval_point(&ray_tape, ctx, v3::sub(foot, v3::scale(n, m))) > 0.0 { b = m } else { a = m }
            }
            own(b + OWN * lat.s)
        });
        let p = p.map(Rc::new);
        self.past.borrow_mut()[i] = Some(p.clone());
        p
    }
    fn tangent(&self, lat: &Lattice, ctx: &Ctx, k: [i64; 3]) -> Option<SampleTangent> {
        let i = self.index(k).expect("a sample beside a walked cell's box");
        if let Some(&p) = self.planes.borrow().get(&i) {
            return p;
        }
        let p = lat.planes.planes.get(k, || {
            let c = lat.centre(k);
            let shape = self.tape_around(lat, ctx, c, 2.0 * lat.s);
            plane_at_on(&shape, lat, ctx, k)
        });
        self.planes.borrow_mut().insert(i, p);
        p
    }
    fn plane(&self, lat: &Lattice, ctx: &Ctx, k: [i64; 3]) -> Option<[f64; 4]> {
        self.tangent(lat, ctx, k).map(|t| t.plane)
    }
    pub(super) fn region(&self, lat: &Lattice, ctx: &Ctx, k: [i64; 3]) -> Option<Arc<Region>> {
        let i = self.index(k).expect("a sample beside a walked cell's box");
        if let Some(r) = self.regions.borrow().get(&i) {
            return r.clone();
        }
        let r = lat.planes.regions.get(k, || {
            let c = lat.centre(k);
            let cached = self.planes.borrow().get(&i).copied().or_else(|| lat.planes.planes.get_cached(k));
            if let Some(t) = cached {
                self.planes.borrow_mut().insert(i, t);
                t.map(|t| {
                    let small = self.tape_around(lat, ctx, c, 0.55 * lat.s);
                    Arc::new(region_at_on(&small, || self.tape_around(lat, ctx, c, 3.0 * lat.s), lat, ctx, k, t))
                })
            } else {
                let shape = self.tape_around(lat, ctx, c, 2.0 * lat.s);
                let t = plane_at_on(&shape, lat, ctx, k);
                lat.planes.planes.insert(k, t);
                self.planes.borrow_mut().insert(i, t);
                t.map(|t| Arc::new(region_at_on(&shape, || self.tape_around(lat, ctx, c, 3.0 * lat.s), lat, ctx, k, t)))
            }
        });
        self.regions.borrow_mut().insert(i, r.clone());
        r
    }
    fn regions_beside(&self, lat: &Lattice, ctx: &Ctx, g: [i64; 3]) -> Option<Rc<Vec<Arc<Region>>>> {
        let i = self.index(g).expect("a walked cell's box");
        if let Some(r) = self.regions_beside.borrow().get(&i) {
            return r.clone();
        }
        let regions: Option<Vec<Arc<Region>>> = self.beside(g).map(|k| self.region(lat, ctx, k)).collect();
        let r = regions.filter(|r| !r.is_empty()).map(Rc::new);
        self.regions_beside.borrow_mut().insert(i, r.clone());
        r
    }
    pub(super) fn anchors_beside(&self, lat: &Lattice, ctx: &Ctx, g: [i64; 3]) -> Rc<Vec<V3>> {
        let i = self.index(g).expect("a walked cell's box");
        if let Some(a) = self.anchors_beside.borrow().get(&i) {
            return a.clone();
        }
        let a: Rc<Vec<V3>> = Rc::new(self.beside(g).chain(self.seen(g).then_some(g)).flat_map(|k| self.anchors(lat, ctx, k).to_vec()).collect());
        self.anchors_beside.borrow_mut().insert(i, a.clone());
        a
    }
    pub(super) fn own(&self, lat: &Lattice, ctx: &Ctx, g: [i64; 3], xs: &[V3]) -> bool {
        let Some(regions) = self.regions_beside(lat, ctx, g) else { return false };
        xs.iter().all(|x| {
            let mut near_one = false;
            for r in regions.iter() {
                let d = r.at(*x);
                if d > r.band {
                    return false;
                }
                if d >= -r.band {
                    near_one = true;
                }
            }
            near_one
        })
    }
    /// Sound box check that every solid point (`f <= 0`) in `b` satisfies `own`:
    /// avoids subdividing air-straddling boxes along flat/gently-curved faces.
    pub(super) fn own_clear(&self, lat: &Lattice, tape: &Tape, ctx: &Ctx, g: [i64; 3], b: &[interval::I; 3]) -> bool {
        use interval::{I, add_o, mul_o};
        let Some(regions) = self.regions_beside(lat, ctx, g) else {
            return false;
        };
        // Check pure-arithmetic lower bound first before running any tape interval/grad evaluations.
        let plane_ge = |p: &[f64; 4], tol: f64| -> bool {
            let lo = (0..3).fold(I::point(-p[3]), |s, a| add_o(s, mul_o(I::point(p[a]), b[a]))).lo;
            lo >= -tol
        };
        let has_ge =
            regions.iter().any(|r| if r.any { !r.planes.is_empty() && r.planes.iter().all(|p| plane_ge(p, r.band)) } else { r.planes.iter().any(|p| plane_ge(p, r.band)) });
        if !has_ge {
            return false;
        }
        let t = tape_for(tape, lat.shape, &self.cell, b);
        let mut g_b: Option<interval::G> = None;
        let mut last_cf: Option<(V3, f64)> = None;
        let mut cleared_boxes: [[I; 3]; 8] = [[I::point(0.0); 3]; 8];
        let mut n_cleared_boxes = 0usize;
        let mut cleared_planes: [([f64; 4], f64); 16] = [([0.0; 4], 0.0); 16];
        let mut n_cleared_planes = 0usize;
        regions.iter().all(|r| {
            if r.any {
                r.planes.iter().try_fold(*b, |q, p| beyond(&q, *p, r.band)).is_none_or(|q| {
                    if q == *b {
                        return false;
                    }
                    if cleared_boxes[..n_cleared_boxes].iter().any(|cb| (0..3).all(|a| q[a].lo >= cb[a].lo && q[a].hi <= cb[a].hi)) {
                        return true;
                    }
                    if eval_interval_sign(t, ctx, self.min_box(&q)).lo > 0.0 {
                        if n_cleared_boxes < cleared_boxes.len() {
                            cleared_boxes[n_cleared_boxes] = q;
                            n_cleared_boxes += 1;
                        }
                        true
                    } else {
                        false
                    }
                })
            } else {
                r.planes.iter().all(|p| {
                    if cleared_planes[..n_cleared_planes].iter().any(|&(cp, ct)| cp == *p && r.band >= ct) {
                        return true;
                    }
                    let cleared = beyond(b, *p, r.band).is_none_or(|q| {
                        let x_max: V3 = std::array::from_fn(|a| if p[a] >= 0.0 { q[a].hi } else { q[a].lo });
                        if p[0] * x_max[0] + p[1] * x_max[1] + p[2] * x_max[2] - p[3] > r.band && eval::eval_point(t, ctx, x_max) < 0.0 {
                            return false;
                        }
                        if q != *b {
                            if cleared_boxes[..n_cleared_boxes].iter().any(|cb| (0..3).all(|a| q[a].lo >= cb[a].lo && q[a].hi <= cb[a].hi)) {
                                return true;
                            }
                            if eval_interval_sign(t, ctx, self.min_box(&q)).lo > 0.0 {
                                if n_cleared_boxes < cleared_boxes.len() {
                                    cleared_boxes[n_cleared_boxes] = q;
                                    n_cleared_boxes += 1;
                                }
                                return true;
                            }
                        }
                        let gb = g_b.get_or_insert_with(|| eval::eval_interval_grad(t, ctx, *b));
                        if clear_past_with_grad(t, ctx, &q, *p, r.band, gb, &mut last_cf) {
                            return true;
                        }
                        q != *b && clear_past(t, ctx, &q, *p, r.band)
                    });
                    if cleared && n_cleared_planes < cleared_planes.len() {
                        cleared_planes[n_cleared_planes] = (*p, r.band);
                        n_cleared_planes += 1;
                    }
                    cleared
                })
            }
        })
    }
    fn anchors(&self, lat: &Lattice, ctx: &Ctx, k: [i64; 3]) -> Rc<Vec<V3>> {
        let i = self.index(k).expect("a sample beside a walked cell's box");
        if let Some(a) = self.anchors.borrow().get(&i) {
            return a.clone();
        }
        let a = Rc::new(anchors(lat, ctx, lat.centre(k), self.region(lat, ctx, k).as_deref()));
        self.anchors.borrow_mut().insert(i, a.clone());
        a
    }
    pub(super) fn placing(&self, lat: &Lattice, ctx: &Ctx, g: [i64; 3]) -> Rc<Placing> {
        let i = self.index(g).expect("a box of a walked cell, or beside it");
        if let Some(p) = self.placing.borrow().get(&i) {
            return p.clone();
        }
        let flat = self.plane(lat, ctx, g).is_none();
        let p = if flat && self.seen(g) {
            Placing::All(true)
        } else if flat && !on_seam(lat, ctx, lat.centre(g)) {
            Placing::All(false)
        } else if flat {
            Placing::Seam(self.beside(g).filter_map(|k| self.region(lat, ctx, k)).collect())
        } else {
            Placing::By(self.seen(g).then_some(g).into_iter().chain(self.beside(g)).filter_map(|k| self.region(lat, ctx, k).map(|r| (lat.centre(k), r))).collect())
        };
        let p = Rc::new(p);
        self.placing.borrow_mut().insert(i, p.clone());
        p
    }
    pub(super) fn unplaced(&self, lat: &Lattice, ctx: &Ctx) -> bool {
        if let Some(u) = self.unplaced.get() {
            return u;
        }
        let (at, starts) = spread();
        let cube: [interval::I; 3] = std::array::from_fn(|a| interval::I::new(lat.o[a] + (self.base[a] + 3) as f64 * lat.s, lat.o[a] + (self.base[a] + 9) as f64 * lat.s));
        let shape = lat.tape_over(ctx, &cube);
        let pts: Vec<V3> = at.iter().map(|u| std::array::from_fn(|a| lat.o[a] + (self.base[a] as f64 + 3.0 + 6.0 * u[a]) * lat.s)).collect();
        let mut f = Vec::new();
        eval_points(&shape, ctx, &pts, &mut f);
        let (mut count, mut against, mut other) = (0usize, BTreeMap::new(), false);
        for b in (0..216).filter(|&b| f[starts[b]..starts[b + 1]].iter().any(|&v| v <= 0.0)) {
            let g = [self.base[0] + 3 + (b % 6) as i64, self.base[1] + 3 + (b / 6 % 6) as i64, self.base[2] + 3 + (b / 36) as i64];
            let placing = self.placing(lat, ctx, g);
            if matches!(*placing, Placing::All(true)) {
                continue;
            }
            let unplaced: Vec<V3> = (starts[b]..starts[b + 1]).filter(|&i| f[i] <= 0.0).map(|i| pts[i]).filter(|&x| !placing.places(x, lat.s)).collect();
            if unplaced.is_empty() && other {
                continue;
            }
            let samples = self.seen(g).then_some(g).into_iter().chain(self.beside(g).filter(|_| !self.seen(g)));
            if unplaced.is_empty() {
                other = samples.into_iter().any(|k| self.region(lat, ctx, k).is_some_and(|r| !r.whole));
                continue;
            }
            let beside: Vec<([i64; 3], V3, Option<Arc<Region>>)> = samples.map(|k| (k, lat.centre(k), self.region(lat, ctx, k))).collect();
            other |= beside.iter().any(|(_, _, r)| r.as_ref().is_some_and(|r| !r.whole));
            for x in unplaced {
                count += 1;
                if let Some((k, _, r)) = beside.iter().min_by(|j, k| v3::norm(v3::sub(j.1, x)).total_cmp(&v3::norm(v3::sub(k.1, x)))) {
                    let face = r.as_ref().and_then(|r| r.nearest(x));
                    let deep = r.as_ref().map_or(OWN, |r| r.band / lat.s);
                    against.insert((*k, face.map(|f| f.0)), (deep, face.map_or(1.0, |(_, p)| 1.0 / (p[0].abs() + p[1].abs() + p[2].abs()))));
                }
            }
        }
        let over = count as f64
            > UNPLACED_POINTS as f64 / 216.0 * against.values().map(|&(deep, share)| if other { OWN } else { deep } * share).sum::<f64>()
                + UNPLACED_LEAST * UNPLACED_POINTS as f64 / 216.0;
        self.unplaced.set(Some(over));
        over
    }
}
