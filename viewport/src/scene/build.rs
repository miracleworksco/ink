use super::blob::BuiltBody;
use super::pack::{Slices, encode_surf, local_tree, ops_blob, pack_slices};
use super::{Anchor, Body, Built, COMPACT, Dump, MOST_PLACED, REFUSED, Scene, TLAS_DEPTH};
use crate::ink_open::cache::Key;
use ink_core::hash::MixHash;
use rayon::prelude::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

impl BuiltBody {
    /// Intern only within a body, so adding a part never changes another's
    /// packed representation. Keep the compact shader records and pack
    /// overlapping runs of surface indices once, on a miss.
    pub(super) fn pack(b: &Built, d: &Dump, body: &Body) -> Self {
        let mut surf = Vec::new();
        let mut surfaces = HashMap::with_hasher(MixHash::default());
        let mut local = HashMap::with_hasher(MixHash::default());
        let mut surface = |r: u32| {
            *local.entry(r).or_insert_with(|| {
                let (kind, words, len) = encode_surf(&b.surf_f64, r);
                *surfaces.entry((kind, words)).or_insert_with(|| {
                    let off = surf.len() as u32;
                    surf.extend_from_slice(&words[..len]);
                    kind << 30 | off
                })
            })
        };
        let mut slices = Slices::default();
        let mut slice_ids = HashMap::with_hasher(MixHash::default());
        let mut ops = Vec::new();
        let mut offsets = Vec::new();
        let mut blobs = HashMap::with_hasher(MixHash::default());
        let mut progs = Vec::new();
        let mut records = HashMap::with_hasher(MixHash::default());
        let mut programs = Vec::with_capacity(b.progs.len());
        let mut fix = Vec::new();
        for &p in &b.progs {
            let w = p[0];
            let n = (w & 63) as usize;
            let table = w & 256 != 0;
            let mut rec = p;
            let len = if w == REFUSED {
                4
            } else {
                if !table {
                    let blob = ops_blob(&d.ops, p[1], n as u32);
                    rec[1] = *blobs.entry(blob).or_insert_with(|| {
                        let off = ops.len() as u32;
                        offsets.push(off);
                        ops.extend_from_slice(blob);
                        off
                    });
                } else if n <= 4 {
                    rec[0] |= (p[1] & 0xffff) << 16;
                    rec[1] = 0;
                }
                if n <= 2 {
                    let start = if table { 1 } else { 2 };
                    rec[start..].fill(0);
                    for j in 0..n {
                        rec[start + j] = surface(p[2 + j]);
                    }
                    if table { 1 + n } else { 4 }
                } else {
                    let start = p[2] as usize;
                    let refs: Vec<_> = b.aidx[start..start + n].iter().copied().map(&mut surface).collect();
                    let sid = *slice_ids.entry(refs).or_insert_with_key(|refs| {
                        let id = slices.len();
                        slices.push(refs);
                        id as u32
                    });
                    let pos = if table && n <= 4 { 1 } else { 2 };
                    rec[pos..].fill(0);
                    rec[pos] = sid;
                    pos + 1
                }
            };
            programs.push(*records.entry(rec).or_insert_with(|| {
                let at = progs.len();
                progs.extend_from_slice(&rec[..len]);
                if n >= 3 {
                    fix.push(at + len - 1);
                }
                at as u32
            }));
        }
        let (aidx, starts) = pack_slices(&slices);
        for i in fix {
            progs[i] = starts[progs[i] as usize];
        }
        let (tree, nodes, placing) = local_tree(b, body, &programs);
        // Keep the portable ops for bundles and devices without register DAGs.
        // A body that cannot fit makes the entire scene use those original bytes.
        let mut reg64 = ops.clone();
        if !offsets.iter().all(|&off| ops[off as usize] == 255 || super::rewrite_ops_blob_reg64(&mut reg64, off as usize, ops.len())) {
            reg64.clear();
        }
        Self { tree, nodes, placing, progs, surf, aidx, ops, reg64, offsets, marched: b.marched, refused: b.refused }
    }

    fn relocate(&mut self, base: Bases, body: usize) -> Vec<(usize, u32)> {
        self.relocate_tree(base.tree as u32, base.prog as u32);
        let mut refused = Vec::new();
        let mut at = 0;
        while at < self.progs.len() {
            let p = &mut self.progs[at..];
            let w = p[0];
            let n = (w & 63) as usize;
            if w == REFUSED {
                refused.push((base.prog + at, body as u32));
                at += 4;
                continue;
            }
            let table = w & 256 != 0;
            if !table {
                p[1] += base.ops as u32;
            }
            let pos = if table && n <= 4 { 1 } else { 2 };
            if n <= 2 {
                for r in &mut p[pos..pos + n] {
                    *r += base.surf as u32;
                }
                at += if table { 1 + n } else { 4 };
            } else {
                p[pos] += base.aidx as u32;
                at += pos + 1;
            }
        }
        for r in &mut self.aidx {
            *r += base.surf as u32;
        }
        for off in &mut self.offsets {
            *off += base.ops as u32;
        }
        refused
    }
}

#[derive(Clone, Copy, Default)]
struct Bases {
    tree: usize,
    prog: usize,
    surf: usize,
    aidx: usize,
    ops: usize,
}

/// A scene's bodies packed for the GPU, each once with its index, and which each other is the same as.
pub(crate) struct Ready {
    built: Vec<(usize, BuiltBody)>,
    dup_of: Vec<Option<usize>>,
    dir: Option<PathBuf>,
}

/// The bodies of one `source` and one box only once: the first of each, and which first each other is.
fn shared<T: std::hash::Hash + Eq>(bodies: &[Body], source: impl Fn(usize) -> Option<T>) -> (Vec<usize>, Vec<Option<usize>>) {
    let (mut firsts, mut unique, mut dup_of) = (HashMap::new(), Vec::new(), vec![None; bodies.len()]);
    for (k, body) in bodies.iter().enumerate() {
        if let Some(source) = source(k) {
            match firsts.entry((source, body.lo.map(f32::to_bits), body.hi.map(f32::to_bits))) {
                std::collections::hash_map::Entry::Occupied(first) => {
                    dup_of[k] = Some(*first.get());
                    continue;
                }
                std::collections::hash_map::Entry::Vacant(v) => _ = v.insert(k),
            }
        }
        unique.push(k);
    }
    (unique, dup_of)
}

impl Scene {
    pub fn build(d: &Dump, stores: &[Option<&Dump>], anchor: Anchor) -> Result<Scene, String> {
        let mut s = Self::pack_cached(d, stores, anchor, None)?;
        s.place_current();
        Ok(s)
    }

    /// Pack the geometry. Place it once, after any formula windows have been added.
    pub(crate) fn pack_cached(d: &Dump, stores: &[Option<&Dump>], anchor: Anchor, cache: Option<(&Path, &[Option<Key>])>) -> Result<Scene, String> {
        assert_eq!(stores.len(), d.bodies.len(), "a store or none for every body");
        let sources: Vec<(&Dump, Body)> = stores
            .iter()
            .zip(&d.bodies)
            .map(|(s, &body)| match s {
                None => (d, body),
                Some(s) => (*s, Body { start: 0, count: s.cells.len() as u32, full: 0, lo: body.lo, hi: body.hi }),
            })
            .collect();
        // Bodies that share the exact same fitted `Dump` pointer (e.g., identical catalog parts
        // imported under multiple subassemblies) and bounds are packed once.
        let (mut unique, dup_of) = shared(&d.bodies, |k| stores[k].map(|s| s as *const Dump));
        // Start the largest reads first, then put bodies back in source order.
        // A work-stealing split by index can leave the largest until last.
        unique.sort_unstable_by_key(|&k| std::cmp::Reverse(sources[k].1.count));
        let dir = cache.map(|(p, _)| p);
        let built = unique
            .into_iter()
            .par_bridge()
            .map(|k| {
                let (src, body) = sources[k];
                BuiltBody::get(dir, src, &body, anchor, true, cache.and_then(|(_, keys)| stores[k].and(keys[k]))).map(|b| (k, b))
            })
            .collect::<Result<_, _>>()?;
        Self::pack_ready(d, Ready { built, dup_of, dir: dir.map(Path::to_owned) })
    }

    /// The bodies of `d` as a scene before packed them, where `dir` still has every one: each fitted body by its fit's key,
    /// the digest of what that is (`Dump::geometry_key`) and its boxes, so with no fit read. None too where `stop` is set.
    pub(crate) fn ready(d: &Dump, dir: &Path, fits: &[Option<(Key, Key, u32)>], anchor: Anchor, stop: &AtomicBool) -> Option<Ready> {
        let (unique, dup_of) = shared(&d.bodies, |k| fits[k].map(|(fit, ..)| fit));
        let built = unique
            .into_par_iter()
            .map(|k| {
                let body = &d.bodies[k];
                let b = match fits[k] {
                    _ if stop.load(Ordering::Relaxed) => None,
                    Some((_, digest, 1..)) => BuiltBody::kept(dir, d, body, anchor, digest),
                    // (Of a fit of no boxes nothing is drawn, as of a body with none.)
                    _ => BuiltBody::get(None, d, body, anchor, true, None).ok(),
                };
                b.map(|b| (k, b))
            })
            .collect::<Option<_>>()?;
        Some(Ready { built, dup_of, dir: Some(dir.to_owned()) })
    }

    /// As `pack_cached`, with the packed bodies at hand.
    pub(crate) fn pack_ready(d: &Dump, Ready { mut built, dup_of, dir }: Ready) -> Result<Scene, String> {
        let mut s = Scene {
            reg64: None,
            gpu_dir: dir,
            tree: Vec::new(),
            meta: Vec::new(),
            meta_aidx: 0,
            meta_ops: 0,
            marched: 0,
            fitted_refused: Vec::new(),
            cell: d.cell,
            surf: Vec::new(),
            inst: Vec::new(),
            to_body: Vec::new(),
            xf: d.instances.iter().map(|i| i.xf).collect(),
            tlas: Vec::new(),
            lo: d.lo,
            hi: d.hi,
            boxes: 0,
            refused: 0,
            placing: Vec::with_capacity(d.bodies.len()),
            inst_body: d.instances.iter().map(|i| i.body).collect(),
            piece_of: vec![None; d.instances.len()],
            hung: Default::default(),
            moves: Vec::new(),
            turns: Vec::new(),
            bounds: Vec::new(),
            shown: (0..d.bodies.len() as u32).collect(),
            moving: None,
            moment_at: 0,
            grids_at: 0,
            fence_at: 0,
            interp: Err("no formulas".into()),
            interp_text: Default::default(),
            moment: Vec::new(),
            time: f64::NAN,
            notes: Vec::new(),
            patch_ops: Vec::new(),
        };
        if s.xf.len() > MOST_PLACED {
            return Err(format!("{} placed bodies: more than the {MOST_PLACED} a tree of {TLAS_DEPTH} levels holds (scene.rs TLAS_DEPTH)", s.xf.len()));
        }
        built.sort_unstable_by_key(|&(k, _)| k);
        // ops addresses are bytes from the beginning of the shared offset table.
        let table: usize = built.iter().map(|(_, b)| b.offsets.len()).sum();
        let mut total = Bases { ops: table * 4, ..Default::default() };
        let bases: Vec<_> = built
            .iter()
            .map(|(_, b)| {
                let base = total;
                total.tree += b.tree.len();
                total.prog += b.progs.len();
                total.surf += b.surf.len();
                total.aidx += b.aidx.len();
                total.ops += b.ops.len();
                base
            })
            .collect();
        if total.prog >= 1 << 28 || total.tree >= COMPACT as usize || total.surf >= 1 << 30 || total.ops > u32::MAX as usize || total.prog + total.aidx > u32::MAX as usize {
            return Err("packed scene exceeds the GPU address space".into());
        }
        s.meta_aidx = total.prog as u32;
        s.meta_ops = (total.prog + total.aidx) as u32;
        s.meta = vec![0; s.meta_ops as usize + total.ops.div_ceil(4) + 1];
        s.tree = vec![0; total.tree];
        s.surf = vec![0.; total.surf];
        // Split output once. Each worker owns its section of each buffer,
        // including the byte-aligned (not necessarily word-aligned) ops.
        let (mut progs, rest) = s.meta.split_at_mut(total.prog);
        let (mut aidx, rest) = rest.split_at_mut(total.aidx);
        let (mut offsets, rest) = rest.split_at_mut(table);
        let mut ops = bytemuck::cast_slice_mut::<u32, u8>(rest);
        let mut tree = s.tree.as_mut_slice();
        let mut surf = s.surf.as_mut_slice();
        let mut jobs = Vec::with_capacity(built.len());
        if table > 0 && built.iter().all(|(_, b)| b.ops.len() == b.reg64.len()) {
            s.reg64 = Some(((s.meta_ops as usize + table) * 4, vec![0; total.ops - table * 4]));
        }
        let mut registers = s.reg64.as_mut().map(|(_, bytes)| bytes.as_mut_slice());
        let mut input = built.into_iter().zip(bases);
        for (k, dup) in dup_of.into_iter().enumerate() {
            if let Some(j) = dup {
                s.placing.push(s.placing[j]);
                continue;
            }
            let ((_, mut b), base) = input.next().unwrap();
            let mut place = b.placing;
            place.root += base.tree as u32;
            s.placing.push(place);
            s.boxes += place.boxes;
            s.marched += b.marched;
            s.refused += b.refused;
            let dst_tree = tree.split_off_mut(..b.tree.len()).unwrap();
            let dst_surf = surf.split_off_mut(..b.surf.len()).unwrap();
            let dst_progs = progs.split_off_mut(..b.progs.len()).unwrap();
            let dst_aidx = aidx.split_off_mut(..b.aidx.len()).unwrap();
            let dst_offsets = offsets.split_off_mut(..b.offsets.len()).unwrap();
            let dst_ops = ops.split_off_mut(..b.ops.len()).unwrap();
            let dst_reg64 = registers.as_mut().map(|r| r.split_off_mut(..b.ops.len()).unwrap());
            let weight = b.tree.len() + b.progs.len() + b.surf.len() + b.aidx.len();
            jobs.push((weight, move || {
                let refused = b.relocate(base, k);
                dst_tree.copy_from_slice(&b.tree);
                dst_surf.copy_from_slice(bytemuck::cast_slice(&b.surf));
                dst_progs.copy_from_slice(&b.progs);
                dst_aidx.copy_from_slice(&b.aidx);
                dst_offsets.copy_from_slice(&b.offsets);
                dst_ops.copy_from_slice(&b.ops);
                if let Some(dst) = dst_reg64 {
                    dst.copy_from_slice(&b.reg64);
                }
                refused
            }));
        }
        jobs.sort_unstable_by_key(|&(weight, _)| std::cmp::Reverse(weight));
        s.fitted_refused = jobs.into_iter().par_bridge().flat_map_iter(|(_, run)| run()).collect();
        s.fitted_refused.sort_unstable();
        Ok(s)
    }
}
