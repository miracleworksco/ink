use super::blob::BuiltBody;
use super::body::build_body;
use super::pack::{encode_surf, ops_blob, relocated_compact};
use super::{Anchor, Body, Built, COMPILED, Cell, Dump, Fast, GeoPatch, MOST_PLACED, Placing, Program, REFUSED, Scene};
use bytemuck::Zeroable;
use rayon::prelude::*;
use std::collections::HashMap;

/// A scene's words may grow by patches to this share of them before it is built again whole (the
/// bodies a patch built again are kept too: words no box reads).
const MOST_PATCHED: f64 = 0.25;

/// Bodies (each built from its store, in its box) as words to append at word `tail` of `s`'s words
/// (`[meta | tree | surf]`): `[progs | aidx | ops | tree | surf]`, each reference in them to its
/// section as the shader reads it (a leaf's program from word 0, a surface from the surf section,
/// ...). Returns the patch and each body's placing.
fn patch_words(bodies: &[(&Built, &Dump, Body)], s: &Scene, tail: usize) -> Result<(GeoPatch, Vec<Placing>), String> {
    // A record's word that names a surface, an aidx slice or an ops blob of the patch: moved to
    // its section once the sections are laid out.
    enum To {
        Surf,
        Aidx,
        Ops,
    }
    let mut surf: Vec<u32> = Vec::new();
    let mut surf_at: HashMap<(u32, [u32; 16]), u32> = HashMap::new();
    let mut ops: Vec<u8> = Vec::new();
    let mut ops_at: HashMap<&[u8], u32> = HashMap::new();
    let mut blobs = Vec::new();
    let mut aidx: Vec<u32> = Vec::new();
    let mut aidx_at: HashMap<Vec<u32>, u32> = HashMap::new();
    let mut progs: Vec<u32> = Vec::new();
    let mut prog_at: HashMap<Vec<u32>, u32> = HashMap::new();
    let mut moves: Vec<(usize, To)> = Vec::new();
    let mut maps: Vec<Vec<u32>> = Vec::with_capacity(bodies.len());
    for &(b, d, _) in bodies {
        let mut surface = |r: u32| -> u32 {
            let (kind, words, len) = encode_surf(&b.surf_f64, r);
            let off = *surf_at.entry((kind, words)).or_insert_with(|| {
                surf.extend_from_slice(&words[..len]);
                (surf.len() - len) as u32
            });
            kind << 30 | off
        };
        let mut map = Vec::with_capacity(b.progs.len());
        for p in &b.progs {
            if p[0] == REFUSED {
                return Err("a refused box in a body patched".into());
            }
            let (n, tabled) = (p[0] & 63, p[0] & 256 != 0);
            let mut blob = || -> u32 {
                let blob = ops_blob(&d.ops, p[1], n);
                *ops_at.entry(blob).or_insert_with(|| {
                    if blob[0] == 254 {
                        blobs.push(ops.len() as u32);
                    }
                    ops.extend_from_slice(blob);
                    (ops.len() - blob.len()) as u32
                })
            };
            // The record `build` makes, but an ops blob always by its offset (the ops table holds
            // only the scene's own), and each word naming the patch's own surfaces, slice or blob.
            let (rec, to): (Vec<u32>, Vec<(usize, To)>) = if n <= 2 {
                let refs = (0..n as usize).map(|j| surface(p[2 + j]));
                if tabled {
                    let rec: Vec<u32> = [p[0] | (p[1] & 0xffff) << 16].into_iter().chain(refs).collect();
                    (rec, (1..=n as usize).map(|i| (i, To::Surf)).collect())
                } else {
                    let mut rec = vec![p[0], blob(), 0, 0];
                    for (j, r) in refs.enumerate() {
                        rec[2 + j] = r;
                    }
                    (rec, [(1, To::Ops)].into_iter().chain((2..2 + n as usize).map(|i| (i, To::Surf))).collect())
                }
            } else {
                let slice: Vec<u32> = b.aidx[p[2] as usize..(p[2] + n) as usize].iter().map(|&r| surface(r)).collect();
                let at = *aidx_at.entry(slice).or_insert_with_key(|slice| {
                    aidx.extend_from_slice(slice);
                    (aidx.len() - slice.len()) as u32
                });
                match (tabled, n <= 4) {
                    (true, true) => (vec![p[0] | (p[1] & 0xffff) << 16, at], vec![(1, To::Aidx)]),
                    (true, false) => (vec![p[0], p[1], at], vec![(2, To::Aidx)]),
                    (false, _) => (vec![p[0], blob(), at], vec![(1, To::Ops), (2, To::Aidx)]),
                }
            };
            let at = *prog_at.entry(rec).or_insert_with_key(|rec| {
                moves.extend(to.into_iter().map(|(i, t)| (progs.len() + i, t)));
                progs.extend_from_slice(rec);
                (progs.len() - rec.len()) as u32
            });
            map.push(at);
        }
        maps.push(map);
    }
    if !ops.is_empty() {
        ops.resize(ops.len().div_ceil(4) * 4 + 4, 0);
    }
    let aidx_at = tail + progs.len();
    let ops_at = aidx_at + aidx.len();
    let tree_at = ops_at + ops.len() / 4;
    if tree_at >= 1 << 28 {
        return Err(format!("{tree_at} program words: more than a leaf's 28 bits"));
    }
    let mut tree: Vec<u32> = Vec::new();
    let mut dedup: HashMap<u64, (u32, u8), Fast> = HashMap::with_hasher(Fast);
    let placings: Vec<Placing> = bodies
        .iter()
        .zip(&maps)
        .map(|(&(b, _, body), map)| relocated_compact(b, &mut tree, (tree_at - s.meta.len()) as u32, &mut dedup, |i| tail as u32 + map[i as usize], (body.lo, body.hi)))
        .collect();
    let surf_from = tree_at + tree.len() - (s.meta.len() + s.tree.len());
    if surf_from + surf.len() >= 1 << 30 {
        return Err("more surface numbers than a reference's 30 bits".into());
    }
    let surf_from = surf_from as u32;
    let moved = |r: u32| (r & 0xc000_0000) | ((r & 0x3fff_ffff) + surf_from);
    let (aidx_from, ops_from) = ((aidx_at - s.meta_aidx as usize) as u32, ((ops_at - s.meta_ops as usize) * 4) as u32);
    for (i, to) in moves {
        progs[i] = match to {
            To::Surf => moved(progs[i]),
            To::Aidx => progs[i] + aidx_from,
            To::Ops => progs[i] + ops_from,
        };
    }
    let mut words = progs;
    words.extend(aidx.iter().map(|&r| moved(r)));
    words.extend(ops.as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes(*c)));
    words.extend_from_slice(&tree);
    words.extend_from_slice(&surf);
    Ok((GeoPatch { at: tail as u32, words, ops: blobs.into_iter().map(|b| ops_from + b).collect() }, placings))
}

impl Scene {
    /// This scene, for `d` and `stores` (as `build` takes them), whose bodies differ from those it
    /// was built from in `changed` alone, each of them boxes alone (fitted, none refused, no paint:
    /// ink_open `BodyKeys`): those bodies built again and their words appended after all the
    /// scene's words, the instances and bounds `d`'s. Err, the scene as it was, where they do not fit.
    pub fn patch(&mut self, d: &Dump, stores: &[Option<&Dump>], changed: &[usize], anchor: Anchor) -> Result<GeoPatch, String> {
        if stores.len() != d.bodies.len() || d.bodies.len() != self.shown.len() {
            return Err(format!("{} bodies, the scene's {}", d.bodies.len(), self.shown.len()));
        }
        if d.instances.len() > MOST_PLACED {
            return Err(format!("{} placed bodies: more than {MOST_PLACED}", d.instances.len()));
        }
        // Bodies alike (one store, one box) built once, as `build` does.
        let mut first: HashMap<(*const Dump, [u32; 3], [u32; 3]), usize> = HashMap::new();
        let mut uniq: Vec<(usize, Body)> = Vec::new();
        let mut of = Vec::with_capacity(changed.len());
        for &k in changed {
            let (Some(store), Some(body)) = (stores.get(k).copied().flatten(), d.bodies.get(k)) else {
                return Err(format!("body {k}: not fitted"));
            };
            let at = *first.entry((store as *const Dump, body.lo.map(f32::to_bits), body.hi.map(f32::to_bits))).or_insert_with(|| {
                uniq.push((k, Body { start: 0, count: store.cells.len() as u32, full: 0, lo: body.lo, hi: body.hi }));
                uniq.len() - 1
            });
            of.push(at);
        }
        let built: Vec<Built> = uniq.par_iter().map(|(k, body)| build_body(stores[*k].unwrap(), body, anchor)).collect::<Result<_, _>>()?;
        if let Some(b) = built.iter().find(|b| b.marched > 0 || b.refused > 0) {
            return Err(format!("a changed body with {} refused boxes", b.marched + b.refused));
        }
        let tail = self.meta.len() + self.tree.len() + self.surf.len();
        let bodies: Vec<_> = built.iter().zip(&uniq).map(|(b, &(k, body))| (b, stores[k].unwrap(), body)).collect();
        let (patch, placings) = patch_words(&bodies, self, tail)?;
        let grown = tail + patch.words.len();
        if !patch.words.is_empty() && (grown >= (crate::frame::GEO_BANK0_MAX_WORDS as usize).min(1 << 28) || patch.words.len() as f64 > MOST_PATCHED * tail as f64) {
            return Err(format!("{} words patched onto {tail}", patch.words.len()));
        }
        // Boxes no body before reads any more are no longer the scene's.
        let mut gone: HashMap<u32, usize> = changed.iter().map(|&k| (self.placing[k].root, self.placing[k].boxes)).collect();
        let mut is_changed = vec![false; self.placing.len()];
        for &k in changed {
            is_changed[k] = true;
        }
        for (p, _) in self.placing.iter().zip(&is_changed).filter(|(_, c)| !**c) {
            gone.remove(&p.root);
        }
        self.boxes = self.boxes.saturating_sub(gone.values().sum()) + built.iter().map(|b| b.boxes).sum::<usize>();
        for (&k, &at) in changed.iter().zip(&of) {
            self.placing[k] = placings[at];
        }
        self.surf.reserve_exact(patch.words.len());
        self.surf.extend(patch.words.iter().map(|&w| f32::from_bits(w)));
        self.patch_ops.extend_from_slice(&patch.ops);
        (self.lo, self.hi, self.cell) = (d.lo, d.hi, d.cell);
        self.inst_body = d.instances.iter().map(|i| i.body).collect();
        self.place(&d.instances.iter().map(|i| i.xf).collect::<Vec<_>>());
        Ok(patch)
    }

    pub fn add_shapes(&mut self, shapes: crate::shapes::Shapes, anchor: Anchor) -> Result<(), String> {
        let mut parts = Vec::new();
        let mut first = 0u32;
        let mut records = Vec::new();
        let mut sets: Vec<(Vec<Vec<u32>>, usize)> = Vec::new();
        let mut set_of: Vec<(usize, usize, u32)> = Vec::new();
        let mut fitted_sets: HashMap<u32, usize> = HashMap::new();
        for p in shapes.parts.into_iter() {
            let indexed = p.formula.indexed().then(|| {
                sets.push((p.sets, p.formula.pieces().1.len()));
                sets.len() - 1
            });
            let in_set = |k: usize, id: u32| sets.last().and_then(|s| s.0.get(id as usize)).is_none_or(|w| crate::compiled::piece_in(w, k));
            if p.body as usize >= self.shown.len() {
                return Err(format!("{}: body {} of a model of {} bodies (a shapes file of another model?)", p.name, p.body, self.shown.len()));
            }
            let most = p.own.iter().chain([&p.formula]).map(|f| f.space_steps()).max().unwrap_or(0);
            if most > crate::shapes::MOST_STEPS {
                return Err(format!("{}: a formula of {most} steps that read space, over the {} a box's record can charge for", p.name, crate::shapes::MOST_STEPS));
            }
            if p.windows.is_empty() {
                let own = p.own.len() as u32;
                if let Some(i) = indexed {
                    fitted_sets.insert(p.body, i);
                }
                parts.push(crate::shapes::MovingPart { body: p.body, bodies: Vec::new(), formula: p.formula, name: p.name, paint: p.paint, own: p.own, first });
                first += 1 + own;
                continue;
            }
            let mut bodies = Vec::with_capacity(p.windows.len());
            let cell = self.cell;
            let built: Vec<BuiltBody> = p
                .windows
                .par_iter()
                .zip(&p.named)
                .map(|(boxes, named)| {
                    let key = |i: usize| match named.get(i).copied().unwrap_or(0) {
                        0 => (0, boxes[i].3),
                        j => (j, u32::MAX),
                    };
                    let mut which: HashMap<(u32, u32), u32> = HashMap::new();
                    for i in 0..boxes.len() {
                        let n = which.len() as u32;
                        which.entry(key(i)).or_insert(n);
                    }
                    let d = Dump {
                        lo: p.lo,
                        hi: p.hi,
                        cell,
                        compiled: which.iter().map(|(&f, &j)| (j, f)).collect(),
                        bodies: vec![Body { start: 0, count: boxes.len() as u32, full: 0, lo: p.lo, hi: p.hi }],
                        cells: boxes.iter().enumerate().map(|(i, &(lo, hi, l, _))| Cell { lo, hi, program: which[&key(i)], lipschitz: l }).collect(),
                        programs: vec![Program::zeroed(); which.len()],
                        ..Dump::default()
                    };
                    BuiltBody::get(self.gpu_dir.as_deref(), &d, &d.bodies[0], anchor, p.windows.len() <= 1, None).map_err(|e| format!("{}: {e}", p.name))
                })
                .collect::<Result<_, _>>()?;
            let mut steps: HashMap<(u32, u32), usize> = HashMap::new();
            for mut b in built {
                let base_word = self.meta.len() as u32;
                if base_word as usize + b.progs.len() >= 1 << 28 {
                    return Err(format!("{}: program words exceed a leaf's 28 bits", p.name));
                }
                if self.tree.len() + b.tree.len() >= super::COMPACT as usize {
                    return Err(format!("{}: tree exceeds 1G words", p.name));
                }
                b.relocate_tree(self.tree.len() as u32, base_word);
                self.tree.extend_from_slice(&b.tree);
                for r in b.progs.as_chunks::<4>().0 {
                    debug_assert!(r[0] == REFUSED && r[1] & COMPILED != 0);
                    let f = first + (r[1] & !COMPILED);
                    let by_set = indexed.filter(|_| f == first && r[2] != u32::MAX);
                    let n = *steps.entry((f, r[2])).or_insert_with(|| match by_set {
                        Some(_) => p.formula.steps_in(&|k| in_set(k, r[2])),
                        None if f == first => p.formula.steps(r[2]),
                        None => p.own[(f - first - 1) as usize].steps(r[2]),
                    }) as u32;
                    if let Some(i) = by_set {
                        set_of.push((self.meta.len(), i, r[2]));
                    }
                    records.push(self.meta.len());
                    self.meta.extend_from_slice(&[REFUSED | crate::shapes::steps_code(n as usize) << 16, COMPILED | f, r[2], r[3]]);
                }
                self.marched += b.marched;
                self.boxes += b.placing.boxes;
                self.placing.push(b.placing);
                bodies.push(self.placing.len() as u32 - 1);
            }
            if let Some(&full) = bodies.iter().find(|&&b| !self.placing[b as usize].empty) {
                let a = self.placing[full as usize];
                for &b in &bodies {
                    let q = &mut self.placing[b as usize];
                    if q.empty {
                        *q = Placing { root: q.root, boxes: q.boxes, ..a };
                    }
                }
            }
            let a = self.placing[bodies[0] as usize];
            for &b in &bodies[1..] {
                let q = self.placing[b as usize];
                if q.n != a.n || q.unit != a.unit || q.anchor != a.anchor || q.la != a.la || q.depth != a.depth {
                    return Err(format!("{}: a window of time whose boxes are not in its first window's units", p.name));
                }
            }
            let own = p.own.len() as u32;
            parts.push(crate::shapes::MovingPart { body: p.body, bodies, formula: p.formula, name: p.name, paint: p.paint, own: p.own, first });
            first += 1 + own;
        }
        for &(r, body) in &self.fitted_refused {
            let p = parts.iter().find(|p| p.body == body && p.bodies.is_empty()).ok_or_else(|| format!("body {body}: refused boxes and no formula to march them with"))?;
            let (j, pieces) = (self.meta[r + 1] & !COMPILED, self.meta[r + 2]);
            let f = match j {
                0 => &p.formula,
                j => p.own.get(j as usize - 1).ok_or_else(|| format!("{}: a refused box names formula {j} of {}", p.name, p.own.len()))?,
            };
            let pieces = if j == 0 { pieces } else { u32::MAX };
            self.meta[r + 2] = pieces;
            let by_set = fitted_sets.get(&body).copied().filter(|_| j == 0 && pieces != u32::MAX);
            let n = match by_set {
                Some(i) => {
                    set_of.push((r, i, pieces));
                    f.steps_in(&|k| sets[i].0.get(pieces as usize).is_none_or(|w| crate::compiled::piece_in(w, k)))
                }
                None => f.steps(pieces),
            };
            self.meta[r] = REFUSED | crate::shapes::steps_code(n) << 16;
            self.meta[r + 1] = COMPILED | (p.first + j);
            records.push(r);
        }
        let mut boxed = vec![false; first as usize];
        for &r in &records {
            boxed[(self.meta[r + 1] & !COMPILED) as usize] = true;
        }
        let m = crate::shapes::Moving { t0: shapes.t0, t1: shapes.t1, parts, grids: shapes.grids, boxed };
        let mut placed: HashMap<(usize, u32), u32> = HashMap::new();
        let mut held: HashMap<usize, (usize, usize)> = HashMap::new();
        for &(r, i, id) in &set_of {
            let words = sets[i].1.div_ceil(32).max(1);
            let at = match sets[i].0.get(id as usize) {
                None => u32::MAX,
                Some(w) => *placed.entry((i, id)).or_insert_with(|| {
                    let at = self.meta.len() as u32;
                    self.meta.extend((0..words).map(|k| w.get(k).copied().unwrap_or(0)));
                    at
                }),
            };
            self.meta[r + 2] = at;
            if at != u32::MAX {
                held.insert(r, (at as usize, words));
            }
        }
        self.moment_at = self.meta.len() as u32;
        let words = m.moment_words();
        self.meta.resize(self.meta.len() + words.max(1), 0);
        let fence_at = self.meta.len() as u32;
        self.meta.push(0);
        let grids_at = self.meta.len() as u32;
        self.meta.extend(crate::grids::words(&m.grids, grids_at));
        let table_at = self.meta.len() as u32;
        self.interp = crate::interp::table_cached(&m, table_at, self.moment_at, grids_at, &mut self.notes, self.gpu_dir.as_deref()).and_then(|w| {
            let mut runs = HashMap::new();
            let mut steps = Vec::with_capacity(records.len());
            for &r in &records {
                let (k, pieces) = (self.meta[r + 1] & !COMPILED, self.meta[r + 2]);
                let set = held.get(&r).map(|&(at, n)| &self.meta[at..at + n]);
                let n = *runs.entry((k, pieces)).or_insert_with(|| crate::interp::runs_in_set(&w, table_at, k, pieces, set));
                let n = n.max(crate::shapes::steps_of(self.meta[r] >> 16));
                if n > crate::shapes::MOST_STEPS {
                    return Err(format!("a box runs {n} of the interpreter's instructions at a point, over the {} its record can charge for", crate::shapes::MOST_STEPS));
                }
                steps.push(crate::shapes::steps_code(n));
            }
            for (&r, n) in records.iter().zip(steps) {
                self.meta[r] = REFUSED | n << 16;
            }
            self.interp_text = crate::interp::Text::of(&w, table_at, None);
            self.meta.extend(w);
            Ok(())
        });
        if let Err(e) = &self.interp {
            self.notes.push(format!("formulas made shader code, not interpreted: {e}"));
        }
        (self.grids_at, self.fence_at) = (grids_at, fence_at);
        let t0 = m.t0;
        for p in &m.parts {
            if let Some(&b) = p.bodies.first() {
                self.shown[p.body as usize] = b;
            }
        }
        for body in m.deforming() {
            self.placing[body as usize].deforming = true;
        }
        self.moving = Some(std::sync::Arc::new(m));
        self.place(&self.xf.clone());
        self.set_time(t0);
        Ok(())
    }

    pub fn changing_wgsl(&self) -> String {
        match &self.moving {
            Some(m) => m.wgsl(self.moment_at, self.grids_at, self.fence_at),
            None => crate::shapes::none(),
        }
    }

    pub fn set_time(&mut self, t: f64) -> bool {
        let Some(m) = &self.moving else {
            return false;
        };
        let t = t.clamp(m.t0, m.t1);
        self.time = t;
        let mut changed = false;
        for (k, p) in m.parts.iter().enumerate() {
            if p.bodies.is_empty() {
                continue;
            }
            let w = p.bodies[m.window(k, t)];
            if self.shown[p.body as usize] != w {
                self.shown[p.body as usize] = w;
                changed = true;
            }
        }
        self.moment = m.moment(t);
        let at = self.moment_at as usize;
        if self.meta.len() >= at + self.moment.len() {
            self.meta[at..at + self.moment.len()].copy_from_slice(&self.moment);
        }
        if changed {
            for (g, &body) in self.inst.iter_mut().zip(&self.inst_body) {
                g.root = self.placing[self.shown[body as usize] as usize].root;
            }
        }
        changed
    }
}
