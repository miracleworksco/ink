use super::*;

impl MeshDistance {
    pub(super) fn crossings(&self, y: f64, z: f64) -> Option<Vec<f64>> {
        let mut xs = Vec::new();
        let mut stack = [0u32; 64];
        let mut sp = 1usize;
        while sp > 0 {
            sp -= 1;
            let n = self.nodes[stack[sp] as usize];
            let y_pad = 128.0 * f64::EPSILON * (n.lo[1] as f64).abs().max((n.hi[1] as f64).abs());
            let z_pad = 128.0 * f64::EPSILON * (n.lo[2] as f64).abs().max((n.hi[2] as f64).abs());
            if y < n.lo[1] as f64 - y_pad || y > n.hi[1] as f64 + y_pad || z < n.lo[2] as f64 - z_pad || z > n.hi[2] as f64 + z_pad {
                continue;
            }
            if !n.is_leaf() {
                stack[sp] = n.a;
                stack[sp + 1] = n.a + 1;
                sp += 2;
                continue;
            }
            let (start, count) = n.leaf_range();
            for &t in &self.order[start..start + count] {
                let v = self.corners(t);
                let yz = tri_yz_bounds(v);
                if y < yz.wy_lo || y > yz.wy_hi || z < yz.wz_lo || z > yz.wz_hi {
                    continue;
                }
                match tri_crossing(v, y, z) {
                    TriCross::Hit(x) => xs.push(x),
                    TriCross::Unclear => return None,
                    TriCross::Miss => {}
                }
            }
        }
        xs.sort_by(f64::total_cmp);
        (xs.len() % 2 == 0).then_some(xs)
    }

    // Signed by ray parity for a closed mesh, else (or where unclear) as `distance`.
    pub fn signed(&self, p: V3) -> f64 {
        if self.closed
            && let Some(xs) = self.crossings(p[1], p[2])
        {
            line_sign(&xs, p[0]) * self.closest_within(p, f64::INFINITY).0.sqrt()
        } else {
            self.distance(p)
        }
    }

    // Bit-identical to `crossings` per line.
    pub(super) fn grid_crossings(&self, origin: V3, h: f64, dims: [usize; 3]) -> Vec<Option<Vec<f64>>> {
        use rayon::prelude::*;
        let rows = dims[1] * dims[2];
        if !self.closed || rows == 0 {
            return vec![None; rows];
        }
        let mut lines: Vec<Option<Vec<f64>>> = (0..rows).map(|_| Some(Vec::new())).collect();
        let nchunks = (rayon::current_num_threads() * 2).clamp(1, dims[2].max(1));
        let k_per = dims[2].div_ceil(nchunks);
        let index_range = |lo: f64, hi: f64, o: f64, dim: usize| -> std::ops::Range<usize> {
            if dim == 0 || hi < o {
                return 0..0;
            }
            let last = o + h * (dim - 1) as f64;
            if lo > last {
                return 0..0;
            }
            let mut s = if lo <= o {
                0
            } else {
                let sf = ((lo - o) / h).floor();
                if sf >= dim as f64 { dim } else { (sf.max(0.0) as usize).saturating_sub(1) }
            };
            let mut e = if hi >= last {
                dim
            } else {
                let ef = ((hi - o) / h).ceil();
                if ef < 0.0 {
                    0
                } else if ef >= dim as f64 {
                    dim
                } else {
                    (ef as usize).saturating_add(2).min(dim)
                }
            };
            // Past |o| / h of 2^52 neighbouring indices round alike: search for the exact ends.
            if s > 0 && o + h * ((s - 1) as f64) >= lo {
                let (mut a, mut b) = (0, s);
                while a < b {
                    let m = a + (b - a) / 2;
                    if o + h * (m as f64) < lo {
                        a = m + 1;
                    } else {
                        b = m;
                    }
                }
                s = a;
            }
            if e < dim && o + h * (e as f64) <= hi {
                let (mut a, mut b) = (e, dim);
                while a < b {
                    let m = a + (b - a) / 2;
                    if o + h * (m as f64) <= hi {
                        a = m + 1;
                    } else {
                        b = m;
                    }
                }
                e = a;
            }
            s.min(e)..e
        };
        lines.par_chunks_mut(dims[1] * k_per).enumerate().for_each(|(chunk, slab)| {
            let k0 = chunk * k_per;
            let k1 = (k0 + k_per).min(dims[2]);
            let z_slab_lo = origin[2] + h * k0 as f64;
            let z_slab_hi = origin[2] + h * (k1 - 1) as f64;
            for t in 0..self.tris.len() as u32 {
                let v = self.corners(t);
                let yz = tri_yz_bounds(v);
                if yz.wz_hi < z_slab_lo || yz.wz_lo > z_slab_hi {
                    continue;
                }
                let kr = index_range(yz.wz_lo, yz.wz_hi, origin[2], dims[2]);
                for k in kr.start.max(k0)..kr.end.min(k1) {
                    let z = origin[2] + h * k as f64;
                    if z < yz.wz_lo || z > yz.wz_hi {
                        continue;
                    }
                    let (y0, y1) = if z <= yz.z_lo + yz.z_pad || z >= yz.z_hi - yz.z_pad {
                        (yz.wy_lo, yz.wy_hi)
                    } else {
                        let (mut y0, mut y1) = (f64::INFINITY, f64::NEG_INFINITY);
                        for (a, b) in [(v[0], v[1]), (v[1], v[2]), (v[2], v[0])] {
                            if (a[2] <= z && z <= b[2]) || (b[2] <= z && z <= a[2]) {
                                if a[2] == b[2] {
                                    y0 = y0.min(a[1]).min(b[1]);
                                    y1 = y1.max(a[1]).max(b[1]);
                                } else {
                                    let yi = a[1] + (b[1] - a[1]) * ((z - a[2]) / (b[2] - a[2]));
                                    y0 = y0.min(yi);
                                    y1 = y1.max(yi);
                                }
                            }
                        }
                        if y0 > y1 {
                            continue;
                        }
                        let margin = 128.0 * f64::EPSILON * yz.y_mag;
                        ((y0 - margin).max(yz.wy_lo), (y1 + margin).min(yz.wy_hi))
                    };
                    let row_off = (k - k0) * dims[1];
                    for j in index_range(y0, y1, origin[1], dims[1]) {
                        let y = origin[1] + h * j as f64;
                        if y < yz.wy_lo || y > yz.wy_hi {
                            continue;
                        }
                        let row = &mut slab[row_off + j];
                        let Some(xs) = row.as_mut() else { continue };
                        match tri_crossing(v, y, z) {
                            TriCross::Hit(x) => xs.push(x),
                            TriCross::Unclear => *row = None,
                            TriCross::Miss => {}
                        }
                    }
                }
            }
            for row in slab.iter_mut() {
                if let Some(xs) = row.as_mut() {
                    if xs.len() % 2 != 0 {
                        *row = None;
                    } else {
                        xs.sort_by(f64::total_cmp);
                    }
                }
            }
        });
        lines
    }

    // `signed` on the grid origin + h (i, j, k), i fastest, and how many lines fell back to `distance`.
    pub fn sample(&self, origin: V3, h: f64, dims: [usize; 3]) -> (Vec<f64>, usize) {
        assert!(h.is_finite() && h >= 0.0, "sample: step {h} is negative or not finite");
        assert!(origin.iter().all(|x| x.is_finite()), "sample: origin {origin:?} is not finite");
        if dims.contains(&0) {
            return (Vec::new(), 0);
        }
        let points = dims.iter().try_fold(1usize, |n, &d| n.checked_mul(d)).expect("sample: more grid points than a usize counts");
        let lines = self.grid_crossings(origin, h, dims);
        let unclear = if self.closed { lines.iter().filter(|xs| xs.is_none()).count() } else { 0 };
        if self.tris.is_empty() {
            return (vec![f64::INFINITY; points], unclear);
        }
        let values = self.sample_with_signs(origin, h, dims, points, SignMode::Lines(&lines), false).expect("not timed");
        (values, unclear)
    }

    // Unsigned mesh distance signed by caller-provided `inside` booleans (i fastest).
    // Returns None if ink_kernel::stop::reached() fires.
    pub fn sample_signed_by(&self, origin: V3, h: f64, dims: [usize; 3], inside: &[bool]) -> Option<Vec<f64>> {
        assert!(h.is_finite() && h >= 0.0, "sample_signed_by: step {h} is negative or not finite");
        assert!(origin.iter().all(|x| x.is_finite()), "sample_signed_by: origin {origin:?} is not finite");
        if dims.contains(&0) {
            return Some(Vec::new());
        }
        let points = dims.iter().try_fold(1usize, |n, &d| n.checked_mul(d)).expect("sample_signed_by: more grid points than a usize counts");
        assert_eq!(inside.len(), points);
        if self.tris.is_empty() {
            return Some(vec![f64::INFINITY; points]);
        }
        self.sample_with_signs(origin, h, dims, points, SignMode::Inside(inside), true)
    }

    // Evaluate max |interp - self.signed(p)| across cell-centre probes (sorted by (k, j, i)),
    // reusing ray crossings across each (j, k) row and seeding BVH queries across adjacent probes.
    pub fn probe_max_deviation(&self, probes: &[([usize; 3], V3, f64)]) -> Option<(f64, usize)> {
        use rayon::prelude::*;
        if probes.is_empty() {
            return None;
        }
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        let mut start = 0usize;
        while start < probes.len() {
            let jk = (probes[start].0[1], probes[start].0[2]);
            let mut end = start + 1;
            while end < probes.len() && (probes[end].0[1], probes[end].0[2]) == jk {
                end += 1;
            }
            ranges.push((start, end));
            start = end;
        }
        let (m, k) = ranges
            .par_iter()
            .filter_map(|&(s, e)| {
                if ink_kernel::stop::reached() {
                    return None;
                }
                let row = &probes[s..e];
                let xs = if self.closed { self.crossings(row[0].1[1], row[0].1[2]) } else { None };
                let mut max_d = 0.0f64;
                let mut count = 0usize;
                match xs {
                    Some(xs) => {
                        let mut seed = 0u32;
                        let mut idx = xs.partition_point(|&c| c <= row[0].1[0]);
                        for &(_, p, interp) in row {
                            while idx < xs.len() && xs[idx] <= p[0] {
                                idx += 1;
                            }
                            let sign = if (xs.len() - idx) & 1 == 1 { -1.0 } else { 1.0 };
                            let (d2, t) = self.closest_seeded(p, seed);
                            seed = t;
                            let truth = sign * d2.sqrt();
                            max_d = max_d.max((interp - truth).abs());
                            count += 1;
                        }
                    }
                    None => {
                        for &(_, p, interp) in row {
                            let truth = self.distance(p);
                            max_d = max_d.max((interp - truth).abs());
                            count += 1;
                        }
                    }
                }
                Some((max_d, count))
            })
            .reduce(|| (0.0, 0), |a, b| (a.0.max(b.0), a.1 + b.1));
        (k > 0).then_some((m, k))
    }

    fn sample_with_signs(&self, origin: V3, h: f64, dims: [usize; 3], points: usize, signs: SignMode<'_>, timed: bool) -> Option<Vec<f64>> {
        use rayon::prelude::*;
        // Room for three squared sums of differences, pads, reach and radius in f32.
        let coord_limit = (f32::MAX as f64).sqrt() / 32.0;
        let last: V3 = std::array::from_fn(|a| origin[a] + h * (dims[a] - 1) as f64);
        let use_box_filter = self.bounds.0.into_iter().chain(self.bounds.1).chain(origin).chain(last).all(|x| x.abs() <= coord_limit);
        let boxes = if use_box_filter { self.turned_boxes() } else { Vec::new() };
        if timed && ink_kernel::stop::reached() {
            return None;
        }
        let grid = Grid { origin, h, dims, signs, boxes };
        let layer = dims[0] * dims[1];
        let mut values = vec![0.0; points];
        let k_blocks = dims[2].div_ceil(TOP);
        let j_blocks = dims[1].div_ceil(TOP);
        let split_j = use_box_filter && j_blocks > 1 && k_blocks < 4 * rayon::current_num_threads();
        let stopped = std::sync::atomic::AtomicBool::new(false);
        let slabs = values.par_chunks_mut(layer * TOP).enumerate();
        if split_j {
            slabs.for_each(|(kb, slab)| {
                if timed && (stopped.load(std::sync::atomic::Ordering::Relaxed) || ink_kernel::stop::reached()) {
                    stopped.store(true, std::sync::atomic::Ordering::Relaxed);
                    return;
                }
                let k0 = kb * TOP;
                let k_len = (dims[2] - k0).min(TOP);
                let nx = dims[0];
                let strips: Vec<(usize, usize, Vec<f64>)> = (0..j_blocks)
                    .into_par_iter()
                    .map(|jb| {
                        let j0 = jb * TOP;
                        let j_len = (dims[1] - j0).min(TOP);
                        let mut buf = vec![0.0; nx * j_len * k_len];
                        if timed && (stopped.load(std::sync::atomic::Ordering::Relaxed) || ink_kernel::stop::reached()) {
                            stopped.store(true, std::sync::atomic::Ordering::Relaxed);
                            return (j0, j_len, buf);
                        }
                        let mut seed = 0u32;
                        let mut sc = Scratch::default();
                        let mut out = SlabOut { buf: &mut buf, j0, k0, stride_y: nx, stride_z: nx * j_len };
                        for i in (0..nx).step_by(TOP) {
                            self.fill_top(&grid, [i, j0, k0], &mut seed, &mut sc, &mut out);
                        }
                        (j0, j_len, buf)
                    })
                    .collect();
                if stopped.load(std::sync::atomic::Ordering::Relaxed) {
                    return;
                }
                for (j0, j_len, buf) in strips {
                    for dk in 0..k_len {
                        let dst_k = dk * layer;
                        let src_k = dk * nx * j_len;
                        slab[dst_k + j0 * nx..dst_k + (j0 + j_len) * nx].copy_from_slice(&buf[src_k..src_k + j_len * nx]);
                    }
                }
            });
        } else if use_box_filter {
            slabs.for_each(|(k, slab)| {
                if timed && (stopped.load(std::sync::atomic::Ordering::Relaxed) || ink_kernel::stop::reached()) {
                    stopped.store(true, std::sync::atomic::Ordering::Relaxed);
                    return;
                }
                let mut seed = 0u32;
                let mut sc = Scratch::default();
                let mut out = SlabOut { buf: slab, j0: 0, k0: k * TOP, stride_y: dims[0], stride_z: layer };
                for j in (0..dims[1]).step_by(TOP) {
                    for i in (0..dims[0]).step_by(TOP) {
                        self.fill_top(&grid, [i, j, k * TOP], &mut seed, &mut sc, &mut out);
                    }
                }
            });
        } else {
            slabs.for_each(|(k, slab)| {
                if timed && (stopped.load(std::sync::atomic::Ordering::Relaxed) || ink_kernel::stop::reached()) {
                    stopped.store(true, std::sync::atomic::Ordering::Relaxed);
                    return;
                }
                let k0 = k * TOP;
                let mut seed = 0;
                let mut out = SlabOut { buf: slab, j0: 0, k0, stride_y: dims[0], stride_z: layer };
                self.fallback_block(&grid, [0..dims[0], 0..dims[1], k0..(k0 + TOP).min(dims[2])], &mut seed, &mut out);
            });
        }
        if timed && (stopped.load(std::sync::atomic::Ordering::Relaxed) || ink_kernel::stop::reached()) {
            return None;
        }
        Some(values)
    }

    pub(super) fn fill_top(&self, grid: &Grid<'_>, from: [usize; 3], seed: &mut u32, sc: &mut Scratch, out: &mut SlabOut<'_>) {
        let ends: [_; 3] = std::array::from_fn(|a| from[a]..(from[a] + TOP).min(grid.dims[a]));
        let b8 = Block::of(grid.at(ends.clone().map(|r| r.start)), grid.at(ends.clone().map(|r| r.end - 1)));
        let centre = self.closest_seeded(b8.c, *seed);
        *seed = centre.1;
        let (reach, w) = self.block_reach_and_witness(&b8, centre);
        match self.gather_from_tree(&grid.boxes, &b8, reach, &w, MOST_TOP, &mut sc.near, &mut sc.bins, &mut sc.sorted, &mut sc.top) {
            Gathered::Overflow => {
                self.fallback_block(grid, ends, seed, out);
            }
            Gathered::Direct(ts, n) => {
                self.direct_block(grid, ends, &ts[..n], reach * reach, seed, out);
            }
            Gathered::Lanes => {
                for k in ends[2].clone().step_by(LEAF) {
                    for j in ends[1].clone().step_by(LEAF) {
                        for i in ends[0].clone().step_by(LEAF) {
                            self.fill_leaf(grid, [i, j, k], &b8, seed, sc, out);
                        }
                    }
                }
            }
        }
    }

    pub(super) fn fill_leaf(&self, grid: &Grid<'_>, from: [usize; 3], b8: &Block, seed: &mut u32, sc: &mut Scratch, out: &mut SlabOut<'_>) {
        let ends: [_; 3] = std::array::from_fn(|a| from[a]..(from[a] + LEAF).min(grid.dims[a]));
        let b4 = Block::of(grid.at(ends.clone().map(|r| r.start)), grid.at(ends.clone().map(|r| r.end - 1)));
        let centre = self.scan_point(b8, &sc.top, b4.c, (self.triangle_hit(b4.c, *seed).0, *seed), &mut sc.lane_d2);
        *seed = centre.1;
        let (reach, w) = self.block_reach_and_witness(&b4, centre);
        let reach2 = reach * reach;
        match Self::gather_sub(b8, &sc.top, &b4, reach, &w, &mut sc.near, &mut sc.bins, &mut sc.sorted, &mut sc.mid) {
            Gathered::Overflow => {
                self.fallback_block(grid, ends, seed, out);
            }
            Gathered::Direct(ts, n) => {
                self.direct_block(grid, ends, &ts[..n], reach2, seed, out);
            }
            Gathered::Lanes => {
                self.eval_block(grid, ends, seed, out, |p, s| {
                    let best = self.scan_point(&b4, &sc.mid, p, (self.triangle_hit(p, s).0, s), &mut sc.lane_d2);
                    if best.0 <= reach2 {
                        best
                    } else {
                        #[cfg(test)]
                        ASKED.with(|m| m.set(m.get() + 1));
                        self.closest_seeded(p, best.1)
                    }
                });
            }
        }
    }

    pub(super) fn direct_block(&self, grid: &Grid<'_>, ends: [std::ops::Range<usize>; 3], ts: &[u32], reach2: f64, seed: &mut u32, out: &mut SlabOut<'_>) {
        if ts.is_empty() {
            self.fallback_block(grid, ends, seed, out);
            return;
        }
        if ts.len() == 1 {
            let t0 = ts[0];
            self.eval_block(grid, ends, seed, out, |p, _| {
                let d2 = self.triangle_hit(p, t0).0;
                if d2 <= reach2 {
                    (d2, t0)
                } else {
                    #[cfg(test)]
                    ASKED.with(|m| m.set(m.get() + 1));
                    self.closest_seeded(p, t0)
                }
            });
            return;
        }
        self.eval_block(grid, ends, seed, out, |p, _| {
            let mut best = (self.triangle_hit(p, ts[0]).0, ts[0]);
            for &t in &ts[1..] {
                let d2 = self.triangle_hit(p, t).0;
                if d2 < best.0 {
                    best = (d2, t);
                }
            }
            if best.0 <= reach2 {
                best
            } else {
                #[cfg(test)]
                ASKED.with(|m| m.set(m.get() + 1));
                self.closest_seeded(p, best.1)
            }
        });
    }

    pub(super) fn fallback_block(&self, grid: &Grid<'_>, ends: [std::ops::Range<usize>; 3], seed: &mut u32, out: &mut SlabOut<'_>) {
        self.eval_block(grid, ends, seed, out, |p, s| {
            #[cfg(test)]
            ASKED.with(|m| m.set(m.get() + 1));
            self.closest_seeded(p, s)
        });
    }

    #[inline(always)]
    pub(super) fn eval_block(&self, grid: &Grid<'_>, ends: [std::ops::Range<usize>; 3], seed: &mut u32, out: &mut SlabOut<'_>, mut nearest: impl FnMut(V3, u32) -> (f64, u32)) {
        let [ri, rj, rk] = ends;
        match grid.signs {
            SignMode::Lines(lines) => {
                for k in rk {
                    let mut plane_seed = *seed;
                    for j in rj.clone() {
                        let xs = lines[j + grid.dims[1] * k].as_deref();
                        let row_base = out.stride_y * (j - out.j0) + out.stride_z * (k - out.k0);
                        let mut row_seed = *seed;
                        match xs {
                            Some(xs) => {
                                let x0 = grid.origin[0] + grid.h * ri.start as f64;
                                let mut idx = xs.partition_point(|&c| c <= x0);
                                for i in ri.clone() {
                                    let p = grid.at([i, j, k]);
                                    while idx < xs.len() && xs[idx] <= p[0] {
                                        idx += 1;
                                    }
                                    let (d2, t) = nearest(p, *seed);
                                    *seed = t;
                                    if i == ri.start {
                                        row_seed = t;
                                        if j == rj.start {
                                            plane_seed = t;
                                        }
                                    }
                                    let sign = if (xs.len() - idx) & 1 == 1 { -1.0 } else { 1.0 };
                                    out.buf[row_base + i] = sign * d2.sqrt();
                                }
                            }
                            None => {
                                for i in ri.clone() {
                                    let p = grid.at([i, j, k]);
                                    out.buf[row_base + i] = self.distance(p);
                                }
                            }
                        }
                        *seed = row_seed;
                    }
                    *seed = plane_seed;
                }
            }
            SignMode::Inside(inside) => {
                let nx = grid.dims[0];
                let layer = nx * grid.dims[1];
                for k in rk {
                    let mut plane_seed = *seed;
                    let k_in = k * layer;
                    for j in rj.clone() {
                        let row_in = k_in + j * nx;
                        let row_base = out.stride_y * (j - out.j0) + out.stride_z * (k - out.k0);
                        let mut row_seed = *seed;
                        for i in ri.clone() {
                            let p = grid.at([i, j, k]);
                            let (d2, t) = nearest(p, *seed);
                            *seed = t;
                            if i == ri.start {
                                row_seed = t;
                                if j == rj.start {
                                    plane_seed = t;
                                }
                            }
                            let d = d2.sqrt();
                            out.buf[row_base + i] = if inside[row_in + i] { -d } else { d };
                        }
                        *seed = row_seed;
                    }
                    *seed = plane_seed;
                }
            }
        }
    }
}

pub(super) struct TriYz {
    pub(super) wy_lo: f64,
    pub(super) wy_hi: f64,
    pub(super) wz_lo: f64,
    pub(super) wz_hi: f64,
    pub(super) z_lo: f64,
    pub(super) z_hi: f64,
    pub(super) y_mag: f64,
    pub(super) z_pad: f64,
}

pub(super) enum TriCross {
    Miss,
    Hit(f64),
    Unclear,
}

// Shared by `crossings` and `grid_crossings` so both filter bit-identically.
#[inline]
pub(super) fn tri_yz_bounds(v: [V3; 3]) -> TriYz {
    let y_lo = v[0][1].min(v[1][1]).min(v[2][1]);
    let y_hi = v[0][1].max(v[1][1]).max(v[2][1]);
    let z_lo = v[0][2].min(v[1][2]).min(v[2][2]);
    let z_hi = v[0][2].max(v[1][2]).max(v[2][2]);
    let y_mag = y_lo.abs().max(y_hi.abs());
    let z_mag = z_lo.abs().max(z_hi.abs());
    let y_pad = 64.0 * f64::EPSILON * y_mag;
    let z_pad = 64.0 * f64::EPSILON * z_mag;
    TriYz { wy_lo: y_lo - y_pad, wy_hi: y_hi + y_pad, wz_lo: z_lo - z_pad, wz_hi: z_hi + z_pad, z_lo, z_hi, y_mag, z_pad }
}

#[inline]
pub(super) fn tri_crossing(v: [V3; 3], y: f64, z: f64) -> TriCross {
    let side = |p: V3, q: V3| (q[1] - p[1]) * (z - p[2]) - (q[2] - p[2]) * (y - p[1]);
    let w = [side(v[1], v[2]), side(v[2], v[0]), side(v[0], v[1])];
    if w.iter().all(|&x| x > 0.0) || w.iter().all(|&x| x < 0.0) {
        let total = w[0] + w[1] + w[2];
        TriCross::Hit((w[0] * v[0][0] + w[1] * v[1][0] + w[2] * v[2][0]) / total)
    } else if w.contains(&0.0) && !(w.iter().any(|&x| x > 0.0) && w.iter().any(|&x| x < 0.0)) && w.iter().any(|&x| x != 0.0) {
        TriCross::Unclear
    } else {
        TriCross::Miss
    }
}

#[inline]
pub(super) fn line_sign(xs: &[f64], x: f64) -> f64 {
    if xs.iter().filter(|&&c| c > x).count() % 2 == 1 { -1.0 } else { 1.0 }
}

pub(super) enum SignMode<'a> {
    Lines(&'a [Option<Vec<f64>>]),
    Inside(&'a [bool]),
}

pub(super) struct SlabOut<'a> {
    pub(super) buf: &'a mut [f64],
    pub(super) j0: usize,
    pub(super) k0: usize,
    pub(super) stride_y: usize,
    pub(super) stride_z: usize,
}

pub(super) struct Grid<'a> {
    pub(super) origin: V3,
    pub(super) h: f64,
    pub(super) dims: [usize; 3],
    pub(super) signs: SignMode<'a>,
    pub(super) boxes: Vec<TriBox>,
}

impl Grid<'_> {
    pub(super) fn at(&self, [i, j, k]: [usize; 3]) -> V3 {
        [self.origin[0] + self.h * i as f64, self.origin[1] + self.h * j as f64, self.origin[2] + self.h * k as f64]
    }
}
