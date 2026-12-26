mod adaptive;
mod bounds;
mod cells;
mod clipping;
mod extrude;
mod faces;
mod sampling;

pub use cells::PASS_CELLS;

use adaptive::{integrate_kept, integrate_within};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval, eval_point};
use ink_core::graph::Fingerprint;
use ink_core::interval::{I, mul_o};
use ink_core::tape::{Op, Tape};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

const MEM_CACHE_CAP: usize = 512;

struct MemCache {
    map: HashMap<u128, Measured>,
    order: std::collections::VecDeque<u128>,
}

impl MemCache {
    fn new() -> Self {
        Self { map: HashMap::new(), order: std::collections::VecDeque::new() }
    }
}

static MEM_CACHE: OnceLock<Mutex<MemCache>> = OnceLock::new();

fn mem_cache() -> &'static Mutex<MemCache> {
    MEM_CACHE.get_or_init(|| Mutex::new(MemCache::new()))
}

fn mem_memo(key: Option<u128>, compute: impl FnOnce() -> Measured) -> Measured {
    let Some(k) = key else {
        return compute();
    };
    {
        let c = mem_cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(m) = c.map.get(&k) {
            return m.clone();
        }
    }
    let m = compute();
    if !crate::stop::reached() {
        let mut c = mem_cache().lock().unwrap_or_else(|e| e.into_inner());
        if c.map.insert(k, m.clone()).is_none() {
            c.order.push_back(k);
            while c.order.len() > MEM_CACHE_CAP {
                if let Some(old) = c.order.pop_front() {
                    c.map.remove(&old);
                }
            }
        }
    }
    m
}

pub const ACCURACY: f64 = 0.02;

pub const BOXES: usize = 1 << 20;

const N_MOMENTS: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Until {
    Accuracy(f64),
    Moments(f64),
    Res(f64),
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Measured {
    pub sums: Vec<f64>,
    pub about: V3,
    pub lo: Vec<f64>,
    pub hi: Vec<f64>,
    pub res: f64,
    pub boxes: usize,
    pub settled: bool,
    pub why: Option<String>,
    pub sampled: Option<f64>,
    pub moved: Vec<f64>,
}

impl Measured {
    pub fn error(&self, k: usize) -> f64 {
        (self.sums[k] - self.lo[k]).max(self.hi[k] - self.sums[k])
    }

    pub fn moments(&self) -> crate::rigid::Moments {
        crate::rigid::Moments { about: self.about, m: std::array::from_fn(|k| self.sums[k]) }
    }

    pub fn volume(&self) -> f64 {
        self.sums[10]
    }

    pub fn unsettled(&self) -> Option<String> {
        (!self.settled).then(|| self.why.clone().unwrap_or_default())
    }
}

pub(super) fn dedup_none_gs<'a>(gs: &[Option<&'a Tape>], moments: bool) -> Option<(Vec<Option<&'a Tape>>, usize, Vec<usize>)> {
    let first = gs.iter().position(Option::is_none)?;
    if !gs[first + 1..].iter().any(Option::is_none) {
        return None;
    }
    let src = if moments && first > 0 { first + 9 } else { first };
    let mut reduced = Vec::with_capacity(gs.len());
    let mut dup_slots = Vec::new();
    for (i, &g) in gs.iter().enumerate() {
        if i > first && g.is_none() {
            dup_slots.push(if moments && i > 0 { i + 9 } else { i });
        } else {
            reduced.push(g);
        }
    }
    Some((reduced, src, dup_slots))
}

pub(super) fn expand_dedup_measured(mut m: Measured, src: usize, dup_slots: &[usize]) -> Measured {
    for &slot in dup_slots {
        let s = m.sums[src];
        let l = m.lo[src];
        let h = m.hi[src];
        let mv = m.moved[src];
        m.sums.insert(slot, s);
        m.lo.insert(slot, l);
        m.hi.insert(slot, h);
        m.moved.insert(slot, mv);
    }
    m
}

fn tagless_tape_fp(t: &Tape, fp: &mut Fingerprint, names: &ink_core::tape::Names) -> bool {
    if t.outputs().len() > 1 {
        return false;
    }
    let n = t.ssa.len();
    if n == 0 {
        return false;
    }
    // Canonicalize ignoring `Op::Tag(_)` (which is a pure identity in value for integration).
    let mut remap = vec![u32::MAX; n];
    let mut next_id = 0u32;
    let mut stack: Vec<(usize, bool)> = vec![(n - 1, false)];
    let mut order: Vec<usize> = Vec::new();
    let mut state = vec![0u8; n]; // 0 = unvisited, 1 = visiting, 2 = done
    while let Some((mut idx, expanded)) = stack.pop() {
        while let Op::Tag(_) = t.ssa[idx].op {
            idx = t.ssa[idx].a as usize;
        }
        if state[idx] == 2 {
            continue;
        }
        if expanded {
            state[idx] = 2;
            order.push(idx);
            continue;
        }
        state[idx] = 1;
        stack.push((idx, true));
        let ins = t.ssa[idx];
        let (args, na) = ins.args();
        for k in (0..na).rev() {
            stack.push((args[k] as usize, false));
        }
    }
    fp.word(order.len() as u64);
    for idx in order {
        let ins = t.ssa[idx];
        remap[idx] = next_id;
        next_id += 1;
        let resolve = |mut u: u32| -> u64 {
            while let Op::Tag(_) = t.ssa[u as usize].op {
                u = t.ssa[u as usize].a;
            }
            remap[u as usize] as u64
        };
        match ins.op {
            Op::Const(v) => _ = fp.word(0).f64(v),
            Op::Var(v) => {
                _ = fp.word(1).word(match v {
                    ink_core::graph::Var::X => 0,
                    ink_core::graph::Var::Y => 1,
                    ink_core::graph::Var::Z => 2,
                    ink_core::graph::Var::T => 3,
                    ink_core::graph::Var::Param(k) => 4 + names.param(k) as u64,
                });
            }
            Op::Un(u) => _ = fp.word(2).word(u as u64).word(resolve(ins.a)),
            Op::Bin(b) => _ = fp.word(3).word(b as u64).word(resolve(ins.a)).word(resolve(ins.b)),
            Op::Select => _ = fp.word(4).word(resolve(ins.a)).word(resolve(ins.b)).word(resolve(ins.c)),
            Op::Grid(g, m) => _ = fp.word(6).word(g as u64).word(m as u64).word(resolve(ins.a)).word(resolve(ins.b)).word(resolve(ins.c)),
            Op::Read => _ = fp.word(7).word(resolve(ins.a)).word(resolve(ins.b)).word(ins.c as u64),
            Op::Lipschitz => _ = fp.word(8).word(resolve(ins.a)).word(resolve(ins.b)).word(resolve(ins.c)),
            Op::Frame => _ = fp.word(9).word(resolve(ins.a)).word(resolve(ins.b)).word(resolve(ins.c)),
            Op::Deriv(k) => _ = fp.word(10).word(k as u64).word(resolve(ins.a)).word(resolve(ins.b)),
            Op::Real => _ = fp.word(11).word(resolve(ins.a)),
            Op::Within(id) => _ = fp.word(12).word(id).word(resolve(ins.a)).word(resolve(ins.b)).word(resolve(ins.c)),
            Op::CornerReach(fa, fb) => {
                _ = fp.word(13).word(fa as u64).word(fb as u64).word(resolve(ins.a)).word(resolve(ins.b)).word(resolve(ins.c));
            }
            Op::Tag(_) => unreachable!("tags skipped"),
        }
    }
    fp.word(t.grids.len() as u64);
    t.grids.iter().for_each(|g| g.fingerprint(fp));
    fp.word(t.forms.len() as u64);
    for f in &t.forms {
        if !tagless_tape_fp(f, fp, names) {
            return false;
        }
    }
    let map_opt = |mut u: u32| -> Option<u32> {
        while let Op::Tag(_) = t.ssa.get(u as usize)?.op {
            u = t.ssa[u as usize].a;
        }
        let r = *remap.get(u as usize)?;
        (r != u32::MAX).then_some(r)
    };
    fp.word(0x5245_4d53);
    for &(a, b) in &t.remainders {
        if let (Some(ra), Some(rb)) = (map_opt(a), map_opt(b)) {
            fp.word(ra as u64).word(rb as u64);
        }
    }
    fp.word(0x4150_5254);
    for &(a, b, s) in &t.apart {
        if let (Some(ra), Some(rb)) = (map_opt(a), map_opt(b)) {
            fp.word(ra as u64).word(rb as u64).word(u64::from(s));
        }
    }
    fp.word(0x4a4d_5053);
    for &j in &t.jumps {
        if let Some(rj) = map_opt(j) {
            fp.word(rj as u64);
        }
    }
    true
}

fn tagless_mem_key(tapes: &[&Tape], ctx: &Ctx, lo: V3, hi: V3, inputs: impl FnOnce(&mut Fingerprint), fallback: Option<u128>) -> Option<u128> {
    if !ctx.p_spans.is_empty() || ctx.t_span.is_some() {
        return fallback;
    }
    let names = ink_core::tape::Names::of(tapes, ctx);
    if !names.ranged.is_empty() {
        return fallback;
    }
    let mut fp = Fingerprint::default();
    fp.str("measured, tagless");
    lo.iter().chain(&hi).for_each(|v| _ = fp.f64(*v));
    inputs(&mut fp);
    if names.reads_t {
        fp.f64(ctx.t);
    }
    for &p in names.params() {
        let Some(&v) = ctx.params.get(p as usize) else {
            return fallback;
        };
        fp.f64(v);
    }
    fp.word(tapes.len() as u64);
    for t in tapes {
        if !tagless_tape_fp(t, &mut fp, &names) {
            return fallback;
        }
    }
    Some(fp.value())
}

pub fn measured(shape: &Arc<Tape>, gs: &[Option<&Tape>], moments: bool, ctx: &Ctx, lo: V3, hi: V3, until: Until) -> Measured {
    if let Some(m) = uniform(shape, gs, moments, ctx, lo, hi, until) {
        return m;
    }
    if let Some((reduced, src, dup_slots)) = dedup_none_gs(gs, moments) {
        let m = measured(shape, &reduced, moments, ctx, lo, hi, until);
        return expand_dedup_measured(m, src, &dup_slots);
    }
    let tapes: Vec<&Tape> = std::iter::once(&**shape).chain(gs.iter().flatten().copied()).collect();
    let inputs = |fp: &mut Fingerprint, kind: u64, v: f64| {
        fp.word(kind).word(v.to_bits()).word(gs.len() as u64).word(moments as u64);
        gs.iter().for_each(|g| _ = fp.word(g.is_some() as u64));
    };
    let (kind, v) = match until {
        Until::Accuracy(a) => (0, a),
        Until::Res(r) => (1, r),
        Until::Moments(a) => (2, a),
    };
    let kept = match until {
        Until::Accuracy(a) | Until::Moments(a) if moments && !gs.is_empty() => {
            let ctx = ctx.project(&tapes);
            let mut fp = Fingerprint::default();
            fp.str("measured, kept");
            lo.iter().chain(&hi).for_each(|x| _ = fp.f64(*x));
            inputs(&mut fp, 0, a);
            for t in &tapes {
                let ps = t.params_read();
                fp.word(ps.len() as u64);
                ps.iter().for_each(|&k| _ = fp.word(k as u64));
                for inst in &t.ssa {
                    if let Op::Var(ink_core::graph::Var::Param(k)) = inst.op {
                        fp.word(k as u64);
                    }
                }
                fp.word(u64::MAX);
            }
            crate::cache::question(&mut fp, &tapes, &ctx).map(|_| fp.value())
        }
        _ => None,
    };
    let region = |kind| crate::cache::region_key(crate::code(), "measured", &tapes, ctx, (lo, hi), |fp| inputs(fp, kind, v));
    let (key, projected) = region(kind);
    let mem_key = tagless_mem_key(&tapes, &projected, lo, hi, |fp| inputs(fp, kind, v), key);
    let stored = crate::cache::stored(key);
    let mass_key = || stored.and_then(|_| region(0).0);
    crate::cache::answer(stored, || mem_memo(mem_key, || integrate_kept(shape, gs, moments, &projected, lo, hi, until, kept, mass_key)))
}

fn uniform(shape: &Arc<Tape>, gs: &[Option<&Tape>], moments: bool, ctx: &Ctx, lo: V3, hi: V3, until: Until) -> Option<Measured> {
    let b: [I; 3] = std::array::from_fn(|k| I::new(lo[k], hi[k]));
    let c = about(lo, hi);
    let factors: Vec<Option<(f64, I)>> = gs
        .iter()
        .map(|g| {
            let g = (*g)?;
            let plain = g.ssa.iter().all(|x| match x.op {
                Op::Var(v) => !matches!(v, ink_core::graph::Var::X | ink_core::graph::Var::Y | ink_core::graph::Var::Z),
                Op::Const(_) | Op::Un(_) | Op::Bin(_) | Op::Select | Op::Tag(_) => true,
                _ => false,
            });
            let (v, r) = (eval_point(g, ctx, c), eval_interval(g, ctx, b, None));
            (plain && v.is_finite() && r.lo.is_finite() && r.hi.is_finite()).then_some((v, r))
        })
        .collect();
    if factors.iter().all(Option::is_none) {
        return None;
    }
    let ones: Vec<Option<&Tape>> = gs.iter().zip(&factors).map(|(g, f)| if f.is_some() { None } else { *g }).collect();
    let mut m = measured(shape, &ones, moments, ctx, lo, hi, until);
    let mut k = 0;
    for (i, f) in factors.iter().enumerate() {
        let terms = if i == 0 && moments { N_MOMENTS } else { 1 };
        if let Some((v, r)) = *f {
            for j in k..k + terms {
                let w = mul_o(r, I::new(m.lo[j], m.hi[j]));
                (m.lo[j], m.hi[j]) = (w.lo, w.hi);
                m.sums[j] = (v * m.sums[j]).max(w.lo).min(w.hi);
                m.moved[j] *= v.abs();
            }
        }
        k += terms;
    }
    Some(m)
}

/// The region's centre: about the origin, a far body's second moments round away.
fn about(lo: V3, hi: V3) -> V3 {
    std::array::from_fn(|k| 0.5 * lo[k] + 0.5 * hi[k])
}

pub fn integrate(shape: &Arc<Tape>, gs: &[Option<&Tape>], moments: bool, ctx: &Ctx, lo: V3, hi: V3, until: Until) -> Measured {
    integrate_within(shape, gs, moments, ctx, lo, hi, until, BOXES, None, false).0
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tight_bounds_tests;
