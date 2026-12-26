//! GPU readback, lit-pass exactness, shadow, glass/far-eye, and TLAS stack depth regressions:
//! - `a_buffer_read_back_is_what_the_gpu_wrote` (ignored by default, ~33s): GB10 Vulkan
//!   host-barrier readback stress test (2,000 rounds x 6.4 MB verified word for word).
//! - `the_lit_passes_see_the_answer`: analytical double-precision depth verification (lit & plain).
//! - `the_lamp_pass_answers_as_exact_lamp_rays` & `..._while_bodies_move`: exact shadow rays
//!   from close and far eyes (2.4 m, 71 m), through refused boxes and moving bodies.
//! - `a_model_with_no_clear_body_has_no_black_patch`: empty clear tree must not mark pixels
//!   behind glass or turn them black.
//! - `the_glass_pass_finds_the_clear_walls_exact_rays_find`: exact glass face depths, glare,
//!   tint, and tonemapped RGB across 8 cameras (including glancing, inside glass, 2.4 m, 71 m).
//! - `a_moving_picture_keeps_every_clear_layer_a_resting_one_does`: stacked clear sheets (three or more faces
//!   of one body down) veiled alike by the moving and resting clear-walls passes (no glass that pops in on stopping).
//! - `the_glass_pass_finds_no_face_where_boxes_in_glass_were_left_out`: eye inside omitted
//!   interior boxes of a thick glass block finds no spurious seam face.
//! - `paint_is_the_models_own_at_the_point`: analytical body-space tilted-plane paint field
//!   verified on both sides of the boundary against exact double-precision rays.
//! - `pieces_ending_on_one_face_paint_it_one_colour`: two pieces of a paint that end on one
//!   face (tied there to within a few micrometres) paint it one colour, not rings of both.
//! - `a_tree_as_deep_as_the_stack_is_walked_whole`: `MOST_PLACED` placed bodies exercise
//!   exact `TLAS_DEPTH` stack depth and `MOST_PLACED + 1` is rejected.
use super::{harness, model};

use harness::{gpu_with_limits, one_at_a_time};
use ink_viewport::compiled::{Changing, Step};
use ink_viewport::lit::looks::{self, NO_TREE};
use ink_viewport::lit::shots::{self, CLEAR, Cam, GROUND, LOOKS, QUICK, SHADOW, Shot};
use ink_viewport::lit::{GBUF_BYTES, Passes, VEIL_BYTES};
use ink_viewport::paint::paints;
use ink_viewport::readback;
use ink_viewport::scene::*;
use ink_viewport::shapes::{self, March, Shapes};
use model::*;

#[test]
#[ignore = "slow: 2,000-round 6.4 MB GPU readback stress test (~33s on Radeon); run with --ignored"]
fn a_buffer_read_back_is_what_the_gpu_wrote() {
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu_with_limits() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    const WORDS: u32 = 1_600_000;
    let text = "@group(0) @binding(0) var<storage, read_write> image: array<u32>;\n@group(0) @binding(1) var<uniform> round: vec4u;\n\
        @compute @workgroup_size(64) fn fill(@builtin(global_invocation_id) g: vec3u) { let i = g.y * 65536u + g.x; if i < arrayLength(&image) { image[i] = (i * 2654435761u + round.x) | 0x01010101u; } }";
    let want = |i: u32, round: u32| i.wrapping_mul(2654435761).wrapping_add(round) | 0x01010101;
    use wgpu::BufferUsages as U;
    let image = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 4 * WORDS as u64, usage: U::STORAGE | U::COPY_SRC, mapped_at_creation: false });
    let round_b = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 16, usage: U::UNIFORM | U::COPY_DST, mapped_at_creation: false });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(text.into()) });
    let pipe = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &module,
        entry_point: Some("fill"),
        compilation_options: Default::default(),
        cache: None,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipe.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: image.as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: round_b.as_entire_binding() }],
    });
    let (mut bad, mut first) = (0, String::new());
    for round in 1..=2000u32 {
        queue.write_buffer(&round_b, 0, bytemuck::cast_slice(&[round, 0, 0, 0]));
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut c = enc.begin_compute_pass(&Default::default());
            c.set_pipeline(&pipe);
            c.set_bind_group(0, &group, &[]);
            c.dispatch_workgroups(1024, WORDS.div_ceil(65536), 1);
        }
        queue.submit([enc.finish()]);
        let got = readback::read(&device, &queue, &image, 0, 4 * WORDS as u64);
        let wrong: Vec<usize> = got.as_chunks::<4>().0.iter().enumerate().filter(|(i, w)| u32::from_le_bytes(**w) != want(*i as u32, round)).map(|(i, _)| i).collect();
        if !wrong.is_empty() {
            bad += 1;
            if first.is_empty() {
                first = format!("round {round}: {} words wrong, from word {} to word {}", wrong.len(), wrong[0], wrong[wrong.len() - 1]);
            }
        }
    }
    assert_eq!(bad, 0, "{name}: {bad} of 2,000 readings were not what the GPU wrote; the first, {first}");
}

#[test]
fn the_lit_passes_see_the_answer() {
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu_with_limits() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let m = Model::new();
    let (mut s, tables) = m.scene_and_tables(None);
    let mut passes = Passes::new_as(&device, &queue, &s, &tables, 64, 0, false, March::Proving, false).unwrap();
    const SIZE: (usize, usize) = (240, 150);
    let shot = Shot { flags: LOOKS | CLEAR | QUICK | SHADOW | GROUND, mode: 0, ..Shot::default() };
    let mut report = Vec::new();
    for (cam_name, at, yaw, pitch) in [
        ("all", [18.0, 11.0, 4.0, 22.0], -55.0, 30.0),
        ("ball-refused", [6.0, 6.0, 6.0, 2.5], 40.0, 35.0),
        ("plate-below", [4.0, 18.0, 4.0, 6.0], 10.0, -65.0),
        ("sheets", [18.0, 18.0, 3.0, 6.0], -30.0, 55.0),
    ] {
        let (eye, dirs, right, up) = camera_rays(at, yaw, pitch, 1.0, SIZE);
        let pixels = (SIZE.0 * SIZE.1) as u64;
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
        for lit in [true, false] {
            let mut light = shots::light(&shot, s.lo, s.hi, yaw, 0, tables.roots);
            if !lit {
                (light.flags, light.solid, light.clear) = (0, 0, NO_TREE);
            }
            passes.set(&queue, &mut s, eye.map(|v| v as f64), &cam, &light);
            let mut enc = device.create_command_encoder(&Default::default());
            passes.encode(&mut enc, SIZE.0 as u32, SIZE.1 as u32, &light, lit, &mut |_, _, _| None);
            queue.submit([enc.finish()]);
            let seen = readback::read(&device, &queue, &passes.gbuf, 0, pixels * GBUF_BYTES);
            let seen: Vec<[u32; 8]> = seen.as_chunks::<4>().0.iter().map(|w| u32::from_le_bytes(*w)).collect::<Vec<_>>().as_chunks::<8>().0.to_vec();
            let aside = 2.0 * 15f64.to_radians().tan() / SIZE.1 as f64 / 7000.0;
            let (mut sure, mut bad, mut first) = (0, 0, String::new());
            for (p, d) in dirs.iter().enumerate() {
                let Some(truth) = m.sure(eye.map(|v| v as f64), d.map(|v| v as f64), right, up, aside) else { continue };
                sure += 1;
                let got = (seen[p][4] as i32 >= 0).then(|| f32::from_bits(seen[p][0]) as f64);
                let ok = match (truth, got) {
                    (None, None) => true,
                    (Some((t, _)), Some(x)) => (t - x).abs() <= 1e-3,
                    _ => false,
                };
                if !ok {
                    bad += 1;
                    if first.is_empty() {
                        first = format!("pixel {p}: the answer {truth:?}, the picture {got:?}");
                    }
                }
            }
            let unwritten = if lit { readback::read(&device, &queue, &passes.image, 0, pixels * 4).as_chunks::<4>().0.iter().filter(|c| c[3] == 0).count() } else { 0 };
            report.push(format!("{cam_name}, {}: {sure} sure pixels, {bad} wrong ({first}), {unwritten} never written", if lit { "lit" } else { "plain" }));
            assert!(sure > 20000, "{name}: {}", report.last().unwrap());
            assert!(bad == 0 && unwritten == 0, "{name}: {}", report.last().unwrap());
        }
    }
    eprintln!("{name}:\n{}", report.join("\n"));
}

#[test]
fn the_lamp_pass_answers_as_exact_lamp_rays() {
    lamp_rays(false);
}

#[test]
fn the_lamp_pass_answers_as_exact_lamp_rays_while_bodies_move() {
    lamp_rays(true);
}

const GRAZE: f64 = 4.0 * 1.7320508 / 63.0;

fn lamp_rays(moving: bool) {
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu_with_limits() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let mut m = Model::new();
    let (mut s, mut tables) = m.scene_and_tables(None);
    let mut passes = Passes::new_as(&device, &queue, &s, &tables, 64, 0, false, March::Proving, false).unwrap();
    const SIZE: (usize, usize) = (240, 150);
    let shot = Shot { flags: LOOKS | CLEAR | QUICK | SHADOW | GROUND, mode: 0, ..Shot::default() };
    let mut report = Vec::new();
    let moments: Vec<Vec<[f32; 12]>> = if moving { (1..MOMENTS).map(|k| moment(&m, k)).collect() } else { vec![m.dump.instances.iter().map(|i| i.xf).collect()] };
    let (mut all_sure, mut all_dark) = (0, 0);
    let (mut all_through, mut all_through_dark) = (0, 0);
    for (k, xf) in moments.iter().enumerate() {
        if moving {
            s.place(0.0, xf);
            tables.grow_trees(&s);
            passes.show(&queue, &tables.trees, &tables.irec, tables.roots);
            m.placed_at(xf);
        }
        for (cam_name, at, yaw, pitch, zoom) in [
            ("all", [18.0, 11.0, 4.0, 22.0], -55.0, 30.0, 1.0),
            ("plates", [14.0, 14.0, 3.0, 10.0], 120.0, 40.0, 1.0),
            ("low", [10.0, 10.0, 2.0, 14.0], 200.0, 12.0, 1.0),
            FAR_NEAR,
            FAR_FAR,
            ("plates, 2.4 m", [14.0, 14.0, 3.0, 591.6], 120.0, 40.0, 59.16),
            ("plates, 71 m", [14.0, 14.0, 3.0, 17500.8], 120.0, 40.0, 1750.1),
        ] {
            let (eye, dirs, right, up) = camera_rays(at, yaw, pitch, zoom, SIZE);
            let pixels = (SIZE.0 * SIZE.1) as u64;
            passes.make_room(&device, &queue, pixels).unwrap();
            let v4 = |v: [f64; 3]| [v[0] as f32, v[1] as f32, v[2] as f32, 0.0];
            let fwd: [f64; 3] = std::array::from_fn(|k| up[(k + 1) % 3] * right[(k + 2) % 3] - up[(k + 2) % 3] * right[(k + 1) % 3]);
            let cam = Cam {
                eye: [eye[0], eye[1], eye[2], 0.0],
                right: v4(right),
                up: v4(up),
                fwd: v4(fwd),
                scale: 15f32.to_radians().tan() / zoom,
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
            let sun: Vec<u32> = sun_of(&readback::read(&device, &queue, &passes.gbuf, 0, pixels * GBUF_BYTES));
            let l = light.sun.map(|v| v as f64);
            let l = [l[0], l[1], l[2]];
            let (floor, eps) = (light.sky_e[3] as f64, light.eps as f64);
            let aside = 2.0 * 15f64.to_radians().tan() / zoom as f64 / SIZE.1 as f64 / 7000.0;
            let (mut sure, mut solid, mut dark, mut wrong, mut entered, mut skipped, mut first) = (0, 0, 0, 0, 0, 0, String::new());
            let (mut through, mut through_dark, mut grazes) = (0, 0, 0);
            for (p, d) in dirs.iter().enumerate() {
                let d = d.map(|v| v as f64);
                let Some(hit) = m.sure(e, d, right, up, aside) else { continue };
                let floor_t = |d: [f64; 3]| if d[2] < 0.0 { (floor - e[2]) / d[2] } else { f64::MAX };
                let tf = floor_t(d);
                let shows = |d: [f64; 3]| m.truth(e, d).filter(|h| h.0 < floor_t(d)).map(|(t, ii)| (ii, m.facing(ii, std::array::from_fn(|k| e[k] + d[k] * t))));
                let shown = shows(d);
                let same = |o: Option<(usize, Option<[f64; 3]>)>| match (shown, o) {
                    (None, None) => true,
                    (Some((a, Some(na))), Some((b, Some(nb)))) => a == b && dot(na, nb).abs() > 0.999,
                    _ => false,
                };
                if HELD > aside
                    && [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)].iter().any(|(x, y)| !same(shows(std::array::from_fn(|k| d[k] + HELD * (x * right[k] + y * up[k])))))
                {
                    continue;
                }
                let (t, n) = match hit {
                    Some((t, _)) if t < tf => {
                        let at: [f64; 3] = std::array::from_fn(|k| e[k] + d[k] * t);
                        let Some(n) = m.facing(hit.unwrap().1, at) else { continue };
                        (t, if dot(n, d) > 0.0 { n.map(|v| -v) } else { n })
                    }
                    _ if tf < f64::MAX && tf > 0.0 => (tf, [0.0, 0.0, 1.0]),
                    _ => continue,
                };
                let at: [f64; 3] = std::array::from_fn(|k| e[k] + d[k] * t);
                let ground = n == [0.0, 0.0, 1.0] && hit.is_none_or(|(th, _)| th >= tf);
                let out = ((at[0] - light.centre[0] as f64).powi(2) + (at[1] - light.centre[1] as f64).powi(2)).sqrt() / light.centre[3] as f64;
                let (faces, fades) = (dot(n, l), ground && out >= 1.0);
                if faces.abs() < 1e-3 || (ground && (out - 1.0).abs() < 1e-3) {
                    continue;
                }
                if faces < 0.0 || fades {
                    continue;
                }
                if sun[p] > 1 {
                    skipped += 1;
                    if first.is_empty() {
                        first = format!("pixel {p}: no lamp ray, where the surface faces the lamp ({faces:.3})");
                    }
                    continue;
                }
                let from: [f64; 3] = std::array::from_fn(|k| e[k] + d[k] * t + n[k] * (eps + 2.0 * HELD * t) + l[k] * 1e-3);
                let a = if dot(right, n).abs() < 0.9 { right } else { up };
                let u: [f64; 3] = std::array::from_fn(|k| a[(k + 1) % 3] * n[(k + 2) % 3] - a[(k + 2) % 3] * n[(k + 1) % 3]);
                let w: [f64; 3] = std::array::from_fn(|k| n[(k + 1) % 3] * u[(k + 2) % 3] - n[(k + 2) % 3] * u[(k + 1) % 3]);
                if m.truth_and_line(from, l).1 < 3.0 {
                    continue;
                }
                let blocked = |o: [f64; 3]| m.truth(o, l).is_some();
                let refused = m.placed.iter().any(|(solid, back, at)| {
                    let rel: [f64; 3] = std::array::from_fn(|k| from[k] - at[k]);
                    let (o, dd): ([f64; 3], [f64; 3]) = (std::array::from_fn(|c| dot(back[c], rel)), std::array::from_fn(|c| dot(back[c], l)));
                    let (mut a, mut b) = (0f64, f64::MAX);
                    for k in 0..3 {
                        let (x, y) = ((4.0 - o[k]) / dd[k], (8.0 - o[k]) / dd[k]);
                        (a, b) = (a.max(x.min(y)), b.min(x.max(y)));
                    }
                    *solid < 2 && b > a
                });
                if refused && m.truth_and_line(from, l).1 * 1e-4 < GRAZE {
                    grazes += 1;
                    continue;
                }
                if let Some((t, ii)) = m.truth(from, l) {
                    let (_, back, at) = &m.placed[ii];
                    let rel: [f64; 3] = std::array::from_fn(|k| from[k] + l[k] * t - at[k]);
                    let q: [f64; 3] = std::array::from_fn(|c| dot(back[c], rel));
                    if q.iter().any(|&c| (c / 2.0 - (c / 2.0).round()).abs() < 1e-5) {
                        entered += 1;
                    }
                }
                let truth = blocked(from);
                let reach = (HELD * t).max(2e-3);
                if [(1.0, 0.0, 0.0), (-1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, -1.0, 0.0), (0.0, 0.0, 1.0), (0.0, 0.0, -1.0)]
                    .iter()
                    .any(|(x, y, z)| blocked(std::array::from_fn(|k| from[k] + reach * (x * u[k] + y * w[k]) + z * HELD * t * n[k])) != truth)
                {
                    continue;
                }
                sure += 1;
                solid += shown.is_some() as usize;
                dark += truth as usize;
                through += refused as usize;
                through_dark += (refused && truth) as usize;
                if (sun[p] == 0) != truth {
                    wrong += 1;
                    if first.is_empty() {
                        first = format!(
                            "pixel {p}: the lamp ray {}{}, the pass {}",
                            if truth { "blocked" } else { "free" },
                            if refused { " (through a refused box)" } else { "" },
                            sun[p]
                        );
                    }
                }
            }
            report.push(format!(
                "{}{cam_name}: {sure} sure pixels ({solid} on a body), {dark} in shadow, {wrong} wrong, {skipped} skipped ({first}); {entered} seam; {through} through refused ({through_dark} dark, {grazes} grazes)",
                if moving { format!("moment {}, ", k + 1) } else { String::new() }
            ));
            (all_sure, all_dark) = (all_sure + sure, all_dark + dark);
            (all_through, all_through_dark) = (all_through + through, all_through_dark + through_dark);
            assert!(moving || (sure > 10000 && solid > 250 && dark > 500), "{name}: {}", report.last().unwrap());
            assert!(wrong == 0 && skipped == 0, "{name}: {}", report.last().unwrap());
        }
    }
    assert!(all_sure > 10000 * moments.len() && all_dark > 500 * moments.len(), "{name}: too little judged\n{}", report.join("\n"));
    assert!(all_through_dark > 100 * moments.len(), "{name}: too few lamp rays judged that a refused box stops\n{}", report.join("\n"));
    eprintln!("{name}:\n{}", report.join("\n"));
}

#[test]
fn a_model_with_no_clear_body_has_no_black_patch() {
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu_with_limits() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let m = Model::new();
    let (mut s, tables) = m.scene_and_tables(None);
    assert_eq!(tables.clear_instances, 0);
    const SIZE: (usize, usize) = (240, 150);
    let pixels = (SIZE.0 * SIZE.1) as u64;
    let passes = Passes::new_as(&device, &queue, &s, &tables, pixels, 0, false, March::Proving, false).unwrap();
    let shot = Shot { flags: LOOKS | CLEAR | QUICK | SHADOW | GROUND, mode: 0, ..Shot::default() };
    let (at, yaw, pitch) = ([0.0, 0.0, 0.0, 4.0], -55.0, 30.0);
    let (eye, _, right, up) = camera_rays(at, yaw, pitch, 1.0, SIZE);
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
    passes.set(&queue, &mut s, eye.map(|v| v as f64), &cam, &light);
    let mut enc = device.create_command_encoder(&Default::default());
    passes.encode(&mut enc, SIZE.0 as u32, SIZE.1 as u32, &light, true, &mut |_, _, _| None);
    queue.submit([enc.finish()]);
    let image = readback::read(&device, &queue, &passes.image, 0, pixels * 4);
    let black = image.as_chunks::<4>().0.iter().filter(|c| c[..3] == [0; 3]).count();
    let seen = readback::read(&device, &queue, &passes.gbuf, 0, pixels * GBUF_BYTES);
    let behind_glass = seen.as_chunks::<32>().0.iter().filter(|g| u32::from_le_bytes(g[24..28].try_into().unwrap()) & 1 != 0).count();
    eprintln!("{name}: {black} black pixels, {behind_glass} marked as behind a clear wall, of {pixels}");
    assert!(black == 0 && behind_glass == 0, "{name}: {black} black pixels, {behind_glass} marked as behind a clear wall, of {pixels}");
}

const HELD: f64 = 4.8e-7;
const FAR_NEAR: Camera = ("far, 2.4 m", [18.0, 11.0, 4.0, 591.6], -55.0, 30.0, 26.9);
const FAR_FAR: Camera = ("far, 71 m", [18.0, 11.0, 4.0, 17500.8], -55.0, 30.0, 795.5);
const ACROSS: f64 = 2.5e-4;

#[test]
fn the_glass_pass_finds_the_clear_walls_exact_rays_find() {
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu_with_limits() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let cams: [Camera; 8] = [
        ("all", [18.0, 11.0, 4.0, 22.0], -55.0, 30.0, 1.0),
        ("plates", [14.0, 14.0, 3.0, 10.0], 120.0, 40.0, 1.0),
        ("low", [10.0, 10.0, 2.0, 14.0], 200.0, 12.0, 1.0),
        ("down", [0.967, 16.658, 4.0, 6.0], 30.0, 89.5, 8.0),
        ("inside", [0.00613, 17.31299, 3.6, 0.1], 205.0, 0.0, 1.0),
        FAR_NEAR,
        FAR_FAR,
        ("by a hole", [-0.696535, 17.865833, 3.101997, 0.001], 160.0, -29.49621, 400.0),
    ];
    let (report, counts, failed) = glass_against_rays(&device, &queue, &Model::new(), 1, &cams, 0.0);
    eprintln!("{name}:\n{}", report.join("\n"));
    assert!(!failed, "{name}:\n{}", report.join("\n"));
    let total = |k: usize| counts.iter().map(|c| c[k]).sum::<usize>();
    assert!(total(0) > 1000 && total(1) > 10000 && total(2) > 500, "{name}: too little judged\n{}", report.join("\n"));
    assert!(counts[4][2] > 1000 && counts[7][0] > 1000, "{name}: too little judged from inside the glass\n{}", report.join("\n"));
    assert!(counts[5][2] > 50 && counts[6][2] > 50, "{name}: too little judged from far off\n{}", report.join("\n"));
}

#[test]
fn the_glass_pass_finds_no_face_where_boxes_in_glass_were_left_out() {
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu_with_limits() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let m = Model::with_block();
    let block = m.dump.bodies.len() as u32 - 1;
    let cams: [Camera; 2] = [("in the block", [2.0919, -15.514, 3.5, 0.001], 160.0, 10.0, 1.0), ("the block", [4.0, -16.0, 4.0, 6.0], -55.0, 30.0, 1.0)];
    let (report, counts, failed) = glass_against_rays(&device, &queue, &m, block, &cams, 0.0);
    eprintln!("{name}:\n{}", report.join("\n"));
    assert!(!failed, "{name}:\n{}", report.join("\n"));
    assert!(counts.iter().all(|c| c[0] > 1000 && c[2] > 500), "{name}: too little judged\n{}", report.join("\n"));
}

/// An LED's lens (`(attr transmission 0.9) (attr glow 2.5)`) is clear: the
/// clear walls' pass draws it, not the shade pass, and must give its glow
/// (its colour's times, where the ray goes into it) over what is behind,
/// tinted by what is in front, as exact rays do.
#[test]
fn a_clear_lens_glows_through_the_glass_pass() {
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu_with_limits() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let cams: [Camera; 3] = [("all", [18.0, 11.0, 4.0, 22.0], -55.0, 30.0, 1.0), ("plates", [14.0, 14.0, 3.0, 10.0], 120.0, 40.0, 1.0), FAR_NEAR];
    let (report, counts, failed) = glass_against_rays(&device, &queue, &Model::new(), 1, &cams, 2.5);
    eprintln!("{name}:\n{}", report.join("\n"));
    assert!(!failed, "{name}:\n{}", report.join("\n"));
    assert!(counts.iter().map(|c| c[2]).sum::<usize>() > 100, "{name}: too little judged\n{}", report.join("\n"));
}

/// Catches glass that pops in as the eye stops: a moving picture's clear walls (`Passes::set_moving`,
/// their pass in singles) kept two faces a body and four in all, a resting one's sixteen, so where a
/// ray crossed more, layers showed up only once the picture stood still (a competition robot's stacked and
/// pocketed polycarbonate: 5.4% of its clear pixels changed on stopping, some by 184 of 255). The
/// model's sheets made clear: a film over a slab, three faces or more of the one body down through
/// both (the slab's underside is its body's bounds, and may be under the floor). Every pixel whose
/// exact ray crosses three or more, and whose neighbours' cross as many, must be veiled moving as
/// at rest.
#[test]
fn a_moving_picture_keeps_every_clear_layer_a_resting_one_does() {
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu_with_limits() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let m = Model::new();
    let (mut s, tables) = m.scene_and_tables(Some(2));
    let clear: Vec<bool> = m.dump.instances.iter().map(|i| i.body == 2).collect();
    const SIZE: (usize, usize) = (240, 150);
    let pixels = (SIZE.0 * SIZE.1) as u64;
    let passes = Passes::new_as(&device, &queue, &s, &tables, pixels, 0, false, March::Proving, false).unwrap();
    let shot = Shot { flags: LOOKS | CLEAR | QUICK | SHADOW | GROUND, mode: 0, ..Shot::default() };
    let word = |b: &[u8], k: usize| u32::from_le_bytes(b[4 * k..4 * k + 4].try_into().unwrap());
    let mut report = Vec::new();
    let (mut deep, mut wrong, mut first) = (0, 0, String::new());
    for (cam_name, at, yaw, pitch) in [("sheets", [18.0, 18.0, 3.0, 6.0], -30.0, 55.0), ("over the sheets", [18.0, 18.0, 3.0, 9.0], 60.0, 75.0)] {
        let (eye, dirs, right, up) = camera_rays(at, yaw, pitch, 1.0, SIZE);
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
        let [rest, moving] = [false, true].map(|moving| {
            passes.set_moving(moving);
            passes.set(&queue, &mut s, e, &cam, &light);
            let mut enc = device.create_command_encoder(&Default::default());
            passes.encode(&mut enc, SIZE.0 as u32, SIZE.1 as u32, &light, true, &mut |_, _, _| None);
            queue.submit([enc.finish()]);
            (readback::read(&device, &queue, &passes.gbuf, 0, pixels * GBUF_BYTES), readback::read(&device, &queue, &passes.veil, 0, pixels * VEIL_BYTES))
        });
        passes.set_moving(false);
        let floor = light.sky_e[3] as f64;
        // (How many clear faces the exact ray crosses before what is behind them.)
        let crossed = |p: usize| {
            let d = dirs[p].map(|v| v as f64);
            let (o, _) = m.truth_among(e, d, &|ii| !clear[ii]);
            let tf = if d[2] < 0.0 { (floor - e[2]) / d[2] } else { f64::MAX };
            m.faces_among(e, d, &|ii| clear[ii], o.map_or(tf, |o| o.0.min(tf)).min(1e20)).0.len()
        };
        let (w, h) = SIZE;
        let mut here = 0;
        for p in 0..w * h {
            let (x, y) = (p % w, p / w);
            if x == 0 || y == 0 || x + 1 == w || y + 1 == h {
                continue;
            }
            let n = crossed(p);
            if n < 3 || [p - 1, p + 1, p - w, p + w].iter().any(|&q| crossed(q) != n) {
                continue;
            }
            here += 1;
            let at_rest = &rest.1[p * 32..p * 32 + 32];
            let seen = &moving.1[p * 32..p * 32 + 32];
            let marked = |g: &[u8]| word(&g[p * 32..p * 32 + 32], 6) & 1 != 0;
            let f = |v: &[u8], k: usize| f32::from_bits(word(v, k));
            let same = marked(&rest.0)
                && marked(&moving.0)
                && word(at_rest, 7) == word(seen, 7)
                && (f(at_rest, 3) - f(seen, 3)).abs() <= 2e-3
                && [0, 1, 2, 4, 5, 6].iter().all(|&k| (f(at_rest, k) - f(seen, k)).abs() <= 2e-3);
            if !same {
                wrong += 1;
                if first.is_empty() {
                    let veil = |v: &[u8]| format!("glare {:?} tint {:?} front {} of {}", [f(v, 0), f(v, 1), f(v, 2)], [f(v, 4), f(v, 5), f(v, 6)], f(v, 3), word(v, 7) as i32);
                    first = format!("{cam_name}, pixel {p} ({n} faces): at rest {}, moving {}", veil(at_rest), veil(seen));
                }
            }
        }
        deep += here;
        report.push(format!("{cam_name}: {here} pixels through three or more clear faces"));
    }
    eprintln!("{name}: {}; {wrong} veiled otherwise moving ({first})", report.join(", "));
    assert!(deep > 1000, "{name}: too little judged: {}", report.join(", "));
    assert_eq!(wrong, 0, "{name}: {wrong} of {deep} pixels veiled otherwise moving than at rest: {first}");
}

type Camera = (&'static str, [f32; 4], f32, f32, f32);

fn glass_against_rays(device: &wgpu::Device, queue: &wgpu::Queue, m: &Model, body: u32, cams: &[Camera], glow: f32) -> (Vec<String>, Vec<[usize; 3]>, bool) {
    let (mut s, mut tables) = m.scene_and_tables(Some(body));
    for r in tables.irec.clone().iter().filter(|r| r[0] == 1) {
        tables.looks[r[1] as usize][6] = looks::Finish { glow, ..Default::default() }.word();
    }
    let clear: Vec<bool> = m.dump.instances.iter().map(|i| i.body == body).collect();
    assert!(tables.clear_instances > 0);
    const SIZE: (usize, usize) = (240, 150);
    let pixels = (SIZE.0 * SIZE.1) as u64;
    let passes = Passes::new_as(device, queue, &s, &tables, pixels, 0, false, March::Proving, false).unwrap();
    let shot = Shot { flags: LOOKS | CLEAR | QUICK | SHADOW | GROUND, mode: 0, ..Shot::default() };
    let mut report = Vec::new();
    let (mut counts, mut failed) = (Vec::new(), false);
    for &(cam_name, at, yaw, pitch, zoom) in cams {
        let (eye, dirs, right, up) = camera_rays(at, yaw, pitch, zoom, SIZE);
        let v4 = |v: [f64; 3]| [v[0] as f32, v[1] as f32, v[2] as f32, 0.0];
        let fwd: [f64; 3] = std::array::from_fn(|k| up[(k + 1) % 3] * right[(k + 2) % 3] - up[(k + 2) % 3] * right[(k + 1) % 3]);
        let cam = Cam {
            eye: [eye[0], eye[1], eye[2], 0.0],
            right: v4(right),
            up: v4(up),
            fwd: v4(fwd),
            scale: 15f32.to_radians().tan() / zoom,
            aspect: SIZE.0 as f32 / SIZE.1 as f32,
            width: SIZE.0 as u32,
            height: SIZE.1 as u32,
        };
        let light = shots::light(&shot, s.lo, s.hi, yaw, 0, tables.roots);
        let e = eye.map(|v| v as f64);
        passes.set(queue, &mut s, e, &cam, &light);
        let mut enc = device.create_command_encoder(&Default::default());
        passes.encode(&mut enc, SIZE.0 as u32, SIZE.1 as u32, &light, true, &mut |_, _, _| None);
        queue.submit([enc.finish()]);
        let seen = readback::read(device, queue, &passes.gbuf, 0, pixels * GBUF_BYTES);
        let veil = readback::read(device, queue, &passes.veil, 0, pixels * VEIL_BYTES);
        let image = readback::read(device, queue, &passes.image, 0, pixels * 4);
        let mut bare_light = light;
        bare_light.flags &= !CLEAR;
        passes.set(queue, &mut s, e, &cam, &bare_light);
        let mut enc = device.create_command_encoder(&Default::default());
        passes.encode(&mut enc, SIZE.0 as u32, SIZE.1 as u32, &bare_light, true, &mut |_, _, _| None);
        queue.submit([enc.finish()]);
        let bare = readback::read(device, queue, &passes.image, 0, pixels * 4);
        let word = |b: &[u8], k: usize| u32::from_le_bytes(b[4 * k..4 * k + 4].try_into().unwrap());
        let floor = light.sky_e[3] as f64;
        let aside = 2.0 * 15f64.to_radians().tan() / zoom as f64 / SIZE.1 as f64 / 1e5;
        let (mut glass, mut bare_n, mut wrong, mut first) = (0, 0, 0, String::new());
        let (mut judged, mut seen_wrong, mut first_seen) = (0, 0, String::new());
        for (p, d) in dirs.iter().enumerate() {
            let d = d.map(|v| v as f64);
            let at = |d: [f64; 3]| {
                let (c, cl) = m.truth_among(e, d, &|ii| clear[ii]);
                let (c, cl) = match c {
                    Some((0.0, _)) => match m.faces_among(e, d, &|ii| clear[ii], f64::MAX).0.into_iter().map(|f| (f.0, f.1)).find(|f| f.0 > 0.0) {
                        Some(f) if m.facing(f.1, std::array::from_fn(|k| e[k] + d[k] * f.0)).is_some() => (Some(f), cl),
                        _ => (None, 0.0),
                    },
                    c => (c, cl),
                };
                let (o, ol) = m.truth_among(e, d, &|ii| !clear[ii]);
                let tf = if d[2] < 0.0 { (floor - e[2]) / d[2] } else { f64::MAX };
                (c, o.map_or(tf, |o| o.0.min(tf)), cl.min(ol))
            };
            let (hit, behind, line) = at(d);
            let c = hit.map(|c| c.0);
            if line < 3.0 {
                continue;
            }
            let refused = m.placed.iter().enumerate().any(|(ii, (solid, back, at))| {
                let rel: [f64; 3] = std::array::from_fn(|k| e[k] - at[k]);
                let (o, dd): ([f64; 3], [f64; 3]) = (std::array::from_fn(|c| dot(back[c], rel)), std::array::from_fn(|c| dot(back[c], d)));
                let (mut a, mut b) = (0f64, behind.min(1e20));
                for k in 0..3 {
                    let (x, y) = ((4.0 - o[k]) / dd[k], (8.0 - o[k]) / dd[k]);
                    (a, b) = (a.max(x.min(y)), b.min(x.max(y)));
                }
                clear[ii] && *solid < 2 && b > a
            });
            if refused {
                continue;
            }
            let slack = |tc: f64, ii: usize| {
                let at: [f64; 3] = std::array::from_fn(|k| e[k] + d[k] * tc);
                let cos = m.facing(ii, at).map_or(1.0, |n| dot(n, d).abs() / dot(d, d).sqrt());
                (2e-3 + 1e-5 * tc).max(ACROSS / cos.max(1e-9))
            };
            let steady = [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)].iter().all(|(x, y)| {
                let (c2, b2, l2) = at(std::array::from_fn(|k| d[k] + aside * (x * right[k] + y * up[k])));
                let c2 = c2.map(|c| c.0);
                l2 >= 3.0 && c.is_some() == c2.is_some() && c.zip(c2).is_none_or(|(a, b)| (a - b).abs() <= 5e-5) && ((behind - b2).abs() <= 5e-5 || behind == f64::MAX)
            });
            let faces = |d: [f64; 3], far: f64| {
                let (f, cut) = m.faces_among(e, d, &|ii| clear[ii], far.min(1e20));
                (f.len(), cut)
            };
            let wide = (ACROSS / c.unwrap_or(behind).clamp(1.0, 1e6)).max(HELD);
            let count = faces(d, behind);
            let sure = [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)].iter().all(|(x, y)| {
                let d2: [f64; 3] = std::array::from_fn(|k| d[k] + wide * (x * right[k] + y * up[k]));
                faces(d2, at(d2).1) == count
            });
            if !steady || !sure {
                continue;
            }
            let g = &seen[p * 32..p * 32 + 32];
            let v = &veil[p * 32..p * 32 + 32];
            let marked = word(g, 6) & 1 != 0;
            let front = if marked { f32::from_bits(word(v, 3)) as f64 } else { f64::MAX };
            let ok = match c {
                Some(tc) if tc < behind - 5e-3 => {
                    glass += 1;
                    let near = (front - tc).abs() <= hit.map_or(2e-3 + 1e-5 * tc, |h| slack(tc, h.1));
                    if let Some((glare, tint)) = glass_expected(m, &tables, &clear, e, d, behind) {
                        judged += 1;
                        let got = |k: usize| f32::from_bits(word(v, k)) as f64;
                        let mut spread = 0f64;
                        for (x, y) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                            let d2: [f64; 3] = std::array::from_fn(|k| d[k] + wide * (x * right[k] + y * up[k]));
                            if let Some((g2, t2)) = glass_expected(m, &tables, &clear, e, d2, at(d2).1) {
                                spread = (0..3).fold(spread, |s, k| s.max((g2[k] - glare[k]).abs()).max((t2[k] - tint[k]).abs()));
                            }
                        }
                        let tol = 2e-3 + spread;
                        let veil_ok = (0..3).all(|k| (got(k) - glare[k]).abs() <= tol && (got(4 + k) - tint[k]).abs() <= tol);
                        let shown_ok = shown_through(&image[4 * p..4 * p + 3], &bare[4 * p..4 * p + 3], p % SIZE.0, p / SIZE.0, glare, tint, light.exposure as f64);
                        if !veil_ok || !shown_ok {
                            seen_wrong += 1;
                            if first_seen.is_empty() {
                                first_seen = format!(
                                    "pixel {p}: glare {:?} tint {:?} expected, pass {:?} {:?}; shown {:?} over {:?} without glass",
                                    glare,
                                    tint,
                                    [got(0), got(1), got(2)],
                                    [got(4), got(5), got(6)],
                                    &image[4 * p..4 * p + 3],
                                    &bare[4 * p..4 * p + 3]
                                );
                            }
                        }
                    }
                    near
                }
                Some(tc) if tc < behind + 5e-3 => continue,
                _ => {
                    bare_n += 1;
                    front >= behind.min(1e20) - 5e-3
                }
            };
            if !ok {
                wrong += 1;
                if first.is_empty() {
                    first =
                        format!("pixel {p}: exact clear face {c:?}, behind it {behind:.4}; pass {}", if marked { format!("a face at {front:.4}") } else { "no clear face".into() });
                }
            }
        }
        report.push(format!(
            "{cam_name}: {glass} sure pixels through glass, {bare_n} with none before surface, {wrong} wrong ({first}); \
             glass colour judged on {judged}, {seen_wrong} wrong ({first_seen})"
        ));
        counts.push([glass, bare_n, judged]);
        failed |= wrong != 0 || seen_wrong != 0;
    }
    (report, counts, failed)
}

fn glass_expected(m: &Model, t: &looks::Tables, clear: &[bool], e: [f64; 3], d: [f64; 3], behind: f64) -> Option<([f64; 3], [f64; 3])> {
    let (faces, cut) = m.faces_among(e, d, &|ii| clear[ii], behind.min(1e20));
    if cut || faces.is_empty() || faces.len() > 16 || faces.windows(2).any(|w| w[1].0 - w[0].0 < 2e-3) {
        return None;
    }
    let l = dot(d, d).sqrt();
    let u: [f64; 3] = d.map(|x| x / l);
    let v = u.map(|x| -x);
    let (mut glare, mut tint) = ([0f64; 3], [1f64; 3]);
    for (tf, ii, into) in faces {
        let at: [f64; 3] = std::array::from_fn(|k| e[k] + d[k] * tf);
        let mut n = m.facing(ii, at)?;
        if dot(n, u) > 0.0 {
            n = n.map(|x| -x);
        }
        let look = t.looks[t.irec[ii][1] as usize];
        let nv = dot(n, v);
        let f = 0.04 + 0.96 * (1.0 - nv.max(0.0)).powi(5);
        let r: [f64; 3] = std::array::from_fn(|k| n[k] * 2.0 * nv - v[k]);
        let sky = if r[2] < 0.0 {
            [0.30; 3]
        } else {
            let h = (1.0 - r[2]).powi(4);
            [0.68 * (1.0 - h) + 1.05 * h, 0.75 * (1.0 - h) + h, 0.88 * (1.0 - h) + 0.95 * h]
        };
        // (A clear body's own light, where the ray goes into it: looks.rs `Finish`.)
        let glow = if into { (look[6] as u32 >> 12) as f64 / 64.0 } else { 0.0 };
        for k in 0..3 {
            glare[k] += tint[k] * (sky[k] * f + look[k] as f64 * glow);
            let c = look[5] as f64;
            tint[k] *= (c + look[k] as f64 * (1.0 - c)).sqrt() * (1.0 - f);
        }
    }
    Some((glare, tint))
}

fn shown_through(shown: &[u8], bare: &[u8], x: usize, y: usize, glare: [f64; 3], tint: [f64; 3], exposure: f64) -> bool {
    let grain = ((52.982_918f32 * ((0.06711056f32 * x as f32 + 0.00583715 * y as f32).fract())).fract()) as f64;
    let undo_screen = |s: f64| if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) };
    let undo_film = |y: f64| {
        let (a, b, c) = (2.43 * y - 2.51, 0.59 * y - 0.03, 0.14 * y);
        if a.abs() < 1e-12 {
            return -c / b;
        }
        let disc = (b * b - 4.0 * a * c).max(0.0).sqrt();
        [(-b + disc) / (2.0 * a), (-b - disc) / (2.0 * a)].into_iter().filter(|r| *r >= 0.0).fold(f64::MAX, f64::min)
    };
    let film = |c: f64| (c * (2.51 * c + 0.03) / (c * (2.43 * c + 0.59) + 0.14)).clamp(0.0, 1.0);
    let screen = |x: f64| if x <= 0.0031308 { 12.92 * x } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 };
    let byte = |c: f64| (255.0 * screen(film(c * exposure)) + grain).clamp(0.0, 255.0).floor();
    (0..3).all(|k| {
        let b = bare[k] as f64;
        if bare[k] == 0 || bare[k] == 255 {
            return true;
        }
        let range = [(b - grain) / 255.0, (b + 1.0 - grain) / 255.0].map(|s| undo_film(undo_screen(s.clamp(0.0, 1.0))) / exposure);
        let (lo, hi) = (byte(glare[k] + tint[k] * range[0]), byte(glare[k] + tint[k] * range[1]));
        let got = shown[k] as f64;
        got >= lo - 1.0 && got <= hi + 1.0
    })
}

/// Catches paint drawn a value per box: a painted part's colour must be the
/// model's own description at the point the ray lands. The ball's colour is a
/// body-space field whose boundary is a tilted plane that lines up with no box
/// (red below `z = 4.3 + 0.37 x - 0.21 y` in the body's millimetres, blue
/// above), given as one formula for both channels. For every pixel whose exact
/// ray (in double, through the solids' own formulas) lands on the ball more
/// than three pixels' width from the boundary, the picture must be red where
/// the field is and blue where it is.
#[test]
fn paint_is_the_models_own_at_the_point() {
    let _one = one_at_a_time();
    if gpu_with_limits().is_none() {
        eprintln!("SKIPPED: no GPU here");
        return;
    }
    // (Compiled whole, and run by the interpreter split into cells.)
    for interp in [false, true] {
        paint_drawn(interp);
    }
}

fn paint_drawn(interp: bool) {
    // The field's sign: x, y, z, then z - 4.3 - 0.37 x + 0.21 y; red picks 1
    // or 0.05 by it, blue the other way: one formula, its two channels' values
    // the last two steps.
    let step = |op, a, b, c, v| Step { op, a, b, c, v };
    let mut code = vec![
        step(1, 0, 0, 0, 0.0),
        step(2, 0, 0, 0, 0.0),
        step(3, 0, 0, 0, 0.0),
        step(0, 0, 0, 0, 4.3),
        step(0, 0, 0, 0, 0.37),
        step(0, 0, 0, 0, 0.21),
        step(17, 0, 4, 0, 0.0),
        step(17, 1, 5, 0, 0.0),
        step(16, 2, 3, 0, 0.0),
        step(16, 8, 6, 0, 0.0),
        step(15, 9, 7, 0, 0.0),
        step(0, 0, 0, 0, 1.0),
        step(0, 0, 0, 0, 0.05),
    ];
    let mut field = 10;
    if interp {
        // (Run by the interpreter, the field is one with a label far from the
        // ball, a square's half-planes (each twice) in its box's corner: a paint split
        // into cells, the label in only those near it.)
        let mut label = u32::MAX;
        for (axis, sign, at) in [(0, 1.0, 0.6), (0, -1.0, -0.2), (1, 1.0, 0.6), (1, -1.0, -0.2), (0, 1.0, 0.7), (0, -1.0, -0.1), (1, 1.0, 0.7), (1, -1.0, -0.1)] {
            code.extend([step(0, 0, 0, 0, sign), step(0, 0, 0, 0, at)]);
            let n = code.len() as u32;
            code.extend([step(17, axis, n - 2, 0, 0.0), step(16, n, n - 1, 0, 0.0)]);
            let h = code.len() as u32 - 1;
            if label != u32::MAX {
                code.push(step(20, label, h, 0, 0.0));
            }
            label = code.len() as u32 - 1;
        }
        code.push(step(19, 10, label, 0, 0.0));
        field = code.len() as u32 - 1;
    }
    code.extend([step(24, field, 11, 12, 0.0), step(24, field, 12, 11, 0.0)]);
    let roots = [code.len() as i32 - 2, -1, code.len() as i32 - 1, -1, -1, -1];
    let Some((name, image, hits)) = paint_shot(code, roots, interp, Some(interp)) else {
        return;
    };
    let (mut below, mut above, mut wrong, mut first) = (0, 0, 0, String::new());
    for &(p, q, pixel) in &hits {
        let field = q[2] - 4.3 - 0.37 * q[0] + 0.21 * q[1];
        // Three pixels' width at the hit from the boundary, along the field's slope.
        if field.abs() < 3.0 * pixel * (1.0f64 + 0.37 * 0.37 + 0.21 * 0.21).sqrt() {
            continue;
        }
        let (r, b) = (image[p] & 255, image[p] >> 16 & 255);
        let is_red = field < 0.0;
        if is_red {
            below += 1;
        } else {
            above += 1;
        }
        let ok = if is_red { r > b } else { b > r };
        if !ok {
            wrong += 1;
            if first.is_empty() {
                first = format!("pixel {p}: the field {field:.4} at {q:.3?}, the picture red {r} blue {b}");
            }
        }
    }
    eprintln!("{name}, interpreter {interp}: {below} pixels of the ball sure to be red, {above} blue, {wrong} wrong ({first})");
    assert!(below > 500 && above > 500, "{name}: too little judged: {below} red, {above} blue");
    assert_eq!(wrong, 0, "{name}: {first}");
}

/// Catches paint read where the ray lands rather than inside the part: two
/// pieces of a paint that end on one face (a heatsink cut by the shroud's
/// cap, both topped at one height) are as far from a point on that face, and
/// the nearer (std.ink `paint`) changed with each hit's last digits, pixel to
/// pixel: rings of both colours (the browser's moving picture, its crossings
/// closed to 2 µm). Here the ball is piece A (red, the later, as the cap)
/// and piece B is A's surface from both sides, its distance |A| and a
/// rounding n of up to 3 µm either way (as far as such a hit strays): what
/// the paint's choice turns on. A hit's paint read at the surface is red or
/// blue by n; read inside (shade.wgsl `paint_point`, at least 4 µm), A wins
/// by twice the depth. Every pixel sure to land on the ball must be red.
#[test]
fn pieces_ending_on_one_face_paint_it_one_colour() {
    let _one = one_at_a_time();
    if gpu_with_limits().is_none() {
        eprintln!("SKIPPED: no GPU here");
        return;
    }
    let step = |op, a, b, c, v| Step { op, a, b, c, v };
    let k = |v| step(0, 0, 0, 0, v);
    let code = vec![
        step(1, 0, 0, 0, 0.0), // 0..2: x, y, z
        step(2, 0, 0, 0, 0.0),
        step(3, 0, 0, 0, 0.0),
        k(4.0),
        step(16, 0, 3, 0, 0.0), // 4..6: from the ball's centre
        step(16, 1, 3, 0, 0.0),
        step(16, 2, 3, 0, 0.0),
        step(8, 4, 0, 0, 0.0),
        step(8, 5, 0, 0, 0.0),
        step(8, 6, 0, 0, 0.0),
        step(15, 7, 8, 0, 0.0),
        step(15, 10, 9, 0, 0.0),
        step(7, 11, 0, 0, 0.0),
        k(3.0),
        step(16, 12, 13, 0, 0.0), // 14: A, the ball
        k(3701.0),
        k(6113.0),
        k(8297.0),
        step(17, 0, 15, 0, 0.0),
        step(17, 1, 16, 0, 0.0),
        step(17, 2, 17, 0, 0.0),
        step(15, 18, 19, 0, 0.0),
        step(15, 21, 20, 0, 0.0),
        step(11, 22, 0, 0, 0.0),
        k(3e-3),
        step(17, 23, 24, 0, 0.0), // 25: n
        step(6, 14, 0, 0, 0.0),
        step(15, 26, 25, 0, 0.0), // 27: B = |A| + n
        step(16, 14, 27, 0, 0.0), // 28: A - B, below zero where A is nearer
        k(1.0),
        k(0.05),
        step(24, 28, 29, 30, 0.0), // 31: red, A's
        step(24, 28, 30, 29, 0.0), // 32: blue, B's
    ];
    for interp in [false, true] {
        let Some((name, image, hits)) = paint_shot(code.clone(), [31, -1, 32, -1, -1, -1], interp, None) else {
            return;
        };
        let (mut judged, mut wrong, mut first) = (0, 0, String::new());
        for &(p, q, _) in &hits {
            // (On the sphere, not the hole's wall: there A is far from 0.)
            if ((q[0] - 4.0).powi(2) + (q[1] - 4.0).powi(2)).sqrt() < 1.05 {
                continue;
            }
            judged += 1;
            let (r, b) = (image[p] & 255, image[p] >> 16 & 255);
            if r <= b {
                wrong += 1;
                if first.is_empty() {
                    first = format!("pixel {p} at {q:.4?}: red {r} blue {b}");
                }
            }
        }
        eprintln!("{name}, interpreter {interp}: {judged} pixels of the ball judged, {wrong} blue ({first})");
        assert!(judged > 1000, "{name}: too little judged: {judged}");
        assert_eq!(wrong, 0, "{name}: {wrong} of {judged} pixels painted by the piece that only ends on the face: {first}");
    }
}

/// The ball (the model's body 0) drawn with a paint of `code` (its colour's
/// channels at `roots`), compiled whole or run by the interpreter; `split`
/// given, its cells must split (true) or must not. The picture, and every pixel whose exact ray (in double, through the
/// solids' own formulas) lands on the ball: where, in the ball's millimetres,
/// and a pixel's width there.
type PaintShot = (String, Vec<u32>, Vec<(usize, [f64; 3], f64)>);

fn paint_shot(code: Vec<Step>, roots: [i32; 6], interp: bool, split: Option<bool>) -> Option<PaintShot> {
    let (device, queue, name) = gpu_with_limits()?;
    let m = Model::new();
    let stores = vec![None; m.dump.bodies.len()];
    let mut s = Scene::build(&m.dump, &stores, Anchor::Block(3)).unwrap();
    let mut body_looks = vec![[0.55, 0.55, 0.55, 0.0, 0.4, 0.0]; m.dump.bodies.len()];
    body_looks[0] = [0.55, 25.0 / 255.0, 0.55, 0.0, 128.0 / 255.0, 0.0];
    let mut tables = looks::of_bodies(&m.dump, &s, &body_looks);
    let mut parts = Model::refused_parts();
    let shape = parts[0].formula.code.clone();
    let p = paints(vec![Some((Changing::new(code), roots, parts[0].lo, parts[0].hi, shape))]).pop().unwrap().unwrap();
    if let Some(split) = split {
        assert_eq!(p.cells.as_ref().is_some_and(|c| c.leaves.len() > 1), split, "the label's paint split, the plane's not");
    }
    parts[0].paint = Some(p);
    let shapes = Shapes { t0: 0.0, t1: 1.0, parts, grids: Default::default() };
    shapes::attach_shapes(&mut s, &mut tables, shapes).unwrap();
    let mut passes = Passes::new_as(&device, &queue, &s, &tables, 64, 0, false, March::Proving, interp).unwrap();
    const SIZE: (usize, usize) = (240, 150);
    let shot = Shot { flags: LOOKS | GROUND, mode: 0, ..Shot::default() };
    let (at, yaw, pitch) = ([4.0, 4.0, 4.0, 3.5], -55.0, 15.0);
    let (eye, dirs, right, up) = camera_rays(at, yaw, pitch, 1.0, SIZE);
    let pixels = (SIZE.0 * SIZE.1) as u64;
    passes.make_room(&device, &queue, pixels).unwrap();
    let v4 = |v: [f64; 3]| [v[0] as f32, v[1] as f32, v[2] as f32, 0.0];
    let fwd: [f64; 3] = std::array::from_fn(|k| up[(k + 1) % 3] * right[(k + 2) % 3] - up[(k + 2) % 3] * right[(k + 1) % 3]);
    let tan = 15f32.to_radians().tan();
    let cam = Cam {
        eye: [eye[0], eye[1], eye[2], 0.0],
        right: v4(right),
        up: v4(up),
        fwd: v4(fwd),
        scale: tan,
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
    let image: Vec<u32> = readback::read(&device, &queue, &passes.image, 0, pixels * 4).as_chunks::<4>().0.iter().map(|w| u32::from_le_bytes(*w)).collect();
    let aside = 2.0 * tan as f64 / SIZE.1 as f64 / 7000.0;
    let mut hits = Vec::new();
    for (p, d) in dirs.iter().enumerate() {
        let d = d.map(|v| v as f64);
        let Some(Some((t, ii))) = m.sure(e, d, right, up, aside) else { continue };
        if m.dump.instances[ii].body != 0 {
            continue;
        }
        let (_, back, at) = &m.placed[ii];
        let rel: [f64; 3] = std::array::from_fn(|k| e[k] + d[k] * t - at[k]);
        hits.push((p, std::array::from_fn(|c| dot(back[c], rel)), t * 2.0 * tan as f64 / SIZE.1 as f64));
    }
    Some((name.to_string(), image, hits))
}

#[test]
fn a_tree_as_deep_as_the_stack_is_walked_whole() {
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu_with_limits() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let mut m = Model::new();
    let one = m.dump.instances[0];
    const SIZE: (usize, usize) = (240, 150);
    let shot = Shot { flags: LOOKS | QUICK | SHADOW | GROUND, mode: 0, ..Shot::default() };
    let mut seen = Vec::new();
    for copies in [1, MOST_PLACED] {
        m.dump.instances = vec![one; copies];
        // Only #0 is visible. Give every sibling on its path one stretched ball
        // whose box surrounds #0 but whose material lies at z >= 32, above
        // the view. All extra balls share the centre (4, 4, 140) off screen.
        // At capacity every split must halve the count. Equal centres break
        // ties by index, so each right half starts at a power of two.
        for (i, inst) in m.dump.instances.iter_mut().enumerate().skip(1) {
            if i.is_power_of_two() {
                inst.xf = [2.0, 0.0, 0.0, -4.0, 0.0, 2.0, 0.0, -4.0, 0.0, 0.0, 36.0, -4.0];
            } else {
                inst.xf[11] = 136.0;
            }
        }
        let stores = vec![None; m.dump.bodies.len()];
        let mut s = Scene::build(&m.dump, &stores, Anchor::Block(3)).unwrap();
        let body_looks = vec![[0.55, 0.55, 0.55, 0.0, 0.4, 0.0]; m.dump.bodies.len()];
        let tables = looks::of_bodies(&m.dump, &s, &body_looks);
        fn depth(t: &[TNode], at: usize) -> usize {
            if t[at].b == u32::MAX { 1 } else { 1 + depth(t, t[at].a as usize).max(depth(t, t[at].a as usize + 1)) }
        }
        if copies > 1 {
            assert_eq!(depth(&s.tlas, 0), TLAS_DEPTH, "{copies} placed bodies: the tree is not as deep as the stack allows");
            // Every eye ray through #0 must push at every split. Equal entries
            // favour the left child (all rays have positive x and z). At the
            // last split #1 enters first, so losing the deepest push loses #0.
            let mut n = &tables.trees[0];
            for _ in 2..TLAS_DEPTH {
                let (a, b) = (&tables.trees[n.a as usize], &tables.trees[n.a as usize + 1]);
                assert!(matches!(n.b & 3, 0 | 2));
                assert_eq!((a.lo, a.hi), (b.lo, b.hi));
                n = a;
            }
            let (a, b) = (&tables.trees[n.a as usize], &tables.trees[n.a as usize + 1]);
            assert_eq!((a.a, b.a), (0, 1));
            assert!((0..3).all(|k| b.lo[k] < a.lo[k] && a.hi[k] < b.hi[k]));
            let solid = depth(&tables.trees, tables.roots[0] as usize);
            assert!(solid <= TLAS_DEPTH, "the solid bodies' tree: {solid} deep");
        }
        let pixels = (SIZE.0 * SIZE.1) as u64;
        let passes = Passes::new_as(&device, &queue, &s, &tables, pixels, 0, false, March::Proving, false).unwrap();
        let (eye, dirs, right, up) = camera_rays([4.0, 4.0, 4.0, 6.0], 200.0, -30.0, 1.0, SIZE);
        assert!(dirs.iter().all(|d| d[0] > 0.0 && d[2] > 0.0), "the left child must win x and z ties");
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
        let light = shots::light(&shot, s.lo, s.hi, 200.0, 0, tables.roots);
        passes.set(&queue, &mut s, eye.map(|v| v as f64), &cam, &light);
        let mut enc = device.create_command_encoder(&Default::default());
        passes.encode(&mut enc, SIZE.0 as u32, SIZE.1 as u32, &light, true, &mut |_, _, _| None);
        queue.submit([enc.finish()]);
        let g = readback::read(&device, &queue, &passes.gbuf, 0, pixels * GBUF_BYTES);
        assert_eq!(g.len() as u64, pixels * GBUF_BYTES);
        let g: Vec<[u32; 8]> = g.as_chunks::<4>().0.iter().map(|w| u32::from_le_bytes(*w)).collect::<Vec<_>>().as_chunks::<8>().0.to_vec();
        assert!(g.iter().all(|p| (p[4] as i32) <= 0), "{name}: hit an off-screen body");
        seen.push(g);
    }
    let hits = seen[0].iter().filter(|p| (p[4] as i32) >= 0).count();
    let eye_differ = seen[0]
        .iter()
        .zip(&seen[1])
        .filter(|(a, b)| ((a[4] as i32) >= 0) != ((b[4] as i32) >= 0) || ((a[4] as i32) >= 0 && (f32::from_bits(a[0]) - f32::from_bits(b[0])).abs() > 1e-4))
        .count();
    eprintln!("{name}: {MOST_PLACED} placed bodies against one: {hits} hits, {eye_differ} eye pixels differ");
    assert!(hits > 1000, "{name}: the body is not in the picture ({hits} hits)");
    assert!(eye_differ == 0, "{name}: {eye_differ} eye pixels differ of {}", seen[0].len());
    let text = ink_viewport::frame::lit_passes_hi(true, false).remove(0).1;
    assert!(text.contains(&format!("const TREE_STACK: u32 = {TLAS_DEPTH}u;")) && text.contains("stack: array<u32, TREE_STACK>,"), "the walk's stack is not TLAS_DEPTH entries");
    m.dump.instances = vec![one; MOST_PLACED + 1];
    let stores = vec![None; m.dump.bodies.len()];
    let err = Scene::build(&m.dump, &stores, Anchor::Block(3)).err().expect("one more placed body than a tree holds is refused");
    assert!(err.contains("placed bodies"), "{err}");
}

#[test]
fn hierarchical_lod_proxy_hits_preserve_silhouettes_and_cull_subtrees() {
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu_with_limits() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let mut m = Model::new();
    let base = m.dump.instances[0];
    // Instance 0 sits far off-screen so any bug writing `inst = 0` fails immediately,
    // and so the TLAS root splits `[instance 0]` from `[the 10x10x10 cluster]`.
    let mut instances = Vec::with_capacity(1001);
    let mut offscreen = base;
    offscreen.xf[3] += 20_000.0;
    offscreen.xf[7] += 20_000.0;
    offscreen.xf[11] += 20_000.0;
    instances.push(offscreen);
    // 10x10x10 dense grid of 1,000 instances at indices 1..=1000; make one known nonzero
    // instance (`DOMINANT_INST`) larger so it wins the cluster's representative slot.
    const DOMINANT_INST: i32 = 555;
    for z in 0..10 {
        for y in 0..10 {
            for x in 0..10 {
                let mut inst = base;
                let id = instances.len() as i32;
                let s_xf = if id == DOMINANT_INST { 0.85 } else { 0.5 };
                inst.xf[0] *= s_xf;
                inst.xf[5] *= s_xf;
                inst.xf[10] *= s_xf;
                inst.xf[3] += x as f32 * 5.0;
                inst.xf[7] += y as f32 * 5.0;
                inst.xf[11] += z as f32 * 5.0;
                instances.push(inst);
            }
        }
    }
    m.dump.instances = instances;
    let stores = vec![None; m.dump.bodies.len()];
    let mut s = Scene::build(&m.dump, &stores, Anchor::Block(3)).unwrap();
    let body_looks = vec![[0.55, 0.55, 0.55, 0.0, 0.4, 0.0]; m.dump.bodies.len()];
    let tables = looks::of_bodies(&m.dump, &s, &body_looks);
    const SIZE: (usize, usize) = (240, 150);
    let pixels = (SIZE.0 * SIZE.1) as u64;
    let passes = Passes::new_as(&device, &queue, &s, &tables, pixels, 0, false, March::Proving, false).unwrap();
    // Aim at the 10x10x10 cluster (~0..50 mm) from distance ~1420 mm (`at[3] * 4.06`):
    // 1 px ~ 5.07 mm, so 0.5x leaves (diag ~6.93 mm = 1.37 px) trigger at 1.5 px with minimal bloat.
    let cluster_center = [25.0, 25.0, 25.0];
    let (eye, _, right, up) = camera_rays([cluster_center[0], cluster_center[1], cluster_center[2], 350.0], 200.0, -35.0, 1.0, SIZE);
    let v4 = |v: [f64; 3]| [v[0] as f32, v[1] as f32, v[2] as f32, 0.0];
    let fwd: [f64; 3] = std::array::from_fn(|k| up[(k + 1) % 3] * right[(k + 2) % 3] - up[(k + 2) % 3] * right[(k + 1) % 3]);
    let scale = 15f32.to_radians().tan();
    let cam = Cam {
        eye: [eye[0], eye[1], eye[2], 0.0],
        right: v4(right),
        up: v4(up),
        fwd: v4(fwd),
        scale,
        aspect: SIZE.0 as f32 / SIZE.1 as f32,
        width: SIZE.0 as u32,
        height: SIZE.1 as u32,
    };
    let shot = Shot { flags: LOOKS | QUICK | SHADOW | GROUND, mode: 0, ..Shot::default() };
    let light = shots::light(&shot, [0.0; 3], [52.0; 3], 1500.0, 0, tables.roots);

    let mut run = |lod_px: f32| -> Vec<[u32; 8]> {
        let lod_rad = if lod_px > 0.0 { lod_px * 2.0 * scale / SIZE.1 as f32 } else { 0.0 };
        passes.set_lod_rad(lod_rad);
        passes.set(&queue, &mut s, eye.map(|v| v as f64), &cam, &light);
        let mut enc = device.create_command_encoder(&Default::default());
        passes.encode(&mut enc, SIZE.0 as u32, SIZE.1 as u32, &light, true, &mut |_, _, _| None);
        queue.submit([enc.finish()]);
        let raw = readback::read(&device, &queue, &passes.gbuf, 0, pixels * GBUF_BYTES);
        raw.as_chunks::<4>().0.iter().map(|w| u32::from_le_bytes(*w)).collect::<Vec<_>>().as_chunks::<8>().0.to_vec()
    };

    let exact = run(0.0);
    // 1) Realistic moving-frame threshold (1.5 px): must cover all exact hits,
    //    keep extra silhouette growth tightly bounded, and report valid nonzero instances.
    let lod_fine = run(1.5);
    let mut exact_hits = 0usize;
    let mut fine_hits = 0usize;
    let mut fine_snapped = 0usize;
    let mut exact_insts = std::collections::HashSet::new();
    let mut fine_insts = std::collections::HashSet::new();
    for (a, b) in exact.iter().zip(&lod_fine) {
        let ha = (a[4] as i32) >= 0;
        let hb = (b[4] as i32) >= 0;
        if ha {
            exact_hits += 1;
            exact_insts.insert(a[4] as i32);
            assert!(hb, "{name}: LOD dropped an exact hit pixel");
            if f32::from_bits(b[0]) + 1e-3 < f32::from_bits(a[0]) {
                fine_snapped += 1;
            }
        }
        if hb {
            fine_hits += 1;
            let inst = b[4] as i32;
            assert!((1..=1000).contains(&inst), "{name}: fine LOD reported invalid/offscreen instance {inst}");
            fine_insts.insert(inst);
            let n = [f32::from_bits(b[1]), f32::from_bits(b[2]), f32::from_bits(b[3])];
            let nlen = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            assert!((nlen - 1.0).abs() < 1e-3, "{name}: non-unit LOD normal {n:?}");
        }
    }
    let extra_hits = fine_hits - exact_hits;
    // 2) Internal subtree-collapse threshold: cluster diag (~90 mm) at tn ~1100 mm projects
    //    to ~22 px, whereas the full scene root (diag ~34,640 mm) projects to ~8,500 px.
    //    A 40 px threshold must collapse the cluster's internal TLAS node in O(1) without
    //    descending into any of its 1,000 leaves, returning ONLY `DOMINANT_INST`.
    let lod_cluster = run(40.0);
    let mut cluster_hits = 0usize;
    let mut cluster_insts = std::collections::HashSet::new();
    let mut proxy_snapped = 0usize;
    for (a, b) in exact.iter().zip(&lod_cluster) {
        let ha = (a[4] as i32) >= 0;
        let hb = (b[4] as i32) >= 0;
        if ha {
            assert!(hb, "{name}: cluster proxy dropped an exact hit pixel");
        }
        if hb {
            cluster_hits += 1;
            let inst = b[4] as i32;
            cluster_insts.insert(inst);
            assert_eq!(inst, DOMINANT_INST, "{name}: internal proxy hit must report dominant representative {DOMINANT_INST}, got {inst}");
            if ha && f32::from_bits(b[0]) + 1e-3 < f32::from_bits(a[0]) {
                proxy_snapped += 1;
            }
        }
    }
    eprintln!(
        "{name}: hierarchical LOD test: exact_hits={exact_hits} ({} insts), fine_hits={fine_hits} (+{extra_hits}, {} insts, snapped={fine_snapped}), cluster_hits={cluster_hits} ({:?}), proxy_snapped={proxy_snapped}",
        exact_insts.len(),
        fine_insts.len(),
        cluster_insts,
    );
    assert!(exact_hits > 100 && exact_insts.len() > 20, "scene must hit many distinct instances ({exact_hits} hits, {} insts)", exact_insts.len());
    assert!(fine_snapped > 50 && fine_insts.len() > 20, "{name}: 1.5 px LOD must trigger leaf/cluster proxy hits across many parts ({fine_snapped}, {} insts)", fine_insts.len());
    assert!(extra_hits * 4 <= exact_hits, "{name}: 1.5 px LOD expanded silhouette too much: exact={exact_hits}, fine={fine_hits} (+{extra_hits})");
    assert!(cluster_hits > exact_hits, "{name}: internal cluster proxy must fill inter-cube gaps ({cluster_hits} vs {exact_hits})");
    assert_eq!(cluster_insts.len(), 1, "{name}: internal cluster proxy must skip descendants and report only DOMINANT_INST");
    assert!(proxy_snapped > 100, "{name}: internal cluster proxy must snap depths forward ({proxy_snapped})");
}

#[test]
fn studio_softbox_ibl_lights_bare_metal_and_switches_presets() {
    let _one = one_at_a_time();
    let Some((device, queue, name)) = gpu_with_limits() else {
        eprintln!("SKIPPED: no GPU here");
        return;
    };
    let m = Model::new();
    let stores = vec![None; m.dump.bodies.len()];
    let mut s = Scene::build(&m.dump, &stores, Anchor::Block(3)).unwrap();
    // Bright bare machined aluminum on all bodies (metallic 0.96, roughness 0.24).
    let body_looks = vec![[0.86, 0.87, 0.89, 0.96, 0.24, 0.0]; m.dump.bodies.len()];
    let tables = looks::of_bodies(&m.dump, &s, &body_looks);
    const SIZE: (usize, usize) = (240, 150);
    let pixels = (SIZE.0 * SIZE.1) as u64;

    let legacy = Passes::new_as(&device, &queue, &s, &tables, pixels, 0, false, March::Proving, false).unwrap();
    let mut studio = Passes::new_with_studio(&device, &queue, &s, &tables, pixels, 0, false, March::Proving, false, Some(ink_viewport::StudioPreset::Lightbox)).unwrap();

    let center = [0.5 * (s.lo[0] + s.hi[0]), 0.5 * (s.lo[1] + s.hi[1]), 0.5 * (s.lo[2] + s.hi[2])];
    let radius = (0..3).map(|k| (s.hi[k] - s.lo[k]).powi(2)).sum::<f32>().sqrt() * 0.5;
    let (eye, _, right, up) = camera_rays([center[0], center[1], center[2], radius], -55.0, 28.0, 1.0, SIZE);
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
    let shot = Shot { flags: LOOKS | QUICK | SHADOW | GROUND, mode: 0, ..Shot::default() };

    let render = |passes: &Passes, light: &shots::Lit, s: &mut Scene| -> (Vec<u8>, Vec<[u32; 8]>) {
        passes.set(&queue, s, eye.map(|v| v as f64), &cam, light);
        let mut enc = device.create_command_encoder(&Default::default());
        passes.encode(&mut enc, SIZE.0 as u32, SIZE.1 as u32, light, true, &mut |_, _, _| None);
        queue.submit([enc.finish()]);
        let img = readback::read(&device, &queue, &passes.image, 0, pixels * 4);
        let raw_g = readback::read(&device, &queue, &passes.gbuf, 0, pixels * GBUF_BYTES);
        let g = raw_g.as_chunks::<4>().0.iter().map(|w| u32::from_le_bytes(*w)).collect::<Vec<_>>().as_chunks::<8>().0.to_vec();
        (img, g)
    };

    let legacy_light = shots::light(&shot, s.lo, s.hi, -55.0, 0, tables.roots);
    let (legacy_img, gbuf) = render(&legacy, &legacy_light, &mut s);

    let lightbox_light = shots::light_studio(&shot, ink_viewport::StudioPreset::Lightbox, s.lo, s.hi, -55.0, 0, tables.roots);
    let (lightbox_img, _) = render(&studio, &lightbox_light, &mut s);

    studio.set_studio(&device, &queue, ink_viewport::StudioPreset::Dark);
    // Hold `lightbox_light` fixed first to prove the rebuilt environment texture itself changes bare-metal pixels.
    let (dark_env_only_img, _) = render(&studio, &lightbox_light, &mut s);
    let dark_light = shots::light_studio(&shot, ink_viewport::StudioPreset::Dark, s.lo, s.hi, -55.0, 0, tables.roots);
    let (dark_img, _) = render(&studio, &dark_light, &mut s);

    studio.set_studio(&device, &queue, ink_viewport::StudioPreset::Workshop);
    let (workshop_env_only_img, _) = render(&studio, &lightbox_light, &mut s);
    let workshop_light = shots::light_studio(&shot, ink_viewport::StudioPreset::Workshop, s.lo, s.hi, -55.0, 0, tables.roots);
    let (workshop_img, _) = render(&studio, &workshop_light, &mut s);

    let luma = |img: &[u8], i: usize| 0.2126 * img[4 * i] as f64 + 0.7152 * img[4 * i + 1] as f64 + 0.0722 * img[4 * i + 2] as f64;
    let mut metal_n = 0usize;
    let (mut legacy_sum, mut lightbox_sum, mut dark_env_sum, mut workshop_env_sum) = (0.0, 0.0, 0.0, 0.0);
    let (mut workshop_warmth, mut lightbox_warmth) = (0.0, 0.0);
    let (mut lightbox_min, mut lightbox_max) = (255.0f64, 0.0f64);
    for (i, g) in gbuf.iter().enumerate() {
        if (g[4] as i32) >= 0 {
            metal_n += 1;
            legacy_sum += luma(&legacy_img, i);
            let lb = luma(&lightbox_img, i);
            lightbox_sum += lb;
            lightbox_min = lightbox_min.min(lb);
            lightbox_max = lightbox_max.max(lb);
            dark_env_sum += luma(&dark_env_only_img, i);
            workshop_env_sum += luma(&workshop_env_only_img, i);
            lightbox_warmth += lightbox_img[4 * i] as f64 - lightbox_img[4 * i + 2] as f64;
            workshop_warmth += workshop_env_only_img[4 * i] as f64 - workshop_env_only_img[4 * i + 2] as f64;
        }
    }
    let legacy_mean = legacy_sum / metal_n as f64;
    let lightbox_mean = lightbox_sum / metal_n as f64;
    let dark_env_mean = dark_env_sum / metal_n as f64;
    let workshop_env_mean = workshop_env_sum / metal_n as f64;
    let lb_rb = lightbox_warmth / metal_n as f64;
    let ws_rb = workshop_warmth / metal_n as f64;
    let bg_lightbox = luma(&lightbox_img, 0);
    let bg_dark = luma(&dark_img, 0);
    let bg_workshop = luma(&workshop_img, 0);
    eprintln!(
        "{name}: studio IBL bare-metal ({metal_n} px): legacy={legacy_mean:.1}, lightbox={lightbox_mean:.1} [{lightbox_min:.0}..{lightbox_max:.0}] (R-B={lb_rb:+.1}), dark_env={dark_env_mean:.1}, workshop_env={workshop_env_mean:.1} (R-B={ws_rb:+.1}); bg lightbox={bg_lightbox:.1}, dark={bg_dark:.1}, workshop={bg_workshop:.1}"
    );
    assert!(metal_n > 500, "{name}: metal test scene must be visible ({metal_n} px)");
    assert!(lightbox_mean > legacy_mean + 15.0, "{name}: Lightbox studio IBL must lift bare aluminum above legacy dark horizon ({lightbox_mean:.1} vs {legacy_mean:.1})");
    assert!(lightbox_max - lightbox_min > 40.0, "{name}: studio softbox IBL must create rich metallic reflection contrast ({lightbox_min:.0}..{lightbox_max:.0})");
    assert!(
        lightbox_mean - dark_env_mean > 20.0,
        "{name}: rebuilding Dark Studio env texture must visibly darken bare-metal reflections with light held fixed ({lightbox_mean:.1} -> {dark_env_mean:.1})"
    );
    assert!(
        workshop_env_mean - dark_env_mean > 15.0 && ws_rb > lb_rb + 1.5,
        "{name}: rebuilding Workshop env texture must restore bright warmer bare-metal reflections with light held fixed (ws={workshop_env_mean:.1} R-B={ws_rb:+.1} vs lb R-B={lb_rb:+.1})"
    );
    assert!(bg_lightbox > bg_dark + 80.0, "{name}: Dark Studio backdrop must be much darker than Lightbox ({bg_dark:.1} vs {bg_lightbox:.1})");
    assert!((bg_workshop - bg_lightbox).abs() > 5.0 && bg_workshop > bg_dark + 80.0, "{name}: Workshop preset must differ cleanly from Lightbox and Dark ({bg_workshop:.1})");
}

/// Each pixel's lamp visibility: the low byte of its record's last word (common.wgsl `G`).
fn sun_of(gbuf: &[u8]) -> Vec<u32> {
    gbuf.as_chunks::<32>().0.iter().map(|g| u32::from_le_bytes([g[28], g[29], g[30], g[31]]) & 255).collect()
}
