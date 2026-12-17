mod bounds_and_slopes;
mod integration;

use super::adaptive::{Integrals, Tested};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_points};
use ink_core::interval::I;
use ink_core::tape::{OWN_TAPE_AT_MOST, Tape};
use std::sync::Arc;

fn xorshift(mut seed: u64) -> impl FnMut() -> f64 {
    move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn grid_count(t: &Tape, ctx: &Ctx, bx: [I; 3], w: V3) -> (f64, f64) {
    let n: usize = 40;
    let mut v = Vec::new();
    let pts: Vec<V3> = (0..n * n * n).map(|i| std::array::from_fn(|k| bx[k].lo + w[k] * (((i / n.pow(k as u32)) % n) as f64 + 0.5) / n as f64)).collect();
    eval_points(t, ctx, &pts, &mut v);
    let vol = w[0] * w[1] * w[2];
    (v.iter().filter(|&&x| x < 0.0).count() as f64 / pts.len() as f64 * vol, 3.0 / n as f64 * vol)
}

fn volume_test(t: &Arc<Tape>, ctx: &Ctx, bx: [I; 3]) -> Option<Tested> {
    Integrals { shape: t, gs: &[None], moments: false, tight_moments: false, skip_est: false, about: [0.0; 3], ctx, n: 1 }.test(t, bx, OWN_TAPE_AT_MOST)
}

fn same_slopes(a: [I; 3], c: [I; 3]) -> bool {
    a.iter().zip(&c).all(|(u, v)| u.lo.to_bits() == v.lo.to_bits() && u.hi.to_bits() == v.hi.to_bits())
}

fn cylinder() -> (Arc<Tape>, V3, V3) {
    let mut b = crate::test_fields::B::new();
    let cyl = b.cylinder_z(7.3, 41.9, 5.1);
    (Arc::new(b.tape(cyl)), [-8.0, -8.0, 5.1 - 21.5], [8.0, 8.0, 5.1 + 21.5])
}
