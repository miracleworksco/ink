use super::*;

#[test]
fn each_tip_lands_on_the_exact_pixel_of_its_point() {
    for (w, h) in [(1600.0f32, 1000.0f32), (640.0, 900.0), (333.0, 211.0)] {
        for cam in [iso(), CameraPose { target: [40.0, 3.0, -2.0], yaw: 125.0, pitch: -35.0, distance: 180.0, fov: 50.0 }] {
            let v = view(beam(), cam);
            let got = v.project((w, h));
            assert_eq!(got.len(), 3);
            let (pose, lens) = eye_and_lens(&cam, (f64::from(w), f64::from(h)));
            for (s, a) in got.iter().zip(&v.arrows) {
                let d = pose.ray(&lens, f64::from(s.tip[0]), f64::from(s.tip[1]));
                let to = [a.at_mm[0] - pose.eye[0], a.at_mm[1] - pose.eye[1], a.at_mm[2] - pose.eye[2]];
                let t = (to[0] * d[0] + to[1] * d[1] + to[2] * d[2]) / (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]);
                let miss = (0..3).map(|k| (pose.eye[k] + d[k] * t - a.at_mm[k]).powi(2)).sum::<f64>().sqrt();
                let px_mm = t * 2.0 * lens.scale / f64::from(h);
                assert!(miss < 1e-3 * px_mm, "{}: {miss} mm off at {w}x{h} ({px_mm} mm a pixel)", a.name);
                let (x, y, _) = pose.project(&lens, a.at_mm);
                assert!((f64::from(s.tip[0]) - x).abs() < 1e-3 && (f64::from(s.tip[1]) - y).abs() < 1e-3);
            }
        }
    }
    let mid = view(vec![arrow("m", ForceKind::Applied, [100.0, 0.0, 0.0], [0.0, 0.0, -1.0])], iso()).project((800.0, 600.0));
    assert!((mid[0].tip[0] - 400.0).abs() < 1e-3 && (mid[0].tip[1] - 300.0).abs() < 1e-3, "{:?}", mid[0].tip);
}

#[test]
fn arrows_point_along_their_force_and_grow_with_it() {
    let v = view(beam(), CameraPose { target: [100.0, 0.0, 0.0], yaw: -90.0, pitch: 0.0, distance: 600.0, fov: 30.0 });
    let got = v.project((1000.0, 800.0));
    let lens = lengths(&v.arrows, v.bounds);
    let diag = (210.0f64.powi(2) + 100.0 + 100.0).sqrt();
    assert!((lens[0] - 0.25 * diag).abs() < 1e-9 && (lens[1] - 0.125 * diag).abs() < 1e-9, "{lens:?}");
    assert!(got[0].tail[1] < got[0].tip[1] && (got[0].tail[0] - got[0].tip[0]).abs() < 1e-3);
    assert!(got[1].tail[1] > got[1].tip[1] && got[2].tail[1] > got[2].tip[1]);
    let shaft = |s: &ScreenArrow| (s.tail[0] - s.tip[0]).hypot(s.tail[1] - s.tip[1]);
    assert!((shaft(&got[0]) / shaft(&got[1]) - 2.0).abs() < 0.02, "1000 N twice 500 N's");
    let mut small = beam();
    small[1] = arrow("pin", ForceKind::Reaction, [0.0, 0.0, -4.94], [0.0, 0.0, 1.0]);
    let l = lengths(&small, v.bounds);
    assert!((l[1] / l[0] - SHORTEST).abs() < 1e-12);
}

const SLOT: &str = r#"{"ok": true, "study": "press", "sources": "00000000000000000000000000000001",
  "loads": [{"name": "hand", "total": [0.0, 0.0, -1000.0], "kind": "force",
             "landed": {"at": [100.0, 0.0, 0.0], "lo": [97.0, -5.0, -5.0], "hi": [103.0, 5.0, 5.0], "volume_mm3": 360.0}}],
  "reactions": [{"name": "pin", "total": [2.75e-07, 5.3e-09, 500.000000200351],
                 "landed": {"at": [-2.86e-07, 0.000746, -4.942345463880598], "lo": [-0.976, -5.0, -5.0], "hi": [0.940, 5.0, -4.063], "area_mm2": 23.1}},
                {"name": "roller", "total": [0.0, 0.0, 500.0000002459566],
                 "landed": {"at": [199.99999971391824, 0.000746, -4.942345463880598], "lo": [199.02, -5.0, -5.0], "hi": [200.98, 5.0, -4.063], "area_mm2": 23.1}}]}"#;

#[test]
fn each_arrow_ends_on_the_point_the_solve_gives_not_a_face_of_its_box() {
    let s = ink_agent::solve::parse_ink_solve_output(SLOT, "", true).unwrap();
    let v = view(s.arrows.clone(), iso());
    let drawn = arrows_3d(&v.arrows, v.bounds);
    assert_eq!(drawn.len(), 3);
    for (d, a) in drawn.iter().zip(&s.arrows) {
        let tip: [f64; 3] = std::array::from_fn(|k| d.origin[k] + d.vector[k]);
        assert!((0..3).all(|k| (tip[k] - a.at_mm[k]).abs() < 1e-9), "{}: tip {tip:?}, acts at {:?}", a.name, a.at_mm);
    }
    let hand: [f64; 3] = std::array::from_fn(|k| drawn[0].origin[k] + drawn[0].vector[k]);
    assert!((hand[2] - 0.0).abs() < 1e-9 && (hand[2] - 5.0).abs() > 1.0, "{hand:?}");
    let (pose, lens) = eye_and_lens(&v.camera, (900.0, 600.0));
    let (x, y, _) = pose.project(&lens, [100.0, 0.0, 0.0]);
    let p = &v.project((900.0, 600.0))[0];
    assert!((f64::from(p.tip[0]) - x).abs() < 1e-3 && (f64::from(p.tip[1]) - y).abs() < 1e-3);
}

#[test]
fn the_view_draws_each_arrow_ending_where_its_force_acts() {
    let v = view(beam(), iso());
    let drawn = arrows_3d(&v.arrows, v.bounds);
    let lens = lengths(&v.arrows, v.bounds);
    for ((d, a), len) in drawn.iter().zip(&v.arrows).zip(&lens) {
        let tip: [f64; 3] = std::array::from_fn(|k| d.origin[k] + d.vector[k]);
        assert!((0..3).all(|k| (tip[k] - a.at_mm[k]).abs() < 1e-9), "{}: tip {tip:?}", a.name);
        let n = (d.vector[0].powi(2) + d.vector[1].powi(2) + d.vector[2].powi(2)).sqrt();
        assert!((n - len).abs() < 1e-9 && (0..3).all(|k| (d.vector[k] / n - a.force_n[k] / a.magnitude_n).abs() < 1e-12), "{}: along its force", a.name);
    }
    assert_eq!(drawn[0].color, [1.0, 172.0 / 255.0, 28.0 / 255.0], "amber load");
    assert_eq!(drawn[1].color, [64.0 / 255.0, 206.0 / 255.0, 118.0 / 255.0], "green reaction");
    let (pose, lens) = eye_and_lens(&v.camera, (1000.0, 700.0));
    for (s, d) in v.project((1000.0, 700.0)).iter().zip(&drawn) {
        let (x, y, _) = pose.project(&lens, d.origin);
        assert!((f64::from(s.tail[0]) - x).abs() < 1e-2 && (f64::from(s.tail[1]) - y).abs() < 1e-2);
    }
    let mut bad = beam();
    bad.push(arrow("nan", ForceKind::Applied, [f64::NAN, 0.0, 0.0], [0.0, 0.0, 1.0]));
    bad.push(arrow("zero", ForceKind::Applied, [0.0; 3], [0.0; 3]));
    assert_eq!(arrows_3d(&bad, v.bounds).len(), 3);
}

#[test]
fn behind_the_eye_is_left_out_and_a_tail_behind_it_is_cut() {
    let cam = CameraPose { target: [0.0, 0.0, 0.0], yaw: -90.0, pitch: 0.0, distance: 100.0, fov: 30.0 };
    let behind = arrow("behind", ForceKind::Applied, [0.0, -150.0, 0.0], [0.0, 0.0, -10.0]);
    let through = arrow("through", ForceKind::Applied, [5.0, -50.0, 0.0], [0.0, 10.0, 0.0]);
    let v = ForceView { arrows: vec![behind, through], camera: cam, bounds: Some(([-600.0; 3], [600.0; 3])) };
    let got = v.project((800.0, 600.0));
    assert_eq!(got.iter().map(|s| s.label.as_str()).collect::<Vec<_>>(), ["through · 10 N"]);
    assert!(got[0].tail.iter().chain(&got[0].tip).all(|v| v.is_finite()), "{:?}", got[0]);
    let at_eye = arrow("at", ForceKind::Reaction, [0.0, 0.0, 0.0], [0.0, 5.0, 0.0]);
    let got = ForceView { arrows: vec![at_eye], camera: cam, bounds: None }.project((800.0, 600.0));
    assert!(got[0].head_on && (got[0].tip[0] - 400.0).abs() < 1e-3);
}

#[test]
fn nothing_finite_nothing_drawn() {
    let nan = vec![
        arrow("nan", ForceKind::Applied, [f64::NAN, 0.0, 0.0], [0.0, 0.0, 1.0]),
        arrow("zero", ForceKind::Applied, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
        ForceArrowInfo { magnitude_n: f64::INFINITY, ..arrow("inf", ForceKind::Applied, [0.0; 3], [0.0, 0.0, 1.0]) },
    ];
    assert!(view(nan, iso()).project((800.0, 600.0)).is_empty());
    let bad = CameraPose { distance: f64::NAN, ..iso() };
    assert!(view(beam(), bad).project((800.0, 600.0)).is_empty());
    assert!(view(beam(), iso()).project((0.0, 600.0)).is_empty());
}

fn blank(w: u32, h: u32, rgb: [u8; 3]) -> Rgba {
    Rgba { width: w, height: h, pixels: (0..w * h).flat_map(|_| [rgb[0], rgb[1], rgb[2], 255]).collect() }
}

fn px(img: &Rgba, x: f32, y: f32) -> [u8; 4] {
    let i = ((y as u32 * img.width + x as u32) * 4) as usize;
    img.pixels[i..i + 4].try_into().unwrap()
}

#[test]
fn snapshots_carry_each_label_beyond_its_arrows_tail() {
    let v = view(beam(), iso());
    let src = (1600u32, 1000u32);
    let arrows = v.project((src.0 as f32, src.1 as f32));
    let mut img = blank(800, 500, [200, 200, 200]);
    composite_labels(&mut img, &arrows, src);
    for (a, want) in arrows.iter().zip([APPLIED_RGBA, REACTION_RGBA, REACTION_RGBA]) {
        let at = [a.tail[0] * 0.5 + a.back[0] * 12.0, a.tail[1] * 0.5 + a.back[1] * 12.0];
        let around = (-30..=30).flat_map(|dy| (-40..=40).map(move |dx| (dx, dy)));
        let hits = around.filter(|&(dx, dy)| {
            let (x, y) = (at[0] + dx as f32, at[1] + dy as f32);
            x >= 0.0 && y >= 0.0 && x < 800.0 && y < 500.0 && px(&img, x, y)[..3] == want[..3]
        });
        assert!(hits.count() > 20, "{}'s label beyond its tail", a.label);
    }
    let dark = img.pixels.chunks(4).filter(|p| p[0] < 80 && p[1] < 80 && p[2] < 80).count();
    assert!(dark > 500, "{dark} dark");
    assert_eq!(px(&img, 2.0, 2.0), [200, 200, 200, 255], "the picture elsewhere untouched");
    let mut clean = blank(80, 50, [9, 9, 9]);
    composite_labels(&mut clean, &[], src);
    assert!(clean.pixels.chunks(4).all(|p| p == [9, 9, 9, 255]));
}

#[test]
fn every_letter_of_a_label_has_a_face() {
    for c in "abcdefghijklmnopqrstuvwxyz0123456789 .,-·/_():+=#%".to_uppercase().chars() {
        assert!(GLYPHS.iter().any(|(g, _)| *g == c), "{c}");
    }
    assert_eq!(text_size("1000 N", 2), (70, 14));
}

#[test]
fn a_shaft_whose_tip_is_behind_the_eye_keeps_its_label() {
    let cam = CameraPose { target: [0.0, 0.0, 0.0], yaw: -90.0, pitch: 0.0, distance: 100.0, fov: 30.0 };
    let tip = [5.0, -150.0, 2.0];
    let a = arrow("back", ForceKind::Reaction, tip, [0.0, -10.0, 0.0]);
    let v = ForceView { arrows: vec![a.clone()], camera: cam, bounds: Some(([-600.0; 3], [600.0; 3])) };
    let size = (800.0, 600.0);
    let got = v.project(size);
    assert_eq!(got.len(), 1, "the view draws its shaft, so it is labelled");
    let s = &got[0];
    assert!(s.tip.iter().chain(&s.tail).chain(&s.back).all(|v| v.is_finite()) && !s.head_on, "{s:?}");
    let (pose, lens) = eye_and_lens(&cam, (800.0, 600.0));
    let len = lengths(std::slice::from_ref(&a), v.bounds)[0];
    let (x, y, z) = pose.project(&lens, [tip[0], tip[1] + len, tip[2]]);
    assert!(z > 0.0 && (f64::from(s.tail[0]) - x).abs() < 1e-2 && (f64::from(s.tail[1]) - y).abs() < 1e-2, "{s:?} against ({x}, {y})");
    let near_tip = [tip[0], -100.0 + f64::from(NEAR), tip[2]];
    let (x, y, _) = pose.project(&lens, near_tip);
    assert!((f64::from(s.tip[0]) - x).abs() < 1e-3 * x.abs() && (f64::from(s.tip[1]) - y).abs() < 1e-3 * y.abs(), "{s:?} against ({x}, {y})");
    let (w, h) = (60.0, 14.0);
    let at = place_labels(&got, &[(w, h)], 6.0, size, 4.0)[0].expect("a label on the picture");
    assert!(at[0] - 0.5 * w >= 0.0 && at[0] + 0.5 * w <= size.0 && at[1] - 0.5 * h >= 0.0 && at[1] + 0.5 * h <= size.1, "{at:?}");
    let gone = arrow("gone", ForceKind::Reaction, [5.0, -150.0, 2.0], [0.0, 10.0, 0.0]);
    assert!(ForceView { arrows: vec![gone], camera: cam, bounds: v.bounds }.project(size).is_empty());
}

#[test]
fn a_short_shaft_straddling_the_viewport_edge_keeps_its_label() {
    let cam = CameraPose { target: [0.0, 0.0, 0.0], yaw: -90.0, pitch: 0.0, distance: 100.0, fov: 30.0 };
    let size = (800.0, 600.0);
    let (pose, lens) = eye_and_lens(&cam, (800.0, 600.0));
    let at_depth = |px: f64, py: f64, depth: f64| -> [f64; 3] {
        let d = pose.ray(&lens, px, py);
        let s = depth / d[1];
        [pose.eye[0] + d[0] * s, pose.eye[1] + d[1] * s, pose.eye[2] + d[2] * s]
    };
    let tail = at_depth(797.75, 300.0, 100.0);
    let near_tip = at_depth(800.5, 300.0, f64::from(NEAR));
    let bounds = Some(([-250.0; 3], [250.0; 3]));
    let probe = arrow("edge", ForceKind::Applied, [0.0; 3], [1.0, 0.0, 0.0]);
    let len = lengths(&[probe], bounds)[0];
    let dir_raw: [f64; 3] = std::array::from_fn(|k| near_tip[k] - tail[k]);
    let seg = (dir_raw[0] * dir_raw[0] + dir_raw[1] * dir_raw[1] + dir_raw[2] * dir_raw[2]).sqrt();
    assert!(len > seg, "arrow length ({len}) must cross the near plane ({seg})");
    let dir: [f64; 3] = dir_raw.map(|v| v / seg);
    let tip: [f64; 3] = std::array::from_fn(|k| tail[k] + dir[k] * len);
    let a = arrow("edge", ForceKind::Applied, tip, dir.map(|v| v * 10.0));
    let got = ForceView { arrows: vec![a], camera: cam, bounds }.project(size);
    assert_eq!(got.len(), 1);
    let s = &got[0];
    assert!(s.head_on, "projected shaft should be < 3 px: {s:?}");
    assert!(s.tip[0] > 800.0 && s.tail[0] < 800.0 && s.tail[0] > 795.0, "tip outside, tail inside: {s:?}");
    assert!(on_picture(s, size), "shaft straddling edge is visible: {s:?}");
    let (w, h) = (60.0, 14.0);
    let at = place_labels(&got, &[(w, h)], 6.0, size, 4.0)[0].expect("visible short edge shaft keeps its label");
    assert!(at[0] - 0.5 * w >= 0.0 && at[0] + 0.5 * w <= size.0 && at[1] - 0.5 * h >= 0.0 && at[1] + 0.5 * h <= size.1, "{at:?}");
}

#[test]
fn labels_cut_at_the_views_own_near_plane() {
    let cam = CameraPose { target: [0.0, 0.0, 0.0], yaw: -90.0, pitch: 0.0, distance: 1000.0, fov: 30.0 };
    let close = arrow("close", ForceKind::Applied, [0.0, -999.5, 0.0], [0.0, 0.0, -1.0]);
    let got = ForceView { arrows: vec![close.clone()], camera: cam, bounds: Some(([-10.0; 3], [10.0; 3])) }.project((800.0, 600.0));
    assert_eq!(got.len(), 1, "drawn by the view, so labelled");
    let behind = ForceArrowInfo { at_mm: [0.0, -1000.0 + 5e-4, 0.0], ..close };
    assert!(ForceView { arrows: vec![behind], camera: cam, bounds: Some(([-10.0; 3], [10.0; 3])) }.project((800.0, 600.0)).is_empty());
}

fn screen(label: &str, tip: [f32; 2], tail: [f32; 2]) -> ScreenArrow {
    let (dx, dy) = (tail[0] - tip[0], tail[1] - tip[1]);
    let n = dx.hypot(dy);
    ScreenArrow { kind: ForceKind::Applied, label: label.into(), tip, tail, head_on: false, back: [dx / n, dy / n] }
}

fn overlap(a: [f32; 2], b: [f32; 2], (w, h): (f32, f32)) -> bool {
    (a[0] - b[0]).abs() < w && (a[1] - b[1]).abs() < h
}

#[test]
fn labels_stay_on_the_picture_and_apart() {
    let size = (800.0, 600.0);
    let b = (120.0, 20.0);
    let same = [screen("a · 1 N", [400.0, 300.0], [400.0, 200.0]), screen("b · 1 N", [400.0, 300.0], [400.0, 200.0])];
    let at = place_labels(&same, &[b, b], 4.0, size, 2.0);
    let (p, q) = (at[0].unwrap(), at[1].unwrap());
    assert!(!overlap(p, q, b), "{p:?} {q:?}");
    assert_eq!(place_labels(&same, &[b, b], 4.0, size, 2.0), at);
    let edge = screen("edge · 5 N", [790.0, 30.0], [790.0, -40.0]);
    let [cx, cy] = place_labels(std::slice::from_ref(&edge), &[b], 4.0, size, 2.0)[0].unwrap();
    assert!(cx - 0.5 * b.0 >= 2.0 && cx + 0.5 * b.0 <= 798.0 && cy - 0.5 * b.1 >= 2.0 && cy + 0.5 * b.1 <= 598.0, "{cx} {cy}");
    let across = screen("across · 5 N", [-50.0, 300.0], [850.0, 300.0]);
    assert!(on_picture(&across, size) && place_labels(&[across], &[b], 4.0, size, 2.0)[0].is_some());
    let off = screen("off · 5 N", [-50.0, -50.0], [-10.0, -90.0]);
    assert_eq!(place_labels(&[off], &[b], 4.0, size, 2.0), [None]);
    let pile: Vec<ScreenArrow> = (0..6).map(|i| screen(&format!("p{i}"), [400.0, 590.0], [400.0, 560.0])).collect();
    let at: Vec<[f32; 2]> = place_labels(&pile, &[b; 6], 4.0, size, 2.0).into_iter().map(Option::unwrap).collect();
    for (i, p) in at.iter().enumerate() {
        assert!(p[1] + 0.5 * b.1 <= 598.0 && p[1] - 0.5 * b.1 >= 2.0, "{p:?}");
        for q in &at[i + 1..] {
            assert!(!overlap(*p, *q, b), "{p:?} {q:?}");
        }
    }
}

#[test]
fn snapshot_labels_of_identical_loads_do_not_overpaint() {
    let cam = CameraPose { target: [0.0, 0.0, 0.0], yaw: -90.0, pitch: 0.0, distance: 600.0, fov: 30.0 };
    let twins = vec![arrow("left", ForceKind::Applied, [0.0, 0.0, 0.0], [0.0, 0.0, -10.0]), arrow("right", ForceKind::Reaction, [0.0, 0.0, 0.0], [0.0, 0.0, -10.0])];
    let v = ForceView { arrows: twins, camera: cam, bounds: Some(([-50.0; 3], [50.0; 3])) };
    let src = (800u32, 600u32);
    let arrows = v.project((800.0, 600.0));
    let mut img = blank(800, 600, [200, 200, 200]);
    composite_labels(&mut img, &arrows, src);
    let count = |c: [u8; 4]| img.pixels.chunks(4).filter(|p| p[..3] == c[..3]).count();
    let (amber, green) = (count(APPLIED_RGBA), count(REACTION_RGBA));
    assert!(amber > 40 && green > 40, "both labels read: {amber} amber, {green} green");
}
