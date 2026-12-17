//! The collapse loop: rounds of disjoint half-edge collapses, each proposed
//! and checked (`check`), then batch-checked against paint sides and the field,
//! and applied.

mod check;

use super::planes::add_plane;
use super::{Candidate, DEAD, Field, NONE, Plan, Proposal, State, centroid, ids, midpoint, passes_flat, probe};
use check::{ProposeScratch, TrackScratch};
use ink_core::V3;
use ink_core::v3::normal;
use rayon::prelude::*;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const TAKEN: u64 = 0;

/// What the collapse loop keeps between rounds.
struct Live {
    cand: Vec<Option<Candidate>>,
    active: Vec<u32>,
    is_active: Vec<bool>,
    /// Refused collapses: the field's verdict stands while u's triangles do,
    /// a tracked vertex's until u's neighbourhood changes.
    off_surface: Vec<Vec<u32>>,
    off_track: Vec<Vec<u32>>,
    probe_pts: Vec<V3>,
    probe_counts: Vec<usize>,
}

impl State<'_> {
    pub(super) fn run(&mut self, tol: f64, field: Option<Field>) {
        if self.grain == usize::MAX {
            self.run_seq(tol, field);
        } else {
            self.run_par(tol, field);
        }
    }

    /// The loop's start, with every vertex that has triangles dirty.
    fn live(&self) -> (Live, Vec<u32>) {
        let nv = self.pos.len();
        let live = Live {
            cand: vec![None; nv],
            active: Vec::new(),
            is_active: vec![false; nv],
            off_surface: vec![Vec::new(); nv],
            off_track: vec![Vec::new(); nv],
            probe_pts: Vec::new(),
            probe_counts: Vec::new(),
        };
        (live, (0..nv as u32).filter(|&u| !self.vt[u as usize].is_empty()).collect())
    }

    /// Each dirty vertex's candidate from its proposal: of a checked list, the
    /// first whose paint sides and field probes pass, the rest refused.
    fn settle(&mut self, dirty: &[u32], fresh: &mut Vec<Proposal>, field: Option<Field>, live: &mut Live) {
        self.filter_checked_sides(fresh);
        let mut verdicts = self.eval_checked_probes(fresh, field, &mut live.probe_pts, &mut live.probe_counts).into_iter();
        for (&u, p) in dirty.iter().zip(fresh.drain(..)) {
            let c = match p {
                Proposal::Shape(c) => c,
                Proposal::Checked(l) => {
                    let mut first = None;
                    let all = !l.is_empty();
                    for (c, _, _) in l {
                        match verdicts.next().unwrap() {
                            true => first = first.or(Some(c)),
                            false => live.off_surface[u as usize].push(c.v),
                        }
                    }
                    // Every collapse refused: the input already strays from the
                    // surface here and coarser only strays further.
                    if all && first.is_none() {
                        self.stays[u as usize] = true;
                    }
                    first
                }
            };
            live.cand[u as usize] = c;
            if c.is_some() && !live.is_active[u as usize] {
                live.is_active[u as usize] = true;
                live.active.push(u);
            }
        }
        let (cand, is_active) = (&live.cand, &mut live.is_active);
        live.active.retain(|&u| {
            let keep = cand[u as usize].is_some();
            is_active[u as usize] = keep;
            keep
        });
    }

    /// Single-threaded collapse loop used inside per-block `alone()` workers:
    /// identical deterministic collapse order to `run_par`, without atomic RMWs
    /// or per-round Rayon dispatch overhead.
    fn run_seq(&mut self, tol: f64, field: Option<Field>) {
        let (mut live, mut dirty) = self.live();
        let nv = self.pos.len();
        let mut slot: Vec<u64> = vec![u64::MAX; self.tris.len()];
        let mut mark: Vec<u32> = vec![0; nv];
        let mut touched: Vec<u32> = vec![0; nv];
        let mut gen_id: u32 = 0;
        let mut scratch = ProposeScratch::default();
        let mut fresh: Vec<Proposal> = Vec::new();
        let mut open_keys: Vec<(u32, u64)> = Vec::new();
        let mut won: Vec<u32> = Vec::new();
        let mut chosen: Vec<Candidate> = Vec::new();
        let mut plan_pool: Vec<Plan> = Vec::new();
        let mut planned: Vec<(Plan, (bool, bool))> = Vec::new();
        let mut tracked: Vec<(u32, u32)> = Vec::new();
        let mut plans: Vec<(Plan, bool)> = Vec::new();
        let mut changed: Vec<u32> = Vec::new();
        let mut next: Vec<u32> = Vec::new();
        let need_probes = field.is_some();

        while !dirty.is_empty() {
            fresh.reserve(dirty.len());
            for &u in &dirty {
                let refused = [live.off_surface[u as usize].as_slice(), live.off_track[u as usize].as_slice()];
                fresh.push(self.propose(u, tol, refused, need_probes, &mut scratch));
            }
            self.settle(&dirty, &mut fresh, field, &mut live);

            chosen.clear();
            open_keys.clear();
            open_keys.extend(live.active.iter().map(|&u| (u, live.cand[u as usize].unwrap().key())));
            let (vt, cand) = (&self.vt, &live.cand);
            let region = |u: u32| {
                let c = cand[u as usize].unwrap();
                vt[c.u as usize].iter().chain(&vt[c.v as usize]).copied()
            };
            for _ in 0..4 {
                for &(u, k) in &open_keys {
                    region(u).for_each(|t| {
                        if k < slot[t as usize] {
                            slot[t as usize] = k;
                        }
                    });
                }
                won.clear();
                won.extend(open_keys.iter().filter(|&&(u, k)| region(u).all(|t| slot[t as usize] == k)).map(|&(u, _)| u));
                for &u in &won {
                    region(u).for_each(|t| slot[t as usize] = TAKEN);
                }
                for &(u, _) in &open_keys {
                    region(u).for_each(|t| {
                        if slot[t as usize] != TAKEN {
                            slot[t as usize] = u64::MAX;
                        }
                    });
                }
                chosen.extend(won.iter().map(|&u| cand[u as usize].unwrap()));
                open_keys.retain(|&(u, _)| region(u).all(|t| slot[t as usize] != TAKEN));
                if open_keys.is_empty() {
                    break;
                }
            }
            for c in &chosen {
                region(c.u).for_each(|t| slot[t as usize] = u64::MAX);
            }
            if chosen.is_empty() {
                break;
            }

            planned.clear();
            for c in &chosen {
                let mut p = plan_pool.pop().unwrap_or_default();
                let valid = self.plan(c.u, c.v, &mut p);
                debug_assert!(valid, "a proposed collapse stays valid while its neighbourhood does");
                if valid {
                    let within = self.track(tol, &mut p, &mut scratch.track);
                    planned.push((p, (c.checked, within)));
                } else {
                    plan_pool.push(p);
                }
            }
            self.read_sides(&mut planned);
            tracked.clear();
            plans.clear();
            for (p, (checked, within)) in planned.drain(..) {
                if within {
                    plans.push((p, checked));
                } else {
                    tracked.push((p.u, p.v));
                    plan_pool.push(p);
                }
            }
            let surfaced = match field {
                Some(f) => self.refuse_seq(&mut plans, tol, f, &mut scratch.edges, &mut live.probe_pts, &mut live.probe_counts, &mut plan_pool),
                None => Vec::new(),
            };

            gen_id += 1;
            if gen_id == 0 {
                mark.fill(0);
                touched.fill(0);
                gen_id = 1;
            }
            changed.clear();
            for (p, _) in &plans {
                for &t in &self.vt[p.u as usize] {
                    for x in self.tris[t as usize] {
                        if touched[x as usize] != gen_id {
                            touched[x as usize] = gen_id;
                            changed.push(x);
                        }
                    }
                }
            }
            for (p, _) in plans.drain(..) {
                self.apply(&p);
                live.cand[p.u as usize] = None;
                plan_pool.push(p);
            }
            next.clear();
            for &w in &changed {
                live.off_surface[w as usize].clear();
                for &t in &self.vt[w as usize] {
                    for x in self.tris[t as usize] {
                        if mark[x as usize] != gen_id {
                            mark[x as usize] = gen_id;
                            next.push(x);
                        }
                    }
                }
            }
            for &w in &next {
                live.off_track[w as usize].clear();
            }
            for (map, refused) in [(&mut live.off_surface, &surfaced), (&mut live.off_track, &tracked)] {
                for &(u, v) in refused {
                    map[u as usize].push(v);
                    if mark[u as usize] != gen_id {
                        mark[u as usize] = gen_id;
                        next.push(u);
                    }
                }
            }
            std::mem::swap(&mut dirty, &mut next);
        }
    }

    fn run_par(&mut self, tol: f64, field: Option<Field>) {
        let (mut live, mut dirty) = self.live();
        let (nv, g) = (self.pos.len(), self.grain);
        let slot: Vec<AtomicU64> = (0..self.tris.len()).map(|_| AtomicU64::new(u64::MAX)).collect();
        let mark: Vec<AtomicBool> = (0..nv).map(|_| AtomicBool::new(false)).collect();
        let touched: Vec<AtomicBool> = (0..nv).map(|_| AtomicBool::new(false)).collect();
        let need_probes = field.is_some();

        while !dirty.is_empty() {
            let st = &*self;
            let (off_surface, off_track) = (&live.off_surface, &live.off_track);
            let mut fresh: Vec<Proposal> = dirty
                .par_iter()
                .with_min_len(g)
                .map_init(ProposeScratch::default, |scratch, &u| {
                    let refused = [off_surface[u as usize].as_slice(), off_track[u as usize].as_slice()];
                    st.propose(u, tol, refused, need_probes, scratch)
                })
                .collect();
            self.settle(&dirty, &mut fresh, field, &mut live);
            drop(fresh);

            // Choose collapses least on every triangle of their neighbourhood,
            // a few rounds, so the chosen ones are disjoint.
            let (st, cand) = (&*self, &live.cand);
            let region = |u: u32| {
                let c = cand[u as usize].unwrap();
                st.vt[c.u as usize].iter().chain(&st.vt[c.v as usize]).copied()
            };
            let mut chosen: Vec<Candidate> = Vec::new();
            let mut open = live.active.clone();
            for _ in 0..4 {
                open.par_iter().with_min_len(g).for_each(|&u| {
                    let k = cand[u as usize].unwrap().key();
                    region(u).for_each(|t| {
                        slot[t as usize].fetch_min(k, Ordering::Relaxed);
                    });
                });
                let won: Vec<u32> =
                    open.par_iter().with_min_len(g).copied().filter(|&u| region(u).all(|t| slot[t as usize].load(Ordering::Relaxed) == cand[u as usize].unwrap().key())).collect();
                won.par_iter().with_min_len(g).for_each(|&u| region(u).for_each(|t| slot[t as usize].store(TAKEN, Ordering::Relaxed)));
                open.par_iter().with_min_len(g).for_each(|&u| {
                    region(u).for_each(|t| {
                        let _ = slot[t as usize].try_update(Ordering::Relaxed, Ordering::Relaxed, |k| (k != TAKEN).then_some(u64::MAX));
                    });
                });
                chosen.extend(won.iter().map(|&u| cand[u as usize].unwrap()));
                open.retain(|&u| region(u).all(|t| slot[t as usize].load(Ordering::Relaxed) != TAKEN));
                if open.is_empty() {
                    break;
                }
            }
            chosen.par_iter().with_min_len(g).for_each(|c| region(c.u).for_each(|t| slot[t as usize].store(u64::MAX, Ordering::Relaxed)));
            if chosen.is_empty() {
                break;
            }
            let mut planned: Vec<(Plan, (bool, bool))> = chosen
                .par_iter()
                .with_min_len(g)
                .map_init(TrackScratch::default, |ts, c| {
                    let mut p = Plan::default();
                    let valid = st.plan(c.u, c.v, &mut p);
                    debug_assert!(valid, "a proposed collapse stays valid while its neighbourhood does");
                    valid.then(|| {
                        let within = st.track(tol, &mut p, ts);
                        (p, (c.checked, within))
                    })
                })
                .filter_map(|x| x)
                .collect();
            st.read_sides(&mut planned);
            let tracked: Vec<(u32, u32)> = planned.iter().filter(|p| !p.1.1).map(|p| (p.0.u, p.0.v)).collect();
            let mut plans: Vec<(Plan, bool)> = planned.into_iter().filter(|p| p.1.1).map(|p| (p.0, p.1.0)).collect();
            let surfaced = match field {
                Some(f) => self.refuse(&mut plans, tol, f),
                None => Vec::new(),
            };

            let st = &*self;
            let changed: Vec<u32> = plans
                .par_iter()
                .with_min_len(g)
                .flat_map_iter(|(p, _)| st.vt[p.u as usize].iter().flat_map(|&t| st.tris[t as usize]))
                .filter(|&x| !touched[x as usize].swap(true, Ordering::Relaxed))
                .collect();
            for (p, _) in &plans {
                self.apply(p);
                live.cand[p.u as usize] = None;
            }
            // A proposal reads its vertex's and neighbours' triangles: redo those
            // next to a change.
            let st = &*self;
            let fresh_mark = |x: u32| !mark[x as usize].swap(true, Ordering::Relaxed);
            let mut next: Vec<u32> =
                changed.par_iter().with_min_len(g).flat_map_iter(|&w| st.vt[w as usize].iter().flat_map(|&t| st.tris[t as usize])).filter(|&x| fresh_mark(x)).collect();
            for &w in &changed {
                live.off_surface[w as usize].clear();
            }
            for &w in &next {
                live.off_track[w as usize].clear();
            }
            for (map, refused) in [(&mut live.off_surface, &surfaced), (&mut live.off_track, &tracked)] {
                for &(u, v) in refused {
                    map[u as usize].push(v);
                    if fresh_mark(u) {
                        next.push(u);
                    }
                }
            }
            next.par_iter().with_min_len(g).for_each(|&w| mark[w as usize].store(false, Ordering::Relaxed));
            changed.par_iter().with_min_len(g).for_each(|&w| touched[w as usize].store(false, Ordering::Relaxed));
            dirty = next;
        }
    }

    fn filter_checked_sides(&self, fresh: &mut [Proposal]) {
        let Some(reads) = self.reads else { return };
        let mut all_sides: Vec<(V3, u32, u32)> = Vec::new();
        let mut spans: Vec<usize> = Vec::new();
        for p in fresh.iter() {
            if let Proposal::Checked(l) = p {
                for (_, _, s) in l {
                    all_sides.extend_from_slice(s);
                    spans.push(all_sides.len());
                }
            }
        }
        if all_sides.is_empty() {
            return;
        }
        let ok = reads(&all_sides);
        let (mut span_idx, mut from) = (0usize, 0usize);
        for p in fresh.iter_mut() {
            if let Proposal::Checked(l) = p {
                l.retain(|_| {
                    let to = spans[span_idx];
                    span_idx += 1;
                    let keep = ok[from..to].iter().all(|&k| k);
                    from = to;
                    keep
                });
            }
        }
    }

    fn eval_checked_probes(&self, fresh: &[Proposal], field: Option<Field>, pts: &mut Vec<V3>, counts: &mut Vec<usize>) -> Vec<bool> {
        pts.clear();
        counts.clear();
        for p in fresh {
            if let Proposal::Checked(l) = p {
                for (_, probes, _) in l {
                    counts.push(probes.len());
                    for &[a, b] in probes {
                        pts.push(a);
                        pts.push(b);
                    }
                }
            }
        }
        match field {
            Some(f) => passes_flat(f, pts, counts),
            None => vec![true; counts.len()],
        }
    }

    /// Probes at each new triangle's centroid and new edge's midpoint (where
    /// a long thin triangle strays most), in that order.
    fn each_probe(&self, p: &Plan, tol: f64, edges: &mut Vec<(u32, V3)>, mut at: impl FnMut([V3; 2])) {
        let pv = self.pos[p.v as usize];
        edges.clear();
        for &(_, t) in &p.rewrite {
            if t == DEAD {
                continue;
            }
            let c = self.tri(t);
            let n = normal(c);
            at(probe(centroid(c), n, tol));
            for x in t {
                if x == p.v {
                    continue;
                }
                match edges.iter_mut().find(|e| e.0 == x) {
                    Some(e) => {
                        e.1[0] += n[0];
                        e.1[1] += n[1];
                        e.1[2] += n[2];
                    }
                    None => edges.push((x, n)),
                }
            }
        }
        for &(x, n) in edges.iter() {
            at(probe(midpoint(pv, self.pos[x as usize]), n, tol));
        }
    }

    fn probes_in(&self, p: &Plan, tol: f64, edges: &mut Vec<(u32, V3)>) -> Vec<[V3; 2]> {
        let mut at = Vec::with_capacity(2 * p.rewrite.len());
        self.each_probe(p, tol, edges, |pr| at.push(pr));
        at
    }

    fn refuse_seq(
        &self,
        plans: &mut Vec<(Plan, bool)>,
        tol: f64,
        field: Field,
        edges: &mut Vec<(u32, V3)>,
        pts: &mut Vec<V3>,
        counts: &mut Vec<usize>,
        pool: &mut Vec<Plan>,
    ) -> Vec<(u32, u32)> {
        pts.clear();
        counts.clear();
        counts.reserve(plans.len());
        for (p, checked) in plans.iter() {
            let start = pts.len();
            if !*checked {
                self.each_probe(p, tol, edges, |[a, b]| {
                    pts.push(a);
                    pts.push(b);
                });
            }
            counts.push((pts.len() - start) / 2);
        }
        let ok = passes_flat(field, pts, counts);
        let mut refused = Vec::new();
        let mut out = 0;
        for i in 0..plans.len() {
            if ok[i] {
                if out != i {
                    plans.swap(out, i);
                }
                out += 1;
            } else {
                refused.push((plans[i].0.u, plans[i].0.v));
            }
        }
        pool.extend(plans.drain(out..).map(|(p, _)| p));
        refused
    }

    fn refuse(&self, plans: &mut Vec<(Plan, bool)>, tol: f64, field: Field) -> Vec<(u32, u32)> {
        let g = self.grain;
        let probes: Vec<Vec<[V3; 2]>> =
            plans.par_iter().with_min_len(g).map_init(Vec::new, |edges, (p, checked)| if *checked { Vec::new() } else { self.probes_in(p, tol, edges) }).collect();
        let mut pts = Vec::with_capacity(probes.iter().map(|v| 2 * v.len()).sum());
        let mut counts = Vec::with_capacity(probes.len());
        for p in &probes {
            counts.push(p.len());
            for &[a, b] in p {
                pts.push(a);
                pts.push(b);
            }
        }
        let ok = passes_flat(field, &pts, &counts);
        let mut refused = Vec::new();
        let mut keep = ok.into_iter();
        plans.retain(|(p, _)| {
            let k = keep.next().unwrap();
            if !k {
                refused.push((p.u, p.v));
            }
            k
        });
        refused
    }

    /// `reads_sides` of each plan its tracked vertices are within tol of, kept as whether it is within:
    /// every plan's probes read at once, where a read of one plan's few went through a block's tape a
    /// call (a painted lens: a tenth of its mesh's time).
    fn read_sides(&self, planned: &mut [(Plan, (bool, bool))]) {
        let Some(reads) = self.reads else { return };
        let (mut probes, mut ends) = (Vec::new(), Vec::with_capacity(planned.len()));
        for (p, (_, within)) in planned.iter() {
            if *within {
                probes.extend(self.side_probes(p));
            }
            ends.push(probes.len());
        }
        if probes.is_empty() {
            return;
        }
        let ok = reads(&probes);
        let mut from = 0;
        for ((_, (_, within)), &to) in planned.iter_mut().zip(&ends) {
            *within &= ok[from..to].iter().all(|&k| k);
            from = to;
        }
    }

    fn apply(&mut self, p: &Plan) {
        let (u, v) = (p.u as usize, p.v as usize);
        for &t in &self.vt[u] {
            self.head[t as usize] = NONE;
        }
        for &(t, tri) in &p.rewrite {
            if tri == DEAD {
                for w in self.tris[t as usize] {
                    if w != p.u {
                        self.vt[w as usize].retain(|&x| x != t);
                    }
                }
            } else {
                self.vt[v].push(t);
            }
            self.tris[t as usize] = tri;
        }
        self.vt[u].clear();
        for &(w, t, d) in &p.assign {
            self.owner[w as usize] = t;
            self.moved[w as usize] = d;
            self.next[w as usize] = self.head[t as usize];
            self.head[t as usize] = w;
        }
        let qu = self.quad[u];
        self.quad[v].add(&qu);
        let pu = self.vert_planes[u];
        for pid in ids(&pu) {
            add_plane(&mut self.vert_planes[v], pid, &self.planes, self.plane_eps);
        }
    }
}
