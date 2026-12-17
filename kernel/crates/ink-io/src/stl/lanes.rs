use super::*;

pub(super) struct TriBox {
    pub(super) axes: [[f32; 3]; 3],
    pub(super) lo: V3,
    pub(super) hi: V3,
    pub(super) t: u32,
}

// Scaled by 1 - 2e-6 so f32 axis rounding never overstates a distance.
#[inline(always)]
pub(super) fn tri_box_d2(tb: &TriBox, c: V3, half: V3) -> (f64, f64) {
    let (mut boxed, mut at) = (0.0, 0.0);
    for a in 0..3 {
        let u = [tb.axes[a][0] as f64, tb.axes[a][1] as f64, tb.axes[a][2] as f64];
        let x = u[0] * c[0] + u[1] * c[1] + u[2] * c[2];
        let r = u[0].abs() * half[0] + u[1].abs() * half[1] + u[2].abs() * half[2];
        let e = fmax64(tb.lo[a] - x, x - tb.hi[a]);
        let eb = fmax64(e - r, 0.0);
        let ep = fmax64(e, 0.0);
        boxed += eb * eb;
        at += ep * ep;
    }
    (boxed * (1.0 - 2e-6), at * (1.0 - 2e-6))
}

#[inline(always)]
pub(super) fn fmax64(a: f64, b: f64) -> f64 {
    if a > b { a } else { b }
}

// Outward-safe: the 4e-6 relative margin is over 30 f32 ULPs.
#[inline(always)]
pub(super) fn most_f32(d2: f64, pad: f64) -> f32 {
    let r = d2.sqrt() * (1.0 + 4e-6) + pad;
    (r * r) as f32
}

#[inline(always)]
pub(super) fn fmax(a: f32, b: f32) -> f32 {
    if a > b { a } else { b }
}

// Fused only with hardware FMA; the f32 box bounds are widened for either rounding.
#[inline(always)]
pub(super) fn mul_add32(a: f32, b: f32, c: f32) -> f32 {
    if cfg!(target_feature = "fma") { a.mul_add(b, c) } else { a * b + c }
}

#[inline(always)]
pub(super) fn f32_hi(x: f64) -> f32 {
    (x * (1.0 + 1e-6) + f32::MIN_POSITIVE as f64) as f32
}

#[inline(always)]
pub(super) fn f32_lo(x: f64) -> f32 {
    (x * (1.0 - 1e-6)).max(0.0) as f32
}

#[derive(Default)]
pub(super) struct BoxesF32 {
    pub(super) anchor: V3,
    pub(super) pad: f64,
    pub(super) lanes: Vec<LaneF32>,
    pub(super) lane_key: Vec<f32>,
}

impl BoxesF32 {
    #[inline(always)]
    pub(super) fn pack_lanes(&mut self, sorted: &[u32], mut entry: impl FnMut(u32) -> ([[f32; 3]; 3], [f32; 3], [f32; 3], u32)) {
        self.lanes.clear();
        for chunk in sorted.chunks(LW) {
            let mut lane = EMPTY_LANE_F32;
            for (j, &k) in chunk.iter().enumerate() {
                let (axes, lo, hi, t) = entry(k);
                for a in 0..3 {
                    let ax = &mut lane.axes[a];
                    ax.ux[j] = axes[a][0];
                    ax.uy[j] = axes[a][1];
                    ax.uz[j] = axes[a][2];
                    ax.lo[j] = lo[a];
                    ax.hi[j] = hi[a];
                }
                lane.t[j] = t;
            }
            self.lanes.push(lane);
        }
    }

    pub(super) fn near(&self, parent: &Block, b: &Block, reach: f64, w: &Witness, out: &mut Vec<(f32, u32)>) {
        out.clear();
        let dist_c = norm(sub(b.c, parent.c));
        let key_limit = f32_hi((reach + dist_c + b.r) * (1.0 + 4e-6) + self.pad);
        let nlanes = self.lane_key.partition_point(|&k| k <= key_limit);
        let dc = [(b.c[0] - self.anchor[0]) as f32, (b.c[1] - self.anchor[1]) as f32, (b.c[2] - self.anchor[2]) as f32];
        let half = [(b.half[0] * (1.0 + 1e-5)) as f32, (b.half[1] * (1.0 + 1e-5)) as f32, (b.half[2] * (1.0 + 1e-5)) as f32];
        let r2 = most_f32(reach * reach, self.pad);
        let qa = sub(w.q, self.anchor);
        let dca = sub(b.c, self.anchor);
        let span = 1.0 + norm(qa) + norm(dca) + w.r;
        let q32 = qa.map(|x| x as f32);
        // Rounding the frame, q and the bounds to f32 moves |x - q| by under 1e-5 of their sizes.
        let far_pad = (1e-5 * norm(qa) + 4.0 * self.pad) as f32;
        let near_q = f32_hi((w.dq2 + self.pad * (2.0 * w.dq + self.pad)) * (1.0 + 1e-5));
        let two_r = f32_hi(2.0 * w.r * (1.0 + 1e-5));
        let pad32 = f32_hi(self.pad);
        let lanes = &self.lanes[..nlanes];
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        {
            if std::arch::is_x86_feature_detected!("avx512f") && std::arch::is_x86_feature_detected!("fma") {
                // SAFETY: runtime-checked avx512f + fma support.
                unsafe {
                    near_lanes_avx512(lanes, dc, half, r2, q32, far_pad, near_q, two_r, pad32, b, w, dca, qa, span, out);
                }
                return;
            }
            if std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma") {
                // SAFETY: runtime-checked avx2 + fma support.
                unsafe {
                    near_lanes_avx2(lanes, dc, half, r2, q32, far_pad, near_q, two_r, pad32, b, w, dca, qa, span, out);
                }
                return;
            }
        }
        near_lanes_impl::<false>(lanes, dc, half, r2, q32, far_pad, near_q, two_r, pad32, b, w, dca, qa, span, out);
    }
}

#[inline(always)]
fn fma32<const FMA: bool>(a: f32, b: f32, c: f32) -> f32 {
    if FMA { a.mul_add(b, c) } else { mul_add32(a, b, c) }
}

#[inline(always)]
fn near_lanes_impl<const FMA: bool>(
    lanes: &[LaneF32],
    dc: [f32; 3],
    half: [f32; 3],
    r2: f32,
    q32: [f32; 3],
    far_pad: f32,
    near_q: f32,
    two_r: f32,
    pad32: f32,
    b: &Block,
    w: &Witness,
    dca: V3,
    qa: V3,
    span: f64,
    out: &mut Vec<(f32, u32)>,
) {
    for (li, l) in lanes.iter().enumerate() {
        let mut d2_box = [0.0f32; LW];
        let mut d2_ctr = [0.0f32; LW];
        for ax in &l.axes {
            for j in 0..LW {
                let x = fma32::<FMA>(ax.uz[j], dc[2], fma32::<FMA>(ax.uy[j], dc[1], ax.ux[j] * dc[0]));
                let r = fma32::<FMA>(ax.uz[j].abs(), half[2], fma32::<FMA>(ax.uy[j].abs(), half[1], ax.ux[j].abs() * half[0]));
                let e = fmax(ax.lo[j] - x, x - ax.hi[j]);
                let eb = fmax(e - r, 0.0);
                let ep = fmax(e, 0.0);
                d2_box[j] = fma32::<FMA>(eb, eb, d2_box[j]);
                d2_ctr[j] = fma32::<FMA>(ep, ep, d2_ctr[j]);
            }
        }
        let mut m = 0u32;
        for j in 0..LW {
            m |= ((d2_box[j] <= r2) as u32) << j;
        }
        if m != 0 {
            // Each entry is within far of q; long slivers this keeps, beyond_lane bounds per axis.
            let (mut off2, mut half2) = ([0.0f32; LW], [0.0f32; LW]);
            for ax in &l.axes {
                for j in 0..LW {
                    let yq = fma32::<FMA>(ax.uz[j], q32[2], fma32::<FMA>(ax.uy[j], q32[1], ax.ux[j] * q32[0]));
                    let o = 0.5 * (ax.lo[j] + ax.hi[j]) - yq;
                    let h = 0.5 * (ax.hi[j] - ax.lo[j]);
                    off2[j] = fma32::<FMA>(o, o, off2[j]);
                    half2[j] = fma32::<FMA>(h, h, half2[j]);
                }
            }
            let mut beyond = 0u32;
            for j in 0..LW {
                let far = (off2[j].sqrt() + half2[j].sqrt()) * (1.0 + 1e-5) + far_pad;
                let d = fmax(d2_ctr[j].sqrt() * (1.0 - 1e-5) - pad32, 0.0);
                beyond |= ((d * d > fma32::<FMA>(two_r, far, near_q)) as u32) << j;
            }
            m &= !beyond;
        }
        if m != 0 {
            m &= !beyond_lane(l, b, w, dca, qa, span);
        }
        while m != 0 {
            let j = m.trailing_zeros() as usize;
            out.push((d2_ctr[j], (LW * li + j) as u32));
            m &= m - 1;
        }
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2,fma")]
unsafe fn near_lanes_avx2(
    lanes: &[LaneF32],
    dc: [f32; 3],
    half: [f32; 3],
    r2: f32,
    q32: [f32; 3],
    far_pad: f32,
    near_q: f32,
    two_r: f32,
    pad32: f32,
    b: &Block,
    w: &Witness,
    dca: V3,
    qa: V3,
    span: f64,
    out: &mut Vec<(f32, u32)>,
) {
    near_lanes_impl::<true>(lanes, dc, half, r2, q32, far_pad, near_q, two_r, pad32, b, w, dca, qa, span, out);
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx512f,fma")]
unsafe fn near_lanes_avx512(
    lanes: &[LaneF32],
    dc: [f32; 3],
    half: [f32; 3],
    r2: f32,
    q32: [f32; 3],
    far_pad: f32,
    near_q: f32,
    two_r: f32,
    pad32: f32,
    b: &Block,
    w: &Witness,
    dca: V3,
    qa: V3,
    span: f64,
    out: &mut Vec<(f32, u32)>,
) {
    near_lanes_impl::<true>(lanes, dc, half, r2, q32, far_pad, near_q, two_r, pad32, b, w, dca, qa, span, out);
}

#[inline(always)]
fn scan_lanes_impl<const FMA: bool>(lanes: &[LaneF32], dp: [f32; 3], lane_d2: &mut [[f32; LW]]) -> ([f32; LW], [u32; LW]) {
    let mut least = [f32::INFINITY; LW];
    let mut least_at = [0u32; LW];
    for (w, (l, out)) in lanes.iter().zip(lane_d2.iter_mut()).enumerate() {
        let mut d2 = [0.0f32; LW];
        for ax in &l.axes {
            for j in 0..LW {
                let x = fma32::<FMA>(ax.uz[j], dp[2], fma32::<FMA>(ax.uy[j], dp[1], ax.ux[j] * dp[0]));
                let e = fmax(fmax(ax.lo[j] - x, x - ax.hi[j]), 0.0);
                d2[j] = fma32::<FMA>(e, e, d2[j]);
            }
        }
        for j in 0..LW {
            let nearer = d2[j] < least[j];
            least[j] = if nearer { d2[j] } else { least[j] };
            least_at[j] = if nearer { w as u32 } else { least_at[j] };
        }
        *out = d2;
    }
    (least, least_at)
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2,fma")]
unsafe fn scan_lanes_avx2(lanes: &[LaneF32], dp: [f32; 3], lane_d2: &mut [[f32; LW]]) -> ([f32; LW], [u32; LW]) {
    scan_lanes_impl::<true>(lanes, dp, lane_d2)
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx512f,fma")]
unsafe fn scan_lanes_avx512(lanes: &[LaneF32], dp: [f32; 3], lane_d2: &mut [[f32; LW]]) -> ([f32; LW], [u32; LW]) {
    scan_lanes_impl::<true>(lanes, dp, lane_d2)
}

#[inline]
pub(super) fn scan_lanes(lanes: &[LaneF32], dp: [f32; 3], lane_d2: &mut [[f32; LW]]) -> ([f32; LW], [u32; LW]) {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        if std::arch::is_x86_feature_detected!("avx512f") && std::arch::is_x86_feature_detected!("fma") {
            // SAFETY: runtime-checked avx512f + fma support.
            return unsafe { scan_lanes_avx512(lanes, dp, lane_d2) };
        }
        if std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma") {
            // SAFETY: runtime-checked avx2 + fma support.
            return unsafe { scan_lanes_avx2(lanes, dp, lane_d2) };
        }
    }
    scan_lanes_impl::<false>(lanes, dp, lane_d2)
}

// Which of a lane's entries are farther than the witness from every point of b, each
// bounded in its own frame y = U x, U orthonormal to 1e-6 and |U (p - c)|_a <= s_a:
// |p - x|^2 - |p - q|^2 >= sum_a min over y_a in [lo_a, hi_a] of
// (1 - 4e-6) (y_a - yc_a)^2 - 2 s_a |y_a - yq_a| - dq^2, each a convex quadratic either side of
// yq_a, least at its stationary point clamped to its side.
#[inline(always)]
pub(super) fn axis_least(u: V3, lo: f64, hi: f64, b: &Block, r: f64, dc: V3, dq: V3) -> f64 {
    const K: f64 = 1.0 - 4e-6;
    let yc = u[0] * dc[0] + u[1] * dc[1] + u[2] * dc[2];
    let yq = u[0] * dq[0] + u[1] * dq[1] + u[2] * dq[2];
    let s = ((u[0].abs() * b.half[0] + u[1].abs() * b.half[1] + u[2].abs() * b.half[2] + 2.0 * b.slack).min(r) * (1.0 + 1e-5)) + 4e-6 * r;
    let at_q = hi.min(yq).max(lo);
    let right = hi.min((yc + s / K).max(at_q)).max(lo);
    let left = hi.min((yc - s / K).min(at_q)).max(lo);
    let f = |y: f64| K * (y - yc) * (y - yc) - 2.0 * s * (y - yq).abs();
    f(right).min(f(left))
}

// Rounding moves the sum by under 1e-15 of the largest square, far below this.
#[inline(always)]
pub(super) fn axes_beyond(g: f64, dq2: f64, span: f64, size: f64) -> bool {
    g > dq2 + 1e-13 * (span + size) * (span + size)
}

#[inline(always)]
pub(super) fn beyond_lane(l: &LaneF32, b: &Block, w: &Witness, dc: V3, dq: V3, span: f64) -> u32 {
    let mut g = [0.0f64; LW];
    let mut size = [0.0f64; LW];
    for ax in &l.axes {
        for j in 0..LW {
            let (lo, hi) = (ax.lo[j] as f64, ax.hi[j] as f64);
            g[j] += axis_least([ax.ux[j] as f64, ax.uy[j] as f64, ax.uz[j] as f64], lo, hi, b, w.r, dc, dq);
            size[j] += lo.abs() + hi.abs();
        }
    }
    let mut m = 0u32;
    for j in 0..LW {
        m |= (axes_beyond(g[j], w.dq2, span, size[j]) as u32) << j;
    }
    m
}

#[derive(Clone, Copy)]
#[repr(C)]
pub(super) struct AxisLane {
    pub(super) ux: [f32; LW],
    pub(super) uy: [f32; LW],
    pub(super) uz: [f32; LW],
    pub(super) lo: [f32; LW],
    pub(super) hi: [f32; LW],
}

#[derive(Clone, Copy)]
#[repr(C, align(64))]
pub(super) struct LaneF32 {
    pub(super) axes: [AxisLane; 3],
    pub(super) t: [u32; LW],
}

pub(super) const EMPTY_AXIS_LANE: AxisLane = AxisLane { ux: [0.0; LW], uy: [0.0; LW], uz: [0.0; LW], lo: [f32::INFINITY; LW], hi: [f32::NEG_INFINITY; LW] };

pub(super) const EMPTY_LANE_F32: LaneF32 = LaneF32 { axes: [EMPTY_AXIS_LANE; 3], t: [0; LW] };

#[derive(Default)]
pub(super) struct Scratch {
    pub(super) near: Vec<(f32, u32)>,
    pub(super) bins: Vec<u8>,
    pub(super) sorted: Vec<u32>,
    pub(super) top: BoxesF32,
    pub(super) mid: BoxesF32,
    pub(super) lane_d2: Vec<[f32; LW]>,
}

// How many of the ascending keys are at most limit, without a branch per step.
#[inline(always)]
pub(super) fn count_at_most(keys: &[f32], limit: f32) -> usize {
    let (mut base, mut n) = (0usize, keys.len());
    if n == 0 {
        return 0;
    }
    while n > 1 {
        let half = n / 2;
        base = if keys[base + half] <= limit { base + half } else { base };
        n -= half;
    }
    base + (keys[base] <= limit) as usize
}

pub(super) fn bin_sort(near: &[(f32, u32)], bins: &mut Vec<u8>, sorted: &mut Vec<u32>, lane_key: &mut Vec<f32>, key_scale: f64) {
    const BINS: usize = 64;
    let (mut lo_d2, mut hi_d2) = (f32::INFINITY, 0.0f32);
    for &(d2, _) in near {
        lo_d2 = lo_d2.min(d2);
        hi_d2 = hi_d2.max(d2);
    }
    let lo_d = lo_d2.sqrt();
    let span = hi_d2.sqrt() - lo_d;
    let scale = if span > 0.0 { BINS as f32 / span } else { 0.0 };
    bins.clear();
    bins.extend(near.iter().map(|x| (((x.0.sqrt() - lo_d) * scale) as usize).min(BINS - 1) as u8));
    let mut start = [0usize; BINS + 1];
    let mut least = [f32::INFINITY; BINS];
    for (&(d2, _), &bin) in near.iter().zip(bins.iter()) {
        start[bin as usize + 1] += 1;
        least[bin as usize] = least[bin as usize].min(d2);
    }
    for bin in 0..BINS {
        start[bin + 1] += start[bin];
    }
    sorted.resize(near.len(), 0);
    let mut next = start;
    for (&(_, k), &bin) in near.iter().zip(bins.iter()) {
        sorted[next[bin as usize]] = k;
        next[bin as usize] += 1;
    }
    lane_key.clear();
    let mut bin = 0usize;
    for idx in (0..sorted.len()).step_by(LW) {
        while bin + 1 < BINS && start[bin + 1] <= idx {
            bin += 1;
        }
        lane_key.push(f32_lo((least[bin] as f64).sqrt() * key_scale));
    }
}

// A point q dq or less from a block's centre c, within rounding of the mesh. For p within r
// of c and x on a triangle, |p - x|^2 - |p - q|^2 = |c - x|^2 - |c - q|^2 + 2 (p - c).(q - x)
// >= |c - x|^2 - dq^2 - 2 r |x - q|: where that exceeds the room for q's rounding for every x,
// the mesh is nearer every point of the block than the triangle is, which is never the nearest.
#[derive(Clone, Copy)]
pub(super) struct Witness {
    pub(super) q: V3,
    pub(super) dq: f64,
    // The block's radius, and dq^2 plus the room for q being off the mesh by rounding.
    pub(super) r: f64,
    pub(super) dq2: f64,
}

impl Witness {
    // Bounds both q's off-triangle rounding and closest_on_triangle's distance error across b,
    // scaled by vertex and block coordinates so large cancelling operands are covered.
    pub(super) fn off(b: &Block, q: V3, corners: [V3; 3]) -> f64 {
        let scale = corners.into_iter().flatten().chain(q).chain(b.lo).chain(b.hi).fold(0.0f64, |m, x| m.max(x.abs()));
        4.0 * b.slack + 1e-8 * scale
    }

    pub(super) fn of(b: &Block, d2: f64, q: V3, corners: [V3; 3]) -> Witness {
        let dq = d2.sqrt() * (1.0 + 1e-9) + 4.0 * b.slack;
        let r = b.r + 2.0 * b.slack;
        let off = Self::off(b, q, corners);
        Witness { q, dq, r, dq2: dq * dq * (1.0 + 1e-9) + 2.0 * off * (dq + r) + off * off }
    }

    // True when what lies at least d from b's centre and within far of q is farther than q
    // from every point of b.
    #[inline(always)]
    pub(super) fn beyond(&self, b: &Block, d: f64, far: f64) -> bool {
        let d = d - 4.0 * b.slack;
        d > 0.0 && d * d > (self.dq2 + 2.0 * self.r * far) * (1.0 + 1e-6)
    }
}

pub(super) struct Block {
    pub(super) lo: V3,
    pub(super) hi: V3,
    pub(super) c: V3,
    pub(super) half: V3,
    pub(super) r: f64,
    pub(super) slack: f64,
}

impl Block {
    pub(super) fn of(lo: V3, hi: V3) -> Block {
        let c = std::array::from_fn(|k| 0.5 * (lo[k] + hi[k]));
        let half: V3 = std::array::from_fn(|k| 0.5 * (hi[k] - lo[k]) * (1.0 + 1e-9));
        let slack = 1e-12 * (1.0 + lo.iter().chain(&hi).fold(0.0f64, |m, x| m.max(x.abs())));
        Block { lo, hi, c, half, r: norm(half) * (1.0 + 1e-9), slack }
    }
}
