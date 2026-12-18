pub const LOOKS: u32 = 1;
pub const SHADOW: u32 = 2;
pub const GROUND: u32 = 4;
pub const QUICK: u32 = 256;
pub const CLEAR: u32 = 512;
pub(crate) const AO: u32 = 1 << 17;

#[derive(Clone, Debug)]
pub struct Shot {
    pub sunaz: f32,
    pub sunel: f32,
    pub sun_e: f32,
    pub exposure: f32,
    pub fade: f32,
    pub flags: u32,
    pub mode: i32,
}
impl Default for Shot {
    fn default() -> Self {
        Shot { sunaz: -50.0, sunel: 52.0, sun_e: 3.2, exposure: 0.6, fade: 2.2, flags: 0, mode: 3 }
    }
}

pub type V = [f32; 3];
fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn mul(a: V, b: f32) -> V {
    [a[0] * b, a[1] * b, a[2] * b]
}
fn dot(a: V, b: V) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[repr(C)]
#[derive(bytemuck::Pod, bytemuck::Zeroable, Clone, Copy)]
pub struct Cam {
    pub eye: [f32; 4],
    pub right: [f32; 4],
    pub up: [f32; 4],
    pub fwd: [f32; 4],
    pub scale: f32,
    pub aspect: f32,
    pub width: u32,
    pub height: u32,
}
#[repr(C)]
#[derive(bytemuck::Pod, bytemuck::Zeroable, Clone, Copy)]
pub struct Lit {
    pub sun: [f32; 4],
    pub sky_e: [f32; 4],
    pub centre: [f32; 4],
    pub exposure: f32,
    pub eps: f32,
    pub flags: u32,
    pub row: u32,
    pub solid: u32,
    pub clear: u32,
    pub sample: u32,
    pub spare: u32,
    pub slice: [f32; 4],
}

fn sky(d: V, ground: bool) -> V {
    if d[2] < 0.0 {
        return [0.30 * if ground { 1.0 } else { 0.6 }; 3];
    }
    let h = (1.0 - d[2]).powi(4);
    add(mul([0.68, 0.75, 0.88], 1.0 - h), mul([1.05, 1.0, 0.95], h))
}

pub fn light(h: &Shot, lo: V, hi: V, yaw: f32, row: u32, roots: [u32; 2]) -> Lit {
    let pi = std::f32::consts::PI;
    let e = sub(hi, lo);
    let scene_centre = mul(add(lo, hi), 0.5);
    let scene_radius = 0.5 * dot(e, e).sqrt();
    let v4 = |v: V, w: f32| [v[0], v[1], v[2], w];
    let (az, el) = ((yaw + h.sunaz) * pi / 180.0, h.sunel * pi / 180.0);
    let sun = [el.cos() * az.cos(), el.cos() * az.sin(), el.sin()];
    let mut sum = [0f64; 3];
    let ground = h.flags & GROUND != 0;
    for a in 0..64 {
        for b in 0..128 {
            let (u, ph) = ((a as f32 + 0.5) / 64.0, 2.0 * pi * (b as f32 + 0.5) / 128.0);
            let r = u.sqrt();
            let c = sky([r * ph.cos(), r * ph.sin(), (1.0 - u).sqrt()], ground);
            for k in 0..3 {
                sum[k] += c[k] as f64;
            }
        }
    }
    let sky_e = sum.map(|s| (pi as f64 * s / 8192.0) as f32);
    let flags = h.flags;
    Lit {
        sun: v4(sun, h.sun_e),
        sky_e: v4(sky_e, lo[2]),
        centre: v4(scene_centre, scene_radius * h.fade),
        exposure: h.exposure,
        eps: 2e-5 * scene_radius,
        flags,
        row,
        solid: if flags & CLEAR != 0 { roots[0] } else { 0 },
        clear: roots[1],
        sample: 0,
        spare: 0,
        slice: [0.0; 4],
    }
}

/// Studio-IBL `Lit` uniform matching `viewport/web/src/studio.ts` `STUDIO_PRESETS`.
pub fn light_studio(h: &Shot, preset: super::studio::StudioPreset, lo: V, hi: V, yaw: f32, row: u32, roots: [u32; 2]) -> Lit {
    let pi = std::f32::consts::PI;
    let e = sub(hi, lo);
    let scene_centre = mul(add(lo, hi), 0.5);
    let scene_radius = 0.5 * dot(e, e).sqrt();
    let v4 = |v: V, w: f32| [v[0], v[1], v[2], w];
    let (sun_az, sun_el, sun_e, exposure, sky_e) = preset.lighting();
    let (az, el) = ((yaw + sun_az) * pi / 180.0, sun_el * pi / 180.0);
    let sun = [el.cos() * az.cos(), el.cos() * az.sin(), el.sin()];
    let flags = h.flags;
    Lit {
        sun: v4(sun, sun_e),
        sky_e: v4(sky_e, lo[2]),
        centre: v4(scene_centre, scene_radius * h.fade.max(2.4)),
        exposure,
        eps: 2e-5 * scene_radius,
        flags,
        row,
        solid: if flags & CLEAR != 0 { roots[0] } else { 0 },
        clear: roots[1],
        sample: 0,
        spare: 0,
        slice: [0.0; 4],
    }
}

pub const SKY_HEIGHTS: usize = 361;
pub const SKY_ROUGHS: usize = 17;
pub fn sky_mirrored() -> &'static [[f32; 4]] {
    static TABLE: std::sync::OnceLock<Vec<[f32; 4]>> = std::sync::OnceLock::new();
    sky_mirrored_in(&TABLE)
}

fn sky_mirrored_in(table: &std::sync::OnceLock<Vec<[f32; 4]>>) -> &[[f32; 4]] {
    // Not Rayon's pool: `sky_mirrored` builds once for all threads, and a Rayon worker
    // entering `into_par_iter` under `OnceLock::get_or_init` would steal a sibling call
    // and self-deadlock on the futex.
    table.get_or_init(|| {
        let total = 2 * SKY_ROUGHS;
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(total);
        let chunk = total.div_ceil(threads);
        std::thread::scope(|s| {
            let parts: Vec<_> = (0..total)
                .step_by(chunk)
                .map(|start| {
                    let end = (start + chunk).min(total);
                    s.spawn(move || (start..end).flat_map(|row| sky_row(row < SKY_ROUGHS, row % SKY_ROUGHS)).collect::<Vec<_>>())
                })
                .collect();
            let mut out = Vec::with_capacity(total * SKY_HEIGHTS);
            for p in parts {
                out.extend(p.join().unwrap());
            }
            out
        })
    })
}
fn sky_row(ground: bool, k: usize) -> Vec<[f32; 4]> {
    const N: usize = 2048;
    let pi = std::f64::consts::PI;
    let r = (k as f64 / (SKY_ROUGHS - 1) as f64).max(0.02);
    let a2 = (r * r) * (r * r);
    (0..SKY_HEIGHTS)
        .map(|j| {
            let el = -0.5 * pi + pi * j as f64 / (SKY_HEIGHTS - 1) as f64;
            let n = [el.cos(), 0.0, el.sin()];
            let t = [-el.sin(), 0.0, el.cos()];
            let b = [0.0, 1.0, 0.0];
            let (mut sum, mut weight) = ([0f64; 3], 0f64);
            for i in 0..N {
                let u = (i as f64 + 0.5) / N as f64;
                let v = (i as u32).reverse_bits() as f64 / 4294967296.0;
                let cos_h = ((1.0 - u) / (1.0 + (a2 - 1.0) * u)).sqrt();
                let sin_h = (1.0 - cos_h * cos_h).max(0.0).sqrt();
                let ph = 2.0 * pi * v;
                let h: [f64; 3] = std::array::from_fn(|q| t[q] * sin_h * ph.cos() + b[q] * sin_h * ph.sin() + n[q] * cos_h);
                let l: [f64; 3] = std::array::from_fn(|q| 2.0 * cos_h * h[q] - n[q]);
                let nl = l[0] * n[0] + l[2] * n[2];
                if nl <= 0.0 {
                    continue;
                }
                let c = sky([l[0] as f32, l[1] as f32, l[2] as f32], ground);
                for q in 0..3 {
                    sum[q] += c[q] as f64 * nl;
                }
                weight += nl;
            }
            [(sum[0] / weight) as f32, (sum[1] / weight) as f32, (sum[2] / weight) as f32, 0.0]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lamp_and_the_sky() {
        let mut h = Shot { flags: LOOKS | GROUND, mode: 0, ..Shot::default() };
        let (lo, hi) = ([-3.0, -4.0, 0.0], [3.0, 4.0, 0.0]);
        let lit = light(&h, lo, hi, 0.0, 16, [5, 9]);
        let (az, el) = ((-50f32).to_radians(), 52f32.to_radians());
        for (k, want) in [el.cos() * az.cos(), el.cos() * az.sin(), el.sin()].into_iter().enumerate() {
            assert!((lit.sun[k] - want).abs() < 1e-6);
        }
        assert_eq!((lit.sun[3], lit.sky_e[3], lit.centre[3], lit.eps), (3.2, 0.0, 5.0 * 2.2, 2e-5 * 5.0));
        assert!(lit.sky_e[2] > 0.88 * 3.0 && lit.sky_e[2] < 0.95 * 3.3, "{:?}", lit.sky_e);
        assert_eq!((lit.solid, lit.clear, lit.row), (0, 9, 16));
        h.flags |= CLEAR | QUICK;
        assert_eq!(light(&h, lo, hi, 0.0, 16, [5, 9]).solid, 5);
    }

    #[test]
    fn sky_mirrored_in_rayon_does_not_deadlock() {
        use rayon::prelude::*;
        use std::sync::{OnceLock, mpsc};
        use std::time::Duration;

        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(16).build().unwrap();
            let table: OnceLock<Vec<[f32; 4]>> = OnceLock::new();
            let lens: Vec<usize> = pool.install(|| {
                let (_, res) = rayon::join(|| sky_mirrored_in(&table).len(), || (0..64).into_par_iter().map(|_| sky_mirrored_in(&table).len()).collect::<Vec<usize>>());
                res
            });
            _ = tx.send(lens);
        });
        let lens = rx.recv_timeout(Duration::from_secs(60)).expect("sky_mirrored deadlocked inside 16-thread Rayon par_iter");
        assert!(lens.iter().all(|&n| n == 2 * SKY_ROUGHS * SKY_HEIGHTS));
    }
}
