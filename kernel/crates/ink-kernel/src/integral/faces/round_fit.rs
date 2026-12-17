use super::{EPS, FittedBoth, FittedBound, RegionMeta, Round, UNDERFLOW};
use ink_core::V3;

struct RoundFit {
    m: V3,
    ends: [[f64; 2]; 3],
    at: [f64; 3],
    err: f64,
    u: [f64; 3],
    g: V3,
    a: [f64; 3],
    shift: f64,
    moved: f64,
}

#[inline(always)]
fn fit_core(round: &Round, rabs: &[[f64; 4]; 3], c: V3, x: &[[f64; 2]; 3]) -> RoundFit {
    let m: V3 = [0.5 * x[0][0] + 0.5 * x[0][1], 0.5 * x[1][0] + 0.5 * x[1][1], 0.5 * x[2][0] + 0.5 * x[2][1]];
    let ends: [[f64; 2]; 3] = [[x[0][0] - m[0], x[0][1] - m[0]], [x[1][0] - m[1], x[1][1] - m[1]], [x[2][0] - m[2], x[2][1] - m[2]]];
    let w: V3 = [ends[0][0].abs().max(ends[0][1].abs()), ends[1][0].abs().max(ends[1][1].abs()), ends[2][0].abs().max(ends[2][1].abs())];
    let from: V3 = [m[0] - c[0], m[1] - c[1], m[2] - c[2]];
    let fw: V3 = [from[0].abs() + w[0], from[1].abs() + w[1], from[2].abs() + w[2]];
    let rows = &round.rows;
    let (mut at, mut size) = ([0.0; 3], 0.0);
    for i in 0..round.n {
        let row = &rows[i];
        at[i] = row[0] + row[1] * from[0] + row[2] * from[1] + row[3] * from[2];
        size += rabs[i][0] + rabs[i][1] * fw[0] + rabs[i][2] * fw[1] + rabs[i][3] * fw[2];
    }
    let err = 64.0 * EPS * size + UNDERFLOW;
    let len = (at[0] * at[0] + at[1] * at[1] + at[2] * at[2]).sqrt();
    let u: [f64; 3] = if len > 1e-140 && len < 1e140 { at.map(|v| v / len * (1.0 - 8.0 * EPS)) } else { [0.0; 3] };
    let g: V3 = if round.n == 2 {
        [u[0] * rows[0][1] + u[1] * rows[1][1], u[0] * rows[0][2] + u[1] * rows[1][2], u[0] * rows[0][3] + u[1] * rows[1][3]]
    } else {
        [
            u[0] * rows[0][1] + u[1] * rows[1][1] + u[2] * rows[2][1],
            u[0] * rows[0][2] + u[1] * rows[1][2] + u[2] * rows[2][2],
            u[0] * rows[0][3] + u[1] * rows[1][3] + u[2] * rows[2][3],
        ]
    };
    let (mut a, mut shift, mut moved) = ([0.0; 3], 0.0, 0.0);
    for k in 0..3 {
        let sg = round.s * g[k];
        a[k] = sg + round.q[k];
        let t = round.q[k] * from[k];
        shift += t;
        moved += (sg.abs() + round.q[k].abs()) * w[k] + t.abs();
    }
    RoundFit { m, ends, at, err, u, g, a, shift, moved }
}

impl RoundFit {
    #[inline(always)]
    fn tangent(&self, n: usize) -> f64 {
        let t = if n == 2 { self.u[0] * self.at[0] + self.u[1] * self.at[1] } else { self.u[0] * self.at[0] + self.u[1] * self.at[1] + self.u[2] * self.at[2] };
        t - self.err
    }
}

/// Evaluates the upper chord `max_{corner} (|L(corner)| - g . d)` over the corners distinct under `reads`.
#[inline]
fn chord_top(round: &Round, reads: u8, at: [f64; 3], g: V3, ends: [[f64; 2]; 3]) -> f64 {
    let rows = &round.rows;
    let eval4 = |d0: [f64; 4], d1: [f64; 4], d2: [f64; 4]| -> f64 {
        let mut sq = [0.0; 4];
        if round.n == 2 {
            let (r0, r1) = (&rows[0], &rows[1]);
            for c in 0..4 {
                let v0 = at[0] + r0[1] * d0[c] + r0[2] * d1[c] + r0[3] * d2[c];
                let v1 = at[1] + r1[1] * d0[c] + r1[2] * d1[c] + r1[3] * d2[c];
                sq[c] = v0 * v0 + v1 * v1;
            }
        } else {
            let (r0, r1, r2) = (&rows[0], &rows[1], &rows[2]);
            for c in 0..4 {
                let v0 = at[0] + r0[1] * d0[c] + r0[2] * d1[c] + r0[3] * d2[c];
                let v1 = at[1] + r1[1] * d0[c] + r1[2] * d1[c] + r1[3] * d2[c];
                let v2 = at[2] + r2[1] * d0[c] + r2[2] * d1[c] + r2[3] * d2[c];
                sq[c] = v0 * v0 + v1 * v1 + v2 * v2;
            }
        }
        let rt = [sq[0].sqrt(), sq[1].sqrt(), sq[2].sqrt(), sq[3].sqrt()];
        let mut m = f64::NEG_INFINITY;
        for c in 0..4 {
            m = m.max(rt[c] - (g[0] * d0[c] + g[1] * d1[c] + g[2] * d2[c]));
        }
        m
    };
    let (x0, x1) = (ends[0][0], ends[0][1]);
    let (y0, y1) = (ends[1][0], ends[1][1]);
    let (z0, z1) = (ends[2][0], ends[2][1]);
    match reads {
        0b011 => eval4([x0, x1, x0, x1], [y0, y0, y1, y1], [z0; 4]),
        0b101 => eval4([x0, x1, x0, x1], [y0; 4], [z0, z0, z1, z1]),
        0b110 => eval4([x0; 4], [y0, y1, y0, y1], [z0, z0, z1, z1]),
        0b111 => eval4([x0, x1, x0, x1], [y0, y0, y1, y1], [z0; 4]).max(eval4([x0, x1, x0, x1], [y0, y0, y1, y1], [z1; 4])),
        _ => {
            let mut top = f64::NEG_INFINITY;
            for corner in 0..8usize {
                if (corner & !(reads as usize)) != 0 {
                    continue;
                }
                let d = [ends[0][corner & 1], ends[1][(corner >> 1) & 1], ends[2][(corner >> 2) & 1]];
                let mut sq = 0.0;
                for i in 0..round.n {
                    let row = &rows[i];
                    let v = at[i] + row[1] * d[0] + row[2] * d[1] + row[3] * d[2];
                    sq += v * v;
                }
                top = top.max(sq.sqrt() - (g[0] * d[0] + g[1] * d[1] + g[2] * d[2]));
            }
            top
        }
    }
}

/// Fits only the linear bound needed for `UPPER` (skips the 4/8-corner chord loop whenever `UPPER == (s > 0.0)`).
pub(super) fn fit_bound<const UPPER: bool>(round: &Round, meta: &RegionMeta, r_idx: usize, x: &[[f64; 2]; 3]) -> FittedBound {
    let f = fit_core(round, &meta.round_row_abs[r_idx], meta.c, x);
    let v = if UPPER == (round.s > 0.0) { f.tangent(round.n) } else { chord_top(round, meta.round_l_reads[r_idx], f.at, f.g, f.ends) + f.err };
    let r = if UPPER {
        let l = round.s * v + f.shift + round.k.lo;
        let pad = 16.0 * EPS * ((round.s * v).abs() + f.moved + round.k.lo.abs()) + f64::MIN_POSITIVE;
        l - pad
    } else {
        let h = round.s * v + f.shift + round.k.hi;
        let pad = 16.0 * EPS * ((round.s * v).abs() + f.moved + round.k.hi.abs()) + f64::MIN_POSITIVE;
        h + pad
    };
    FittedBound { r, a: f.a, c: f.m }
}

/// Fits BOTH inner (`r_in`) and outer (`r_out`) linear bounds for a round face in a single pass.
pub(super) fn fit_both(round: &Round, meta: &RegionMeta, r_idx: usize, x: &[[f64; 2]; 3]) -> FittedBoth {
    let f = fit_core(round, &meta.round_row_abs[r_idx], meta.c, x);
    let tangent = f.tangent(round.n);
    let chord = chord_top(round, meta.round_l_reads[r_idx], f.at, f.g, f.ends) + f.err;
    let (v_out, v_in) = if round.s > 0.0 { (tangent, chord) } else { (chord, tangent) };
    let l = round.s * v_out + f.shift + round.k.lo;
    let pad_out = 16.0 * EPS * ((round.s * v_out).abs() + f.moved + round.k.lo.abs()) + f64::MIN_POSITIVE;
    let h = round.s * v_in + f.shift + round.k.hi;
    let pad_in = 16.0 * EPS * ((round.s * v_in).abs() + f.moved + round.k.hi.abs()) + f64::MIN_POSITIVE;
    FittedBoth { r_out: l - pad_out, r_in: h + pad_in, a: f.a, c: f.m }
}

/// Lazily computes `apart = hi - lo` for a single open round face.
pub(super) fn fit_apart(round: &Round, meta: &RegionMeta, r_idx: usize, x: &[[f64; 2]; 3]) -> f64 {
    let fb = fit_both(round, meta, r_idx, x);
    fb.r_in - fb.r_out
}
