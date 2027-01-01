use super::*;

pub(crate) fn png_rows(path: &str) -> (usize, usize, Vec<Vec<u8>>) {
    let data = std::fs::read(path).unwrap();
    assert_eq!(&data[..8], b"\x89PNG\r\n\x1a\n", "{path}: not a PNG");
    let be = |o: usize| u32::from_be_bytes(data[o..o + 4].try_into().unwrap()) as usize;
    let (w, h) = (be(16), be(20));
    assert_eq!(&data[24..26], &[8, 2], "{path}: not 8-bit RGB");
    let (mut idat, mut pos) = (vec![], 8);
    while pos < data.len() {
        let size = be(pos);
        if &data[pos + 4..pos + 8] == b"IDAT" {
            idat.extend_from_slice(&data[pos + 8..pos + 8 + size]);
        }
        pos += size + 12;
    }
    let raw = inflate(&idat[2..]);
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    assert_eq!((b << 16 | a).to_be_bytes(), idat[idat.len() - 4..], "{path}: inflated data fails its Adler-32");
    let stride = 1 + 3 * w;
    assert_eq!(raw.len(), stride * h, "{path}: {w} x {h} needs {} bytes, inflated {}", stride * h, raw.len());
    (w, h, raw.chunks(stride).map(<[u8]>::to_vec).collect())
}

fn inflate(d: &[u8]) -> Vec<u8> {
    struct Bits<'a>(&'a [u8], usize);
    impl Bits<'_> {
        fn bit(&mut self) -> usize {
            let b = (self.0[self.1 >> 3] >> (self.1 & 7)) & 1;
            self.1 += 1;
            b as usize
        }
        fn bits(&mut self, n: usize) -> usize {
            (0..n).map(|i| self.bit() << i).sum()
        }
        fn decode(&mut self, (count, sym): &(Vec<usize>, Vec<usize>)) -> usize {
            let (mut code, mut first, mut index) = (0, 0, 0);
            for &n in &count[1..] {
                code |= self.bit();
                if code < first + n {
                    return sym[index + code - first];
                }
                index += n;
                first = (first + n) << 1;
                code <<= 1;
            }
            panic!("bad Huffman code");
        }
    }
    fn huff(lengths: &[usize]) -> (Vec<usize>, Vec<usize>) {
        let mut count = vec![0; 16];
        lengths.iter().for_each(|&l| count[l] += 1);
        count[0] = 0;
        let mut syms: Vec<usize> = (0..lengths.len()).filter(|&s| lengths[s] > 0).collect();
        syms.sort_by_key(|&s| lengths[s]);
        (count, syms)
    }
    const LBASE: [usize; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
    const LEXT: [usize; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
    const DBASE: [usize; 30] = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
    const DEXT: [usize; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
    let (mut b, mut out) = (Bits(d, 0), Vec::<u8>::new());
    loop {
        let last = b.bit();
        match b.bits(2) {
            0 => {
                let at = b.1.div_ceil(8);
                let len = u16::from_le_bytes([d[at], d[at + 1]]) as usize;
                out.extend_from_slice(&d[at + 4..at + 4 + len]);
                b.1 = (at + 4 + len) * 8;
            }
            kind @ (1 | 2) => {
                let (lit, dist) = if kind == 1 {
                    let l: Vec<usize> = (0..288)
                        .map(|s| match s {
                            0..=143 => 8,
                            144..=255 => 9,
                            256..=279 => 7,
                            _ => 8,
                        })
                        .collect();
                    (huff(&l), huff(&[5; 30]))
                } else {
                    let (hlit, hdist, hclen) = (b.bits(5) + 257, b.bits(5) + 1, b.bits(4) + 4);
                    let mut cl = [0; 19];
                    for &k in &[16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15][..hclen] {
                        cl[k] = b.bits(3);
                    }
                    let cl = huff(&cl);
                    let mut l = vec![];
                    while l.len() < hlit + hdist {
                        match b.decode(&cl) {
                            s @ 0..=15 => l.push(s),
                            16 => {
                                let prev = *l.last().unwrap();
                                let n = 3 + b.bits(2);
                                l.extend(std::iter::repeat_n(prev, n));
                            }
                            17 => {
                                let n = 3 + b.bits(3);
                                l.extend(std::iter::repeat_n(0, n));
                            }
                            _ => {
                                let n = 11 + b.bits(7);
                                l.extend(std::iter::repeat_n(0, n));
                            }
                        }
                    }
                    (huff(&l[..hlit]), huff(&l[hlit..]))
                };
                loop {
                    match b.decode(&lit) {
                        s @ 0..=255 => out.push(s as u8),
                        256 => break,
                        s => {
                            let len = LBASE[s - 257] + b.bits(LEXT[s - 257]);
                            let k = b.decode(&dist);
                            let back = DBASE[k] + b.bits(DEXT[k]);
                            let from = out.len() - back;
                            for i in 0..len {
                                out.push(out[from + i]);
                            }
                        }
                    }
                }
            }
            _ => panic!("bad DEFLATE block type"),
        }
        if last == 1 {
            return out;
        }
    }
}

fn px(row: &[u8], x: usize) -> [u8; 3] {
    row[1 + 3 * x..4 + 3 * x].try_into().unwrap()
}

fn count(path: &str, k: usize) -> usize {
    png_rows(path).2.iter().map(|r| r[1..].chunks(3).filter(|p| p[k] as i32 > p[2 - k] as i32 + 40).count()).sum()
}

fn floats(v: &Value) -> Vec<f64> {
    v.as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect()
}

fn targets(d: &Value) -> Vec<&str> {
    d["legend"].as_array().unwrap().iter().map(|l| l["target"].as_str().unwrap()).collect()
}

#[test]
fn render_writes_a_png_size_across_and_says_what_res_it_meshed_at() {
    let s = Scratch::new("render-shelf");
    let png = s.path("shelf.png");
    let d = s.ink(["render", &fixture("shelf.ink"), "--out", &png, "--size", "300"]).ok();
    let (w, h, rows) = png_rows(&png);
    assert!((w, h) == (300, 300), "--size is the image's side: {w} x {h}");
    assert!(rows.iter().all(|r| r[0] == 0), "rows are unfiltered");
    assert!(d["legend"].as_array().unwrap().iter().all(|l| l["res"].as_f64().unwrap() > 0.0 && l["unresolved"]["cells"].as_u64().is_some()), "{}", pretty(&d));
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to how ink render picks what to draw")]
fn render_without_a_target_or_root_draws_the_first_assembly_no_other_places() {
    let s = Scratch::new("render-lamp");
    let d = s.ink(["render", &root("examples/desk-lamp.ink"), "--out", &s.path("lamp.png"), "--size", "128"]).ok();
    let legend: Vec<&str> = d["legend"].as_array().unwrap().iter().filter_map(|l| l["target"].as_str()).collect();
    assert!(d["target"] == "lamp" && legend.iter().all(|t| t.starts_with("lamp/")) && legend.len() == 4, "{}", pretty(&d));
    assert_eq!(d["other_assemblies"], serde_json::json!(["long-lamp", "swung-lamp", "swung-long-lamp"]));
}

#[test]
fn a_larger_render_resolves_the_ring_and_follows_its_circular_outline() {
    let s = Scratch::new("render-ring");
    let ring = s.model("ring.ink", r##"(body root (shape (revolve-z (max (- (abs (- x 54.55)) 1.45) (- (abs y) 12)))) (attr color "#FF0000"))"##);
    let png = s.path("ring.png");
    let default = s.ink(["render", &ring, "--out", &png]).ok();
    let res = default["legend"][0]["res"].as_f64().unwrap();
    // Compare both 2048px pictures against the exact annulus in the top-right panel.
    let errors = || {
        let (_, _, rows) = png_rows(&png);
        let mut missed = 0;
        for (y, row) in rows[..1024].iter().enumerate() {
            for x in 0..1024 {
                let radius = (x as f64 - 511.5).hypot(y as f64 - 511.5) * 112.0 / (0.9 * 1024.0);
                let [r, _, b] = px(row, 1024 + x);
                if (r > b) != (53.1..=56.0).contains(&radius) {
                    missed += 1;
                }
            }
        }
        missed
    };
    let fixed = s.ink(["render", &ring, "--out", &png, "--size", "2048", "--res", &res.to_string()]).ok();
    let coarse = &fixed["legend"][0];
    assert_eq!(coarse["res"], res);
    assert!(coarse["unresolved"]["region_count"].as_u64().unwrap() > 0, "{coarse}");
    let before = errors();
    let large = s.ink(["render", &ring, "--out", &png, "--size", "2048"]).ok();
    let fine = &large["legend"][0];
    assert_eq!(fine["unresolved"]["region_count"], 0, "{fine}");
    assert!(fine["res"].as_f64().unwrap() < res && fine["triangles"].as_u64().unwrap() > coarse["triangles"].as_u64().unwrap(), "{fine}");
    let after = errors();
    assert!(after < before, "{before} wrong pixels at default mesh detail, {after} at higher detail");
}

#[test]
fn render_meshes_a_thin_long_part_finer_until_it_leaves_nothing_out() {
    let s = Scratch::new("render-band");
    let band = s.model("band.ink", "(import \"std\")\n(body band (shape (subtract (box 200 150 6) (box 198.8 148.8 8))))\n");
    let d = s.ink(["render", &band, "--out", &s.path("band.png")]).ok();
    let b = &d["legend"][0];
    assert!(b["unresolved"]["material"] == 0 && b["res"].as_f64().unwrap() < 1.0, "{}", pretty(b));
}

// The first mesh's planes fall on both faces of the floor and miss it. Finding that out once read the
// whole field at each such sample and overspent the view's budget, so no finer mesh was made.
#[test]
fn render_meshes_a_vented_floor_as_thick_as_res_finer_until_it_is_drawn() {
    let s = Scratch::new("render-vented-floor");
    let tray = s.model(
        "tray.ink",
        "(import \"std\")\n(def vents (map (lambda (i) (extrude-z (move (slot-2d 6 30) (+ 50 (* 38 (mod i 10))) (+ 20 (* 13 (floor (/ i 10)))) 0) -1 3)) (range 200)))\n\
        (body tray (shape (apply subtract (concat (vec (min (box-bounds 0 440 0 300 0 2) (box-bounds 0 3 0 300 0 38) (box-bounds 437 440 0 300 0 38))) vents))))\n",
    );
    let d = s.ink(["render", &tray, "--out", &s.path("tray.png")]).ok();
    let b = &d["legend"][0];
    assert!(b["unresolved"]["material"] == 0 && b["res"].as_f64().unwrap() < 2.0, "{}", pretty(b));
}

#[test]
fn render_meshes_a_thin_walled_tube_at_the_res_under_its_walls() {
    let s = Scratch::new("render-tube");
    let tube = s.model("tube.ink", "(import \"std\")\n(body tube (shape (subtract (box 50.8 25.4 635) (box 47.625 22.225 640))))\n");
    let d = s.ink(["render", &tube, "--out", &s.path("tube.png")]).ok();
    let b = &d["legend"][0];
    let res = b["res"].as_f64().unwrap();
    assert!(b["triangles"].as_u64().unwrap() > 0 && b["unresolved"]["material"] == 0 && 0.79 < res && res < 1.59, "{}", pretty(b));
}

/// What a mesh missed makes the tube's finer, so leaving that unsought would draw another picture. And what
/// is kept for the picture is completed, not taken as it is, by a render that reports what is missed.
#[test]
fn render_picture_only_draws_the_same_picture_and_leaves_the_report_to_an_ordinary_render() {
    let s = Scratch::new("render-picture-only");
    let m = s.model(
        "tube.ink",
        "(import \"std\")\n(body tube (shape (subtract (box 50.8 25.4 635) (box 47.625 22.225 640))))\n(body foot (shape (box 60 40 10)))\n\
        (assembly root (instance tube tube) (instance foot foot (at (move 0 0 -330))))\n",
    );
    let render = |cache: &str, name: &str, flags: &[&str]| {
        let out = s.path(name);
        let args = ["render", &m, "--view", "iso", "--out", &out].into_iter().chain(flags.iter().copied());
        let mut d = s.ink(args).env("INK_CACHE_DIR", s.path(cache)).env_remove("INK_NO_CACHE").ok();
        ["out", "ms"].iter().for_each(|k| _ = d.as_object_mut().unwrap().remove(*k));
        (std::fs::read(out).unwrap(), d)
    };
    let plain = render("a", "plain.png", &[]);
    let picture = render("b", "picture.png", &["--picture-only"]);
    assert!(plain.0 == picture.0, "{}", pretty(&picture.1));
    assert!(picture.1["not_checked"].is_array() && picture.1["legend"][0].get("unresolved").is_none(), "{}", pretty(&picture.1));
    assert!(plain == render("b", "after.png", &[]), "an ordinary render after the picture");
    assert!(s.ink(["render", &m, "--picture-only", "--diagnostics"]).run().json()["error"]["message"].as_str().unwrap().contains("--picture-only"));
}

#[test]
fn render_does_not_mesh_again_for_a_speck_left_out() {
    let s = Scratch::new("render-crest");
    let crest = s.model(
        "crest.ink",
        "(import \"std\")\n(body plate (shape (subtract (place (extrude-z (polygon (vec (vec -40 6.3374) (vec -20 17.8844) \
        (vec -18 17.8844) (vec -18 -18) (vec -40 -18))) -17 17) (at (rot -0.57735 -0.57735 -0.57735 120)))\n\
        (extrude-z (move (circle-2d 1.143) 12.7 0 0) -31 -18))))\n",
    );
    let d = s.ink(["render", &crest, "--out", &s.path("crest.png")]).ok();
    let b = &d["legend"][0];
    assert!(b["res"].as_f64().unwrap() > 0.2 && b["triangles"].as_u64().unwrap() < 500_000, "{}", pretty(b));
}

#[test]
fn render_transmission_reveals_a_part_inside_a_lid_and_follows_its_instance() {
    let s = Scratch::new("render-window");
    let window = s.model(
        "window.ink",
        "(import \"std\")\n(param transmission 0)\n\
        (body inside (shape (box 6 6 2)) (attr color \"#FF0000\"))\n\
        (body lid (shape (box 8 8 .5)) (attr color \"#0000FF\") (attr transmission (select x 0 transmission)))\n\
        (assembly root (instance inside inside) (instance lid lid (at (rot-z 180) (move 0 0 2.5))))\n",
    );
    let mut pixels = vec![];
    for tr in ["0", "0.78", "1"] {
        let image = s.path(&format!("window-{tr}.png"));
        s.ink(["render", &window, "--out", &image, "--size", "128", "--res", ".5", "--param", &format!("transmission={tr}")]).ok();
        let rows = png_rows(&image).2;
        pixels.push([px(&rows[32], 86), px(&rows[32], 106)]);
    }
    assert!(pixels[0][0][0] == 0 && 0 < pixels[1][0][0] && pixels[1][0][0] < pixels[2][0][0] && pixels[2][0][2] == 0, "reveals the red part: {pixels:?}");
    assert!(pixels[0][1] == pixels[1][1] && pixels[1][1] == pixels[2][1] && pixels[0][1][2] > 0, "follows the rotated instance: {pixels:?}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to ink render's thin-wall warning")]
fn render_warns_where_walls_thinner_than_res_fall_between_samples() {
    let s = Scratch::new("render-thin");
    let thin = s.model("thin.ink", "(import \"std\")\n(body cup (shape (subtract (cylinder-z 40 60) (move (cylinder-z 39.6 60) 0 0 1))))\n");
    let d = s.ink(["render", &thin, "--out", &s.path("thin.png"), "--size", "128", "--res", "0.5"]).ok();
    assert!(d["legend"][0]["unresolved"]["cells"].as_u64().unwrap() > 0 && warned(&d, &["thinner than"]), "{}", pretty(&d));
}

#[test]
fn render_warns_of_a_ball_in_a_cell_the_surface_crosses() {
    let s = Scratch::new("render-crossed-ball");
    let m = s.model("ball.ink", "(import \"std\")\n(body b (shape (min (box 6.4 6.4 6.4) (move (sphere .15) 3.45 .2 .2))))\n");
    let d = s.ink(["render", &m, "--out", &s.path("ball.png"), "--res", "1", "--size", "128", "--view", "front"]).ok();
    assert!(warned(&d, &["'b'"]), "{}", pretty(&d));
}

/// Three instances of a 1.55 mm sheet at a --res that misses it (Build F's vented roof drew nothing).
#[test]
fn render_names_a_blank_mesh_once_for_its_instances_with_a_res_that_draws_it() {
    let s = Scratch::new("render-blank-shared");
    let m = s.model(
        "sheets.ink",
        "(import \"std\")\n(body sheet (shape (extrude-z (rect-2d 333 338) 0 1.55)))\n\
        (assembly root (instance a sheet) (instance b sheet (at (move 400 0 0))) (instance c sheet (at (move 800 0 0))))\n",
    );
    let r = s.ink(["render", &m, "--out", &s.path("sheets.png"), "--size", "128", "--res", "1.68"]).run();
    let d = r.json();
    let said: Vec<&str> = r.stderr.lines().filter(|l| l.contains(": not drawn:")).collect();
    let warned: Vec<&str> = d["warnings"].as_array().map_or(vec![], |w| w.iter().filter_map(|w| w.as_str()).filter(|w| w.contains(": not drawn:")).collect());
    assert!(d["legend"].as_array().unwrap().iter().all(|l| l["triangles"] == 0), "{}", pretty(&d));
    // One line for the three, on stderr as in the JSON, naming the first and counting the others.
    assert!(said.len() == 1 && warned.len() == 1 && said[0] == format!("warning: {}", warned[0]), "{said:?}\n{}", pretty(&d));
    assert!(warned[0].starts_with("'root/a' (+ 2 more instances): not drawn") && warned[0].ends_with("--target root/a --res 0.775 draws it"), "{}", warned[0]);
    let left: Vec<&str> = d["left_out"].as_array().map_or(vec![], |l| l.iter().filter_map(|l| l["target"].as_str()).collect());
    assert_eq!(left, ["root/a"], "{}", pretty(&d));
    // The --res it names, the CLI takes, and it draws the sheet.
    let fixed = s.ink(["render", &m, "--out", &s.path("sheet.png"), "--size", "128", "--target", "root/a", "--res", "0.775"]).ok();
    assert!(fixed["legend"][0]["triangles"].as_u64().unwrap() > 0, "{}", pretty(&fixed));
}

#[test]
fn render_reports_and_warns_of_material_found_beside_its_surface() {
    let s = Scratch::new("render-thick-ball");
    let m = s.model("ball.ink", "(import \"std\")\n(body b (shape (min (move (box 2.6 6.4 6.4) -1.9 0 0) (move (box 2.2 6.4 6.4) 2.1 0 0) (move (sphere .7) .2 .2 .2))))\n");
    let d = s.ink(["render", &m, "--out", &s.path("ball.png"), "--res", "1", "--size", "128", "--view", "front"]).ok();
    assert!(d["legend"][0]["unresolved"]["material"].as_u64().unwrap() > 0 && warned(&d, &["'b'", "leaves out"]), "{}", pretty(&d));
}

#[test]
fn render_meshes_again_for_a_foil_seen_face_on() {
    let s = Scratch::new("render-foil-face");
    let blue = |thick: f64| {
        let m = s.model(
            "foil.ink",
            &format!("(import \"std\")\n(body b (shape (min (box 6.4 6.4 6.4) (move (box 6 6 {thick}) 7 0 0.05) (move (box 1 1 1) 11 0 0))) (attr color \"#0000FF\"))\n"),
        );
        let out = s.path("foil.png");
        let d = s.ink(["render", &m, "--out", &out, "--size", "128", "--view", "top"]).ok();
        (count(&out, 2), d)
    };
    let ((plate, _), (foil, d)) = (blue(0.5), blue(0.015));
    assert!(foil as f64 > 0.95 * plate as f64, "{foil} blue pixels, with a plate {plate}: {}", pretty(&d));
}

#[test]
fn render_meshes_a_body_by_its_box_and_a_glb_by_its_surface() {
    let s = Scratch::new("render-plate");
    let plate = s.model("plate.ink", "(import \"std\")\n(body plate (shape (box 200 200 1)))\n");
    let r = s.ink(["render", &plate, "--out", &s.path("plate.png")]).ok();
    let g = s.ink(["mesh", &plate, "--out", &s.path("plate.glb")]).ok();
    let (picture, glb) = (r["legend"][0]["res"].as_f64().unwrap(), g["objects"][0]["res"].as_f64().unwrap());
    assert!(picture >= 1.4 * glb, "render res {picture}, GLB res {glb}: {}\n{}", pretty(&r["legend"]), pretty(&g["objects"]));
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to ink render or its mesh res")]
fn a_picture_draws_a_thin_wall_seen_face_on() {
    let s = Scratch::new("render-cup");
    let cup = s.model("cup.ink", "(import \"std\")\n(body cup (shape (subtract (cylinder-z 40 60) (move (cylinder-z 39.6 60) 0 0 1))))\n");
    for size in ["256", "512"] {
        let d = s.ink(["render", &cup, "--out", &s.path("cup.png"), "--size", size]).ok();
        let drawn = d["legend"][0]["res"].as_f64().unwrap() < 0.4 && d["legend"][0]["unresolved"]["material"] == 0;
        assert!(drawn || (size == "256" && warned(&d, &["'cup'", "leaves out"])), "--size {size}: {}", pretty(&d));
    }
}

#[test]
fn shapes_that_only_touch_intersected_have_no_interior_and_render_nothing() {
    let s = Scratch::new("render-touch");
    let touch = s.model("touch.ink", "(import \"std\")\n(body tt (shape (max (move (box 14 14 12) 0 0 6) (move (box 36 30 2.5) 0 -12 13.25))))\n");
    let d = s.ink(["check", &touch]).ok();
    let w = d["warnings"].as_array().unwrap();
    assert!(w.len() == 1 && warned(&d, &["no interior", "(min a b)"]), "{}", pretty(&d));
    let d = s.ink(["render", &touch, "--out", &s.path("touch.png"), "--size", "64"]).ok();
    assert!(warned(&d, &["no triangles"]), "{}", pretty(&d));
}

const HIDDEN: &str = "(import \"std\")\n(body shell (shape (subtract (box 20 20 20) (sphere 8))) (attr color \"#0000FF\"))\n\
(body ball (shape (sphere 6)) (attr color \"#FF0000\"))\n(body lid (shape (move (box 4 4 4) 15 15 20)) (attr color \"#00FF00\"))\n";

#[test]
fn render_view_picks_one_view_by_name_or_direction() {
    let s = Scratch::new("render-view");
    let hidden = s.model("hidden.ink", HIDDEN);
    let out = s.path("view.png");
    let d = s.ink(["render", &hidden, "--out", &out, "--view", "back", "--size", "64", "--res", ".5"]).ok();
    let views: Vec<&Value> = d["views"].as_array().unwrap().iter().map(|v| &v["view"]).collect();
    assert!(d["width"] == 64 && d["height"] == 64 && views == [&json!("back")] && floats(&d["views"][0]["camera_from"]) == [0.0, 1.0, 0.0], "{}", pretty(&d));
    let d = s.ink(["render", &hidden, "--out", &out, "--view", "[0,0,-1]", "--size", "64", "--res", ".5"]).ok();
    assert!(floats(&d["views"][0]["camera_from"]) == [0.0, 0.0, -1.0] && d["views"][0]["view"] == "from -z", "{}", pretty(&d["views"]));
    let e = s.ink(["render", &hidden, "--out", &out, "--view", "side"]).err();
    assert!(e["error"]["message"].as_str().unwrap().contains("iso, top, front, right, back, left, bottom"), "an unknown view lists the names: {}", pretty(&e));
}

#[test]
fn render_cut_removes_the_half_on_the_cameras_side() {
    let s = Scratch::new("render-cut");
    let hidden = s.model("hidden.ink", HIDDEN);
    let centre = |path: &str| px(&png_rows(path).2[32], 33);
    let cut = s.path("cut.png");
    let d = s.ink(["render", &hidden, "--out", &cut, "--view", "top", "--cut", "z=0", "--size", "64", "--res", ".5"]).ok();
    let c = centre(&cut);
    assert!(d["cut"]["removed"] == "z > 0" && targets(&d) == ["shell", "ball"] && c[0] as u32 > 2 * c[2] as u32, "centre {c:?}: {}", pretty(&d));
    let whole = s.path("whole.png");
    s.ink(["render", &hidden, "--out", &whole, "--view", "top", "--size", "64", "--res", ".5"]).ok();
    let c = centre(&whole);
    assert!(c[2] as u32 > 2 * c[0] as u32, "uncut, the box hides it: centre {c:?}");
}

#[test]
fn render_cut_at_a_shared_face_leaves_out_a_target_with_nothing_left() {
    let s = Scratch::new("render-capped");
    let capped = s.model("capped.ink", "(import \"std\")\n(body block (shape (box 40 40 10)))\n(body cap (shape (move (box 20 20 10) 0 0 10)))\n");
    for cut in ["z", "z=5"] {
        let d = s.ink(["render", &capped, "--out", &s.path("capped.png"), "--view", "top", "--cut", cut, "--size", "64"]).ok();
        assert!(d["cut"]["removed"] == "z > 5" && targets(&d) == ["block"] && d["warnings"].as_array().is_none_or(Vec::is_empty), "--cut {cut}: {}", pretty(&d));
    }
}

#[test]
fn render_cut_keeps_a_crossed_target_empty_for_being_thin_and_warns() {
    let s = Scratch::new("render-foil");
    let foil = s.model("foil.ink", "(import \"std\")\n(body block (shape (box 40 40 10)))\n(body foil (shape (move (box 30 0.05 20) 0 25 0)))\n");
    let d = s.ink(["render", &foil, "--out", &s.path("foil.png"), "--view", "top", "--cut", "z=0", "--res", "1", "--size", "64"]).ok();
    assert!(targets(&d) == ["block", "foil"] && warned(&d, &["'foil'", "thinner than res"]), "{}", pretty(&d));
}

#[test]
fn render_cut_keeps_a_target_with_a_stub_on_the_side_kept() {
    let s = Scratch::new("render-rod");
    let rod = s.model("rod.ink", "(import \"std\")\n(body block (shape (move (box 40 40 10) 300 0 -20)))\n(body rod (shape (move (box 40 40 1000) 0 0 497)))\n");
    let d = s.ink(["render", &rod, "--out", &s.path("rod.png"), "--view", "top", "--cut", "z=0", "--size", "64"]).ok();
    let got: Vec<(&str, bool)> = d["legend"].as_array().unwrap().iter().map(|l| (l["target"].as_str().unwrap(), l["triangles"].as_u64().unwrap() > 0)).collect();
    assert!(got == [("block", true), ("rod", true)], "{}", pretty(&d["legend"]));
}

#[test]
fn render_gives_every_target_its_own_colour_where_the_palette_allows() {
    let s = Scratch::new("render-colours");
    let mut src = String::from("(import \"std\")\n(body cube (shape (box 4 4 4)))\n(body plate (shape (move (box 60 6 2) 0 0 -4)))\n(assembly root\n  (instance p plate)\n");
    for k in 0..7 {
        src += &format!("  (instance c{k} cube (at (move {} 0 0)))\n", 8 * k - 24);
    }
    src += ")\n";
    let m = s.model("cubes.ink", &src);
    let d = s.ink(["render", &m, "--out", &s.path("cubes.png"), "--size", "64"]).ok();
    let colours: Vec<&str> = d["legend"].as_array().unwrap().iter().map(|l| l["color"].as_str().unwrap()).collect();
    let distinct: std::collections::HashSet<&&str> = colours.iter().collect();
    assert!(colours.len() == 8 && distinct.len() == 8, "{}", pretty(&d["legend"]));
}

#[test]
fn render_coincident_surfaces_show_the_target_listed_first() {
    let s = Scratch::new("render-shared");
    let shared = s.model(
        "shared.ink",
        "(import \"std\")\n(body solid (shape (box 16 16 16)) (attr color \"#FF0000\"))\n\
        (body lattice (shape (lattice-fill (box 16 16 16) (gyroid 8) 1)) (attr color \"#0000FF\"))\n",
    );
    for (view, res) in [("top", "0.125"), ("top", "0.5"), ("iso", "0.25"), ("iso", "0.5")] {
        let image = s.path(&format!("shared-{view}-{res}.png"));
        s.ink(["render", &shared, "--out", &image, "--size", "256", "--view", view, "--res", res]).ok();
        let (blue, red) = (count(&image, 2), count(&image, 0));
        assert!(blue == 0 && red > 1000, "{view} at {res}: blue {blue}, red {red}");
    }
}

#[test]
fn render_hides_the_targets_named() {
    let s = Scratch::new("render-hide");
    let m = s.model(
        "box.ink",
        "(import \"std\")\n(body base (shape (box 20 20 4)))\n(body lid (shape (box 20 20 2)))\n(body screw (shape (cylinder-z 1 6)))\n\
         (assembly cover (instance lid lid) (instance s1 screw (at (move 5 5 -4))) (instance s2 screw (at (move -5 5 -4))))\n\
         (assembly root (instance base base) (instance top cover (at (move 0 0 8))))\n",
    );
    let png = s.path("hidden.png");
    let drawn = |hide: &[&str]| {
        let args: Vec<&str> = ["render", &m, "--out", &png, "--size", "128"].into_iter().chain(hide.iter().flat_map(|h| ["--hide", *h])).collect();
        let d = s.ink(args).ok();
        (targets(&d).into_iter().map(String::from).collect::<Vec<_>>(), d["hidden"].clone())
    };
    assert_eq!(drawn(&[]).0, ["root/base", "root/top/lid", "root/top/s1", "root/top/s2"]);
    assert_eq!(drawn(&["top/lid"]), (vec!["root/base".to_string(), "root/top/s1".into(), "root/top/s2".into()], serde_json::json!(["root/top/lid"])));
    assert_eq!(drawn(&["screw", "root/base"]).0, ["root/top/lid"]);
    assert_eq!(drawn(&["top"]).0, ["root/base"]);
    for hide in [&["top", "screw"][..], &["screw", "top"], &["top", "top/lid"]] {
        assert_eq!(drawn(hide), (vec!["root/base".to_string()], serde_json::json!(["root/top/lid", "root/top/s1", "root/top/s2"])), "{hide:?}");
    }
    assert_eq!(drawn(&["screw", "screw"]), (vec!["root/base".to_string(), "root/top/lid".into()], serde_json::json!(["root/top/s1", "root/top/s2"])));
    let deep = s.model(
        "deep.ink",
        "(import \"std\")\n(body lid (shape (box 20 20 2)))\n(assembly inner (instance lid lid))\n\
         (assembly cover (instance root inner) (instance cap lid (at (move 0 0 4))))\n\
         (assembly root (instance lid lid) (instance root inner (at (move 0 0 -8))) (instance top cover (at (move 0 0 8))))\n",
    );
    let deep_drawn = |more: &[&str]| {
        let d = s.ink(["render", &deep, "--out", &png, "--size", "128"].into_iter().chain(more.iter().copied())).ok();
        targets(&d).into_iter().map(String::from).collect::<Vec<_>>()
    };
    assert_eq!(deep_drawn(&["--hide", "root/lid"]), ["root/root/lid", "root/top/root/lid", "root/top/cap"]);
    assert_eq!(deep_drawn(&["--hide", "top/root/lid"]), ["root/lid", "root/root/lid", "root/top/cap"]);
    assert_eq!(deep_drawn(&["--target", "root/top", "--hide", "root/lid"]), ["root/top/cap"]);
    let e = s.ink(["render", &deep, "--out", &png, "--hide", "top/lid"]).err();
    assert!(e["error"]["message"] == "--hide top/lid: no target drawn is it or under it", "{}", pretty(&e));
    let e = s.ink(["render", &m, "--out", &png, "--hide", "lif"]).err();
    assert!(e["error"]["message"] == "--hide lif: no target drawn is it or under it" && e["error"]["hint"].as_str().is_some_and(|h| h.contains("root/top/lid")), "{}", pretty(&e));
    let e = s.ink(["render", &m, "--out", &png, "--hide", "root"]).err();
    assert!(e["error"]["message"].as_str().is_some_and(|m| m.contains("hides every target")), "{}", pretty(&e));
}

#[test]
fn render_hide_requires_a_selector() {
    let s = Scratch::new("render-hide-value");
    let model = s.model("box.ink", "(import \"std\")\n(body plate (shape (box 20 20 4)))\n(assembly root (instance base plate) (instance true plate (at (move 0 0 8))))\n");
    let png = s.path("hidden.png");
    let args = ["render", &model, "--out", &png, "--size", "64"];
    for hide in [&["--hide"][..], &["--hide", "--clean"], &["--hide", "true", "--hide"]] {
        let d = s.ink(args.into_iter().chain(hide.iter().copied())).err();
        assert_eq!(d["error"]["message"], "--hide takes a target, given none");
    }
    let d = s.ink(args.into_iter().chain(["--hide", "true"])).ok();
    assert_eq!(d["hidden"], serde_json::json!(["root/true"]));
}

#[test]
fn what_a_meshs_res_cannot_tell_is_said() {
    let s = Scratch::new("mesh-res-said");
    let cone = s.model("cone.ink", "(import \"std\")\n(body a (shape (min (box 100 100 100) (cone-z 0.6 0 50 50.5))))\n");
    let magenta = |png: &str| -> usize { png_rows(png).2.iter().map(|r| r[1..].chunks(3).filter(|p| *p == [230, 0, 230]).count()).sum() };
    // Clean by default: said in the JSON and on stderr, never stamped on the picture.
    let run = s.ink(["render", &cone, "--out", &s.path("cone.png"), "--size", "256", "--view", "top"]).run();
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert!(run.stderr.contains("may miss features") && run.stderr.contains("--show-unresolved"), "stderr: {}", run.stderr);
    let d: serde_json::Value = serde_json::from_str(&run.stdout).unwrap();
    assert!(d["warnings"][0].as_str().is_some_and(|w| w.contains("could not rule out material") && w.contains("it may miss features there")), "{}", pretty(&d));
    assert!(d["left_out"][0]["target"] == "a" && d["left_out"][0]["what"].as_str().is_some_and(|w| w.contains("it may miss features there")), "{}", pretty(&d));
    assert_eq!(magenta(&s.path("cone.png")), 0, "a default render stamps zero magenta boxes or banner pixels");
    // The apex is undecided. A detected gap, in contrast, gets a box under both names.
    let gap = s.model("gap.ink", "(import \"std\")\n(body a (shape (min (box 10 10 10) (move (box 10 10 10) 10.05 0 0))))\n");
    let gap_args = ["render", &gap, "--out", &s.path("gap.png"), "--size", "256", "--view", "top"];
    let gap_clean = s.ink(gap_args).ok();
    for flag in ["--show-unresolved", "--diagnostics"] {
        let png = s.path(&format!("boxed{flag}.png"));
        let b = s.ink(["render", &cone, "--out", &png, "--size", "256", "--view", "top", flag]).ok();
        assert!(b["left_out"] == d["left_out"] && b["warnings"] == d["warnings"], "{}", pretty(&b));
        assert_eq!(magenta(&png), 0, "an undecided apex alone gets no box");
        let b = s.ink(["render", &gap, "--out", &png, "--size", "256", "--view", "top", flag]).ok();
        assert_eq!(b["left_out"], gap_clean["left_out"]);
        assert_eq!(b["warnings"], gap_clean["warnings"]);
        let boxed: usize = png_rows(&png).2[..256 - 14].iter().map(|r| r[1..].chunks(3).filter(|p| *p == [230, 0, 230]).count()).sum();
        assert!(boxed > 20, "{flag}: {boxed} magenta pixels");
    }
    // --clean, the old way to ask for the default, still works and says the same.
    let clean = s.path("clean.png");
    for size in [256usize, 64] {
        let run = s.ink(["render", &cone, "--size", &size.to_string(), "--view", "top", "--clean", "-o", &clean]).run();
        assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
        assert!(run.stderr.contains("may miss features"), "stderr: {}", run.stderr);
        let c: serde_json::Value = serde_json::from_str(&run.stdout).unwrap();
        assert!(c["out"] == clean.as_str() && c["left_out"] == d["left_out"] && c["warnings"] == d["warnings"], "{}", pretty(&c));
        assert_eq!(magenta(&clean), 0, "{size} px: --clean must stamp zero magenta boxes or banner pixels");
    }
    let d = s.ink(["components", &gap]).ok();
    assert!(d["targets"][0]["solids"] == 1 && d["warnings"][0].as_str().is_some_and(|w| w.contains("hold a gap thinner than res that it closes")), "{}", pretty(&d));
    assert_eq!(s.ink(["components", &gap, "--res", "0.02"]).ok()["targets"][0]["solids"], 2);
}

#[test]
fn render_at_time_renders_distinct_poses() {
    let s = Scratch::new("render-at-time");
    let anim = s.model(
        "anim.ink",
        "(import \"std\")\n(t-span -1s 2s)\n\
        (body base (shape (box 100 20 6)) (attr color \"#808080\"))\n\
        (body block (shape (box 16 16 16)) (attr color \"#FF0000\"))\n\
        (assembly root (instance base base (at (move 0 0 -11))) (instance slider block (at (move 0 0 0)) (slide x (* 20mm/s t))))\n",
    );
    let p_neg = s.path("t_neg.png");
    let p0 = s.path("t0.png");
    let p_half = s.path("t_half.png");
    let p1 = s.path("t1.png");
    let p1_t = s.path("t1_via_t.png");
    let p2 = s.path("t2.png");
    let r_neg = s.ink(["render", &anim, "--view", "top", "--size", "128", "--clean", "--at-time", "-1", "-o", &p_neg]).ok();
    let r0 = s.ink(["render", &anim, "--view", "top", "--size", "128", "--clean", "--at-time", "0", "-o", &p0]).ok();
    let r_half = s.ink(["render", &anim, "--view", "top", "--size", "128", "--clean", "--at-time", "500ms", "-o", &p_half]).ok();
    let r1 = s.ink(["render", &anim, "--view", "top", "--size", "128", "--clean", "--at-time", "1", "-o", &p1]).ok();
    let r1_t = s.ink(["render", &anim, "--view", "top", "--size", "128", "--clean", "--t", "1", "-o", &p1_t]).ok();
    let r2 = s.ink(["render", &anim, "--view", "top", "--size", "128", "--clean", "--at-time", "2s", "-o", &p2]).ok();
    assert_eq!(r_neg["at_time"], serde_json::json!(-1.0));
    assert_eq!(r0["at_time"], serde_json::json!(0.0));
    assert_eq!(r_half["at_time"], serde_json::json!(0.5));
    assert_eq!(r1["at_time"], serde_json::json!(1.0));
    assert_eq!(r1_t["at_time"], serde_json::json!(1.0));
    assert_eq!(r2["at_time"], serde_json::json!(2.0));
    let bytes_neg = std::fs::read(&p_neg).unwrap();
    let bytes0 = std::fs::read(&p0).unwrap();
    let bytes_half = std::fs::read(&p_half).unwrap();
    let bytes1 = std::fs::read(&p1).unwrap();
    let bytes1_t = std::fs::read(&p1_t).unwrap();
    let bytes2 = std::fs::read(&p2).unwrap();
    assert_eq!(bytes1, bytes1_t, "--at-time 1 and --t 1 must render identically");
    assert_ne!(bytes_neg, bytes0, "--at-time -1 and --at-time 0 must render distinct poses");
    assert_ne!(bytes0, bytes_half, "--at-time 0 and --at-time 500ms must render distinct poses");
    assert_ne!(bytes0, bytes1, "--at-time 0 and --at-time 1 must render distinct poses");
    assert_ne!(bytes1, bytes2, "--at-time 1 and --at-time 2s must render distinct poses");
    let both = s.ink(["render", &anim, "--view", "top", "--size", "64", "--at-time", "1", "--t", "1", "-o", &p0]).err();
    assert!(both["error"]["message"].as_str().is_some_and(|m| m.contains("--at-time") && m.contains("--t")), "{}", pretty(&both));
    let nan = s.ink(["render", &anim, "--view", "top", "--size", "64", "--at-time", "NaN", "-o", &p0]).err();
    assert!(nan["error"]["message"].as_str().is_some_and(|m| m.contains("finite")), "{}", pretty(&nan));
    let bad_unit = s.ink(["render", &anim, "--view", "top", "--size", "64", "--at-time", "5mm", "-o", &p0]).err();
    assert!(bad_unit["error"]["message"].as_str().is_some_and(|m| m.contains("--at-time")), "{}", pretty(&bad_unit));
    let bare = s.ink(["render", &anim, "--view", "top", "--size", "64", "--at-time", "-o", &p0]).err();
    assert!(bare["error"]["message"].as_str().is_some_and(|m| m.contains("--at-time")), "{}", pretty(&bare));
}

#[test]
fn render_a_cover_just_proud_of_a_block_shows_in_a_large_scene() {
    let s = Scratch::new("render-cover");
    let cover = s.model(
        "cover.ink",
        "(import \"std\")\n(body block (shape (box 100 100 10)))\n(body cover (shape (box 60 60 4)) (attr color \"#FF0000\"))\n\
        (body far (shape (box 10 10 10)))\n\
        (assembly root (instance block block) (instance cover cover (at (move 0 0 3.8))) (instance far far (at (move 1900 0 0))))\n",
    );
    let image = s.path("cover.png");
    s.ink(["render", cover.as_str(), "--out", image.as_str(), "--view", "top", "--size", "256"]).ok();
    let red = count(&image, 0);
    assert!(red > 20, "{red} red pixels");
}

#[test]
fn render_is_clean_by_default_however_many_regions_and_boxes_them_only_when_asked() {
    let s = Scratch::new("render-dense-unresolved");
    let mut src = String::from("(import \"std\")\n(body tip (shape (min (box 10 10 10) (move (box 10 10 10) 10.05 0 0))))\n(assembly root\n");
    for i in 0..8 {
        src += &format!("  (instance t{i} tip (at (move {} 0 0)))\n", i * 24);
    }
    src += ")\n";
    let model = s.model("dense.ink", &src);
    let magenta = |rows: &[Vec<u8>]| -> usize { rows.iter().map(|r| r[1..].chunks(3).filter(|p| *p == [230, 0, 230]).count()).sum() };
    let default_png = s.path("default.png");
    let run = s.ink(["render", &model, "--out", &default_png, "--size", "256", "--view", "top"]).run();
    assert_eq!(run.code, Some(0), "stderr: {}", run.stderr);
    assert!(run.stderr.contains("may miss features") && run.stderr.contains("--show-unresolved") && run.stderr.contains("--diagnostics"), "stderr: {}", run.stderr);
    let d: serde_json::Value = serde_json::from_str(&run.stdout).unwrap();
    assert!(!d["left_out"].as_array().unwrap().is_empty() && !d["warnings"].as_array().unwrap().is_empty(), "{}", pretty(&d));
    assert_eq!(magenta(&png_rows(&default_png).2), 0, "a default render stamps neither boxes nor the banner");

    let clean_png = s.path("clean.png");
    let c = s.ink(["render", &model, "--out", &clean_png, "--size", "256", "--view", "top", "--clean"]).ok();
    assert!(c["left_out"] == d["left_out"] && c["warnings"] == d["warnings"], "{}", pretty(&c));
    assert_eq!(png_rows(&clean_png).2, png_rows(&default_png).2, "--clean draws the default picture");
    let bare_png = s.path("bare.png");
    s.ink(["render", &model, "--out", &bare_png, "--size", "256", "--view", "top", "--no-labels"]).ok();
    let ink = |png: &String| png_rows(png).2.iter().flat_map(|r| r[1..].chunks(3)).filter(|p| *p == [70; 3]).count();
    assert!(ink(&default_png) > 0 && ink(&bare_png) == 0, "--no-labels leaves the view's name off");

    for flag in ["--show-unresolved", "--diagnostics"] {
        let boxed_png = s.path(&format!("boxed{flag}.png"));
        let b = s.ink(["render", &model, "--out", &boxed_png, "--size", "256", "--view", "top", flag]).ok();
        assert_eq!(b["left_out"], d["left_out"]);
        let forced = magenta(&png_rows(&boxed_png).2[..256 - 14]);
        assert!(forced > 20, "{flag} must draw magenta boxes ({forced} px)");

        let conflict = s.ink(["render", &model, "--out", &boxed_png, "--size", "64", "--clean", flag]).err();
        assert!(conflict["error"]["message"].as_str().is_some_and(|m| m.contains("--clean") && m.contains(flag)), "{}", pretty(&conflict));
    }
}

/// The pixels' box, width and height, where channel `k` (0 red, 2 blue) stands 40 above the other.
fn drawn_box(path: &str, k: usize) -> (usize, usize) {
    let (mut x0, mut x1, mut y0, mut y1) = (usize::MAX, 0, usize::MAX, 0);
    for (y, row) in png_rows(path).2.iter().enumerate() {
        for (x, p) in row[1..].chunks(3).enumerate() {
            if p[k] as i32 > p[2 - k] as i32 + 40 && p[k] as i32 > p[1] as i32 + 40 {
                (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
            }
        }
    }
    if x0 > x1 { (0, 0) } else { (x1 - x0 + 1, y1 - y0 + 1) }
}

const NEAR_AND_FAR: &str = "(import \"std\")\n(body inner (shape (box 10 10 10)) (attr color \"#FF0000\"))\n\
(body outer (shape (box 10 10 10)) (attr color \"#0000FF\"))\n\
(assembly group (instance inner inner))\n\
(assembly root (instance near group) (instance far outer (at (move 400 0 0))))\n";

#[test]
fn render_frames_only_what_it_draws_when_hide_only_or_target_leave_a_far_part_out() {
    let s = Scratch::new("render-frame");
    let m = s.model("near.ink", NEAR_AND_FAR);
    let png = s.path("near.png");
    let red = |more: &[&str]| {
        let d = s.ink(["render", &m, "--out", &png, "--view", "top", "--size", "128", "--res", "1"].into_iter().chain(more.iter().copied())).ok();
        let (w, h, _) = png_rows(&png);
        assert_eq!((w, h), (128, 128), "{}", pretty(&d));
        (drawn_box(&png, 0), d)
    };
    let ((w0, h0), all) = red(&[]);
    assert!(w0 > 0 && targets(&all) == ["root/near/inner", "root/far"], "{}", pretty(&all));
    for (more, drawn) in [
        (&["--hide", "far"][..], vec!["root/near/inner"]),
        (&["--only", "near"], vec!["root/near/inner"]),
        (&["--only", "root/near/inner"], vec!["root/near/inner"]),
        (&["--target", "root/near"], vec!["root/near/inner"]),
    ] {
        let ((w, h), d) = red(more);
        assert_eq!(targets(&d), drawn, "{more:?}: {}", pretty(&d));
        assert!(w > 3 * w0 && h > 3 * h0.max(1), "{more:?}: the red part {w} x {h} px, drawn with the far one {w0} x {h0}");
    }
    let (_, d) = red(&["--only", "near", "--only", "far"]);
    assert_eq!(targets(&d), ["root/near/inner", "root/far"]);
    let e = s.ink(["render", &m, "--out", &png, "--only", "lid"]).err();
    assert!(e["error"]["message"] == "--only lid: no target drawn is it or under it", "{}", pretty(&e));
    let e = s.ink(["render", &m, "--out", &png, "--only", "near", "--hide", "inner"]).err();
    assert!(e["error"]["message"].as_str().is_some_and(|m| m.contains("hides every target --only keeps")), "{}", pretty(&e));
    let e = s.ink(["render", &m, "--out", &png, "--only", "near", "--hide", "far"]).err();
    assert!(e["error"]["message"] == "--hide far: no target drawn is it or under it", "--hide picks among what --only keeps: {}", pretty(&e));
    let e = s.ink(["render", &m, "--out", &png, "--only="]).err();
    assert_eq!(e["error"]["message"], "--only takes a target, given none");
    let (_, d) = red(&["--only", "near"]);
    assert_eq!(d["hidden"], json!(["root/far"]));
}

#[test]
fn render_summarises_unresolved_regions_unless_verbose() {
    let s = Scratch::new("render-regions");
    // Each body has a cone's apex, which bounds cannot resolve, at each of 16 places: as many regions as a mesh keeps.
    let mut src = String::from("(import \"std\")\n(body tips (shape (min (box 100 100 10)");
    for i in 0..16 {
        src += &format!(" (move (cone-z 0.6 0 5 5.5) {} {} 0)", 25 * (i % 4) - 37, 25 * (i / 4) - 37);
    }
    src += ")))\n(assembly root\n";
    for i in 0..8 {
        src += &format!("  (instance t{i} tips (at (move {} 0 0)))\n", i * 120);
    }
    src += ")\n";
    let model = s.model("tips.ink", &src);
    let png = s.path("tips.png");
    let brief = s.ink(["render", &model, "--out", &png, "--size", "128", "--view", "top"]).run();
    let full = s.ink(["render", &model, "--out", &png, "--size", "128", "--view", "top", "--verbose"]).run();
    let (b, f) = (brief.json(), full.json());
    for (l, v) in b["legend"].as_array().unwrap().iter().zip(f["legend"].as_array().unwrap()) {
        let (u, w) = (&l["unresolved"], &v["unresolved"]);
        let regions = w["regions"].as_array().unwrap();
        assert!(u.get("regions").is_none() && u["region_count"] == regions.len() && !regions.is_empty(), "{}", pretty(u));
        for k in ["cells", "material", "thinner_than"] {
            assert_eq!(u[k], w[k], "{k}");
        }
        let worst = &u["worst_region"];
        assert!(regions.iter().any(|r| ["at", "cells", "material", "thinner_than", "thinnest"].iter().all(|k| r[*k] == worst[*k])), "{}", pretty(worst));
        assert!(regions.iter().all(|r| r["material"].as_u64() <= worst["material"].as_u64()), "{}", pretty(worst));
    }
    assert!(brief.stdout.len() * 4 < full.stdout.len() && brief.stdout.len() < 10_000, "{} bytes, verbose {}", brief.stdout.len(), full.stdout.len());
    assert_eq!(b["left_out"], f["left_out"]);
}

/// The top face of a 20 mm square block drawn alone from +z: each pixel `inset` in from its edge,
/// at (x, y) mm on the face, and whether it is red and whether blue.
fn top_face(path: &str, inset: usize) -> Vec<(f64, f64, bool, bool)> {
    let (w, h, rows) = png_rows(path);
    let (red, blue) =
        (|p: [u8; 3]| p[0] as i32 > p[2] as i32 + 40 && p[0] as i32 > p[1] as i32 + 40, |p: [u8; 3]| p[2] as i32 > p[0] as i32 + 40 && p[2] as i32 > p[1] as i32 + 40);
    let (mut x0, mut x1, mut y0, mut y1) = (w, 0, h, 0);
    for (y, row) in rows.iter().enumerate() {
        for x in (0..w).filter(|&x| red(px(row, x)) || blue(px(row, x))) {
            (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
        }
    }
    assert!(x1 > x0 + 4 * inset && y1 > y0 + 4 * inset, "{path}: no face drawn");
    let mm = |v: usize, lo: usize, hi: usize| -10.0 + 20.0 * ((v - lo) as f64 + 0.5) / (hi - lo + 1) as f64;
    let mut face = Vec::new();
    for y in y0 + inset..=y1 - inset {
        for x in x0 + inset..=x1 - inset {
            let p = px(&rows[y], x);
            face.push((mm(x, x0, x1), mm(y, y0, y1), red(p), blue(p)));
        }
    }
    face
}

/// Catches paint read on the surface rather than inside the part (the CLI's side of the viewport's
/// `pieces_ending_on_one_face_paint_it_one_colour`): two pieces of a paint that end on one face are as
/// near a point on it, and the piece the paint picks turned on the point's last digits, vertex to vertex.
/// Here B is A's surface from both sides, |A| plus a ripple of up to 2 or 3 µm, so on the face it is red
/// (A) or blue (B) by the ripple, a speckle over half the face; read 4 µm in, A wins by twice that.
/// Exactly coplanar, a heatsink cut by its cap and both topped at z = 10: the heatsink nearer above the
/// face, the cap below it, so the cap's red where it is and the heatsink's blue round it.
#[test]
fn pieces_of_a_paint_ending_on_one_face_paint_it_one_colour() {
    let s = Scratch::new("render-paint-tied");
    let pieces = "(paint (vec (component b (vec 0 0 1) 0 0.5) (component a (vec 1 0 0) 0 0.5)) 1)";
    for ripple in ["0.002", "0.003"] {
        let m = s.model(
            &format!("tied-{ripple}.ink"),
            &format!(
                "(import \"std\")\n(def a (move (box 20 20 10) 0 0 5))\n\
                 (def b (+ (abs a) (* {ripple} (sin (+ (* 3701 x) (* 6113 y) (* 8297 z))))))\n\
                 (body tied (shape a) (attr color {pieces}))\n"
            ),
        );
        for res in [None, Some("0.5")] {
            let png = s.path(&format!("tied-{ripple}-{}.png", res.unwrap_or("auto")));
            s.ink(["render", &m, "--view", "top", "--size", "256", "--out", &png].into_iter().chain(res.map(|r| ["--res", r]).into_iter().flatten())).ok();
            let face = top_face(&png, 3);
            let wrong = face.iter().filter(|p| !p.2).count();
            assert!(face.len() > 40_000 && wrong == 0, "ripple {ripple} mm, res {res:?}: {wrong} of {} face pixels not A's red", face.len());
        }
    }
    let cap = s.model(
        "cap.ink",
        "(import \"std\")\n(def heat (* 0.5 (move (box 20 20 10) 0 0 5)))\n(def cap (move (box 12 12 2) 0 0 9))\n\
         (body sink (shape (min heat cap)) (attr color (paint (vec (component heat (vec 0 0 1) 0 0.5) (component cap (vec 1 0 0) 0 0.5)) 1)))\n",
    );
    for res in [None, Some("0.5")] {
        let png = s.path(&format!("cap-{}.png", res.unwrap_or("auto")));
        s.ink(["render", &cap, "--view", "top", "--size", "256", "--out", &png].into_iter().chain(res.map(|r| ["--res", r]).into_iter().flatten())).ok();
        let face = top_face(&png, 3);
        let inner = |p: &&(f64, f64, bool, bool)| p.0.abs().max(p.1.abs()) < 5.6;
        let outer = |p: &&(f64, f64, bool, bool)| p.0.abs().max(p.1.abs()) > 6.4;
        let (caps, rims) = (face.iter().filter(inner).count(), face.iter().filter(outer).count());
        let wrong = face.iter().filter(|p| (inner(p) && !p.2) || (outer(p) && !p.3)).count();
        assert!(caps > 15_000 && rims > 15_000 && wrong == 0, "res {res:?}: {wrong} wrong of {caps} cap and {rims} heatsink pixels");
    }
}

/// Catches paint read too far in at a seam: a vertex where a paint steps reads it just either side of
/// the step, and a step leaning to the face (x + z < 10, 3x + z < 10: x < 0 on the top face) is crossed
/// by going straight in, smearing one colour over the large triangles of the other's flat face.
#[test]
fn a_paint_step_leaning_to_the_face_is_drawn_where_it_crosses_it() {
    let s = Scratch::new("render-paint-lean");
    for lean in ["x", "(* 3 x)"] {
        let m = s.model("lean.ink", &format!("(import \"std\")\n(body s (shape (move (box 20 20 10) 0 0 5)) (attr color (select (- (+ {lean} z) 10) (vec 1 0 0) (vec 0 0 1))))\n"));
        for res in [None, Some("1")] {
            let png = s.path("lean.png");
            s.ink(["render", &m, "--view", "top", "--size", "256", "--out", &png].into_iter().chain(res.map(|r| ["--res", r]).into_iter().flatten())).ok();
            let face = top_face(&png, 3);
            let (reds, blues) = (face.iter().filter(|p| p.0 < -0.3).count(), face.iter().filter(|p| p.0 > 0.3).count());
            let wrong = face.iter().filter(|p| (p.0 < -0.3 && !p.2) || (p.0 > 0.3 && !p.3)).count();
            assert!(reds > 20_000 && blues > 20_000 && wrong == 0, "{lean} + z < 10, res {res:?}: {wrong} wrong of {reds} red and {blues} blue pixels");
        }
    }
}

#[test]
fn render_keeps_a_subcell_stripe_sharp_on_a_placed_flat_face() {
    let s = Scratch::new("render-stripe");
    // One period per mm on a 2 mm mesh. Local +x runs up the image.
    let m = s.model(
        "stripe.ink",
        r#"(import "std")
        (body panel (shape (box 20 20 4))
          (attr color (select (sin (deg->rad (* 360 x))) (vec 1 0 0) (vec 0 0 1))))
        (assembly root (instance face panel (at (rot-z 90) (move 30.25 40.25 0))))"#,
    );
    let png = s.path("stripe.png");
    s.ink(["render", &m, "--view", "top", "--size", "200", "--res", "2", "--out", &png]).ok();
    let (_, _, rows) = png_rows(&png);
    // The 20 mm face fills 180 pixels. Skip the middle pixel of each nine, which straddles an edge.
    for y in 19..181 {
        let phase = (y - 100i32).rem_euclid(9);
        if phase == 4 {
            continue;
        }
        for x in 19..181 {
            let [r, _, b] = px(&rows[y as usize], x).map(i32::from);
            assert!(if phase < 4 { r > b + 40 } else { b > r + 40 }, "wrong stripe at {x}, {y}: {r}, {b}");
        }
    }
}

#[test]
fn render_reads_paint_inside_a_sheet_thinner_than_the_usual_inset() {
    let s = Scratch::new("render-paint-sheet");
    let m = s.model(
        "sheet.ink",
        r#"(import "std")
        (def sheet (box 0.04 0.04 0.002))
        (body root (shape sheet) (attr color (select sheet (vec 1 0 0) (vec 0 0 1))))"#,
    );
    let png = s.path("sheet.png");
    s.ink(["render", &m, "--view", "top", "--size", "64", "--res", "0.0005", "--out", &png]).ok();
    let [r, _, b] = px(&png_rows(&png).2[32], 32);
    assert!(r > b, "read through the sheet at its center");
}

#[test]
fn render_samples_both_finish_channels_on_a_translucent_face() {
    let s = Scratch::new("render-finish");
    let m = s.model(
        "finish.ink",
        r##"(import "std")
        (body root (shape (box 20 20 4)) (attr color "#808080")
          (attr metallic (select x 0 1)) (attr roughness (select y 0.1 0.9))
          (attr transmission 0.25))"##,
    );
    let png = s.path("finish.png");
    s.ink(["render", &m, "--view", "top", "--size", "100", "--res", "1", "--out", &png]).ok();
    let rows = png_rows(&png).2;
    for i in [25, 75] {
        assert_ne!(px(&rows[i], 25), px(&rows[i], 75), "metallic varies across x");
        assert_ne!(px(&rows[25], i), px(&rows[75], i), "roughness varies across y");
    }
}

#[test]
fn diagnostics_keep_seam_counts_without_boxing_the_surface() {
    let s = Scratch::new("render-seam");
    let model = s.model("seam.ink", "(import \"std\")\n(body stepf (shape (select (- (len3 x y z) 10) -1 1)))\n");
    let png = s.path("seam.png");
    let args = ["render", &model, "--res", "1", "--out", &png, "--size", "256", "--view", "top"];
    let clean = s.ink(args).ok();
    let original = png_rows(&png).2;
    let d = s.ink(args.into_iter().chain(["--diagnostics"])).ok();
    let u = &d["legend"][0]["unresolved"];
    assert!(u["seams_at_least"].as_u64().unwrap() > 0, "{u}");
    assert_eq!(d["legend"], clean["legend"]);
    assert_eq!(d["left_out"], clean["left_out"]);
    let diagnostic = png_rows(&png).2;
    assert_eq!(original[..242], diagnostic[..242], "no boxes on the surface");
    assert_ne!(original[242..], diagnostic[242..], "retain the counts in the caption");
}
