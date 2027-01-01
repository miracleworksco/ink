use super::body::{build_body_aligned, build_body_shared};
use super::pack::{Slices, hash_words, pack_slices};
use super::tlas::{refit, tlas, tree_cost};
use super::*;
use ink_core::hash::MixHash;
use std::collections::HashMap;

/// The packing as it was first written (one hash map entry for every run of every chain), which
/// `pack_slices` must match word for word.
fn pack_slices_as_first_written(unique_slices: &[Vec<u32>]) -> (Vec<u32>, Vec<u32>) {
    let hash_u32s = hash_words;
    let mut slice_order: Vec<usize> = (0..unique_slices.len()).collect();
    slice_order.sort_by(|&a, &b| unique_slices[b].len().cmp(&unique_slices[a].len()).then_with(|| unique_slices[a].cmp(&unique_slices[b])));
    let mut slice_offs = vec![0u32; unique_slices.len()];
    let mut sub_index: HashMap<u64, (usize, u32, u8), MixHash> = HashMap::default();
    let mut chains: Vec<Vec<u32>> = Vec::new();
    let mut chain_first_sid: Vec<usize> = Vec::new();
    let mut slice_in_chain: Vec<(usize, u32)> = vec![(0, 0); unique_slices.len()];
    let mut sub_slices: Vec<(usize, usize, u32)> = Vec::new();
    for sid in slice_order {
        let refs = &unique_slices[sid];
        let key = hash_u32s(0, refs);
        if let Some(&(cid, prev_off, prev_len)) = sub_index.get(&key)
            && prev_len as usize == refs.len()
            && &chains[cid][prev_off as usize..prev_off as usize + refs.len()] == refs.as_slice()
        {
            chain_first_sid[cid] = chain_first_sid[cid].min(sid);
            sub_slices.push((sid, cid, prev_off));
            continue;
        }
        let cid = chains.len();
        chains.push(refs.clone());
        chain_first_sid.push(sid);
        slice_in_chain[sid] = (cid, 0);
        let l = refs.len();
        for a in 0..l {
            for b in a + 3..=l {
                sub_index.entry(hash_u32s(0, &refs[a..b])).or_insert((cid, a as u32, (b - a) as u8));
            }
        }
    }
    let n_chains = chains.len();
    let mut alive = vec![true; n_chains];
    let mut chain_parent: Vec<(usize, u32)> = (0..n_chains).map(|i| (i, 0)).collect();
    for k in (2..=8).rev() {
        let mut pref_map: HashMap<u64, Vec<usize>, MixHash> = HashMap::default();
        for (i, ch) in chains.iter().enumerate() {
            if alive[i] && ch.len() >= k {
                pref_map.entry(hash_u32s(k as u32, &ch[..k])).or_default().push(i);
            }
        }
        for i in 0..n_chains {
            if !alive[i] {
                continue;
            }
            loop {
                let clen = chains[i].len();
                if clen < k {
                    break;
                }
                let Some(cands) = pref_map.get_mut(&hash_u32s(k as u32, &chains[i][clen - k..])) else {
                    break;
                };
                let mut found = None;
                while let Some(c) = cands.pop() {
                    if alive[c] && c != i && chains[c].len() >= k && chains[i][clen - k..] == chains[c][..k] {
                        found = Some(c);
                        break;
                    }
                }
                let Some(j) = found else {
                    break;
                };
                let tail = chains[j][k..].to_vec();
                chains[i].extend_from_slice(&tail);
                chain_first_sid[i] = chain_first_sid[i].min(chain_first_sid[j]);
                alive[j] = false;
                chain_parent[j] = (i, (clen - k) as u32);
            }
        }
    }
    let mut live_order: Vec<usize> = (0..n_chains).filter(|&i| alive[i]).collect();
    live_order.sort_unstable_by_key(|&i| chain_first_sid[i]);
    let mut aidx_all: Vec<u32> = Vec::new();
    let mut chain_base = vec![0u32; n_chains];
    for i in live_order {
        chain_base[i] = aidx_all.len() as u32;
        aidx_all.extend_from_slice(&chains[i]);
    }
    let resolve_chain = |mut cid: usize| -> u32 {
        let mut off = 0u32;
        while chain_parent[cid].0 != cid {
            off += chain_parent[cid].1;
            cid = chain_parent[cid].0;
        }
        chain_base[cid] + off
    };
    for sid in 0..unique_slices.len() {
        let (cid, off) = slice_in_chain[sid];
        slice_offs[sid] = resolve_chain(cid) + off;
    }
    for (sid, cid, off) in sub_slices {
        slice_offs[sid] = resolve_chain(cid) + off;
    }
    (aidx_all, slice_offs)
}

#[test]
fn packed_slices_read_back_whole_and_pack_as_first_written() {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = |below: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % below
    };
    for (trial, alphabet) in [4u64, 6, 10, 40, 1000].into_iter().cycle().take(40).enumerate() {
        let mut unique: Vec<Vec<u32>> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for _ in 0..200 + trial * 25 {
            // Fresh runs, runs cut from earlier slices, and earlier slices with their ends shared.
            let s: Vec<u32> = match (next(3), unique.len()) {
                (1, n) if n > 0 => {
                    let from = &unique[next(n as u64) as usize];
                    let a = next(from.len() as u64 - 2) as usize;
                    let len = 3 + next((from.len() - a - 2) as u64) as usize;
                    from[a..a + len].to_vec()
                }
                (2, n) if n > 0 => {
                    let from = &unique[next(n as u64) as usize];
                    let keep = 1 + next(from.len().min(8) as u64) as usize;
                    let mut s = from[from.len() - keep..].to_vec();
                    s.extend((0..1 + next(10)).map(|_| next(alphabet) as u32));
                    s
                }
                _ => (0..3 + next(30)).map(|_| next(alphabet) as u32).collect(),
            };
            if s.len() >= 3 && seen.insert(s.clone()) {
                unique.push(s);
            }
        }
        let mut slices = Slices::default();
        for s in &unique {
            slices.push(s);
        }
        let (aidx, offs) = pack_slices(&slices);
        for (s, &off) in unique.iter().zip(&offs) {
            assert_eq!(&aidx[off as usize..off as usize + s.len()], s.as_slice(), "trial {trial}");
        }
        assert_eq!((aidx, offs), pack_slices_as_first_written(&unique), "trial {trial}");
    }
}

fn body_of(side: f32, boxes: &[([f32; 3], [f32; 3])]) -> Dump {
    let cells = boxes.iter().map(|&(lo, hi)| Cell { lo, hi, program: 0, lipschitz: 1.0 }).collect();
    let program = Program { offset: 0, count: 0, slots: 0, root: 0, qoffset: 0, qcount: 0, closed: 3 };
    Dump {
        lo: [0.0; 3],
        hi: [side; 3],
        cell: 1.0,
        bodies: vec![Body { start: 0, count: boxes.len() as u32, full: 0, lo: [0.0; 3], hi: [side; 3] }],
        cells,
        programs: vec![program],
        ops: vec![255, 1],
        ..Dump::default()
    }
}

#[test]
fn a_body_made_on_many_threads_is_the_body_made_on_one() {
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = |n: u32| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 32) as u32 % n
    };
    let mut taken = std::collections::HashSet::new();
    let mut cells = Vec::new();
    let mut put = |lo: [u32; 3], side: u32, program: u32, lipschitz: f32| {
        cells.push(Cell { lo: lo.map(|v| v as f32), hi: lo.map(|v| (v + side) as f32), program, lipschitz });
    };
    for _ in 0..30_000 {
        let p = [next(512), next(1024), next(1024)];
        if taken.insert(p) {
            let program = next(6);
            put(p, 1, program, [1.0, 2.0][next(2) as usize]);
        }
    }
    for _ in 0..3_000 {
        let p = [512 + 2 * next(128), 2 * next(512), 2 * next(512)];
        if taken.insert(p) {
            put(p, 2, next(4), 1.0);
        }
    }
    put([768, 0, 0], 128, 4, 3.0);
    put([896, 128, 0], 128, 5, 3.0);
    let quad = |c: [f64; 10]| Quad { c };
    let d = Dump {
        lo: [0.0; 3],
        hi: [1024.0; 3],
        cell: 1.0,
        compiled: HashMap::from([(4, (0, 1)), (5, (2, 3))]),
        bodies: vec![Body { start: 0, count: cells.len() as u32, full: 0, lo: [0.0; 3], hi: [1024.0; 3] }],
        instances: Vec::new(),
        cells,
        programs: vec![
            Program { offset: 0, count: 0, slots: 0, root: 0, qoffset: 0, qcount: 1, closed: 3 },
            Program { offset: 0, count: 0, slots: 0, root: 0, qoffset: 1, qcount: 2, closed: 3 },
            Program { offset: 0, count: 0, slots: 0, root: 0, qoffset: 3, qcount: 3, closed: 3 },
            Program { offset: 2, count: 0, slots: 0, root: 0, qoffset: 0, qcount: 4, closed: 3 },
            Program { offset: 0, count: 0, slots: 0, root: 0, qoffset: 0, qcount: 0, closed: 0 },
            Program { offset: 0, count: 0, slots: 0, root: 0, qoffset: 0, qcount: 0, closed: 0 },
        ],
        quads: vec![
            quad([1.0, 0.5, -0.25, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            quad([-90.0, 0.0, 0.0, 0.0, 0.01, 0.02, 0.0, 0.0, 0.0, 0.0]),
            quad([4.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            quad([1.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0]),
            quad([1.0, 2.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        ],
        atoms: vec![Atom { p: 0, q: -1, k: 0.0 }, Atom { p: 1, q: -1, k: 0.0 }, Atom { p: 2, q: 3, k: 1.5 }, Atom { p: 0, q: 4, k: 1.0 }],
        atom_idx: vec![0, 1, 0, 2, 1, 3, 3],
        ops: vec![255, 1, 254, 0, 0, 0],
    };
    let body = d.bodies[0];
    let one = build_body_shared(&d, &body, Anchor::Block(3), usize::MAX, true).unwrap();
    let many = build_body_shared(&d, &body, Anchor::Block(3), 1, true).unwrap();
    assert!(one.depth == 5 && one.la == 3 && one.marched > 1000 && !one.aidx.is_empty(), "depth {} la {} marched {}", one.depth, one.la, one.marched);
    let words = |b: &Built| (b.tree.clone(), b.progs.clone(), b.aidx.clone(), b.surf.iter().map(|v| v.to_bits()).collect::<Vec<_>>(), b.root, b.boxes, b.marched);
    assert!(words(&one) == words(&many), "the trees differ: {} and {} words, {} and {} copies", one.tree.len(), many.tree.len(), one.progs.len(), many.progs.len());
    assert_eq!(build_body(&d, &body, Anchor::Block(3)).map(|b| words(&b)).ok(), Some(words(&one)));
}

#[test]
fn a_truth_table_is_packed_without_what_is_stored_after_it() {
    // One half space, stored twice: a table of one byte, then another program's first bytes.
    let mut d = body_of(2.0, &[([0.0; 3], [1.0; 3]), ([1.0; 3], [2.0; 3])]);
    d.quads.push(Quad { c: [-1.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0] });
    d.atoms.push(Atom { p: 0, q: -1, k: 0.0 });
    d.atom_idx = vec![0, 0];
    d.ops = vec![255, 0b10, 254, 7, 255, 0b10, 255, 1];
    d.programs = [0, 4].map(|offset| Program { offset, count: 2, slots: 0, root: 0, qoffset: offset / 4, qcount: 1, closed: 3 }).to_vec();
    d.cells[1].program = 1;
    let b = build_body(&d, &d.bodies[0], Anchor::Block(3)).expect("packed");
    assert_eq!(b.progs.len(), 2);
    assert_eq!(b.progs[0], b.progs[1]);
    assert_eq!(b.progs[0][1], 0b10);
}

#[test]
fn boxes_a_halving_apart_take_the_levels_their_halvings_need() {
    let side = (1u32 << 14) as f32;
    let d = body_of(side, &[([0.0; 3], [2.0; 3]), ([2.0, 0.0, 0.0], [3.0, 1.0, 1.0]), ([side - 1.0; 3], [side; 3])]);
    let b = build_body(&d, &d.bodies[0], Anchor::Block(3)).expect("packed");
    assert_eq!((b.depth, b.n, b.boxes), (7, [1 << 14; 3], 3));
    assert_eq!(b.unit, [1.0; 3]);
    let d = body_of(2.0 * side, &[([0.0; 3], [2.0; 3]), ([2.0, 0.0, 0.0], [3.0, 1.0, 1.0])]);
    assert!(build_body(&d, &d.bodies[0], Anchor::Block(3)).is_err());
}

#[test]
fn a_small_body_anchors_at_its_centre() {
    let mut d = body_of(8.0, &[([0.0; 3], [2.0; 3]), ([4.0; 3], [8.0; 3])]);
    // Sphere centred at (4, 4, 4), r = 3: at the body's centre c0 = -9, whereas
    // at Anchor::Block(3)'s 32-unit offset (64 mm) c0 would blow up to 10,791.
    d.quads.push(Quad { c: [3.0 * 16.0 - 9.0, -8.0, -8.0, -8.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0] });
    d.atoms.push(Atom { p: 0, q: -1, k: 0.0 });
    d.atom_idx.push(0);
    d.programs[0].qcount = 1;
    let b = build_body(&d, &d.bodies[0], Anchor::Block(3)).expect("packed");
    assert_eq!(b.la, 255);
    assert_eq!(b.anchor, [2.0; 3]);
    assert!((b.surf[0] - (-9.0)).abs() < 1e-6, "expected c0 = -9 at centre, got {}", b.surf[0]);

    // Pin integer-division anchoring on a 1-cell axis (`n = [1, 4, 4]` ->
    // `whole = [0, 2, 2]`, world `(0, 4, 4)`), which both CPU and shader agree on.
    let mut flat = body_of(8.0, &[([0.0, 0.0, 0.0], [2.0, 2.0, 2.0]), ([0.0, 4.0, 4.0], [2.0, 6.0, 6.0])]);
    flat.hi = [2.0, 8.0, 8.0];
    flat.bodies[0].hi = [2.0, 8.0, 8.0];
    flat.quads.push(Quad { c: [3.0 * 16.0 - 9.0, -8.0, -8.0, -8.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0] });
    flat.atoms.push(Atom { p: 0, q: -1, k: 0.0 });
    flat.atom_idx.push(0);
    flat.programs[0].qcount = 1;
    let bf = build_body(&flat, &flat.bodies[0], Anchor::Block(3)).expect("packed");
    assert_eq!(bf.n, [1, 4, 4]);
    assert_eq!(bf.la, 255);
    assert_eq!(bf.anchor, [0.0, 2.0, 2.0]);
    // At world (0, 4, 4) the sphere (x-4)^2 + (y-4)^2 + (z-4)^2 - 9 has c0 = 7
    // (whereas floating-point half-cell x = 1 would give c0 = 0).
    assert!((bf.surf[0] - 7.0).abs() < 1e-6, "expected c0 = 7 at [0, 2, 2], got {}", bf.surf[0]);
}

#[test]
fn parity_alignment_avoids_8x_leaf_duplication_on_dominant_odd_level() {
    let mut boxes = vec![([0.0f32, 0.0, 0.0], [1.0, 1.0, 1.0])];
    for z in 1..17 {
        for y in 1..17 {
            for x in 1..17 {
                let lo = [(x * 2) as f32, (y * 2) as f32, (z * 2) as f32];
                boxes.push((lo, [lo[0] + 2.0, lo[1] + 2.0, lo[2] + 2.0]));
            }
        }
    }
    let d = body_of(64.0, &boxes);
    let unaligned = build_body_aligned(&d, &d.bodies[0], Anchor::Block(3), false).unwrap();
    let aligned = build_body_aligned(&d, &d.bodies[0], Anchor::Block(3), true).unwrap();
    assert!(aligned.tree.len() * 4 < unaligned.tree.len(), "expected >4x tree shrink from parity alignment: aligned {} vs unaligned {}", aligned.tree.len(), unaligned.tree.len());
}

#[test]
fn binned_sah_tlas_scales_to_115k_instances_and_packs_rep_inst() {
    const N: usize = 115_300;
    let boxes: Vec<([f32; 3], [f32; 3])> = (0..N)
        .map(|i| {
            let x = (i % 50) as f32 * 10.0;
            let y = ((i / 50) % 50) as f32 * 10.0;
            let z = (i / 2500) as f32 * 10.0;
            let s = if i == 42 { 8.0 } else { 1.0 };
            ([x, y, z], [x + s, y + s, z + s])
        })
        .collect();
    let t0 = std::time::Instant::now();
    let tree = tlas(&boxes);
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    eprintln!("binned SAH TLAS for {N} instances: {} nodes in {ms:.1} ms", tree.len());
    assert_eq!(tree.len(), 2 * N - 1);
    fn depth(t: &[TNode], at: usize) -> usize {
        if t[at].b == u32::MAX {
            1
        } else {
            assert!((t[at].b & 3) < 3, "axis bits must be 0..=2");
            assert!(((t[at].b >> 2) as usize) < N, "rep_inst out of range");
            1 + depth(t, t[at].a as usize).max(depth(t, t[at].a as usize + 1))
        }
    }
    let d = depth(&tree, 0);
    assert!(d <= TLAS_DEPTH, "depth {d} exceeded TLAS_DEPTH {TLAS_DEPTH}");
    assert_eq!(tree[0].b >> 2, 42, "root rep_inst must pick the largest-volume instance (42)");
}

/// A fully overlapping tree cannot prune a single leaf on a miss. Check
/// every branch on the CPU so this worst case cannot time out a GPU.
#[test]
fn coincident_boxes_at_capacity_keep_every_copy() {
    let bounds = ([-0.001; 3], [8.001; 3]);
    let tree = tlas(&vec![bounds; MOST_PLACED]);
    let mut seen = vec![false; MOST_PLACED];
    let mut pending = vec![0];
    let mut peak = 0;
    while let Some(i) = pending.pop() {
        let node = &tree[i];
        assert_eq!((node.lo, node.hi), bounds);
        if node.b == u32::MAX {
            assert!(!std::mem::replace(&mut seen[node.a as usize], true));
        } else {
            pending.push(node.a as usize + 1);
            pending.push(node.a as usize);
            peak = peak.max(pending.len());
        }
    }
    assert_eq!(peak, TLAS_DEPTH);
    assert!(seen.into_iter().all(|visited| visited));
}

/// shader.wgsl `inside()` over a `254` list of steps (each kept in memory) or, `OPS_REG64`, a
/// `253` one (in two `u32`s).
fn inside_by(ops: &[u8], off: usize, bits: u32) -> bool {
    let count = ops[off + 1] as usize;
    let (mut v, mut r, mut last) = ([0u32; 8], 0u64, 0u32);
    for k in 0..count {
        let (hd, a, b) = (ops[off + 2 + 3 * k], ops[off + 3 + 3 * k] as u32, ops[off + 4 + 3 * k] as u32);
        if ops[off] == 253 {
            let reg = |x: u32| (r >> x) as u32 & 1;
            last = match hd >> 6 {
                0 => (bits >> (a & 31)) & 1,
                1 => reg(a) & reg(b),
                2 => reg(a) | reg(b),
                _ => reg(a) ^ 1,
            };
            let dst = hd & 63;
            r = (r & !(1 << dst)) | (u64::from(last) << dst);
        } else {
            let at = |x: u32| (v[x as usize >> 5] >> (x & 31)) & 1;
            last = match hd {
                2 => (bits >> (a & 31)) & 1,
                3 => at(a) & at(b),
                4 => at(a) | at(b),
                _ => at(a) ^ 1,
            };
            v[k >> 5] = (v[k >> 5] & !(1 << (k & 31))) | (last << (k & 31));
        }
    }
    last != 0
}

fn steps(list: &[[u8; 3]]) -> Vec<u8> {
    [254, list.len() as u8].into_iter().chain(list.iter().flatten().copied()).collect()
}

#[test]
fn steps_in_64_registers_say_what_the_steps_in_memory_say() {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = |n: u32| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % u64::from(n)) as u8
    };
    let (mut kept, mut refused) = (0, 0);
    for _ in 0..3000 {
        let count = 1 + next(250) as usize;
        let mut list = Vec::with_capacity(count);
        for k in 0..count {
            // (Near steps mostly, as and/or trees make them; now and then one far back.)
            let back = |next: &mut dyn FnMut(u32) -> u8| {
                if next(8) == 0 { next(k as u32) } else { (k as u32 - 1 - u32::from(next((k as u32).min(12)))) as u8 }
            };
            list.push(match if k == 0 { 2 } else { 2 + next(4) } {
                2 => [2, next(32), 0],
                5 => [5, back(&mut next), 0],
                kind => [kind, back(&mut next), back(&mut next)],
            });
        }
        let was = steps(&list);
        let mut ops = was.clone();
        let end = ops.len();
        if !rewrite_ops_blob_reg64(&mut ops, 0, end) {
            refused += 1;
            continue;
        }
        kept += 1;
        assert_eq!(ops[0], 253);
        for _ in 0..32 {
            let bits = (0..4).fold(0u32, |b, _| (b << 8) | u32::from(next(256)));
            assert_eq!(inside_by(&ops, 0, bits), inside_by(&was, 0, bits), "{list:?} for signs {bits:#x}");
        }
    }
    assert!(kept > 2500, "{kept} rewritten, {refused} refused");
}

#[test]
fn steps_wanting_more_than_64_registers_are_left_in_memory() {
    // n signs, each read by an and after the last of them: n live at once.
    let chain = |n: u8| -> Vec<u8> {
        let ands = [[3, 0, 1]].into_iter().chain((2..n).map(|k| [3, n + k - 2, k]));
        steps(&(0..n).map(|k| [2, k % 32, 0]).chain(ands).collect::<Vec<_>>())
    };
    let (mut over, mut fits) = (chain(65), chain(64));
    let end = over.len();
    assert!(!rewrite_ops_blob_reg64(&mut over, 0, end), "65 live at once");
    let was = fits.clone();
    assert!(rewrite_ops_blob_reg64(&mut fits, 0, was.len()), "64 live at once");
    for bits in [0, u32::MAX, 0x5555_5555, 0xffff_fffe] {
        assert_eq!(inside_by(&fits, 0, bits), inside_by(&was, 0, bits));
    }
    // (Past its end, or a step reading one not yet made: not rewritten.)
    assert!(!rewrite_ops_blob_reg64(&mut steps(&[[2, 0, 0], [3, 0, 1]]), 0, 8));
    assert!(!rewrite_ops_blob_reg64(&mut steps(&[[2, 0, 0]]), 0, 4));
}

#[test]
fn the_scene_s_dags_and_a_patch_s_are_rewritten_in_copies() {
    let a = steps(&[[2, 0, 0], [2, 1, 0], [3, 0, 1], [5, 2, 0]]);
    let table_blob = [255u8, 0b0110];
    let done = [253u8, 1, 0, 0, 0];
    // [2 words | the ops table (3 offsets) | a | 255 | 253 | pad | 1 tree word | a patch's 254]
    let mut geo = vec![0u8; 8];
    let ops_start = geo.len();
    let table = 12;
    let offs = [table, table + a.len(), table + a.len() + table_blob.len()];
    geo.extend(offs.iter().flat_map(|&o| (o as u32).to_le_bytes()));
    geo.extend(&a);
    geo.extend(table_blob);
    geo.extend(done);
    while !geo.len().is_multiple_of(4) {
        geo.push(0);
    }
    let tree_at = geo.len() as u32 / 4 + 1;
    geo.extend([0u8; 4]);
    let patch = (geo.len() - ops_start) as u32;
    geo.extend(&a);
    geo.extend([0u8; 2]);
    let writes = build_ops_reg64(&geo, 2, tree_at, &[patch]).expect("every DAG fits");
    assert_eq!(writes.iter().map(|w| w.0).collect::<Vec<_>>(), [ops_start, ops_start + patch as usize]);
    let mut now = geo.clone();
    for (at, w) in &writes {
        now[*at..at + w.len()].copy_from_slice(w);
    }
    let (scene_a, patch_a) = (ops_start + offs[0], ops_start + patch as usize);
    assert_eq!((now[scene_a], now[patch_a]), (253, 253));
    for bits in 0..4 {
        assert_eq!(inside_by(&now, scene_a, bits), inside_by(&geo, scene_a, bits));
        assert_eq!(inside_by(&now, patch_a, bits), inside_by(&geo, patch_a, bits));
    }
    let changed: Vec<usize> = (0..geo.len()).filter(|&i| now[i] != geo[i]).collect();
    assert!(changed.iter().all(|&i| (scene_a..scene_a + a.len()).contains(&i) || (patch_a..patch_a + a.len()).contains(&i)), "{changed:?}");
    // A patch past bank 0, a table past it, or a blob of no kind known: nothing rewritten.
    assert!(build_ops_reg64(&geo[..patch_a], 2, tree_at, &[patch]).is_none());
    assert!(build_ops_reg64(&geo[..ops_start + 16], 2, tree_at, &[]).is_none());
    let mut odd = geo.clone();
    odd[ops_start + offs[1]] = 7;
    assert!(build_ops_reg64(&odd, 2, tree_at, &[]).is_none());
    // No ops table and no patch: nothing to write, and rewritten all the same.
    assert_eq!(build_ops_reg64(&[0u8; 16], 1, 3, &[]), Some(vec![]));
}

#[test]
fn packed_geometry_tracks_the_fit_even_when_its_bounds_do_not_change() {
    use super::blob::{BuiltBody, key};
    use crate::ink_open::cache::Blob;
    let mut d = body_of(8., &[([0.; 3], [2.; 3]), ([4.; 3], [8.; 3])]);
    let b = d.bodies[0];
    let dir = std::env::temp_dir().join(format!("ink-packed-store-{}", std::process::id()));
    let anchor = Anchor::Block(3);
    let address = |d: &Dump| key(d, &b, anchor, true, None);
    let old = address(&d);
    let first = BuiltBody::get(Some(&dir), &d, &b, anchor, true, None).unwrap();
    let read = |k| Blob::new(&dir, k).read(|bytes| BuiltBody::decode(bytes, &b));
    assert_eq!(read(old).unwrap().progs, first.progs);
    assert_ne!(key(&d, &b, Anchor::Block(1), true, None), old);
    assert_ne!(key(&d, &b, anchor, false, None), old);
    d.ops[1] ^= 1;
    assert_ne!(address(&d), old);
    assert!(read(address(&d)).is_none());
    let edited = BuiltBody::get(Some(&dir), &d, &b, anchor, true, None).unwrap();
    assert_ne!(edited.progs, first.progs);
    assert_eq!(read(address(&d)).unwrap().progs, edited.progs);
    assert_eq!(read(old).unwrap().progs, first.progs);
    d.compiled.insert(1, (3, 5));
    d.compiled.insert(4, (2, 1));
    let mapping = address(&d);
    d.compiled = HashMap::from([(4, (2, 1)), (1, (3, 5))]);
    assert_eq!(address(&d), mapping);
    d.compiled.insert(4, (1, 2));
    assert_ne!(address(&d), mapping);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn place_skips_singular_and_non_finite_instance_transforms_without_nan_tlas() {
    let mut d = body_of(8.0, &[([0.0; 3], [4.0; 3])]);
    let ok_xf = [1.0f32, 0.0, 0.0, 10.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let singular_xf = [0.0f32; 12];
    let nan_xf = [f32::NAN, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    d.instances = vec![Instance { body: 0, xf: ok_xf }, Instance { body: 0, xf: singular_xf }, Instance { body: 0, xf: nan_xf }];
    let mut scene = Scene::build(&d, &[None], Anchor::Block(3)).unwrap();
    scene.set_eye([0.0, 0.0, 100.0]);
    for inst in &scene.inst {
        for row in inst.m.iter().chain(&inst.s) {
            assert!(row.iter().all(|v| v.is_finite()), "non-finite GpuInst row: {row:?}");
        }
    }
    // Only the valid instance (0) should appear in the TLAS, with finite bounds.
    assert_eq!(scene.tlas.len(), 1);
    assert_eq!(scene.tlas[0].a, 0);
    assert_eq!(scene.tlas[0].b, u32::MAX);
    assert!(scene.tlas[0].lo.iter().chain(&scene.tlas[0].hi).all(|v| v.is_finite()));
}

#[test]
fn patch_handles_edge_cases_and_rejects_invalid_inputs_without_mutation() {
    let s0 = body_of(8.0, &[([0.0; 3], [4.0; 3]), ([4.0; 3], [8.0; 3])]);
    let s1 = body_of(8.0, &[([0.0; 3], [2.0; 3])]);
    let mut d = Dump {
        lo: [0.0; 3],
        hi: [20.0, 8.0, 8.0],
        cell: 1.0,
        bodies: vec![Body { start: 0, count: 0, full: 0, lo: [0.0; 3], hi: [8.0; 3] }, Body { start: 0, count: 0, full: 0, lo: [0.0; 3], hi: [8.0; 3] }],
        instances: vec![Instance { body: 0, xf: [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0.] }, Instance { body: 1, xf: [1., 0., 0., 10., 0., 1., 0., 0., 0., 0., 1., 0.] }],
        ..Dump::default()
    };
    let stores = [Some(&s0), Some(&s1)];
    let mut scene = Scene::build(&d, &stores, Anchor::Block(3)).unwrap();
    let orig_surf_len = scene.surf.len();
    let orig_boxes = scene.boxes;
    let orig_xf = scene.xf.clone();

    // 1. Out-of-bounds instance body index must fail cleanly without mutating `scene`.
    let bad_inst =
        Dump { lo: d.lo, hi: d.hi, cell: d.cell, bodies: d.bodies.clone(), instances: vec![d.instances[0], Instance { body: 99, xf: d.instances[1].xf }], ..Dump::default() };
    assert!(scene.patch(&bad_inst, &stores, &[0], Anchor::Block(3)).is_err());
    assert_eq!(scene.surf.len(), orig_surf_len);
    assert_eq!(scene.boxes, orig_boxes);
    assert_eq!(scene.xf, orig_xf);

    // 2. Switched body (`shown[k] != k`, e.g. formula body) must fail cleanly without mutating `scene`.
    let mut switched = scene.clone();
    switched.shown[1] = 0;
    assert!(switched.patch(&d, &stores, &[1], Anchor::Block(3)).is_err());
    assert_eq!(switched.surf.len(), orig_surf_len);
    assert_eq!(switched.boxes, orig_boxes);

    // 3. Empty `changed` fast-path updates instance transforms cleanly without growing geometry.
    d.instances[1].xf[3] = 12.0;
    let p_empty = scene.patch(&d, &stores, &[], Anchor::Block(3)).unwrap();
    assert!(p_empty.words.is_empty());
    assert_eq!(scene.surf.len(), orig_surf_len);
    assert_eq!(scene.xf[1][3], 12.0);

    // 4. Patching a body to an empty/zero-cell `Dump` succeeds without panicking.
    let empty_store = Dump { lo: [0.0; 3], hi: [8.0; 3], bodies: vec![Body { start: 0, count: 0, full: 0, lo: [0.0; 3], hi: [8.0; 3] }], ..Dump::default() };
    let stores_empty = [Some(&s0), Some(&empty_store)];
    let empty = scene.patch(&d, &stores_empty, &[1], Anchor::Block(3)).unwrap();
    assert_eq!(empty.words, [0, 0]); // Even an empty body needs a tree root.
    assert!(scene.patch_prefix(&d, &stores_empty, &[1, 0], Anchor::Block(3), empty.at as usize + 2).is_none());
    assert_eq!(scene.boxes, s0.cells.len());
}

/// The third change copies the first. The fourth adds a second ops blob
/// whose bytes must disappear from the first blob's padding after a cut.
#[test]
fn a_preview_keeps_the_same_words_as_patching_its_fitting_prefix_alone() {
    let anchor = Anchor::Block(3);
    let a = body_of(8., &[([0.; 3], [4.; 3])]);
    let b = body_of(8., &[([0.; 3], [2.; 3]), ([4.; 3], [8.; 3])]);
    let with_ops = |ops: Vec<u8>| {
        let mut c = body_of(8., &[([4.; 3], [8.; 3])]);
        c.quads.push(Quad { c: [-6., 1., 0., 0., 0., 0., 0., 0., 0., 0.] });
        c.atoms.push(Atom { p: 0, q: -1, k: 0. });
        c.atom_idx.push(0);
        c.programs[0].qcount = 1;
        c.programs[0].count = ops.len() as i32;
        c.ops = ops;
        c
    };
    let c = with_ops(steps(&[[2, 0, 0]]));
    let second = with_ops(steps(&[[2, 0, 0], [5, 0, 0]]));
    let d = Dump { bodies: vec![a.bodies[0]; 7], ..Dump::default() };
    let base = Scene::build(&d, &[Some(&a); 7], anchor).unwrap();
    let stores = [&c, &b, &c, &second, &c, &second, &a].map(Some);
    let changed = [0, 1, 2, 3, 4, 5, 6];
    let mut whole = base.clone();
    let full = whole.patch_within(&d, &stores, &changed, anchor, (f64::INFINITY, usize::MAX)).unwrap();
    assert_eq!(full.ops.len(), 2);
    let tail = full.at as usize;
    for cap in tail..=tail + full.words.len() + 1 {
        let (mut old, mut new) = (base.clone(), base.clone());
        let expected = [7, 3, 1].into_iter().find_map(|n| old.patch_within(&d, &stores, &changed[..n], anchor, (f64::INFINITY, cap)).ok().map(|patch| (patch, n)));
        assert_eq!(new.patch_prefix(&d, &stores, &changed, anchor, cap), expected, "cap {cap}");
        assert_eq!((new.boxes, &new.patch_ops), (old.boxes, &old.patch_ops));
        assert_eq!(new.surf.len(), old.surf.len());
        assert!(new.placing.iter().zip(&old.placing).all(|(a, b)| a.root == b.root));
    }
    let mut missing = stores;
    missing[3] = None;
    let first = base.clone().patch_within(&d, &missing, &changed[..3], anchor, (f64::INFINITY, usize::MAX)).unwrap();
    assert_eq!(base.clone().patch_prefix(&d, &missing, &changed, anchor, usize::MAX), Some((first, 3)));
}

/// A patch counts boxes as `build` does: once for each body, or for copies of one (one store, one
/// box). Two bodies patched to alike trees from stores of their own are two bodies, so editing
/// one of them again takes only its own boxes away, however often it is edited.
#[test]
fn patched_box_counts_stay_those_of_a_whole_build() {
    let anchor = Anchor::Block(3);
    let xf = |x: f32| [1., 0., 0., x, 0., 1., 0., 0., 0., 0., 1., 0.];
    let body = Body { start: 0, count: 0, full: 0, lo: [0.0; 3], hi: [8.0; 3] };
    let d = Dump {
        lo: [0.0; 3],
        hi: [30.0, 8.0, 8.0],
        cell: 1.0,
        bodies: vec![body; 3],
        instances: (0..3).map(|k| Instance { body: k, xf: xf(10.0 * k as f32) }).collect(),
        ..Dump::default()
    };
    let corners = |n: usize| body_of(8.0, &[([0.0; 3], [2.0; 3]), ([6.0; 3], [8.0; 3]), ([0.0, 6.0, 0.0], [2.0, 8.0, 2.0])][..n]);
    let (one, twin_a, twin_b, three, still) = (corners(1), corners(2), corners(2), corners(3), corners(3));
    let whole = |stores: [&Dump; 3]| Scene::build(&d, &stores.map(Some), anchor).unwrap().boxes;
    let mut scene = Scene::build(&d, &[Some(&one), Some(&one), Some(&still)], anchor).unwrap();
    // (Words no box reads, so each patch is a small share of the scene's: `MOST_PATCHED`.)
    scene.surf.resize(1 << 16, 0.0);
    assert_eq!(scene.boxes, whole([&one, &one, &still]));
    scene.patch(&d, &[Some(&twin_a), Some(&twin_b), Some(&still)], &[0, 1], anchor).unwrap();
    assert_eq!(scene.boxes, whole([&twin_a, &twin_b, &still]));
    let twins = (scene.placing[0].root, scene.placing[1].root);
    for (again, n) in [(&three, 3), (&one, 1), (&twin_a, 2)] {
        scene.patch(&d, &[Some(again), Some(&twin_b), Some(&still)], &[0], anchor).unwrap();
        assert_eq!(scene.boxes, whole([again, &twin_b, &still]), "body 0 edited again to {n} boxes");
    }
    assert_ne!(twins.0, twins.1, "bodies of stores of their own share no root");
}

#[test]
fn a_tree_fitted_to_moved_bodies_holds_each_where_it_is() {
    let at = |i: usize, t: f32| {
        let lo = [(i % 10) as f32 * 10.0 + if i.is_multiple_of(3) { t } else { 0.0 }, (i / 10) as f32 * 10.0, 0.0];
        (lo, lo.map(|v| v + 5.0))
    };
    let boxes = |t: f32| (0..60).map(|i| at(i, t)).collect::<Vec<_>>();
    let mut tree = tlas(&boxes(0.0));
    let made = tree_cost(&tree);
    let moved: Vec<_> = boxes(7.0).into_iter().map(Some).collect();
    assert!(refit(&mut tree, &moved));
    let mut seen = [false; 60];
    for n in &tree {
        if n.b == u32::MAX {
            assert_eq!((n.lo, n.hi), at(n.a as usize, 7.0));
            assert!(!std::mem::replace(&mut seen[n.a as usize], true));
        } else {
            for k in [&tree[n.a as usize], &tree[n.a as usize + 1]] {
                assert!((0..3).all(|a| n.lo[a] <= k.lo[a] && k.hi[a] <= n.hi[a]), "a node holds its children");
            }
        }
    }
    assert!(seen.iter().all(|s| *s) && tree_cost(&tree) > 0.0 && made > 0.0);
    let gone: Vec<_> = moved.iter().enumerate().map(|(i, b)| b.filter(|_| i != 7)).collect();
    assert!(!refit(&mut tree, &gone), "a body with no box has the tree made again");
}
