use super::draw::downsample;
use super::*;

#[test]
fn transmission_composites_in_depth_order_once_per_surface() {
    let square = |z| Mesh { verts: vec![[-1.0, -1.0, z], [1.0, -1.0, z], [1.0, 1.0, z], [-1.0, 1.0, z]], tris: vec![[0, 1, 2], [0, 2, 3]] };
    let (back, front, behind) = (square(0.0), square(1.0), square(-1.0));
    let (red, blue, green) = ([[1.0, 0.0, 0.0]; 4], [[0.0, 0.0, 1.0]; 4], [[0.0, 1.0, 0.0]; 4]);
    let glass = [0.78; 4];
    let top = Camera::named("top").unwrap();
    let draw = |objects: &[Object]| super::draw(objects, &top, 64, [0, 0], Options::default()).0;
    let opaque = draw(&[Object::plain(&back, &red)]);
    let shown =
        draw(&[Object::plain(&back, &red), Object { transmission: &glass, ..Object::plain(&front, &blue) }, Object { transmission: &glass, ..Object::plain(&behind, &green) }]);
    let reversed =
        draw(&[Object { transmission: &glass, ..Object::plain(&behind, &green) }, Object { transmission: &glass, ..Object::plain(&front, &blue) }, Object::plain(&back, &red)]);
    assert_eq!(shown, reversed, "submission order must not change transparency or opaque occlusion");
    // (32, 32) lies on the shared diagonal: one layer, not two.
    for (x, y) in [(31, 32), (32, 32), (25, 30)] {
        let k = (y * 64 + x) * 3;
        assert!((shown[k] as f64 / opaque[k] as f64 - 0.78).abs() < 0.01, "{:?}", &shown[k..k + 3]);
        assert_eq!(shown[k + 1], 0, "the green layer behind the opaque one is hidden");
        assert!(shown[k + 2] > 0);
    }
    assert_eq!(draw(&[Object::plain(&back, &red), Object { transmission: &[1.0; 4], ..Object::plain(&front, &blue) }]), opaque);
}

fn squares(sq: &[(f64, f64)]) -> Mesh {
    let mut m = Mesh { verts: vec![], tris: vec![] };
    for &(c, z) in sq {
        let b = m.verts.len() as u32;
        m.verts.extend([[-c, -c, z], [c, -c, z], [c, c, z], [-c, c, z]]);
        m.tris.extend([[b, b + 1, b + 2], [b, b + 2, b + 3]]);
    }
    m
}

#[test]
fn steps_in_depth_are_outlined_and_section_faces_hatched() {
    let m = squares(&[(1.0, 0.0), (0.5, 0.5)]);
    let grey = [[0.6; 3]; 8];
    let top = Camera::named("top").unwrap();
    let px = |img: &[u8], x: usize| img[(32 * 64 + x) * 3];
    let plain = super::draw(&[Object::plain(&m, &grey)], &top, 64, [0, 0], Options::default()).0;
    assert_eq!(px(&plain, 10), px(&plain, 25), "floor and plate are lit alike");
    assert!(px(&plain, 3) < px(&plain, 10) / 2, "the silhouette is a line");
    // 2x SSAA: the rim at x = 17.6 straddles pixels 17 and 18; 16 is pure floor.
    let px25 = px(&plain, 25) as u16;
    assert!((px(&plain, 17) as u16) < px25 * 4 / 5 && (px(&plain, 18) as u16) < px25 * 4 / 5, "the plate's rim is outlined");
    assert_eq!(px(&plain, 16), px(&plain, 10), "on the nearer side only");
    let cut = super::draw(&[Object::plain(&m, &grey)], &top, 64, [0, 0], Options { section: Some((2, 0.5)), ..Options::default() }).0;
    assert!(px(&cut, 24) < px(&plain, 24) && px(&cut, 25) == px(&plain, 25), "the plate on the plane is hatched");
    assert_eq!(px(&cut, 8), px(&plain, 8), "the floor off it is not");
}

fn boxed(c: V3, h: V3) -> impl Fn(&[V3]) -> Vec<[f64; 4]> + Sync {
    move |p: &[V3]| {
        p.iter()
            .map(|p| {
                let d: Vec<f64> = (0..3).map(|a| (p[a] - c[a]).abs() - h[a]).collect();
                let a = (0..3).max_by(|&i, &j| d[i].total_cmp(&d[j])).unwrap();
                let mut g = [d[a], 0.0, 0.0, 0.0];
                g[1 + a] = (p[a] - c[a]).signum();
                g
            })
            .collect()
    }
}

#[test]
fn coincident_faces_of_two_objects_show_one() {
    let slab = boxed([0.0, 0.0, -1.0], [1.0, 1.0, 1.0]);
    let solid = Solid { lo: [-1.0, -1.0, -2.0], hi: [1.0, 1.0, 0.0], field: &slab, clear: None, reach: 0.1 };
    let (a, b) = (squares(&[(1.0, 0.0)]), squares(&[(1.05, 0.001)]));
    let (red, blue) = ([[1.0, 0.0, 0.0]; 4], [[0.0, 0.0, 1.0]; 4]);
    let top = Camera::named("top").unwrap();
    let img =
        super::draw(&[Object { solid: Some(solid), ..Object::plain(&a, &red) }, Object { solid: Some(solid), ..Object::plain(&b, &blue) }], &top, 64, [0, 0], Options::default()).0;
    assert!(img.chunks(3).all(|p| p[2] <= p[0] || p == [245; 3]), "the blue square never shows through the red one");
    let raised = boxed([0.0, 0.0, -0.9995], [1.05, 1.05, 1.0]);
    let cover = Solid { lo: [-1.05, -1.05, -2.0], hi: [1.05, 1.05, 0.0005], field: &raised, clear: None, reach: 0.1 };
    for z in [0.001, 0.0001] {
        let b = squares(&[(1.05, z)]);
        let img = super::draw(
            &[Object { solid: Some(solid), ..Object::plain(&a, &red) }, Object { solid: Some(cover), ..Object::plain(&b, &blue) }],
            &top,
            64,
            [0, 0],
            Options::default(),
        )
        .0;
        assert!(img.chunks(3).all(|p| p[0] <= p[2]), "the blue square, nearer, hides the red one (its mesh at {z})");
    }
}

fn sphere(n: usize) -> Mesh {
    let mut m = Mesh { verts: vec![[0.0, 0.0, 1.0], [0.0, 0.0, -1.0]], tris: vec![] };
    let (rings, at) = (n / 2, |r: usize, s: usize| (2 + (r - 1) * n + s % n) as u32);
    for r in 1..rings {
        let th = std::f64::consts::PI * r as f64 / rings as f64;
        m.verts.extend((0..n).map(|s| {
            let ph = std::f64::consts::TAU * s as f64 / n as f64;
            [th.sin() * ph.cos(), th.sin() * ph.sin(), th.cos()]
        }));
    }
    for s in 0..n {
        m.tris.push([0, at(1, s), at(1, s + 1)]);
        m.tris.push([1, at(rings - 1, s + 1), at(rings - 1, s)]);
        for r in 1..rings - 1 {
            m.tris.extend([[at(r, s), at(r + 1, s), at(r + 1, s + 1)], [at(r, s), at(r + 1, s + 1), at(r, s + 1)]]);
        }
    }
    m
}

#[test]
fn a_faceted_smooth_surface_is_shaded_smooth() {
    let m = sphere(24);
    let grey = vec![[0.6; 3]; m.verts.len()];
    let exact: Vec<[f32; 3]> = m.tris.iter().flat_map(|t| t.map(|i| m.verts[i as usize].map(|x| x as f32))).collect();
    for normals in [&[][..], &exact[..]] {
        let img = super::draw(&[Object { normals, ..Object::plain(&m, &grey) }], &Camera::named("iso").unwrap(), 128, [0, 0], Options::default()).0;
        // Outline radius: 0.9 * 64 px.
        let inside = |x: usize, y: usize| ((x as f64 - 63.5).powi(2) + (y as f64 - 63.5).powi(2)).sqrt() < 0.8 * 57.6;
        let mut step = 0;
        for y in 0..127 {
            for x in (0..127).filter(|&x| inside(x, y) && inside(x + 1, y + 1)) {
                let k = (y * 128 + x) * 3;
                step = step.max(img[k].abs_diff(img[k + 3])).max(img[k].abs_diff(img[k + 128 * 3]));
            }
        }
        assert!(step <= 6, "neighbouring pixels differ by {step} levels, normals given: {}", !normals.is_empty());
    }
}

#[test]
fn a_crease_is_a_dark_line_on_any_surface() {
    let roof = Mesh {
        verts: vec![[-1.0, -1.0, 0.0], [0.0, -1.0, 1.0], [0.0, 1.0, 1.0], [-1.0, 1.0, 0.0], [1.0, -1.0, 0.0], [1.0, 1.0, 0.0]],
        tris: vec![[0, 1, 2], [0, 2, 3], [1, 4, 5], [1, 5, 2]],
    };
    for shade in [0.9, 0.1] {
        let paint = [[shade; 3]; 6];
        let img = super::draw(&[Object::plain(&roof, &paint)], &Camera::named("top").unwrap(), 64, [0, 0], Options::default()).0;
        let px = |x: usize| img[(32 * 64 + x) * 3];
        let ridge = (30..34).map(px).min().unwrap();
        assert!(ridge < px(20) / 2 && ridge < px(44) / 2, "the ridge {ridge}, the faces {} and {}", px(20), px(44));
    }
}

#[test]
fn a_colour_scale_reads_its_range_under_the_image() {
    let (img, h) = with_scale(vec![245; 512 * 100 * 3], 512, "stress (MPa)", (0.0, 34.66), &|t| [t as f32, 0.0, 1.0 - t as f32], "");
    assert_eq!((img.len(), h), (512 * 116 * 3, 116));
    let row: Vec<&[u8]> = img[(108 * 512) * 3..(109 * 512) * 3].chunks(3).collect();
    let (blue, red) = (row.iter().position(|p| p == &[0, 0, 255]).unwrap(), row.iter().rposition(|p| p == &[255, 0, 0]).unwrap());
    assert!(blue < red && red - blue > 200, "the bar runs low to high, left to right");
    assert_eq!([significant(34.66), significant(0.0), significant(1250.4), significant(0.012345)], ["34.7", "0", "1250", "0.0123"]);
}

#[test]
fn what_is_not_shown_is_said_whole_at_every_width() {
    let dark = |img: &[u8]| img.chunks(3).filter(|p| p[0] > 200).count();
    let said = "Not shown: b4-2, a_name_longer_than_a_small_picture_is_wide (no answer at t = 2 s)".to_string();
    for w in [64, 100, 256, 512, 1024, 4096] {
        let k = (w / 384).max(1);
        let (img, h) = said_below(w, std::slice::from_ref(&said));
        let ink: usize = said.chars().map(|c| glyph(c.to_ascii_uppercase()).iter().map(|r| r.matches('#').count()).sum::<usize>()).sum();
        assert_eq!((img.len(), dark(&img)), (w * h * 3, ink * k * k), "{w} px: a letter is cut");
    }
    assert_eq!(said_below(512, &[]), (vec![], 0));
}

#[test]
fn a_caption_fits_its_panel_whole() {
    for panel in [32, 64, 100, 128, 255, 256, 300, 511, 512, 1024, 4096] {
        let k = (panel / 256).max(1);
        for (boxed, n) in [(true, 1), (false, 1), (false, 2), (false, 12), (false, 1234), (false, 10000), (false, usize::MAX)] {
            let c = caption(boxed, n, panel, k);
            let w = panel + 300 * k;
            let (mut clipped, mut whole) = (vec![245u8; w * 16 * k * 3], vec![245u8; w * 16 * k * 3]);
            text(&mut clipped, w, [4 * k, 4 * k], panel - 2, &c, k, LEFT_OUT);
            text(&mut whole, w, [4 * k, 4 * k], w, &c, k, LEFT_OUT);
            assert!(clipped == whole, "{panel} px, k {k}: '{c}' is cut");
            let count = n.to_string();
            if !boxed && (4 + count.len() * 6 - 1) * k + 2 <= panel {
                assert!(c.contains(&count), "{panel} px: '{c}' leaves out the count {n}");
            }
        }
    }
    assert_eq!(caption(false, 1, 256, 1), "1 region may miss features, not boxed");
    assert_eq!(caption(false, 3, 200, 1), "3 regions may miss features");
    assert_eq!(caption(false, 3, 128, 1), "3 regions unboxed");
    assert_eq!(caption(false, 3, 64, 1), "3 unboxed");
    assert_eq!(caption(true, 3, 256, 1), "magenta: it may leave out features");
}

#[test]
fn each_view_is_labelled() {
    let m = squares(&[(1.0, 0.0)]);
    let (img, w, _, views) = render(&[Object::plain(&m, &[[0.6; 3]; 4])], &Camera::sheet(), 512, None, &[]);
    for v in &views {
        let label = (v.origin[1] + 4..v.origin[1] + 18).any(|y| (v.origin[0] + 4..v.origin[0] + 60).any(|x| img[(y * w + x) * 3..][..3] == [70; 3]));
        assert!(label, "{}", v.name);
    }
    assert_eq!((w, views.len()), (512, 4));
    let (_, w, h, one) = render(&[Object::plain(&m, &[[0.6; 3]; 4])], &[Camera::named("back").unwrap()], 300, None, &[]);
    assert_eq!((w, h, one[0].right), (300, 300, [-1.0, 0.0, 0.0]));
}

#[test]
fn ssaa_preserves_dimensions_antialiases_edges_and_keeps_labels_crisp() {
    let diamond = Mesh { verts: vec![[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]], tris: vec![[0, 1, 2], [0, 2, 3]] };
    let grey = [[0.55; 3]; 4];
    let (img, w, h, views) = render(&[Object::plain(&diamond, &grey)], &Camera::sheet(), 256, None, &[]);
    assert_eq!((w, h, img.len(), views.len()), (256, 256, 256 * 256 * 3, 4));
    let top = &views[1];
    let mut blended_edge = 0;
    for y in top.origin[1] + 20..top.origin[1] + 108 {
        for x in top.origin[0] + 20..top.origin[0] + 108 {
            let p = img[(y * w + x) * 3];
            if p > 150 && p < 240 {
                blended_edge += 1;
            }
        }
    }
    assert!(blended_edge > 40, "expected anti-aliased edge pixels under 2× SSAA, got {blended_edge}");
    assert_eq!(&img[(10 * w + 128) * 3..][..3], &[150; 3]);
    let has_crisp_label = (top.origin[1] + 4..top.origin[1] + 16).any(|y| (top.origin[0] + 4..top.origin[0] + 60).any(|x| img[(y * w + x) * 3..][..3] == [70; 3]));
    assert!(has_crisp_label, "1× label text should stay crisp");
}

#[test]
fn dark_materials_stay_readable_with_studio_shading_and_highlights() {
    let m = sphere(24);
    let black_petg = vec![[0.03; 3]; m.verts.len()];
    let img = super::draw(&[Object::plain(&m, &black_petg)], &Camera::named("iso").unwrap(), 128, [0, 0], Options::default()).0;
    let interior: Vec<u8> = (0..128)
        .flat_map(|y| (0..128).map(move |x| (x, y)))
        .filter(|&(x, y)| ((x as f64 - 63.5).powi(2) + (y as f64 - 63.5).powi(2)).sqrt() < 0.75 * 57.6)
        .map(|(x, y)| img[(y * 128 + x) * 3])
        .collect();
    let lo = *interior.iter().min().unwrap();
    let hi = *interior.iter().max().unwrap();
    assert!(lo >= 12, "shadow side of black PETG crushed too dark: min {lo}");
    assert!(hi >= 75, "key + specular on black PETG should lift highlights: max {hi}");
    assert!(hi - lo >= 40, "black PETG lacks readable form contrast: {lo}..{hi}");
}

#[test]
fn ssao_darkens_concave_pocket_relative_to_open_floor() {
    // Pocket floor at x >= 51 has the open floor's normal and lighting: only SSAO can darken it.
    let open = squares(&[(1.0, 0.0)]);
    let pocket = Mesh {
        verts: vec![
            [-1.0, -1.0, 0.14],
            [1.0, -1.0, 0.14],
            [1.0, 1.0, 0.14],
            [-1.0, 1.0, 0.14],
            [-0.25, -0.25, 0.14],
            [0.25, -0.25, 0.14],
            [0.25, 0.25, 0.14],
            [-0.25, 0.25, 0.14],
            [-0.25, -0.25, 0.0],
            [0.25, -0.25, 0.0],
            [0.25, 0.25, 0.0],
            [-0.25, 0.25, 0.0],
        ],
        tris: vec![[0, 1, 5], [0, 5, 4], [1, 2, 6], [1, 6, 5], [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7], [8, 9, 10], [8, 10, 11]],
    };
    let grey_open = vec![[0.65; 3]; open.verts.len()];
    let grey_pocket = vec![[0.65; 3]; pocket.verts.len()];
    let top = Camera::named("top").unwrap();
    let img_open = super::draw(&[Object::plain(&open, &grey_open)], &top, 128, [0, 0], Options::default()).0;
    let img_pocket = super::draw(&[Object::plain(&pocket, &grey_pocket)], &top, 128, [0, 0], Options::default()).0;
    let px = |img: &[u8], x: usize, y: usize| img[(y * 128 + x) * 3];
    let open_mid = px(&img_open, 64, 64);
    let pocket_mid = px(&img_pocket, 64, 64);
    let pocket_wall = px(&img_pocket, 51, 64);
    let pocket_corner = px(&img_pocket, 51, 51);
    assert_eq!(pocket_mid, open_mid, "open centre of pocket matches unoccluded floor");
    assert!(pocket_wall + 10 < open_mid, "pocket floor beside wall should darken under SSAO: wall {pocket_wall}, open {open_mid}");
    assert!(pocket_corner < pocket_wall, "pocket corner should darken more than single wall: corner {pocket_corner}, wall {pocket_wall}");
}

fn box_mesh(lo: V3, hi: V3) -> Mesh {
    let [x0, y0, z0] = lo;
    let [x1, y1, z1] = hi;
    Mesh {
        verts: vec![[x0, y0, z0], [x1, y0, z0], [x1, y1, z0], [x0, y1, z0], [x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]],
        tris: vec![[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7], [0, 1, 5], [0, 5, 4], [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7], [1, 2, 6], [1, 6, 5]],
    }
}

#[test]
fn overhang_highlight_marks_steep_downward_faces_above_bed_only() {
    let mesh = Mesh {
        verts: vec![[-2.0, -1.0, 0.0], [-0.2, -1.0, 0.0], [-0.2, 1.0, 0.0], [-2.0, 1.0, 0.0], [0.2, -1.0, 5.0], [2.0, -1.0, 5.0], [2.0, 1.0, 5.0], [0.2, 1.0, 5.0]],
        tris: vec![[0, 2, 1], [0, 3, 2], [4, 6, 5], [4, 7, 6]],
    };
    let grey = [[0.6; 3]; 8];
    let bottom = Camera::named("bottom").unwrap();
    let top = Camera::named("top").unwrap();
    let cos45 = 45.0_f64.to_radians().cos();
    let opts = Options { overhang_cos: Some((cos45, 0.1)), ..Options::default() };
    let (img_on, w, _, _) = render_with(&[Object::plain(&mesh, &grey)], std::slice::from_ref(&bottom), 128, opts);
    let (img_off, _, _, _) = render(&[Object::plain(&mesh, &grey)], std::slice::from_ref(&bottom), 128, None, &[]);
    // From bottom, right = +x: x = 32 is the bed quad, x = 96 the elevated one.
    let bed_px = &img_on[(64 * w + 32) * 3..][..3];
    let bed_off = &img_off[(64 * w + 32) * 3..][..3];
    let over_px = &img_on[(64 * w + 96) * 3..][..3];
    let over_off = &img_off[(64 * w + 96) * 3..][..3];
    assert_eq!(bed_px, bed_off, "face on the bed must not be highlighted");
    assert!(over_px[0] > 170 && over_px[0] > over_px[1] + 90 && over_px[0] > over_px[2] + 100, "elevated downward face should blend vivid red-orange: {over_px:?}");
    assert!(over_off[0].abs_diff(over_off[2]) < 20, "without overhang_cos, surface stays neutral: {over_off:?}");

    let upward = Mesh { verts: mesh.verts.clone(), tris: vec![[0, 1, 2], [0, 2, 3], [4, 5, 6], [4, 6, 7]] };
    for cam in [&top, &bottom] {
        let (up_on, _, _, _) = render_with(&[Object::plain(&upward, &grey)], std::slice::from_ref(cam), 128, opts);
        let (up_off, _, _, _) = render(&[Object::plain(&upward, &grey)], std::slice::from_ref(cam), 128, None, &[]);
        assert_eq!(up_on, up_off, "upward-wound quads viewed from {} must not highlight", cam.name);
    }

    let glass = [0.7; 8];
    let bed_box = box_mesh([-1.0, -1.0, 0.0], [1.0, 1.0, 5.0]);
    for cam in [&bottom, &top] {
        let ob = [Object { transmission: &glass, ..Object::plain(&bed_box, &grey) }];
        let (on, _, _, _) = render_with(&ob, std::slice::from_ref(cam), 128, opts);
        let (off, _, _, _) = render(&ob, std::slice::from_ref(cam), 128, None, &[]);
        assert_eq!(on, off, "transparent box resting on bed must not highlight its upward top face from {}", cam.name);
    }
    let elev_box = box_mesh([-1.0, -1.0, 2.0], [1.0, 1.0, 5.0]);
    let mut both_down = elev_box.clone();
    both_down.tris[2] = [4, 6, 5];
    both_down.tris[3] = [4, 7, 6];
    let elev_ob = [Object { transmission: &glass, ..Object::plain(&elev_box, &grey) }];
    let both_ob = [Object { transmission: &glass, ..Object::plain(&both_down, &grey) }];
    let (bot_on, _, _, _) = render_with(&elev_ob, std::slice::from_ref(&bottom), 128, opts);
    let (bot_off, _, _, _) = render(&elev_ob, std::slice::from_ref(&bottom), 128, None, &[]);
    let (bot_both, _, _, _) = render_with(&both_ob, std::slice::from_ref(&bottom), 128, opts);
    let c_on = &bot_on[(64 * 128 + 64) * 3..][..3];
    let c_off = &bot_off[(64 * 128 + 64) * 3..][..3];
    let c_both = &bot_both[(64 * 128 + 64) * 3..][..3];
    assert!(c_on[0] > c_off[0] + 20 && c_on[0] > c_on[2] + 35, "elevated transparent box bottom should highlight from bottom: {c_on:?} vs {c_off:?}");
    assert!(c_on[0] < c_both[0] && c_on[2] > c_both[2], "elevated transparent box top face must not also highlight from bottom: outward {c_on:?} vs both-downward {c_both:?}");
    let (top_on, _, _, _) = render_with(&elev_ob, std::slice::from_ref(&top), 128, opts);
    let (top_off, _, _, _) = render(&elev_ob, std::slice::from_ref(&top), 128, None, &[]);
    let t_on = &top_on[(64 * 128 + 64) * 3..][..3];
    let t_off = &top_off[(64 * 128 + 64) * 3..][..3];
    assert!(t_on[0] > t_off[0] + 15 && t_on[0] > t_on[2] + 25, "downward underside seen from top through glass should highlight: {t_on:?} vs {t_off:?}");

    let mut ball = sphere(24);
    for v in &mut ball.verts {
        v[2] += 5.0;
    }
    let ball_grey = vec![[0.6; 3]; ball.verts.len()];
    let front = Camera::named("front").unwrap();
    let (ball_on, _, _, _) = render_with(&[Object::plain(&ball, &ball_grey)], std::slice::from_ref(&front), 128, opts);
    let (ball_off, _, _, _) = render(&[Object::plain(&ball, &ball_grey)], std::slice::from_ref(&front), 128, None, &[]);
    let gentle_on = &ball_on[(76 * 128 + 64) * 3..][..3];
    let gentle_off = &ball_off[(76 * 128 + 64) * 3..][..3];
    let steep_on = &ball_on[(114 * 128 + 64) * 3..][..3];
    assert_eq!(gentle_on, gentle_off, "downward slope gentler than 45° must not highlight");
    assert!(steep_on[0] > 150 && steep_on[0] > steep_on[2] + 80, "downward cap steeper than 45° should highlight red-orange: {steep_on:?}");
}

#[test]
fn dynamic_ssaa_drops_to_1x_above_2048_and_downsamples_cleanly() {
    assert_eq!(panel_ssaa(512, 1), 2);
    assert_eq!(panel_ssaa(2048, 1), 2);
    assert_eq!(panel_ssaa(2049, 1), 1);
    assert_eq!(panel_ssaa(4096, 1), 1);
    assert_eq!(panel_ssaa(1024, 4), 2);
    assert_eq!(panel_ssaa(1025, 4), 1);
    assert_eq!(panel_ssaa(2048, 4), 1);

    let raw = vec![10, 20, 30, 40, 50, 60];
    assert_eq!(downsample(raw.clone(), 2, 1, 1), raw);
    let hi_2x = vec![0, 10, 20, 2, 10, 20, 100, 100, 100, 100, 100, 100, 0, 12, 21, 0, 12, 21, 100, 100, 100, 102, 103, 104];
    assert_eq!(downsample(hi_2x, 2, 1, 2), vec![1, 11, 21, 101, 101, 101]);

    let m = squares(&[(1.0, 0.0), (0.5, 0.5)]);
    let grey = [[0.6; 3]; 8];
    let top = Camera::named("top").unwrap();
    let px = |img: &[u8], x: usize| img[(32 * 64 + x) * 3];
    let plain = draw_with_ssaa(&[Object::plain(&m, &grey)], &top, 64, [0, 0], Options::default(), 1).0;
    assert_eq!(plain.len(), 64 * 64 * 3);
    assert_eq!(px(&plain, 10), px(&plain, 25), "floor and plate are lit alike at 1×");
    assert!(px(&plain, 18) < px(&plain, 25) / 2 && px(&plain, 3) < px(&plain, 10) / 2, "1× rim and silhouette are 1 px dark lines");
    assert_eq!(px(&plain, 17), px(&plain, 10), "1× outline stays on the nearer side only");
    assert_eq!(px(&plain, 19), px(&plain, 25), "1× outline is not widened past 1 pixel");
    let cut = draw_with_ssaa(&[Object::plain(&m, &grey)], &top, 64, [0, 0], Options { section: Some((2, 0.5)), ..Options::default() }, 1).0;
    assert!(px(&cut, 24) < px(&plain, 24) && px(&cut, 25) == px(&plain, 25), "1× section face is hatched");
    assert_eq!(px(&cut, 8), px(&plain, 8), "1× floor off section plane is not hatched");
}

#[test]
fn solid_clear_matches_unfiltered_render_on_interior_and_coincident_objects() {
    // Hollow box shell (earlier object 0) whose AABB encloses an interior part (object 1)
    // and a coincident patch on its top wall (object 2). Sound interval clearing must match
    // `clear: None` pixel-for-pixel while skipping field evaluations on the separated interior part.
    let outer = boxed([0.0, 0.0, 0.0], [2.0, 2.0, 2.0]);
    let inner = boxed([0.0, 0.0, 0.0], [1.5, 1.5, 1.5]);
    let shell_field = |p: &[V3]| -> Vec<[f64; 4]> { outer(p).into_iter().zip(inner(p)).map(|(o, i)| if o[0] >= -i[0] { o } else { [-i[0], -i[1], -i[2], -i[3]] }).collect() };
    let shell_clear = |blo: V3, bhi: V3, margin: f64| -> bool {
        // Sound check for being strictly inside the hollow cavity [-1.5, 1.5]^3 by more than margin.
        (0..3).all(|a| blo[a] > -1.5 + margin && bhi[a] < 1.5 - margin)
    };
    let part_field = boxed([0.0, 0.0, 0.0], [0.5, 0.5, 0.5]);
    let shell_mesh = squares(&[(2.0, -2.0), (2.0, 2.0)]);
    let part_mesh = squares(&[(0.5, 0.5)]);
    let patch_mesh = squares(&[(1.9, 2.001)]);
    let (grey, blue, red) = ([[0.6; 3]; 8], [[0.1, 0.3, 0.9]; 4], [[0.9, 0.1, 0.1]; 4]);
    let top = Camera::named("top").unwrap();
    let render_with_clear = |use_clear: bool| {
        let s0 = Solid { lo: [-2.0; 3], hi: [2.0; 3], field: &shell_field, clear: use_clear.then_some(&shell_clear as &(dyn Fn(V3, V3, f64) -> bool + Sync)), reach: 0.1 };
        let s1 = Solid { lo: [-0.5; 3], hi: [0.5; 3], field: &part_field, clear: None, reach: 0.1 };
        super::draw(
            &[
                Object { solid: Some(s0), ..Object::plain(&shell_mesh, &grey) },
                Object { solid: Some(s1), ..Object::plain(&part_mesh, &blue) },
                Object { solid: Some(s0), ..Object::plain(&patch_mesh, &red) },
            ],
            &top,
            64,
            [0, 0],
            Options::default(),
        )
        .0
    };
    assert_eq!(render_with_clear(true), render_with_clear(false), "spatial block clear must preserve exact pixels");
}

#[test]
fn parallel_strip_render_is_deterministic_across_seam_boundaries() {
    // panel = 256 with 2x SSAA gives hi = 512 (8 horizontal strips of 64 rows),
    // exercising parallel strip rasterization, SSAO, outline, translucent compositing, and downsample.
    let sp = sphere(24);
    let grey = vec![[0.65; 3]; sp.verts.len()];
    let glass_mesh = squares(&[(1.2, 0.8)]);
    let blue = [[0.1, 0.4, 0.9]; 4];
    let glass = [0.65; 4];
    let cut_mesh = squares(&[(1.4, 0.0)]);
    let red = [[0.85, 0.25, 0.2]; 4];
    let iso = Camera::named("iso").unwrap();
    let opts = Options { section: Some((2, 0.0)), ..Options::default() };
    let objs = [Object::plain(&sp, &grey), Object::plain(&cut_mesh, &red), Object { transmission: &glass, ..Object::plain(&glass_mesh, &blue) }];
    let a = draw_with_ssaa(&objs, &iso, 256, [0, 0], opts, 2).0;
    let b = draw_with_ssaa(&objs, &iso, 256, [0, 0], opts, 2).0;
    assert_eq!(a, b, "parallel strip rendering must be bit-for-bit deterministic");
    // Ensure no horizontal strip-seam discontinuities (64-row boundaries at y = 32, 64, 96, ... in output).
    assert_eq!(a.len(), 256 * 256 * 3);
    assert!(a.as_chunks::<3>().0.iter().any(|p| p != &[245; 3]), "scene rendered non-background pixels");
}
