use super::{Built, COMPACT, KIND_PLANE, KIND_QUADRIC, KIND_ROOT, NODE, Placing};
use ink_core::hash::{Fx, MixHash};
use rayon::prelude::*;
use std::collections::HashMap;
use std::hash::Hasher;

/// A set of hashes that may say yes wrongly but never no wrongly: a bit each, small enough to stay
/// in cache, so the many lookups that miss skip the hash map.
struct Filter(Vec<u64>);

impl Filter {
    fn new(n: usize) -> Filter {
        Filter(vec![0; (n * 16).next_power_of_two().max(64) / 64])
    }
    fn at(&self, key: u64) -> (usize, u64) {
        ((key as usize / 64) & (self.0.len() - 1), 1 << (key & 63))
    }
    fn add(&mut self, key: u64) {
        let (w, bit) = self.at(key);
        self.0[w] |= bit;
    }
    fn may_hold(&self, key: u64) -> bool {
        let (w, bit) = self.at(key);
        self.0[w] & bit != 0
    }
}

/// Slices of words, end to end in one buffer.
#[derive(Default)]
pub(super) struct Slices {
    words: Vec<u32>,
    ends: Vec<u32>,
}

impl Slices {
    pub(super) fn len(&self) -> usize {
        self.ends.len()
    }
    pub(super) fn get(&self, i: usize) -> &[u32] {
        let start = if i == 0 { 0 } else { self.ends[i - 1] };
        &self.words[start as usize..self.ends[i] as usize]
    }
    pub(super) fn push(&mut self, s: &[u32]) {
        self.words.extend_from_slice(s);
        self.ends.push(self.words.len() as u32);
    }
}

pub(super) fn hash_words(tag: u32, words: &[u32]) -> u64 {
    let mut h = Fx::<true>::default();
    h.write_u32(tag);
    h.write_u32(words.len() as u32);
    for &w in words {
        h.write_u32(w);
    }
    h.finish()
}

/// Every slice, once, in one `aidx`, and where each starts in it. Longest first, a slice that lies in
/// an earlier chain (the first to hold it, at its first offset there) points into it, and the rest
/// start chains; then chains whose ends overlap by k = 8 down to 2 words are joined, greedily. Chains
/// go out in the order of the earliest slice in each, so offsets in `progs` stay monotonic and a
/// body's references stay together for gzip.
pub(super) fn pack_slices(slices: &Slices) -> (Vec<u32>, Vec<u32>) {
    const NONE: u32 = u32::MAX;
    let n = slices.len();
    if n == 0 {
        return (Vec::new(), Vec::new());
    }
    if n == 1 {
        return (slices.get(0).to_vec(), vec![0]);
    }
    let par = n >= 512;
    let mut order: Vec<usize> = (0..n).collect();
    if par {
        order.par_sort_unstable_by(|&a, &b| slices.get(b).len().cmp(&slices.get(a).len()).then_with(|| slices.get(a).cmp(slices.get(b))));
    } else {
        order.sort_unstable_by(|&a, &b| slices.get(b).len().cmp(&slices.get(a).len()).then_with(|| slices.get(a).cmp(slices.get(b))));
    }

    // Each slice's runs that are other slices, as (that slice, offset), by offset then length: every
    // run from one start hashed in a single rolling pass, on all threads.
    let seal = |mut f: Fx<true>, len: usize| {
        f.write_usize(len);
        f.finish()
    };
    let key_of = |i: usize| {
        let s = slices.get(i);
        let mut h = Fx::<true>::default();
        for &w in s {
            h.write_u32(w);
        }
        seal(h, s.len())
    };
    let keys: Vec<u64> = if par { (0..n).into_par_iter().map(key_of).collect() } else { (0..n).map(key_of).collect() };
    let longest = (0..n).map(|i| slices.get(i).len()).max().unwrap_or(0);
    let mut has_len = vec![false; longest + 1];
    let mut wanted: HashMap<u64, u32, MixHash> = HashMap::with_capacity_and_hasher(n, MixHash::default());
    let mut filter = Filter::new(n);
    for (i, &key) in keys.iter().enumerate() {
        has_len[slices.get(i).len()] = true;
        filter.add(key);
        wanted.entry(key).or_insert(i as u32);
    }
    drop(keys);
    let find_holds = |i: usize| {
        let refs = slices.get(i);
        let l = refs.len();
        let mut found = Vec::new();
        for a in 0..l.saturating_sub(2) {
            let mut h = Fx::<true>::default();
            for (run, &w) in refs[a..].iter().enumerate() {
                h.write_u32(w);
                let len = run + 1;
                if len < 3 || len == l || !has_len[len] {
                    continue;
                }
                let key = seal(h, len);
                if !filter.may_hold(key) {
                    continue;
                }
                if let Some(&q) = wanted.get(&key)
                    && slices.get(q as usize) == &refs[a..a + len]
                {
                    found.push((q, a as u32));
                }
            }
        }
        found
    };
    let holds: Vec<Vec<(u32, u32)>> = if par { (0..n).into_par_iter().map(find_holds).collect() } else { (0..n).map(find_holds).collect() };
    drop((wanted, filter));

    // Longest first, each slice not yet placed starts a chain, and claims the slices it holds that
    // are not yet placed, in the order of their offsets.
    let mut placed = vec![(NONE, 0u32); n];
    let mut seed: Vec<u32> = Vec::new();
    let mut earliest: Vec<u32> = Vec::new();
    for sid in order {
        let (c, _) = placed[sid];
        if c != NONE {
            earliest[c as usize] = earliest[c as usize].min(sid as u32);
            continue;
        }
        let c = seed.len() as u32;
        placed[sid] = (c, 0);
        for &(q, a) in &holds[sid] {
            if placed[q as usize].0 == NONE {
                placed[q as usize] = (c, a);
            }
        }
        seed.push(sid as u32);
        earliest.push(sid as u32);
    }
    drop(holds);

    // A chain is its first slice, until something is joined to its end: then `grown`, whole.
    let n_chains = seed.len();
    let mut grown: Vec<Vec<u32>> = vec![Vec::new(); n_chains];
    fn chain<'a>(slices: &'a Slices, seed: &[u32], grown: &'a [Vec<u32>], c: usize) -> &'a [u32] {
        if grown[c].is_empty() { slices.get(seed[c] as usize) } else { &grown[c] }
    }
    let mut alive = vec![true; n_chains];
    let mut parent: Vec<(u32, u32)> = (0..n_chains as u32).map(|c| (c, 0)).collect();
    // Chains by their first k words, sorted: each key's run is a stack (the highest chain on top),
    // `top` one past the candidate left on it, kept at the run's start once it is first taken from.
    // Each chain's last k words are found among them up front, on all threads; again once it grows.
    let par_chains = n_chains >= 512;
    let edge_key = |k: usize, words: &[u32]| (words.len() >= k).then(|| hash_words(k as u32, words));
    for k in (2..=8).rev() {
        let mut firsts: Vec<(u64, u32)> = if par_chains {
            (0..n_chains).into_par_iter().filter(|&c| alive[c]).filter_map(|c| Some((edge_key(k, chain(slices, &seed, &grown, c).get(..k)?)?, c as u32))).collect()
        } else {
            (0..n_chains).filter(|&c| alive[c]).filter_map(|c| Some((edge_key(k, chain(slices, &seed, &grown, c).get(..k)?)?, c as u32))).collect()
        };
        if par_chains {
            firsts.par_sort_unstable();
        } else {
            firsts.sort_unstable();
        }
        let run_of = |ch: &[u32]| -> u32 {
            let Some(key) = edge_key(k, &ch[ch.len().saturating_sub(k)..]) else {
                return NONE;
            };
            let run = firsts.partition_point(|e| e.0 < key);
            if firsts.get(run).is_some_and(|e| e.0 == key) { run as u32 } else { NONE }
        };
        let runs: Vec<u32> = if par_chains {
            (0..n_chains).into_par_iter().map(|c| if alive[c] { run_of(chain(slices, &seed, &grown, c)) } else { NONE }).collect()
        } else {
            (0..n_chains).map(|c| if alive[c] { run_of(chain(slices, &seed, &grown, c)) } else { NONE }).collect()
        };
        let mut top = vec![NONE; firsts.len()];
        for (i, mut run) in runs.into_iter().enumerate() {
            if !alive[i] {
                continue;
            }
            while run != NONE {
                let run_at = run as usize;
                if top[run_at] == NONE {
                    let key = firsts[run_at].0;
                    top[run_at] = (run_at + firsts[run_at..].partition_point(|e| e.0 == key)) as u32;
                }
                let ends = chain(slices, &seed, &grown, i);
                let clen = ends.len();
                let mut found = None;
                while top[run_at] as usize > run_at {
                    top[run_at] -= 1;
                    let c = firsts[top[run_at] as usize].1 as usize;
                    if alive[c] && c != i && ends[clen - k..] == chain(slices, &seed, &grown, c)[..k] {
                        found = Some(c);
                        break;
                    }
                }
                let Some(j) = found else {
                    break;
                };
                if grown[i].is_empty() {
                    grown[i] = slices.get(seed[i] as usize).to_vec();
                }
                let joined = std::mem::take(&mut grown[j]);
                let tail = if joined.is_empty() { &slices.get(seed[j] as usize)[k..] } else { &joined[k..] };
                grown[i].extend_from_slice(tail);
                earliest[i] = earliest[i].min(earliest[j]);
                alive[j] = false;
                parent[j] = (i as u32, (clen - k) as u32);
                run = run_of(&grown[i]);
            }
        }
    }

    let mut live: Vec<usize> = (0..n_chains).filter(|&c| alive[c]).collect();
    live.sort_unstable_by_key(|&c| earliest[c]);
    let mut aidx: Vec<u32> = Vec::with_capacity(slices.words.len());
    let mut base = vec![0u32; n_chains];
    for c in live {
        base[c] = aidx.len() as u32;
        aidx.extend_from_slice(chain(slices, &seed, &grown, c));
    }
    let at = |mut c: usize| -> u32 {
        let mut off = 0;
        while parent[c].0 as usize != c {
            off += parent[c].1;
            c = parent[c].0 as usize;
        }
        base[c] + off
    };
    let offs: Vec<u32> = placed.iter().map(|&(c, off)| at(c as usize) + off).collect();
    debug_assert!(
        offs.iter().enumerate().all(|(i, &off)| aidx.get(off as usize..off as usize + slices.get(i).len()) == Some(slices.get(i))),
        "every packed slice reads back whole"
    );
    (aidx, offs)
}

pub(super) fn append_tree(tree: &mut Vec<u32>, from: &[u32], leaf: impl Fn(u32) -> u32) -> u32 {
    let base = tree.len() as u32;
    tree.reserve(from.len());
    let mut i = 0;
    while i < from.len() {
        let held = (from[i].count_ones() + from[i + 1].count_ones()) as usize;
        tree.extend_from_slice(&from[i..i + 2]);
        for &w in &from[i + 2..i + 2 + held] {
            tree.push(if w & NODE != 0 { NODE | ((w & !NODE) + base) } else { leaf(w) });
        }
        i += 2 + held;
    }
    base
}

/// `src`'s nodes packed onto `dst`, alike nodes once; `dst` starts at word `base` of the tree.
/// The root is always written anew: no two bodies packed onto one `dst` share a root, as no two
/// `Scene::build` builds do (`Scene::patch` counts a root's boxes once: one body, or copies of it).
fn pack_tree(src: &[u32], dst: &mut Vec<u32>, base: u32, dedup: &mut HashMap<u64, (u32, u8), MixHash>, leaf: impl Fn(u32) -> u32, mut record: impl FnMut([u8; 2])) -> u32 {
    const OCT_MASKS: [u64; 8] = [
        0x0000_0000_0033_0033,
        0x0000_0000_00cc_00cc,
        0x0000_0000_3300_3300,
        0x0000_0000_cc00_cc00,
        0x0033_0033_0000_0000,
        0x00cc_00cc_0000_0000,
        0x3300_3300_0000_0000,
        0xcc00_cc00_0000_0000,
    ];
    if src.is_empty() {
        return 0;
    }
    let mut offs: Vec<u32> = Vec::new();
    let mut i = 0usize;
    while i < src.len() {
        offs.push(i as u32);
        let held = (src[i].count_ones() + src[i + 1].count_ones()) as usize;
        i += 2 + held;
    }
    let mut mapped: Vec<u32> = vec![0; src.len()];
    let mut kids = [0u32; 64];
    let mut slot_kid = [0u32; 64];
    let mut buf = [0u32; 67];
    for &old in offs.iter().rev() {
        let pos = old as usize;
        let mlo = src[pos];
        let mhi = src[pos + 1];
        let mask: u64 = mlo as u64 | (mhi as u64) << 32;
        let pc = mask.count_ones() as usize;
        for (k, &w) in src[pos + 2..pos + 2 + pc].iter().enumerate() {
            kids[k] = if w & NODE != 0 { mapped[(w & !NODE) as usize] } else { leaf(w) };
        }
        buf[0] = mlo;
        buf[1] = mhi;
        let (buf_len, header) = if pc > 2 && kids[1..pc].iter().all(|&x| x == kids[0]) {
            buf[2] = 256;
            buf[3] = kids[0];
            (4, 3)
        } else {
            let mut m = mask;
            let mut idx = 0usize;
            while m != 0 {
                let b = m.trailing_zeros() as usize;
                slot_kid[b] = kids[idx];
                idx += 1;
                m &= m - 1;
            }
            // Candidate 1: partial-octant collapse (any 2x2x2 octant with >= 2 occupied slots sharing one child).
            let mut oct_mask = 0u32;
            let mut oct_kids = [0u32; 8];
            let mut n_oct = 0usize;
            let mut collapsed = 0u64;
            for (o, &om) in OCT_MASKS.iter().enumerate() {
                let sub = mask & om;
                if sub.count_ones() >= 2 {
                    let mut om_bits = sub;
                    let first_b = om_bits.trailing_zeros() as usize;
                    let k0 = slot_kid[first_b];
                    om_bits &= om_bits - 1;
                    let mut same = true;
                    while om_bits != 0 {
                        let b = om_bits.trailing_zeros() as usize;
                        if slot_kid[b] != k0 {
                            same = false;
                            break;
                        }
                        om_bits &= om_bits - 1;
                    }
                    if same {
                        oct_mask |= 1u32 << o;
                        oct_kids[n_oct] = k0;
                        n_oct += 1;
                        collapsed |= sub;
                    }
                }
            }
            let oct_len = if oct_mask != 0 { 3 + n_oct + (mask & !collapsed).count_ones() as usize } else { usize::MAX };

            // Candidate 2: node-local palette (<= 16 unique children, 1/2/4-bit packed per occupied slot).
            let mut pal = [0u32; 16];
            let mut pal_n = 0usize;
            let mut pal_ok = pc > 3;
            let mut kid_pi = [0u8; 64];
            if pal_ok {
                for (i, &w) in kids[..pc].iter().enumerate() {
                    if let Some(pos) = pal[..pal_n].iter().position(|&x| x == w) {
                        kid_pi[i] = pos as u8;
                    } else if pal_n < 16 {
                        kid_pi[i] = pal_n as u8;
                        pal[pal_n] = w;
                        pal_n += 1;
                    } else {
                        pal_ok = false;
                        break;
                    }
                }
            }
            let (pal_mode, pal_idx_w, pal_len) = if pal_ok && pal_n >= 2 {
                let (mode, per_w) = if pal_n <= 2 {
                    (1u32, 32usize)
                } else if pal_n <= 4 {
                    (2u32, 16usize)
                } else {
                    (3u32, 8usize)
                };
                let idx_w = pc.div_ceil(per_w);
                (mode, idx_w, 3 + idx_w + pal_n)
            } else {
                (0u32, 0usize, usize::MAX)
            };

            let norm_len = 2 + pc;
            if pal_len < oct_len && pal_len < norm_len {
                // Sort palette ascending so child pointers are monotonic for gzip and canonical.
                let mut pairs = [(0u32, 0u8); 16];
                for j in 0..pal_n {
                    pairs[j] = (pal[j], j as u8);
                }
                pairs[..pal_n].sort_unstable_by_key(|p| p.0);
                let mut remap = [0u8; 16];
                for (new_i, &(v, old_i)) in pairs[..pal_n].iter().enumerate() {
                    pal[new_i] = v;
                    remap[old_i as usize] = new_i as u8;
                }
                for pi in &mut kid_pi[..pc] {
                    *pi = remap[*pi as usize];
                }
                let bits = 1u32 << (pal_mode - 1);
                let per_w = 32usize >> (pal_mode - 1);
                buf[2] = (pal_mode << 9) | (pal_idx_w as u32);
                for w in &mut buf[3..3 + pal_idx_w] {
                    *w = 0;
                }
                for (i, &pi) in kid_pi[..pc].iter().enumerate() {
                    buf[3 + i / per_w] |= (pi as u32) << ((i % per_w) as u32 * bits);
                }
                buf[3 + pal_idx_w..3 + pal_idx_w + pal_n].copy_from_slice(&pal[..pal_n]);
                (pal_len, 3 + pal_idx_w)
            } else if oct_len < norm_len {
                buf[2] = oct_mask;
                let mut len = 3usize;
                buf[len..len + n_oct].copy_from_slice(&oct_kids[..n_oct]);
                len += n_oct;
                let mut rem = mask & !collapsed;
                while rem != 0 {
                    let b = rem.trailing_zeros() as usize;
                    buf[len] = slot_kid[b];
                    len += 1;
                    rem &= rem - 1;
                }
                (len, 3)
            } else {
                buf[2..2 + pc].copy_from_slice(&kids[..pc]);
                (norm_len, 2)
            }
        };
        let compact = header != 2;
        let key = hash_words(compact as u32, &buf[..buf_len]);
        let flag = if compact { NODE | COMPACT } else { NODE };
        // A node whose words match the first one written under its hash reuses it; on a hash
        // collision it is written again and the first keeps the entry.
        let prev = dedup.get(&key).copied();
        let alike = |&(ptr, len): &(u32, u8)| {
            let at = ((ptr & 0x3fff_ffff) - base) as usize;
            ((ptr & COMPACT) != 0) == compact && len as usize == buf_len && dst[at..at + buf_len] == buf[..buf_len]
        };
        let ptr = match prev {
            Some(p) if old != 0 && alike(&p) => p.0,
            _ => {
                let off = base + dst.len() as u32;
                assert!(off < COMPACT, "tree exceeds 1G words");
                record([header as u8, (buf_len - header) as u8]);
                dst.extend_from_slice(&buf[..buf_len]);
                if prev.is_none() {
                    dedup.insert(key, (flag | off, buf_len as u8));
                }
                flag | off
            }
        };
        mapped[old as usize] = ptr;
    }
    mapped[0] & !NODE
}

/// Each emitted node ends in the child pointers to rebase. Its mask, mode and
/// palette indices must stay untouched, even when they look like pointers.
pub(super) fn local_tree(b: &Built, body: &super::Body, programs: &[u32]) -> (Vec<u32>, Vec<[u8; 2]>, Placing) {
    let mut tree = Vec::new();
    let mut nodes = Vec::new();
    let root = pack_tree(&b.tree, &mut tree, 0, &mut HashMap::default(), |w| (w & 0xf000_0000) | programs[(w & 0x0fff_ffff) as usize], |node| nodes.push(node));
    (tree, nodes, placing(b, (body.lo, body.hi), root))
}

pub(super) fn relocated_compact(
    b: &Built,
    tree: &mut Vec<u32>,
    base: u32,
    dedup: &mut HashMap<u64, (u32, u8), MixHash>,
    prog_map: impl Fn(u32) -> u32,
    bounds: ([f32; 3], [f32; 3]),
) -> Placing {
    let root = pack_tree(&b.tree, tree, base, dedup, |w| (w & 0xf000_0000) | prog_map(w & 0x0fff_ffff), |_| {});
    placing(b, bounds, root)
}

fn placing(b: &Built, bounds: ([f32; 3], [f32; 3]), root: u32) -> Placing {
    Placing {
        n: [b.n[0] as f32, b.n[1] as f32, b.n[2] as f32, b.pad],
        anchor: [b.anchor[0], b.anchor[1], b.anchor[2], 0.0],
        lo: b.lo,
        unit: b.unit,
        root,
        depth: b.depth,
        la: b.la,
        empty: b.boxes == 0,
        deforming: false,
        bounds,
        boxes: b.boxes,
    }
}

fn canon_f32(v: f32) -> u32 {
    let u = v.to_bits();
    if (u & 0x7fff_ffff) == 0 { 0 } else { u }
}

fn encode_unit_coeffs(src: &[f64], inv: f64, tmp: &mut [u32; 16]) -> usize {
    let shift = src.len() as u32;
    let (mut nz, mut um, mut us, mut n) = (0u32, 0u32, 0u32, 1usize);
    for (i, &val) in src.iter().enumerate() {
        let u = canon_f32((val * inv) as f32);
        if u == 0 {
            continue;
        }
        if u == 1.0f32.to_bits() {
            um |= 1u32 << i;
        } else if u == (-1.0f32).to_bits() {
            um |= 1u32 << i;
            us |= 1u32 << i;
        } else {
            nz |= 1u32 << i;
            tmp[n] = u;
            n += 1;
        }
    }
    tmp[0] = nz | (um << shift) | (us << (2 * shift));
    n
}

/// Each source surface starts at least four numbers after the previous one (a plane).
/// Look it up directly within its body, sharing equal encodings across bodies too.
#[derive(Default)]
pub(super) struct Surfaces {
    pub words: Vec<u32>,
    at: HashMap<u64, (u32, u32), MixHash>,
}

impl Surfaces {
    pub fn of<'a>(&'a mut self, b: &'a Built) -> impl FnMut(u32) -> u32 + 'a {
        let mut local = vec![u32::MAX; b.surf_f64.len() / 4];
        move |r| {
            let slot = &mut local[(r & 0x3fff_ffff) as usize / 4];
            if *slot == u32::MAX {
                let (kind, words, len) = encode_surf(&b.surf_f64, r);
                *slot = self.intern(kind, &words[..len]);
            }
            *slot
        }
    }

    // Keep one copy of the coefficients, in the output. Resolve even a hash
    // collision by the full encoding, including its kind.
    fn intern(&mut self, kind: u32, words: &[u32]) -> u32 {
        use std::collections::hash_map::Entry;
        let mut key = hash_words(kind, words);
        loop {
            match self.at.entry(key) {
                Entry::Occupied(entry) => {
                    let &(saved, len) = entry.get();
                    let off = (saved & 0x3fff_ffff) as usize;
                    if saved >> 30 == kind && len as usize == words.len() && &self.words[off..off + words.len()] == words {
                        return saved;
                    }
                    key = key.wrapping_add(1);
                }
                Entry::Vacant(entry) => {
                    let saved = kind << 30 | self.words.len() as u32;
                    self.words.extend_from_slice(words);
                    entry.insert((saved, words.len() as u32));
                    return saved;
                }
            }
        }
    }
}

/// A surface's numbers as the shader reads them (shader.wgsl `along_unit_plane`, ...): a plane's or
/// quadric's over its largest, with a mask of which are nonzero and which are +-1 (those not
/// written), a root's and a fold's as they are.
pub(super) fn encode_surf(b_surf: &[f64], r: u32) -> (u32, [u32; 16], usize) {
    let kind = r >> 30;
    let off = (r & 0x3fff_ffff) as usize;
    let mut tmp = [0u32; 16];
    let len = match kind {
        KIND_PLANE | KIND_QUADRIC => {
            // (A plane over its largest linear term, a quadric over its largest square or product.)
            let (len, from) = if kind == KIND_PLANE { (4, 1) } else { (10, 4) };
            let c = &b_surf[off..off + len];
            let s = c[from..].iter().fold(0.0f64, |m, &v| m.max(v.abs()));
            encode_unit_coeffs(c, if s > 0.0 { 1.0 / s } else { 1.0 }, &mut tmp)
        }
        KIND_ROOT => {
            let mut mask = if b_surf[off] < 0.0 { 1u32 << 14 } else { 0 };
            let mut n = 1usize;
            for i in 0..14 {
                let u = canon_f32(b_surf[off + 1 + i] as f32);
                if u != 0 {
                    mask |= 1u32 << i;
                    tmp[n] = u;
                    n += 1;
                }
            }
            tmp[0] = mask;
            n
        }
        _ => {
            for i in 0..15 {
                tmp[i] = canon_f32(b_surf[off + i] as f32);
            }
            15
        }
    };
    (kind, tmp, len)
}

/// The bytes of a box's and/or/not tree at `off` in `ops` (a table of `n_atoms` atoms' signs, or a
/// list of steps).
pub(super) fn ops_blob(ops: &[u8], off: u32, n_atoms: u32) -> &[u8] {
    let start = off as usize;
    let len = if ops[start] == 255 { 1 + (1usize << n_atoms).div_ceil(8) } else { 2 + 3 * ops[start + 1] as usize };
    &ops[start..start + len]
}
