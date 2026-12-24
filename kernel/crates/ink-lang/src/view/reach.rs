use super::{ModelView, Scope};
use crate::{Doc, Reach};
use ink_core::V3;
use ink_core::eval::Ctx;
use ink_core::graph::{Node, Var};
use ink_core::tape::Tape;
use ink_kernel::query::{Bounds, max_extent};
use ink_kernel::stop::{Limit, Stopped, reached};
use std::collections::HashMap;
use std::sync::Arc;

impl ModelView {
    pub fn reach(&mut self, f: u32) -> Reach {
        let key = (f, self.scope(&[f]));
        if let Some(r) = self.answers.reaches.get(&key) {
            return *r;
        }
        let ahead = if self.plane { None } else { self.ahead.take_if(|(k, _)| *k == key) }.or_else(|| Some((key.clone(), self.known_reach(f, &self.ctx)?)));
        let r = match (ahead, self.slab(f)) {
            (Some((_, r)), _) => r,
            (None, Some(s)) => crate::plane_reach(&self.doc.g, self.doc.domain(), s, &self.ctx),
            (None, None) => self.doc.reach(f, &self.ctx),
        };
        if !r.stopped && !reached() {
            self.answers.reaches.insert(key, r);
        }
        r
    }

    /// Where a pair's overlap lies at the moment (or over the span) of `ctx`, by the boxes its parts are known to
    /// lie in there: no search, however hard its fields are to bound.
    pub(super) fn known_reach(&self, f: u32, ctx: &Ctx) -> Option<Reach> {
        fn meet(v: &ModelView, f: u32, (t0, t1): (f64, f64), depth: usize) -> Option<(V3, V3)> {
            if let Some(pieces) = v.known.get(&f) {
                return pieces.iter().filter(|(s, _)| s.0 <= t1 && t0 <= s.1).map(|p| p.1).reduce(ink_core::v3::box_union);
            }
            match v.doc.g.nodes[f as usize] {
                Node::Tag(_, a) if depth > 0 => meet(v, a, (t0, t1), depth - 1),
                Node::Bin(ink_core::graph::BinOp::Max, a, b) if depth > 0 => match (meet(v, a, (t0, t1), depth - 1), meet(v, b, (t0, t1), depth - 1)) {
                    (Some(p), Some(q)) => Some((std::array::from_fn(|k| p.0[k].max(q.0[k])), std::array::from_fn(|k| p.1[k].min(q.1[k])))),
                    (p, q) => p.or(q),
                },
                _ => None,
            }
        }
        if self.plane || self.known.is_empty() {
            return None;
        }
        let (lo, hi) = meet(self, f, ctx.t_span.unwrap_or((ctx.t, ctx.t)), 8)?;
        // Boxes that only touch, or lie apart, still leave a cell to ask.
        let (lo, hi): (V3, V3) = (std::array::from_fn(|k| lo[k].min(hi[k])), std::array::from_fn(|k| lo[k].max(hi[k])));
        let pad = 1e-6 * max_extent(lo, hi).max(1e-9);
        Some(Reach { lo: lo.map(|x| x - pad), hi: hi.map(|x| x + pad), whole: true, stopped: false })
    }

    /// `ask` with each field's region searched for, not read from the boxes it is known to lie in: a search that bounds
    /// what two parts share often finds that they share nothing, where cells over their boxes cannot tell.
    pub(crate) fn afresh<R>(&mut self, ask: impl FnOnce(&mut Self) -> R) -> R {
        let of_boxes: std::collections::HashSet<u32> = self.answers.reaches.keys().map(|k| k.0).filter(|&f| self.known_reach(f, &self.ctx).is_some()).collect();
        self.answers.reaches.retain(|k, _| !of_boxes.contains(&k.0));
        self.answers.tapes.retain(|k, _| !of_boxes.contains(&k.0));
        self.answers.boxes.retain(|k, _| !of_boxes.contains(&k.0));
        self.forget_ahead();
        let known = std::mem::take(&mut self.known);
        let out = ask(self);
        self.known = known;
        out
    }

    /// Returns an already-cached reach (or pre-judged ahead reach) without running a new search.
    pub(crate) fn cached_reach(&mut self, f: u32) -> Option<Reach> {
        let key = (f, self.scope(&[f]));
        if let Some(&r) = self.answers.reaches.get(&key) {
            return Some(r);
        }
        if !self.plane
            && let Some((_, r)) = self.ahead.take_if(|(k, _)| *k == key)
        {
            if !r.stopped && !reached() {
                self.answers.reaches.insert(key, r);
            }
            return Some(r);
        }
        None
    }

    pub(crate) fn cached_lost(&mut self, f: u32, ctx: &Ctx, compute: impl FnOnce(&Doc) -> Option<f64>) -> Option<f64> {
        let key = (f, Scope::of(ctx, Self::inputs_of(&self.doc, &mut self.inputs, f)));
        if let Some(&v) = self.lost.get(&key) {
            return v;
        }
        let v = compute(&self.doc);
        self.lost.insert(key, v);
        v
    }

    /// Sound upper bound on the reach of `f` using already-cached `whole` reaches of its
    /// `Max` (intersection) operands: `solid(max(a, b)) ⊆ solid(a) ∩ solid(b)`.
    fn cached_max_reach(&mut self, f: u32, depth: usize) -> Option<Reach> {
        use ink_core::graph::BinOp;
        if self.plane || depth > 8 {
            return None;
        }
        let key = (f, self.scope(&[f]));
        if let Some(&r) = self.answers.reaches.get(&key) {
            return r.whole.then_some(r);
        }
        match self.doc.g.nodes[f as usize] {
            Node::Tag(_, a) => self.cached_max_reach(a, depth + 1),
            Node::Bin(BinOp::Max, a, b) => match (self.cached_max_reach(a, depth + 1), self.cached_max_reach(b, depth + 1)) {
                (Some(ra), Some(rb)) => {
                    let far = |r: Reach| r.lo.iter().chain(&r.hi).fold(0.0f64, |m, c| m.max(c.abs()));
                    Some(if far(ra) <= far(rb) { ra } else { rb })
                }
                (Some(r), None) | (None, Some(r)) => Some(r),
                (None, None) => None,
            },
            _ => None,
        }
    }

    /// Reach for validity range checks: returns `(reach, is_upper_bound)`.
    /// When no cached or pre-judged reach is present, avoids a 4D extent search for
    /// a moving rigid body (or an intersection containing one) whose interval-transformed
    /// static bounds already stay inside the window, or a static intersection whose
    /// operand's proven reach is already cached (`is_upper_bound = true`).
    pub(crate) fn validity_reach(&mut self, f: u32) -> (Reach, bool) {
        let key = (f, self.scope(&[f]));
        if let Some(r) = self.answers.reaches.get(&key) {
            return (*r, false);
        }
        if !self.plane && self.ahead.as_ref().is_some_and(|(k, _)| *k == key) {
            return (self.reach(f), false);
        }
        if let Some(r) = self.cached_max_reach(f, 0) {
            return (r, true);
        }
        if let Some(r) = self.placed_reach(f, 0) {
            return (r, false);
        }
        (self.reach(f), false)
    }

    fn placed_reach(&mut self, f: u32, depth: usize) -> Option<Reach> {
        use ink_core::eval::eval_interval_scope;
        use ink_core::graph::BinOp;
        use ink_core::interval::{I, add_o, mul_o};
        if self.ctx.t_span.is_none() || self.plane || depth > 8 || !self.doc.g.depends_on_t(f) {
            return None;
        }
        if let Some(p) = self.doc.placement_of(f)
            && !self.doc.g.depends_on_t(p.shape)
            && !self.doc.solves_read(&[p.shape]).iter().any(|&i| self.doc.solves[i].on_t)
            && !self.doc.solves_read(&p.at.entries()).iter().any(|&i| self.doc.solves[i].on_t)
            && p.at.preserves_distances(&self.doc.g, &self.ctx)
        {
            let (wlo, whi) = self.doc.domain();
            let (whole, bounds) = self.at_point(Ctx { t_span: None, ..self.ctx.clone() }, |v| (v.whole(p.shape), v.bounds_checked(p.shape).ok()));
            if !whole {
                return None;
            }
            let bounds = bounds?;
            let Some((slo, shi, _)) = bounds else {
                return Some(Reach { lo: wlo, hi: whi, whole: true, stopped: false });
            };
            let entry = |n: u32| eval_interval_scope(&Tape::new(&self.doc.g, n), &self.ctx, [I::point(0.0); 3], None);
            for i in 0..3 {
                let mut b = entry(p.at.t[i]);
                for j in 0..3 {
                    b = add_o(b, mul_o(entry(p.at.r[i][j]), I::new(slo[j], shi[j])));
                }
                if !(b.lo.is_finite() && b.hi.is_finite() && b.lo >= wlo[i] && b.hi <= whi[i]) {
                    return None;
                }
            }
            return Some(Reach { lo: wlo, hi: whi, whole: true, stopped: false });
        }
        match self.doc.g.nodes[f as usize] {
            Node::Tag(_, a) => self.placed_reach(a, depth + 1),
            Node::Bin(BinOp::Max, a, b) => self.placed_reach(a, depth + 1).or_else(|| self.placed_reach(b, depth + 1)),
            _ => None,
        }
    }

    pub(super) fn flat(&self, f: u32) -> bool {
        self.plane && !self.doc.g.value_depends_on(f, |v| v == Var::Z)
    }

    fn slab(&mut self, f: u32) -> Option<u32> {
        self.flat(f).then(|| crate::services::profile_slab(&mut self.doc.g, f))
    }

    pub fn in_plane<R>(&mut self, run: impl FnOnce(&mut Self) -> R) -> R {
        let kept = std::mem::take(&mut self.answers);
        self.plane = true;
        let out = run(self);
        self.plane = false;
        self.answers = kept;
        out
    }

    pub(crate) fn param_ways(&mut self, f: u32, ks: &[u32]) -> Vec<Option<i8>> {
        let key = (f, ks.to_vec());
        if let Some(w) = self.ways.get(&key) {
            return w.clone();
        }
        let tape = Tape::new(&self.doc.g, f);
        let w: Vec<Option<i8>> = ks.iter().map(|&k| tape.param_way(k)).collect();
        self.ways.insert(key, w.clone());
        w
    }

    pub(crate) fn param_ways_batch(&mut self, items: &[(u32, Vec<u32>)]) {
        use rayon::prelude::*;
        if reached() {
            return;
        }
        let mut todo: Vec<(u32, Vec<u32>)> = items.iter().filter(|k| !self.ways.contains_key(*k)).cloned().collect();
        todo.sort_unstable();
        todo.dedup();
        if todo.is_empty() {
            return;
        }
        let g = &self.doc.g;
        let found: Vec<((u32, Vec<u32>), Vec<Option<i8>>)> = todo
            .into_par_iter()
            .filter_map(|(f, ks)| {
                if reached() {
                    return None;
                }
                let tape = Tape::new(g, f);
                let w = ks.iter().map(|&k| tape.param_way(k)).collect();
                Some(((f, ks), w))
            })
            .collect();
        self.ways.extend(found);
    }

    pub(crate) fn subst(&mut self, f: u32, map: &[(Var, u32)]) -> u32 {
        let key = (f, map.to_vec());
        if let Some(&n) = self.substs.get(&key) {
            return n;
        }
        let n = self.doc.g.subst(f, map);
        self.substs.insert(key, n);
        n
    }

    fn uncached<T>(doc: &Doc, ctx: &Ctx, inputs: &mut HashMap<u32, Vec<u32>>, fs: &[u32], cache: &HashMap<(u32, Scope), T>) -> Vec<(u32, Scope)> {
        let mut todo: Vec<_> = fs.iter().map(|&f| (f, Scope::of(ctx, Self::inputs_of(doc, inputs, f)))).filter(|k| !cache.contains_key(k)).collect();
        todo.sort_unstable_by_key(|k| k.0);
        todo.dedup_by_key(|k| k.0);
        todo
    }

    pub fn reach_all(&mut self, fs: &[u32]) {
        use rayon::prelude::*;
        if ink_kernel::stop::reached() {
            return;
        }
        let todo = Self::uncached(&self.doc, &self.ctx, &mut self.inputs, fs, &self.answers.reaches);
        let slabs: Vec<Option<u32>> = todo.iter().map(|k| self.slab(k.0)).collect();
        let (g, window, ctx) = (&self.doc.g, self.doc.domain(), &self.ctx);
        // Different instance names often describe the same field. Compare the
        // complete numerical questions only within this batch, as surveys do.
        enum Field {
            Plane(u32),
            Solid(Arc<Tape>),
        }
        let asks: Option<Vec<_>> = todo
            .par_iter()
            .zip(&slabs)
            .map(|(k, slab)| {
                if reached() {
                    return None;
                }
                if let Some(s) = slab {
                    return Some((Field::Plane(*s), None));
                }
                let t = Arc::new(Tape::new(g, k.0));
                let key = if !ctx.p_spans.is_empty() || ctx.t_span.is_some() { None } else { crate::cache::region_key(crate::code(), "extent", &[&t], ctx, window, |_| {}).0 };
                Some((Field::Solid(t), key))
            })
            .collect();
        let Some(asks) = asks else { return };
        let found = crate::cache::once_per_key_weighted(
            &asks.iter().map(|a| a.1).collect::<Vec<_>>(),
            |i| match &asks[i].0 {
                Field::Solid(t) => t.len(),
                Field::Plane(_) => 0,
            },
            |i| match &asks[i].0 {
                Field::Solid(t) => crate::reach_of(t, window, ctx),
                Field::Plane(s) => crate::plane_reach(g, window, *s, ctx),
            },
        );
        if !reached() {
            self.answers.reaches.extend(todo.into_iter().zip(found).filter(|(_, r)| !r.stopped));
        }
    }

    pub(crate) fn reach_ahead(&mut self, at: &Ctx, f: u32) -> Option<(u32, Scope)> {
        let key = (f, Scope::of(at, Self::inputs_of(&self.doc, &mut self.inputs, f)));
        (!self.answers.reaches.contains_key(&key)).then_some(key)
    }

    pub(crate) fn reach_search(&self, at: &Ctx, f: u32) -> ReachSearch {
        ReachSearch { tape: Arc::new(Tape::new(&self.doc.g, f)), window: self.doc.domain(), at: at.clone() }
    }

    pub(crate) fn found_ahead(&mut self, key: (u32, Scope), r: Reach) {
        if !r.stopped && !reached() {
            self.ahead = Some((key, r));
        }
    }

    pub(crate) fn seed_reach(&mut self, f: u32, r: Reach) {
        if self.plane {
            return;
        }
        let key = (f, self.scope(&[f]));
        if !self.answers.reaches.contains_key(&key) {
            self.found_ahead(key, r);
        }
    }

    pub fn bounds_all(&mut self, fs: &[u32]) {
        use rayon::prelude::*;
        self.reach_all(fs);
        if ink_kernel::stop::reached() {
            return;
        }
        let todo = Self::uncached(&self.doc, &self.ctx, &mut self.inputs, fs, &self.answers.boxes);
        let limit = Limit::current();
        // Add clips to the graph in order. Once the graph is read-only,
        // each tape can be compiled alongside its bounds key.
        let clips: Vec<_> = todo
            .iter()
            .take_while(|_| !limit.reached())
            .map(|k| {
                let r = self.reach(k.0);
                (self.clip_to(k.0, r), r)
            })
            .collect();
        let (g, ctx, tapes) = (&self.doc.g, &self.ctx, &self.answers.tapes);
        let asked: Option<Vec<_>> = todo
            .par_iter()
            .zip(clips)
            .map(|(k, (clip, r))| {
                if limit.reached() {
                    return None;
                }
                let t = tapes.get(k).cloned().unwrap_or_else(|| Arc::new(Tape::new(g, clip)));
                let key = if r.stopped { None } else { crate::cache::region_key(crate::code(), "bounds", &[&t], ctx, (r.lo, r.hi), |_| {}).0 };
                Some((t, r, key))
            })
            .collect();
        let Some(asked) = asked else { return };
        let keys: Vec<_> = asked.iter().map(|a| a.2).collect();
        let found = crate::cache::once_per_key_weighted(
            &keys,
            |i| asked[i].0.len(),
            |i| {
                let (t, r, _) = &asked[i];
                if r.stopped { Err(Stopped) } else { ink_kernel::query::bounds_with_limit(t, ctx, r.lo, r.hi, limit) }
            },
        );
        if !reached() {
            for ((key, (t, _, _)), result) in todo.into_iter().zip(asked).zip(found) {
                if let Ok(b) = result {
                    self.answers.tapes.insert(key.clone(), t);
                    self.answers.boxes.insert(key, b);
                }
            }
        }
    }

    pub fn at_point<R>(&mut self, at: Ctx, f: impl FnOnce(&mut Self) -> R) -> R {
        let whole = std::mem::replace(&mut self.ctx, at);
        let kept = self.answers.clone();
        let scope = (self.unsolved.clone(), self.motion);
        let out = f(self);
        (self.ctx, self.answers) = (whole, kept);
        (self.unsolved, self.motion) = scope;
        out
    }

    pub(super) fn inputs_of<'a>(doc: &Doc, inputs: &'a mut HashMap<u32, Vec<u32>>, f: u32) -> &'a [u32] {
        inputs.entry(f).or_insert_with(|| {
            let mut reads: Vec<u32> = doc
                .g
                .reachable(&[f])
                .into_iter()
                .filter_map(|n| match doc.g.nodes[n as usize] {
                    Node::Var(Var::T) => Some(u32::MAX),
                    Node::Var(Var::Param(k)) => Some(k),
                    _ => None,
                })
                .collect();
            let params: Vec<usize> = reads.iter().filter(|&&k| k != u32::MAX).map(|&k| k as usize).collect();
            for i in doc.solves_under(&params) {
                let s = &doc.solves[i];
                reads.extend(s.reads.iter().map(|&k| k as u32));
                if s.on_t {
                    reads.push(u32::MAX);
                }
            }
            reads.sort_unstable();
            reads.dedup();
            reads
        })
    }

    pub(crate) fn scope(&mut self, fs: &[u32]) -> Scope {
        Self::scope_in(&self.doc, &mut self.inputs, &self.ctx, fs)
    }

    fn scope_in(doc: &Doc, inputs: &mut HashMap<u32, Vec<u32>>, ctx: &Ctx, fs: &[u32]) -> Scope {
        if let [f] = *fs {
            return Scope::of(ctx, Self::inputs_of(doc, inputs, f));
        }
        let mut reads = Vec::new();
        for &f in fs {
            reads.extend_from_slice(Self::inputs_of(doc, inputs, f));
        }
        reads.sort_unstable();
        reads.dedup();
        Scope::of(ctx, &reads)
    }

    pub fn whole(&mut self, f: u32) -> bool {
        self.reach(f).whole
    }

    pub fn clipped(&mut self, f: u32) -> Arc<Tape> {
        let r = self.reach(f);
        self.clipped_to(f, r)
    }

    pub(super) fn clipped_to(&mut self, f: u32, r: Reach) -> Arc<Tape> {
        let key = (f, self.scope(&[f]));
        if let Some(t) = self.answers.tapes.get(&key) {
            return t.clone();
        }
        let c = self.clip_to(f, r);
        let t = Arc::new(Tape::new(&self.doc.g, c));
        if !r.stopped && !reached() {
            self.answers.tapes.insert(key, t.clone());
        }
        t
    }

    pub(crate) fn clip_to(&mut self, f: u32, r: Reach) -> u32 {
        let z = if self.flat(f) { (f64::NEG_INFINITY, f64::INFINITY) } else { (r.lo[2], r.hi[2]) };
        self.doc.clip(f, [r.lo[0], r.lo[1], z.0], [r.hi[0], r.hi[1], z.1])
    }

    pub fn bounds(&mut self, f: u32) -> Option<Bounds> {
        let reach = self.reach(f);
        self.bounds_in(f, reach).unwrap_or_else(|_| Some((reach.lo, reach.hi, max_extent(reach.lo, reach.hi))))
    }

    pub fn bounds_checked(&mut self, f: u32) -> Result<Option<Bounds>, Stopped> {
        let reach = self.reach(f);
        self.bounds_in(f, reach)
    }

    pub(super) fn bounds_in(&mut self, f: u32, reach: Reach) -> Result<Option<Bounds>, Stopped> {
        if reach.stopped {
            return Err(Stopped);
        }
        let key = (f, self.scope(&[f]));
        if let Some(b) = self.answers.boxes.get(&key) {
            return Ok(*b);
        }
        let limit = Limit::current();
        let t = self.clipped_to(f, reach);
        let b = ink_kernel::query::bounds_with_limit(&t, &self.ctx, reach.lo, reach.hi, limit)?;
        if !reached() {
            self.answers.boxes.insert(key, b);
        }
        Ok(b)
    }
}

pub(crate) struct ReachSearch {
    tape: Arc<Tape>,
    window: (V3, V3),
    at: Ctx,
}

impl ReachSearch {
    pub(crate) fn run(&self) -> Reach {
        crate::reach_of(&self.tape, self.window, &self.at)
    }
}
