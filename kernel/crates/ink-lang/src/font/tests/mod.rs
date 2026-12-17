use super::outline::lerp;
use super::region::{Edge, filled};
use super::*;
use crate::v2::add;

mod bounds;
mod shaping;

static CORE: crate::Registry = crate::Registry::new(&[]);

fn load(src: &str) -> R<Doc> {
    Doc::load_str_in(&CORE, src, "t", std::path::Path::new("."), &[])
}

fn load_error(src: &str) -> String {
    load(src).err().map(|e| e.message).unwrap_or_default()
}

fn spec(font: &str, axes: &[(&str, f64)]) -> Spec {
    Spec { key: font.to_string(), axes: axes.iter().map(|(k, v)| (k.to_string(), *v)).collect() }
}

fn num(d: &Doc, n: &str) -> f64 {
    match d.def(n) {
        Some(Value::Field(f, _)) => d.g.as_const(*f).unwrap(),
        v => panic!("{n}: {v:?}"),
    }
}

fn nums(d: &Doc, n: &str) -> Vec<f64> {
    let Some(Value::Vec(v)) = d.def(n) else { panic!("{n}") };
    v.iter().map(|x| if let Value::Field(g, _) = x { d.g.as_const(*g).unwrap() } else { panic!() }).collect()
}

fn within_bound(b: &[f64], m: &[f64]) -> bool {
    b[2] - b[0] <= m[0] && b[1] + 0.5 >= m[1] - 1e-12 && b[3] + 0.5 <= m[2] + 1e-12
}

fn gid(d: &mut Doc, s: &Spec, c: char) -> u16 {
    d.with_face(s, |f| Ok(f.glyph_index(c).expect("a glyph"))).unwrap()
}

fn polygon(p: &[P]) -> Vec<Edge> {
    edges(&p.iter().map(|q| [q[0], q[1], 0.0]).collect::<Vec<_>>())
}

fn square(x0: f64, y0: f64, s: f64, ccw: bool) -> Vec<Edge> {
    let mut p = [[x0, y0], [x0 + s, y0], [x0 + s, y0 + s], [x0, y0 + s]];
    if !ccw {
        p.reverse();
    }
    polygon(&p)
}

fn loops_area(ls: &[Vec<Edge>]) -> f64 {
    ls.iter().map(|l| area(&starts(l))).sum()
}

#[test]
fn overlapping_loops_fill_their_union() {
    let u = filled(&[square(0.0, 0.0, 1.0, true), square(0.5, 0.5, 1.0, true)]);
    assert_eq!(u.len(), 1, "{u:?}");
    assert!((loops_area(&u) - 1.75).abs() < 1e-12, "{}", loops_area(&u));
    let h = filled(&[square(0.0, 0.0, 1.0, true), square(0.25, 0.25, 0.5, false)]);
    assert!(h.len() == 2 && (loops_area(&h) - 0.75).abs() < 1e-12, "{h:?}");
    let f = filled(&[square(0.0, 0.0, 1.0, true), square(0.25, 0.25, 0.5, true)]);
    assert!(f.len() == 1 && (loops_area(&f) - 1.0).abs() < 1e-12, "{f:?}");
}

#[test]
fn a_loop_crossing_itself_fills_both_lobes() {
    let tie = polygon(&[[0.0, 0.0], [2.0, 1.0], [2.0, 0.0], [0.0, 1.0]]);
    let f = filled(&[tie]);
    assert_eq!(f.len(), 2, "{f:?}");
    for l in &f {
        let a = area(&starts(l));
        assert!((a - 0.5).abs() < 1e-12, "each lobe counter-clockwise, area 1/2: {a}");
    }
}

#[test]
fn arcs_crossing_are_cut_where_they_meet() {
    let disc = |cx: f64| vec![Edge { a: [cx + 1.0, 0.0], b: [cx - 1.0, 0.0], bu: 1.0 }, Edge { a: [cx - 1.0, 0.0], b: [cx + 1.0, 0.0], bu: 1.0 }];
    let u = filled(&[disc(0.0), disc(1.0)]);
    let want = 2.0 * std::f64::consts::PI - (2.0 * std::f64::consts::PI / 3.0 - 3f64.sqrt() / 2.0);
    assert!(u.len() == 1 && (loops_area(&u) - want).abs() < 1e-9, "{} {want}", loops_area(&u));
}

// Areas (em^2) from skia-pathops / fontTools AreaPen.
const REFERENCE: &[(&str, &[(&str, f64)], char, f64)] = &[
    ("sans", &[("wght", 400.0)], 'A', 0.172527),
    ("sans", &[("wght", 400.0)], 'B', 0.231041),
    ("sans", &[("wght", 400.0)], '8', 0.185661),
    ("sans", &[("wght", 400.0)], 'g', 0.206453),
    ("sans", &[("wght", 400.0)], '@', 0.307637),
    ("sans", &[("wght", 900.0)], 'A', 0.276825),
    ("sans", &[("wght", 900.0)], 'B', 0.344303),
    ("sans", &[("wght", 900.0)], 'g', 0.335399),
    ("rounded", &[("wght", 700.0), ("wdth", 100.0)], 'A', 0.258757),
    ("rounded", &[("wght", 700.0), ("wdth", 100.0)], 'M', 0.355333),
    ("rounded", &[("wght", 700.0), ("wdth", 100.0)], '6', 0.245436),
    ("script", &[], 'A', 0.321367),
    ("script", &[], 'g', 0.233403),
    ("serif", &[("wght", 300.0)], 'A', 0.088361),
    ("serif", &[("wght", 300.0)], '&', 0.093636),
];

#[test]
fn a_glyph_fills_what_the_font_fills() {
    let mut d = load("").unwrap();
    for (font, axes, c, want) in REFERENCE {
        let s = spec(font, axes);
        let id = gid(&mut d, &s, *c);
        let g = d.glyph_outline(&s, id).unwrap();
        let a: f64 = g.loops.iter().map(|l| area(l)).sum();
        assert!((a - want).abs() < 1e-3 * want, "{font} {axes:?} {c}: {a} against {want}");
    }
}

#[test]
fn every_printable_glyph_of_every_vendored_font_is_a_profile() {
    for (name, _, _) in VENDORED {
        let axes: Vec<&str> = match *name {
            "sans" | "serif" => vec!["(wght 100)", "(wght 400)", "(wght 900)"],
            "rounded" => vec!["(wght 300) (wdth 75)", "(wght 700) (wdth 125)"],
            _ => vec![""],
        };
        for a in axes {
            let src: String = format!("(def f (font \"{name}\" {a}))\n") + &(33..127).map(|c| format!("(def g{c} (glyph-2d f {c}))\n")).collect::<String>();
            if let Err(e) = load(&src) {
                panic!("{name} {a}: {}", e.message);
            }
        }
    }
}

#[test]
fn kerning_and_metrics_are_the_fonts() {
    let src = "(def f (font \"sans\"))\n(def av (get (glyph-metrics f 65 86) \"kern\"))\n(def aa (get (glyph-metrics f 65 65) \"kern\"))\n\
               (def hole (len (get (glyph-metrics f 79) \"holes\")))\n(def space (get (glyph-metrics f 32) \"ink\"))\n\
               (def ve (get (glyph-metrics (font \"rounded\" (wght 700) (wdth 75)) 118 101) \"kern\"))\n\
               (def ve-default (get (glyph-metrics (font \"rounded\") 118 101) \"kern\"))\n\
               (def a-run (get (nth (nth (nth (nth (glyph-run f \"A\") 0) 0) 0) 1) \"box\"))\n(def a-code (get (glyph-metrics f 65) \"box\"))\n";
    let d = load(src).unwrap();
    let num = |n: &str| num(&d, n);
    assert!(num("av") < -0.01 && num("aa") == 0.0, "A V kerns closer, A A not: {} {}", num("av"), num("aa"));
    assert!(num("hole") == 1.0 && num("space") == 0.0);
    assert_eq!((num("ve"), num("ve-default")), (0.0, -0.03));
    assert_eq!(nums(&d, "a-run"), nums(&d, "a-code"), "code 65 is A, as glyph-run sets it");
}

#[test]
fn a_missing_glyph_and_axis_are_errors_naming_them() {
    let e = load_error;
    assert!(e("(def g (glyph-2d (font \"sans\") 20013))").contains("has no glyph for '中' (U+4E2D)"));
    assert!(e("(def f (font \"script\" (wght 700)))").contains("has no axis 'wght'"));
    assert!(e("(def f (font \"sans\" (wght 1000)))").contains("runs from 100 to 900"));
    assert!(e("(def f (font \"comic\"))").contains("no font 'comic'"));
}

#[test]
fn a_text_param_is_its_value_and_refuses_what_it_does_not_allow() {
    let load = |src: &str, o: &[(String, Given)]| Doc::load_str_in(&CORE, src, "t", std::path::Path::new("."), o);
    let src = "(param name \"Ada\" (chars \"AdaGrcen \") (len 1 8))\n(def n (len (char-codes name)))\n";
    let d = load(src, &[]).unwrap();
    assert!(matches!(d.def("name"), Some(Value::Str(s)) if s == "Ada") && d.texts[0].value == "Ada");
    let d = load(src, &[("name".into(), Given::text("Grace"))]).unwrap();
    assert!(matches!(d.def("name"), Some(Value::Str(s)) if s == "Grace"));
    let e = load(src, &[("name".into(), Given::text("Grace!"))]).err().unwrap().message;
    assert!(e.contains("holds \"!\" (character 6), which name does not allow"), "{e}");
    let e = load(src, &[("name".into(), Given::text("GraceGrace"))]).err().unwrap().message;
    assert!(e.contains("holds 10 characters; name holds 1 to 8"), "{e}");
    let e = load("(param name \"Ada!\" (chars \"Ad\"))", &[]).err().unwrap().message;
    assert!(e.contains("name's default"), "{e}");
    let e = load("(param name \"Ada\" (tol 0 1))", &[]).err().unwrap().message;
    assert!(e.contains("a text param has no tolerance"), "{e}");
}

#[test]
fn an_advance_is_the_fonts_at_its_axes() {
    // Expected advances from fontTools instancer at (wght 700) (wdth 75).
    let src = "(def f (font \"rounded\" (wght 700) (wdth 75)))\n\
               (def i (get (glyph-metrics f 105) \"advance\"))\n(def iu (get (glyph-metrics f 239) \"advance\"))\n(def h (get (glyph-metrics f 72) \"advance\"))\n";
    let d = load(src).unwrap();
    assert_eq!([num(&d, "i"), num(&d, "iu"), num(&d, "h")], [0.251, 0.251, 0.554]);
}

#[test]
fn a_glyphs_box_holds_its_outline() {
    let mut d = load("").unwrap();
    let ctx = ink_core::eval::Ctx::new(0.0, vec![0.0; 256]);
    for (font, axes) in [("sans", &[][..]), ("sans", &[("wght", 900.0)]), ("script", &[])] {
        let s = spec(font, axes);
        for c in "AGOQRSaegos@&8".chars() {
            let code = gid(&mut d, &s, c);
            let g = d.glyph_outline(&s, code).unwrap();
            let Value::Data(m) = d.glyph_metrics(&s, code, 0.0).unwrap() else { panic!() };
            let b: Vec<f64> = m.value()["box"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
            let Value::Field(f, _) = d.glyph_2d(&s, code).unwrap() else { panic!() };
            let tape = Tape::new(&d.g, f);
            let mut ext = [(f64::MAX, [0.0; 2]), (f64::MAX, [0.0; 2]), (f64::MIN, [0.0; 2]), (f64::MIN, [0.0; 2])];
            for l in &g.loops {
                for (i, p) in l.iter().enumerate() {
                    let q = l[(i + 1) % l.len()];
                    let (a, e) = ([p[0], p[1]], [q[0], q[1]]);
                    let th = 4.0 * p[2].atan();
                    let ch = sub(e, a);
                    let len = norm(ch);
                    for k in 0..=1000 {
                        let u = k as f64 / 1000.0;
                        let v = if p[2] == 0.0 {
                            lerp(a, e, u)
                        } else {
                            let centre = add(mul(add(a, e), 0.5), mul([-ch[1] / len, ch[0] / len], len / (2.0 * (th / 2.0).tan())));
                            let r = sub(a, centre);
                            let (sn, cs) = (th * u).sin_cos();
                            add(centre, [r[0] * cs - r[1] * sn, r[0] * sn + r[1] * cs])
                        };
                        for k in 0..2 {
                            if v[k] < ext[k].0 {
                                ext[k] = (v[k], v);
                            }
                            if v[k] > ext[k + 2].0 {
                                ext[k + 2] = (v[k], v);
                            }
                        }
                    }
                }
            }
            for k in 0..4 {
                let (axis, x) = (k % 2, ext[k].0);
                let (inside, near) = if k < 2 { (b[k] <= x, x - b[k]) } else { (x <= b[k], b[k] - x) };
                assert!(inside && near < 1e-6, "{font} {c}: box {b:?}, outline reaches {x} on side {k}");
                let other = 1 - axis;
                let along = (0..=2000).map(|i| b[other] + (b[other + 2] - b[other]) * i as f64 / 2000.0).chain([ext[k].1[other]]);
                for t in along {
                    let mut pt = [0.0; 3];
                    (pt[axis], pt[other]) = (b[k], t);
                    let v = ink_core::eval::eval_point(&tape, &ctx, pt);
                    assert!(v >= 0.0, "{font} {:?} {c}: box {b:?}, field {v} at {pt:?} on its side", s.axes);
                }
            }
        }
    }
}

#[test]
fn a_case_not_allowed_is_recorded_why_not_refused() {
    let src = "(param maxlen 1)\n(param name \"A\" (chars \"AB\") (len 1 maxlen) (cases \"AA\" \"C\"))\n(def first (nth (char-codes name) 5))\n";
    let load = |o: &[(String, Given)]| Doc::load_str_in(&CORE, src, "t", std::path::Path::new("."), o);
    let d = load(&[("name".into(), Given::case(0))]).unwrap();
    assert!(matches!(d.refused.as_slice(), [(p, t, Refusal::Length { n: 2, lo: 1, hi: 1 })] if p.name == "name" && t == "AA"), "{:?}", d.refused);
    let d = load(&[("name".into(), Given::case(1))]).unwrap();
    assert!(matches!(d.refused.as_slice(), [(_, _, Refusal::Char { at: 0, c: 'C' })]), "{:?}", d.refused);
    assert!(load(&[("name".into(), Given::text("AA"))]).is_err());
}

#[test]
fn a_drawn_box_holds_the_glyph_built() {
    let mut d = load("").unwrap();
    let fonts: [(&str, &[(&str, f64)]); 5] =
        [("sans", &[("wght", 100.0)]), ("sans", &[("wght", 900.0)]), ("serif", &[("wght", 900.0)]), ("rounded", &[("wght", 700.0), ("wdth", 75.0)]), ("script", &[])];
    for (font, axes) in fonts {
        let s = spec(font, axes);
        for c in (33u32..0x100).filter_map(char::from_u32) {
            let Some(g) = d.with_face(&s, |f| Ok(f.glyph_index(c))).unwrap() else { continue };
            let m = d.metrics_json(&s, g).unwrap();
            let drawn = d.with_face(&s, |f| Ok(Doc::drawn_box(f, g))).unwrap();
            if m["ink"] == 0 {
                continue;
            }
            let b: Vec<f64> = m["box"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
            let x = drawn.unwrap_or_else(|| panic!("{font} {c}: ink, and no contours"));
            assert!(x[0] <= b[0] && x[1] <= b[1] && x[2] >= b[2] && x[3] >= b[3], "{font} {axes:?} {c}: drawn {x:?}, built {b:?}");
        }
    }
}

const SNAPSHOT: &[(&str, &[(&str, f64)])] = &[
    ("sans", &[("wght", 100.0)]),
    ("sans", &[("wght", 400.0)]),
    ("sans", &[("wght", 650.0)]),
    ("sans", &[("wght", 900.0)]),
    ("serif", &[("wght", 100.0)]),
    ("serif", &[("wght", 400.0)]),
    ("serif", &[("wght", 650.0)]),
    ("serif", &[("wght", 900.0)]),
    ("rounded", &[("wght", 300.0), ("wdth", 75.0)]),
    ("rounded", &[("wght", 300.0), ("wdth", 100.0)]),
    ("rounded", &[("wght", 300.0), ("wdth", 125.0)]),
    ("rounded", &[("wght", 700.0), ("wdth", 75.0)]),
    ("rounded", &[("wght", 700.0), ("wdth", 125.0)]),
    ("rounded", &[("wght", 550.0), ("wdth", 90.0)]),
    ("script", &[]),
];

fn outline_hash(o: &Outline) -> u32 {
    let mut h: u64 = 0xcbf29ce484222325;
    let mut eat = |v: u64| {
        for b in v.to_le_bytes() {
            h = (h ^ b as u64).wrapping_mul(0x100000001b3);
        }
    };
    eat(o.contours.len() as u64);
    for c in &o.contours {
        eat(c.len() as u64);
        for seg in c {
            eat(seg.len() as u64);
            for p in seg {
                eat(p[0].to_bits());
                eat(p[1].to_bits());
            }
        }
    }
    (h ^ (h >> 32)) as u32
}

fn drawn_outline(d: &mut Doc, s: &Spec, g: u16) -> Outline {
    d.with_face(s, |f| {
        let mut o = Outline::default();
        f.outline_glyph(g, &mut o);
        Ok(o)
    })
    .unwrap()
}

#[test]
fn every_vendored_outline_is_as_it_was() {
    // Baseline snapshot captured with ttf-parser 0.25.1 (testdata/outlines.txt).
    let exact = ["sans wght=100", "sans wght=400", "sans wght=900", "serif wght=100", "rounded wght=300 wdth=100", "script"];
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/font/testdata/outlines.txt");
    let want: Vec<String> = std::fs::read_to_string(path).unwrap().lines().filter(|l| !l.starts_with('#')).map(String::from).collect();
    let got: Vec<String> = SNAPSHOT
        .iter()
        .map(|(font, axes)| {
            let a: Vec<String> = axes.iter().map(|(k, v)| format!("({k} {v})")).collect();
            let mut d = load(&format!("(def f (font \"{font}\" {}))", a.join(" "))).unwrap();
            let Some(Value::Data(f)) = d.def("f") else { panic!() };
            let m: Vec<String> = ["ascender", "descender", "line-gap", "cap-height", "x-height"].iter().map(|k| format!("{}", f.value()[k])).collect();
            let s = spec(font, axes);
            let n = d.with_face(&s, |f| Ok(f.number_of_glyphs())).unwrap();
            let hashes: Vec<String> = (0..n).map(|g| format!("{:08x}", outline_hash(&drawn_outline(&mut d, &s, g)))).collect();
            let name = format!("{font}{}", axes.iter().map(|(k, v)| format!(" {k}={v}")).collect::<String>());
            format!("{name}|{}|{}", m.join(" "), hashes.join(" "))
        })
        .collect();
    assert_eq!(want.len(), got.len());
    for (w, g) in want.iter().zip(&got) {
        let (wp, gp): (Vec<&str>, Vec<&str>) = (w.split('|').collect(), g.split('|').collect());
        assert_eq!((wp[0], wp[1]), (gp[0], gp[1]), "{}: line metrics", wp[0]);
        if exact.contains(&wp[0]) {
            let (wh, gh): (Vec<&str>, Vec<&str>) = (wp[2].split(' ').collect(), gp[2].split(' ').collect());
            let differ: Vec<usize> = (0..wh.len().max(gh.len())).filter(|&i| wh.get(i) != gh.get(i)).collect();
            assert!(differ.is_empty(), "{}: {} of {} glyphs drawn otherwise, first {:?}", wp[0], differ.len(), wh.len(), &differ[..differ.len().min(8)]);
        }
    }
}

#[test]
fn outline_points_are_within_rounding() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/font/testdata/outline-points.txt");
    let mut d = load("").unwrap();
    let (mut worst, mut n) = (0.0f64, 0);
    for line in std::fs::read_to_string(path).unwrap().lines().filter(|l| !l.starts_with('#')) {
        let mut toks = line.splitn(2, ' ');
        let font = toks.next().unwrap();
        let mut rest = toks.next().unwrap();
        let mut axes = Vec::new();
        while let Some((k, r)) = rest.split_once('=').filter(|(k, _)| *k == "wght" || *k == "wdth") {
            let (v, r) = r.split_once(' ').unwrap();
            axes.push((k.to_string(), v.parse::<f64>().unwrap()));
            rest = r;
        }
        let (c, outline) = (rest.chars().next().unwrap(), &rest[2..]);
        let s = Spec { key: font.to_string(), axes };
        let g = gid(&mut d, &s, c);
        let o = drawn_outline(&mut d, &s, g);
        let contours: Vec<&str> = outline.split('|').collect();
        assert_eq!(o.contours.len(), contours.len(), "{font} {:?} {c}: contours", s.axes);
        for (got, want) in o.contours.iter().zip(contours) {
            let tok: Vec<&str> = want.split(' ').collect();
            let num = |i: usize| tok[i].parse::<f64>().unwrap();
            let mut at = 2;
            let mut close = |a: [f64; 2], i: usize| {
                let e = (a[0] - num(i)).abs().max((a[1] - num(i + 1)).abs());
                worst = worst.max(e);
                e <= 0.0035
            };
            assert!(close(got[0][0], 0), "{font} {:?} {c}: start {:?} against {} {}", s.axes, got[0][0], tok[0], tok[1]);
            assert_eq!(got.len(), tok.iter().filter(|t| matches!(**t, "L" | "Q" | "C")).count(), "{font} {:?} {c}: segments", s.axes);
            for seg in got {
                let k = match tok[at] {
                    "L" => 1,
                    "Q" => 2,
                    _ => 3,
                };
                assert_eq!(seg.len() - 1, k, "{font} {:?} {c}: a segment's kind", s.axes);
                for (j, p) in seg[1..].iter().enumerate() {
                    assert!(close(*p, at + 1 + 2 * j), "{font} {:?} {c}: {p:?} against {} {}", s.axes, tok[at + 1 + 2 * j], tok[at + 2 + 2 * j]);
                }
                at += 1 + 2 * k;
            }
            n += 1;
        }
    }
    assert!(n > 800, "{n} contours read");
    eprintln!("outline points within {worst} units of ttf-parser's over {n} contours");
}

#[test]
fn outline_edge_pruning_keeps_exact_field() {
    use ink_core::eval::{eval_grads, eval_interval, eval_points};
    use ink_core::interval::I;
    use ink_core::tape::{BOTH, Op, Tape};

    let mut d = load("").unwrap();
    let s = spec("sans", &[("wght", 500.0)]);
    for (c, max_avg, max_peak) in [('O', 80.0, 100usize), ('S', 180.0, 350usize)] {
        let id = gid(&mut d, &s, c);
        let g = d.glyph_outline(&s, id).unwrap();
        let Value::Field(f, _) = d.glyph_2d(&s, id).unwrap() else { panic!() };
        let ctx = d.ctx(&[], 0.0).unwrap();
        let t = Tape::new(&d.g, f);
        let lips = t.ssa.iter().filter(|ins| matches!(ins.op, Op::Lipschitz)).count();
        assert!(lips <= g.loops.len(), "glyph '{c}' has {lips} Lipschitz ops across {} loops", g.loops.len());

        let lp = &g.loops[0];
        let mut sum_kept = 0usize;
        let mut peak_kept = 0usize;
        for (idx, p) in lp.iter().enumerate() {
            let r = 0.025;
            let b = [I::new(p[0] - r, p[0] + r), I::new(p[1] - r, p[1] + r), I::new(-1.0, 1.0)];
            let mut ch = vec![BOTH; t.len()];
            let bound = eval_interval(&t, &ctx, b, Some(&mut ch));
            let sub = t.simplify(&ch);
            sum_kept += sub.len();
            peak_kept = peak_kept.max(sub.len());
            if idx % 4 == 0 {
                let mut pts = Vec::with_capacity(9);
                for ix in 0..3 {
                    for iy in 0..3 {
                        let px = b[0].lo + (b[0].hi - b[0].lo) * (ix as f64 / 2.0);
                        let py = b[1].lo + (b[1].hi - b[1].lo) * (iy as f64 / 2.0);
                        pts.push([px, py, 0.0]);
                    }
                }
                let (mut va, mut vb) = (Vec::new(), Vec::new());
                eval_points(&t, &ctx, &pts, &mut va);
                eval_points(&sub, &ctx, &pts, &mut vb);
                let ga = eval_grads(&t, &ctx, &pts);
                let gb = eval_grads(&sub, &ctx, &pts);
                for k in 0..pts.len() {
                    assert!(bound.contains(va[k]), "glyph '{c}' bound {bound:?} missed {}", va[k]);
                    assert_eq!(va[k].to_bits(), vb[k].to_bits(), "glyph '{c}' point mismatch at {:?}", pts[k]);
                    for j in 0..4 {
                        assert!((ga[k][j] - gb[k][j]).abs() <= 1e-12, "glyph '{c}' grad mismatch at {:?}", pts[k]);
                    }
                }
            }
        }
        let avg = sum_kept as f64 / lp.len() as f64;
        assert!(avg < max_avg, "glyph '{c}' avg_kept={avg:.1} >= {max_avg}");
        assert!(peak_kept < max_peak, "glyph '{c}' peak_kept={peak_kept} >= {max_peak}");
    }
}
