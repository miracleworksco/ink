//! Sampled-grid raymarching, normal accuracy, own-formula dispatch, and grid-driven paint:
//! - `the_grids_ball_is_not_the_sphere_it_was_sampled_from` (CPU): verifies the sampled grid
//!   interpolant differs from the analytical sphere (> 0.05 mm).
//! - `a_part_drawn_from_a_sampled_grid_is_the_grids_interpolant` (GPU): renders a grid-backed
//!   body (half its boxes naming an own formula) via `Passes` and checks hit depths (<= 1 µm)
//!   and world-space normals (<= 0.5 deg) against double-precision CPU raymarching.
//! - `a_paint_that_reads_a_grid_colours_the_part_where_the_ray_lands` (GPU): verifies a paint
//!   formula reading a grid derivative (component 1) colours the surface with > 0.8 pixel
//!   correlation against CPU `ink-core` evaluation.
use super::{harness, kernel, model};

use harness::{gpu_with_limits, one_at_a_time};
use ink_viewport::compiled::{Changing, Step};
use ink_viewport::grids::Grid;
use ink_viewport::lit::shots::{self, Cam, LOOKS, Shot};
use ink_viewport::lit::{GBUF_BYTES, Passes, looks};
use ink_viewport::scene::{Anchor, Scene};
use ink_viewport::shapes::{self, March, Part, Shapes, WindowBox};
use model::*;

const SIZE: (usize, usize) = (240, 150);
const H: f64 = 0.25;
const N: u32 = 33;
const C: V = [4.2, 3.9, 4.1];
const R: f64 = 2.3;

fn grid() -> Grid {
    let mut values = Vec::new();
    for k in 0..N {
        for j in 0..N {
            for i in 0..N {
                let p = [i as f64 * H, j as f64 * H, k as f64 * H];
                let d = (0..3).map(|a| (p[a] - C[a]).powi(2)).sum::<f64>().sqrt() - R + 0.15 * ((p[0] - C[0]) / R).powi(2);
                values.push(d as f32);
            }
        }
    }
    Grid::new([0.0; 3], H, [N; 3], values)
}

fn formula() -> Vec<Step> {
    let s = |op, a, b, c, v| Step { op, a, b, c, v };
    vec![
        s(1, 0, 0, 0, 0.0),   // 0 x
        s(2, 0, 0, 0, 0.0),   // 1 y
        s(3, 0, 0, 0, 0.0),   // 2 z
        s(0, 0, 0, 0, 0.0),   // 3
        s(0, 0, 0, 0, 8.0),   // 4
        s(19, 0, 4, 0, 0.0),  // 5 min(x, 8)
        s(20, 5, 3, 0, 0.0),  // 6 max(.., 0)
        s(19, 1, 4, 0, 0.0),  // 7
        s(20, 7, 3, 0, 0.0),  // 8
        s(19, 2, 4, 0, 0.0),  // 9
        s(20, 9, 3, 0, 0.0),  // 10
        s(25, 6, 8, 10, 0.0), // 11 grid 0, its value
    ]
}

fn own() -> Vec<Step> {
    let s = |op, a, b, c, v| Step { op, a, b, c, v };
    vec![s(1, 0, 0, 0, 0.0), s(2, 0, 0, 0, 0.0), s(3, 0, 0, 0, 0.0), s(25, 0, 1, 2, 0.0)]
}

fn steepest(g: &Grid) -> f64 {
    let at = |i: u32, j: u32, k: u32| g.values()[((k * N + j) * N + i) as usize] as f64;
    let mut most = [0f64; 3];
    for k in 0..N {
        for j in 0..N {
            for i in 0..N {
                if i + 1 < N {
                    most[0] = most[0].max((at(i + 1, j, k) - at(i, j, k)).abs() / H);
                }
                if j + 1 < N {
                    most[1] = most[1].max((at(i, j + 1, k) - at(i, j, k)).abs() / H);
                }
                if k + 1 < N {
                    most[2] = most[2].max((at(i, j, k + 1) - at(i, j, k)).abs() / H);
                }
            }
        }
    }
    (most[0] * most[0] + most[1] * most[1] + most[2] * most[2]).sqrt()
}

fn boxes(g: &Grid, lip: f64) -> (Vec<WindowBox>, Vec<u32>) {
    let at = |i: u32, j: u32, k: u32| g.values()[((k * N + j) * N + i) as usize];
    let mut wb = Vec::new();
    let mut named = Vec::new();
    for b in 0..512u32 {
        let lo = [b % 8, b / 8 % 8, b / 64];
        let (mut a, mut z) = (f32::MAX, f32::MIN);
        for k in lo[2] * 4..=lo[2] * 4 + 4 {
            for j in lo[1] * 4..=lo[1] * 4 + 4 {
                for i in lo[0] * 4..=lo[0] * 4 + 4 {
                    a = a.min(at(i, j, k));
                    z = z.max(at(i, j, k));
                }
            }
        }
        if a <= 0.0 && z >= 0.0 {
            let l = lo.map(|v| v as f32);
            named.push((wb.len() % 2) as u32);
            wb.push((l, l.map(|v| v + 1.0), lip as f32, 1));
        }
    }
    (wb, named)
}

fn grid_shapes(g: Grid, lip: f64, paint: Option<(Changing, [i32; 6])>) -> (Shapes, usize) {
    let (wb, named) = boxes(&g, lip);
    let n = wb.len();
    let grids = std::sync::Arc::new(vec![g]);
    let ball = Part {
        body: 0,
        name: "ball".into(),
        lo: [0.0; 3],
        hi: [8.0; 3],
        formula: Changing::read(formula(), grids.clone()).unwrap(),
        paint: paint.map(|(f, roots)| ink_viewport::paint::Paint { f, roots, cells: None }),
        own: vec![Changing::read(own(), grids.clone()).unwrap()],
        named: vec![named],
        windows: vec![wb],
        sets: vec![],
    };
    let plate = Part {
        body: 1,
        name: "plate".into(),
        lo: [0.0; 3],
        hi: [SIDE as f32; 3],
        formula: plate_formula(),
        paint: None,
        own: vec![],
        named: vec![],
        windows: vec![],
        sets: vec![],
    };
    (Shapes { t0: 0.0, t1: 1.0, parts: vec![ball, plate], grids }, n)
}

fn crossing(f: &Changing, lip: f64, o: V, d: V) -> Option<(f64, V)> {
    let (mut a, mut b) = (0f64, f64::MAX);
    for k in 0..3 {
        let (x, y) = ((0.0 - o[k]) / d[k], (8.0 - o[k]) / d[k]);
        (a, b) = (a.max(x.min(y)), b.min(x.max(y)));
    }
    if a >= b {
        return None;
    }
    let len = dot(d, d).sqrt();
    let at = |t: f64| kernel::at(f, 0.0, std::array::from_fn(|k| o[k] + d[k] * t));
    let (mut t, mut v) = (a, at(a));
    if v <= 0.0 {
        return None;
    }
    while t < b {
        let step = (v / (lip * len)).max(1e-9);
        let (u, w) = (t + step, at(t + step));
        if w <= 0.0 {
            let (mut lo, mut hi) = (t, u);
            while hi - lo > 1e-9 {
                let m = 0.5 * (lo + hi);
                if at(m) > 0.0 { lo = m } else { hi = m }
            }
            let p: V = std::array::from_fn(|k| o[k] + d[k] * hi);
            let e = 1e-6;
            let g = std::array::from_fn(|k| {
                let (mut x, mut y) = (p, p);
                x[k] += e;
                y[k] -= e;
                (kernel::at(f, 0.0, x) - kernel::at(f, 0.0, y)) / (2.0 * e)
            });
            return Some((hi, g));
        }
        (t, v) = (u, w);
    }
    None
}

#[test]
fn a_part_drawn_from_a_sampled_grid_is_the_grids_interpolant() {
    let g = grid();
    let lip = steepest(&g) * 1.0001;
    let f = Changing::read(formula(), std::sync::Arc::new(vec![g.clone()])).unwrap();
    assert_eq!(kernel::at(&f, 0.0, [1.0, 2.0, 3.0]), g.values()[((12 * N + 8) * N + 4) as usize] as f64);

    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu_with_limits() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let mut m = Model::new();
    // Body 0 is drawn entirely from its sampled grid window, not the base dump's fitted/refused cells.
    m.dump.bodies[0].count = 0;
    let stores = vec![None; m.dump.bodies.len()];
    let mut s = Scene::build(&m.dump, &stores, Anchor::Block(3)).unwrap();
    let body_looks = vec![[0.55, 0.55, 0.55, 0.0, 0.4, 0.0]; m.dump.bodies.len()];
    let mut tables = looks::of_bodies(&m.dump, &s, &body_looks);
    let (shapes, n) = grid_shapes(g, lip, None);
    assert!(n > 100, "{n} boxes");
    shapes::attach_shapes(&mut s, &mut tables, shapes).unwrap();
    let pixels = (SIZE.0 * SIZE.1) as u64;
    let mut passes = Passes::new_as(&device, &queue, &s, &tables, pixels, 0, false, March::Proving, false).unwrap();
    let shot = Shot { flags: LOOKS, mode: 0, ..Shot::default() };
    let placed: Vec<[f32; 12]> = m.dump.instances.iter().map(|i| i.xf).collect();
    m.placed_at(&placed);

    let mut report = Vec::new();
    for (cam_name, at, yaw, pitch) in [("all", [6.0, 9.0, 3.0, 12.0], -55.0, 30.0), ("near", [4.0, 4.0, 4.0, 4.0], -20.0, 35.0), ("turned", [16.0, 4.0, 3.0, 7.0], 60.0, 25.0)] {
        let (eye, dirs, right, up) = camera_rays(at, yaw, pitch, 1.0, SIZE);
        passes.make_room(&device, &queue, pixels).unwrap();
        let v4 = |v: [f64; 3]| [v[0] as f32, v[1] as f32, v[2] as f32, 0.0];
        let fwd: [f64; 3] = std::array::from_fn(|k| up[(k + 1) % 3] * right[(k + 2) % 3] - up[(k + 2) % 3] * right[(k + 1) % 3]);
        let cam = Cam {
            eye: [eye[0], eye[1], eye[2], 0.0],
            right: v4(right),
            up: v4(up),
            fwd: v4(fwd),
            scale: 15f32.to_radians().tan(),
            aspect: SIZE.0 as f32 / SIZE.1 as f32,
            width: SIZE.0 as u32,
            height: SIZE.1 as u32,
        };
        let light = shots::light(&shot, s.lo, s.hi, yaw, 0, tables.roots);
        let e = eye.map(|v| v as f64);
        passes.set(&queue, &mut s, e, &cam, &light);
        let mut enc = device.create_command_encoder(&Default::default());
        passes.encode(&mut enc, SIZE.0 as u32, SIZE.1 as u32, &light, false, &mut |_, _, _| None);
        queue.submit([enc.finish()]);
        let gbuf = ink_viewport::readback::read(&device, &queue, &passes.gbuf, 0, pixels * GBUF_BYTES);
        let seen: Vec<[u32; 8]> = gbuf.as_chunks::<4>().0.iter().map(|w| u32::from_le_bytes(*w)).collect::<Vec<_>>().as_chunks::<8>().0.to_vec();

        let truth = |d: V| -> Option<(f64, usize, V)> {
            let mut best = m.truth_among(e, d, &|ii| ii >= 2).0.map(|(t, i)| (t, i, [0.0; 3]));
            for (ii, (_, back, at)) in m.placed.iter().enumerate().take(2) {
                let rel: V = std::array::from_fn(|k| e[k] - at[k]);
                let o: V = std::array::from_fn(|c| dot(back[c], rel));
                let dd: V = std::array::from_fn(|c| dot(back[c], d));
                if let Some((t, gb)) = crossing(&f, lip, o, dd)
                    && best.is_none_or(|b| t < b.0)
                {
                    let gw: V = std::array::from_fn(|k| (0..3).map(|c| back[c][k] * gb[c]).sum());
                    best = Some((t, ii, gw));
                }
            }
            best
        };
        let (mut sure, mut on, mut bad, mut bent, mut first) = (0, 0, 0, 0, String::new());
        let aside = 2.0 * 15f64.to_radians().tan() / SIZE.1 as f64 / 300.0;
        for (p, d) in dirs.iter().enumerate() {
            let d = d.map(|v| v as f64);
            let centre = truth(d);
            let agree = [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)].iter().all(|&(x, y)| {
                let o = truth(std::array::from_fn(|k| d[k] + aside * (x * right[k] + y * up[k])));
                match (centre, o) {
                    (None, None) => true,
                    (Some(a), Some(b)) => a.1 == b.1 && (a.0 - b.0).abs() <= 5e-4,
                    _ => false,
                }
            });
            if !agree {
                continue;
            }
            sure += 1;
            let inst = seen[p][4] as i32;
            let got = (inst >= 0).then(|| (f32::from_bits(seen[p][0]), inst as usize));
            let wrong = match (centre, got) {
                (None, None) => false,
                (Some((t, i, gw)), Some((x, j))) => {
                    if i < 2 && j == i {
                        on += 1;
                        let n = [f32::from_bits(seen[p][1]) as f64, f32::from_bits(seen[p][2]) as f64, f32::from_bits(seen[p][3]) as f64];
                        let l = dot(gw, gw).sqrt();
                        if l > 0.0 && dot(n, gw) / l < 0.5f64.to_radians().cos() {
                            bent += 1;
                        }
                    }
                    i != j || (t - x as f64).abs() > 1e-3
                }
                _ => true,
            };
            if wrong {
                bad += 1;
                if first.is_empty() {
                    first = format!("pixel {p}: {:?} against {:?}", centre.map(|c| (c.0, c.1)), got);
                }
            }
        }
        report.push(format!("{cam_name}: {sure} sure, {on} on the grid's ball, {bad} wrong ({first}), {bent} normals over 0.5 degrees off"));
        assert!(on > 500, "{name}: {}: too little of the ball to test", report.last().unwrap());
        assert_eq!(bad, 0, "{name}: {}", report.last().unwrap());
        assert_eq!(bent, 0, "{name}: {}", report.last().unwrap());
    }
    eprintln!("{name}:\n{}", report.join("\n"));
}

#[test]
fn the_grids_ball_is_not_the_sphere_it_was_sampled_from() {
    let g = grid();
    let f = Changing::read(formula(), std::sync::Arc::new(vec![g])).unwrap();
    let p = [C[0] + R * 0.8, C[1] + R * 0.6, C[2]];
    let sphere = (0..3).map(|a| (p[a] - C[a]).powi(2)).sum::<f64>().sqrt() - R;
    assert!((kernel::at(&f, 0.0, p) - sphere).abs() > 0.05, "{} {sphere}", kernel::at(&f, 0.0, p));
}

fn paint() -> Vec<Step> {
    let s = |op, a, b, c, v| Step { op, a, b, c, v };
    let mut code = formula();
    code.pop();
    code.extend([
        s(25, 6, 8, 10, 1.0),  // 11 grid's x-slope (component 1)
        s(0, 0, 0, 0, 0.5),    // 12
        s(17, 11, 12, 0, 0.0), // 13
        s(15, 13, 12, 0, 0.0), // 14 0.5 + slope / 2
    ]);
    code
}

#[test]
fn a_paint_that_reads_a_grid_colours_the_part_where_the_ray_lands() {
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu_with_limits() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let g = grid();
    let lip = steepest(&g) * 1.0001;
    let mut m = Model::new();
    // Body 0 is drawn entirely from its sampled grid window, not the base dump's fitted/refused cells.
    m.dump.bodies[0].count = 0;
    let placed: Vec<[f32; 12]> = m.dump.instances.iter().map(|i| i.xf).collect();
    m.placed_at(&placed);
    let code = paint();
    let red = Changing::read(code, std::sync::Arc::new(vec![g.clone()])).unwrap();
    let stores = vec![None; m.dump.bodies.len()];
    let mut s = Scene::build(&m.dump, &stores, Anchor::Block(3)).unwrap();
    let body_looks = vec![[0.55, 0.55, 0.55, 0.0, 0.4, 0.0]; m.dump.bodies.len()];
    let mut tables = looks::of_bodies(&m.dump, &s, &body_looks);
    let (shapes, _) = grid_shapes(g, lip, Some((red.clone(), [14, -1, -1, -1, -1, -1])));
    shapes::attach_shapes(&mut s, &mut tables, shapes).unwrap();
    let pixels = (SIZE.0 * SIZE.1) as u64;
    let mut passes = Passes::new_as(&device, &queue, &s, &tables, 64, 0, false, March::Proving, false).unwrap();
    let shot = Shot { flags: LOOKS, mode: 0, ..Shot::default() };
    let (at, yaw, pitch) = ([4.0f32, 4.0, 4.0, 4.0], -20.0f32, 35.0f32);
    let (eye, dirs, right, up) = camera_rays(at, yaw, pitch, 1.0, SIZE);
    passes.make_room(&device, &queue, pixels).unwrap();
    let v4 = |v: [f64; 3]| [v[0] as f32, v[1] as f32, v[2] as f32, 0.0];
    let fwd: [f64; 3] = std::array::from_fn(|k| up[(k + 1) % 3] * right[(k + 2) % 3] - up[(k + 2) % 3] * right[(k + 1) % 3]);
    let cam = Cam {
        eye: [eye[0], eye[1], eye[2], 0.0],
        right: v4(right),
        up: v4(up),
        fwd: v4(fwd),
        scale: 15f32.to_radians().tan(),
        aspect: SIZE.0 as f32 / SIZE.1 as f32,
        width: SIZE.0 as u32,
        height: SIZE.1 as u32,
    };
    let light = shots::light(&shot, s.lo, s.hi, yaw, 0, tables.roots);
    let e = eye.map(|v| v as f64);
    passes.set(&queue, &mut s, e, &cam, &light);
    let mut enc = device.create_command_encoder(&Default::default());
    passes.encode(&mut enc, SIZE.0 as u32, SIZE.1 as u32, &light, true, &mut |_, _, _| None);
    queue.submit([enc.finish()]);
    let gbuf = ink_viewport::readback::read(&device, &queue, &passes.gbuf, 0, pixels * GBUF_BYTES);
    let image = ink_viewport::readback::read(&device, &queue, &passes.image, 0, pixels * 4);
    let lin = |c: f64| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    let (mut want, mut got) = (Vec::new(), Vec::new());
    for (p, d) in dirs.iter().enumerate() {
        let w: &[u8] = &gbuf[32 * p..32 * p + 32];
        let f = |k: usize| f32::from_le_bytes(w[4 * k..4 * k + 4].try_into().unwrap());
        let inst = i32::from_le_bytes(w[16..20].try_into().unwrap());
        if !(0..2).contains(&inst) {
            continue;
        }
        let at: V = std::array::from_fn(|k| e[k] + d[k] as f64 * f(0) as f64);
        let (_, back, origin) = &m.placed[inst as usize];
        let rel: V = std::array::from_fn(|k| at[k] - origin[k]);
        let q: V = std::array::from_fn(|c| dot(back[c], rel));
        let (r, gr) = (image[4 * p] as f64 / 255.0, image[4 * p + 1] as f64 / 255.0);
        if gr < 0.05 {
            continue;
        }
        want.push(lin(kernel::at(&red, 0.0, q).clamp(0.0, 1.0)));
        got.push(lin(r) / lin(gr));
    }
    let n = want.len() as f64;
    let mean = |v: &[f64]| v.iter().sum::<f64>() / n;
    let (mw, mg) = (mean(&want), mean(&got));
    let cov: f64 = want.iter().zip(&got).map(|(a, b)| (a - mw) * (b - mg)).sum();
    let sd = |v: &[f64], m: f64| v.iter().map(|a| (a - m).powi(2)).sum::<f64>().sqrt();
    let corr = cov / (sd(&want, mw) * sd(&got, mg));
    let spread = want.iter().cloned().fold(f64::MAX, f64::min)..want.iter().cloned().fold(f64::MIN, f64::max);
    eprintln!("{name}: {} pixels on the ball; paint red {:.2}..{:.2}; red/green correlation {corr:.3}", want.len(), spread.start, spread.end);
    assert!(want.len() > 1000, "too little of the ball to test");
    assert!(spread.end - spread.start > 0.5, "the paint hardly changes over the picture");
    assert!(corr > 0.8, "the picture's colour does not follow the paint: correlation {corr:.3}");
}
