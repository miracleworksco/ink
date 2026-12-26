use ink_viewport::ink_open::cache::Counts;
use ink_viewport::ink_open::{BodyCache, Opened, Options, open, open_cached};
use ink_viewport::scene;

fn fixture(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink").join(name)
}

fn exact(path: &std::path::Path) -> Opened {
    let t = std::time::Instant::now();
    let o = open(path, &Options { seconds: 0.0, boxes: 0, grid: 200.0, fit: false, ..Default::default() }).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    eprintln!("{}: {}, {} boxes of {:.3} mm, opened in {:.2} s", path.display(), o.what, o.boxes(), o.box_mm, t.elapsed().as_secs_f64());
    o
}

fn place(x: &[f32; 12], p: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|j| (0..3).map(|k| x[j * 4 + k] as f64 * p[k]).sum::<f64>() + x[j * 4 + 3] as f64)
}

fn kernel_value(path: &std::path::Path, body: &str, t: f64, p: [f64; 3]) -> f64 {
    let mut doc = ink::load_file(path).unwrap();
    let ctx = doc.ctx(&[], t).unwrap();
    let items = doc.items(body).unwrap();
    ink::eval::eval_point(&ink::tape::Tape::new(&doc.g, items[0].shape), &ctx, p)
}

fn formulas_are_the_kernels(path: &std::path::Path, o: &Opened, labels: &[&str], t: f64) {
    for (part, label) in o.shapes.parts.iter().zip(labels) {
        let (lo, hi) = (part.lo.map(|v| v as f64), part.hi.map(|v| v as f64));
        for k in 0..64 {
            let p: [f64; 3] = std::array::from_fn(|a| lo[a] + (hi[a] - lo[a]) * (((k * 37 + a * 11) % 64) as f64 / 63.0 * 1.2 - 0.1));
            let (ours, theirs) = (part.formula.at(t, p), kernel_value(path, label, t, p));
            assert!((ours - theirs).abs() <= 1e-9 * (1.0 + theirs.abs()), "{label} at {p:?}: {ours} against the kernel's {theirs}");
        }
        for w in &part.windows {
            for b in w {
                for a in 0..3 {
                    assert!(
                        b.0[a] >= part.lo[a] && b.1[a] <= part.hi[a] && b.1[a] - b.0[a] <= o.box_mm as f32 * 1.0001,
                        "{label}: a box {b:?} outside {lo:?}..{hi:?} or over {} mm",
                        o.box_mm
                    );
                }
            }
        }
    }
}

#[test]
fn a_solid_opens_with_its_bounds_and_look() {
    let path = fixture("solid.ink");
    let o = exact(&path);
    assert_eq!(o.what, "every body");
    assert_eq!((o.dump.bodies.len(), o.dump.instances.len(), o.shapes.parts.len()), (1, 1, 1));
    assert_eq!(o.looks[0], [1.0, 0.0, 0.0, 1.0, 0.2, 0.0]);
    let b = o.dump.bodies[0];
    for (a, half) in [10.0f32, 5.0, 2.0].into_iter().enumerate() {
        assert!(b.lo[a] <= -half && b.hi[a] >= half && b.hi[a] - b.lo[a] <= 2.0 * half + 2.0, "axis {a}: {b:?}");
    }
    let part = &o.shapes.parts[0];
    assert!(part.formula.at(0.0, [0.0; 3]) < 0.0 && part.formula.at(0.0, [11.0, 0.0, 0.0]) > 0.0);
    assert!(!part.own.is_empty(), "a still body's boxes name their own pruned formulas");
    assert!(part.own.iter().all(|f| f.code.len() <= part.formula.code.len() / 2));
    assert!(part.named[0].contains(&0), "boxes with near-copies use the whole");
    for (b, &id) in part.windows[0].iter().zip(&part.named[0]).filter(|(_, id)| **id != 0) {
        let p = std::array::from_fn(|a| (b.0[a] as f64).midpoint(b.1[a] as f64));
        assert_eq!(part.own[id as usize - 1].at(0.0, p), part.formula.at(0.0, p), "box {b:?} names formula {id}");
    }
    formulas_are_the_kernels(&path, &o, &["block"], 0.0);
    let boxes = &part.windows[0];
    for p in [[10.0f32, 0.0, 0.0], [0.0, -5.0, 0.0], [0.0, 0.0, 2.0]] {
        assert!(boxes.iter().any(|b| (0..3).all(|a| b.0[a] <= p[a] && p[a] <= b.1[a])), "no box at {p:?}");
    }
    assert!(!boxes.iter().any(|b| (0..3).all(|a| b.0[a] <= 0.0 && 0.0 <= b.1[a])), "a box at the middle, inside the material");
    let (s, tables, motion) = o.scene().unwrap();
    assert!(motion.is_none());
    assert_eq!((s.tlas.len(), tables.irec.len(), tables.clear_instances), (1, 1, 0));
    assert!(s.moving.is_some() && s.marched > 0);
}

#[test]
fn an_assembly_places_turns_and_paints_its_bodies() {
    let path = fixture("assembly.ink");
    let o = exact(&path);
    assert_eq!(o.what, "root");
    assert_eq!((o.dump.bodies.len(), o.dump.instances.len()), (3, 4));
    let names: Vec<&str> = o.shapes.parts.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["plate", "pin", "lens"]);
    let (left, right) = (o.dump.instances[0], o.dump.instances[1]);
    assert_eq!((left.body, right.body), (0, 0));
    let p = place(&left.xf, [5.0, 0.0, 0.0]);
    assert!((p[0] - 30.0).abs() < 1e-5 && (p[1] - 5.0).abs() < 1e-5 && p[2].abs() < 1e-5, "{p:?}");
    let p = place(&right.xf, [0.0, 5.0, 0.0]);
    assert!((p[0] + 35.0).abs() < 1e-5 && p[1].abs() < 1e-5, "{p:?}");
    assert!((place(&o.dump.instances[3].xf, [0.0; 3])[2] - 20.0).abs() < 1e-6);
    assert!(o.dump.lo[0] <= -35.0 && o.dump.hi[0] >= 35.0 && o.dump.lo[1] <= -10.0 && o.dump.hi[1] >= 10.0 && o.dump.hi[2] >= 23.0, "{:?} {:?}", o.dump.lo, o.dump.hi);
    let palette = ink::lang::look::PALETTE[1];
    assert_eq!(o.looks[1][..3], palette[..]);
    assert_eq!(o.looks[2][5], 0.9);
    let roots = o.shapes.parts[0].paint.as_ref().expect("the plate's paint is a field").roots;
    assert!(roots[0] >= 0 && roots[2] >= 0 && roots[3] < 0, "{roots:?}");
    assert!(o.shapes.parts[1].paint.is_none());
    formulas_are_the_kernels(&path, &o, &["plate", "pin", "lens"], 0.0);
    let (s, tables, _) = o.scene().unwrap();
    assert_eq!(tables.irec.len(), 4);
    assert_eq!(tables.clear_instances, 1);
    assert_eq!(tables.irec[3][0], 1, "the lens, placed fourth, is clear");
    let look = tables.looks[tables.irec[0][1] as usize];
    assert_eq!(look[7].to_bits(), 1);
    assert_eq!(s.inst_body, [0, 0, 1, 2]);
}

#[test]
fn definitions_alone_draw_their_last_bounded_field() {
    let path = fixture("defs.ink");
    let o = exact(&path);
    assert_eq!(o.what, "definition ring");
    assert_eq!((o.dump.bodies.len(), o.dump.instances.len()), (1, 1));
    let b = o.dump.bodies[0];
    assert!(b.lo[0] <= -8.0 && b.hi[0] >= 8.0 && b.lo[2] <= -1.0 && b.hi[2] >= 1.0 && b.hi[2] <= 3.0, "{b:?}");
    let part = &o.shapes.parts[0];
    assert!(part.formula.at(0.0, [7.0, 0.0, 0.0]) < 0.0 && part.formula.at(0.0, [0.0; 3]) > 0.0, "the ring is solid between radius 6 and 8, open in the middle");
    formulas_are_the_kernels(&path, &o, &["ring"], 0.0);
    o.scene().unwrap();
    let dir = std::env::temp_dir().join(format!("wfh-ink-open-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let none = dir.join("numbers.ink");
    std::fs::write(&none, "(def a 1)\n(def b (+ a 2))\n").unwrap();
    let e = open(&none, &Options::default()).err().expect("numbers alone draw nothing");
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(e.contains("no body, assembly or field definition"), "{e}");
}

#[test]
fn motion_and_changing_shapes_are_made_from_the_file() {
    let path = fixture("moving.ink");
    let o = exact(&path);
    let m = o.motion.as_ref().expect("the slider's placement reads t");
    assert_eq!((m.times[0], *m.times.last().unwrap()), (0.0, 1.0));
    let (first, last) = (m.frame_xf(0), m.frame_xf(m.n_frames() - 1));
    assert_eq!((first[0][3], last[0][3]), (0.0, 10.0));
    assert_eq!(first[1], last[1]);
    assert_eq!(m.moving(), [0]);
    let (mid, _) = (m.at(0.5).1, ());
    assert!((mid[0][3] - 5.0).abs() < 0.01, "{:?}", mid[0]);
    assert!(o.dump.lo[0] <= -2.0 && o.dump.hi[0] >= 12.0, "{:?} {:?}", o.dump.lo, o.dump.hi);
    let growing = &o.shapes.parts[1];
    assert_eq!((growing.name.as_str(), growing.windows.len()), ("growing", 8));
    assert!(growing.windows.iter().all(|w| !w.is_empty()));
    assert!(growing.formula.at(0.0, [0.0, 0.0, 2.5]) > 0.0 && growing.formula.at(1.0, [0.0, 0.0, 2.5]) < 0.0, "2 tall at t = 0, 6 at t = 1");
    let top =
        |w: &Vec<ink_viewport::shapes::WindowBox>| w.iter().filter(|b| b.0[0] <= 0.0 && 0.0 <= b.1[0] && b.0[1] <= 0.0 && 0.0 <= b.1[1]).map(|b| b.1[2]).fold(f32::MIN, f32::max);
    assert!(top(&growing.windows[0]) < top(&growing.windows[7]), "the top face's boxes rise with t");
    formulas_are_the_kernels(&path, &o, &["slider", "growing"], 0.0);
    formulas_are_the_kernels(&path, &o, &["slider", "growing"], 0.7);
    let (mut s, _, motion) = o.scene().unwrap();
    motion.unwrap().check_count(s.inst_body.len()).unwrap();
    let low = s.tlas[0].hi[2];
    assert!(s.set_time(0.99));
    assert!(s.tlas[0].hi[2] > low + 1.0, "the box a ray looks for them in grows with the one that does: {low} to {}", s.tlas[0].hi[2]);
}

fn examples_open(only: Option<&[&str]>) {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../kernel/examples");
    let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "ink")).collect();
    files.sort();
    assert!(files.len() >= 20, "{} examples in {}", files.len(), dir.display());
    if let Some(only) = only {
        files.retain(|f| only.iter().any(|n| f.ends_with(n)));
        assert_eq!(files.len(), only.len(), "an example named is not there");
    }
    for f in &files {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        let t = std::time::Instant::now();
        match open(f, &Options::default()) {
            Ok(o) => {
                let (what, boxes, mm, load, made) = (o.what.clone(), o.boxes(), o.box_mm, o.load_s, o.boxes_s);
                let fitted = o.fit.bodies;
                let (s, tables, _) = o.scene().unwrap_or_else(|e| panic!("{name}: {e}"));
                assert!((s.marched > 0 || fitted > 0) && boxes > 0 && !tables.irec.is_empty(), "{name}: nothing to draw");
                eprintln!("{name}: {what}, {boxes} boxes of {mm:.3} mm; kernel load {load:.2} s, boxes {made:.2} s, scene in all {:.2} s", t.elapsed().as_secs_f64());
            }
            Err(e) => {
                assert_eq!(name, "sheet-metal-varying-holes.ink", "{name}: {e}");
                assert!(e.contains("no body, assembly or field definition"), "{e}");
            }
        }
    }
}

/// The showcase models (showcase/README.md) open as one body each: the studies they carry are solved by
/// hand there, not here.
#[test]
fn the_showcase_models_open() {
    for name in ["gusset-bracket.ink", "coolant-manifold.ink"] {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("showcase").join(name);
        let o = open(&path, &Options { fit_seconds: 0.0, ..Default::default() }).unwrap_or_else(|e| panic!("{name}: {e}"));
        let (fitted, boxes) = (o.fit.bodies, o.boxes());
        let (_, tables, _) = o.scene().unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(fitted == 1 && boxes > 0 && tables.irec.len() == 1, "{name}: {fitted} fitted bodies, {boxes} boxes, {} instances", tables.irec.len());
    }
}

#[test]
fn kernel_examples_open() {
    examples_open(Some(&["desk-lamp.ink", "geared-drive.ink", "motors-on-radius.ink", "sheet-metal-varying-holes.ink"]));
}

#[test]
#[ignore]
fn every_kernel_example_opens() {
    examples_open(None);
}

#[test]
fn a_shape_empty_at_first_opens() {
    let path = fixture("appears.ink");
    let o = exact(&path);
    let ball = &o.shapes.parts[0];
    assert!(ball.windows.first().unwrap().is_empty() && !ball.windows.last().unwrap().is_empty(), "{:?}", ball.windows.iter().map(|w| w.len()).collect::<Vec<_>>());
    let (mut s, _, _) = o.scene().unwrap();
    assert!(s.set_time(0.9));
}

fn kernel_xf(path: &std::path::Path, t: f64) -> [f64; 12] {
    let mut doc = ink::load_file(path).unwrap();
    let ctx = doc.ctx(&[], t).unwrap();
    let items = doc.default_items().unwrap();
    let x = &items[0].instance.as_ref().unwrap().1;
    let v = |n| ink::eval::eval_point(&ink::tape::Tape::new(&doc.g, n), &ctx, [0.0; 3]);
    std::array::from_fn(|k| if k % 4 == 3 { v(x.t[k / 4]) } else { v(x.r[k / 4][k % 4]) })
}

#[test]
fn a_shaken_part_is_followed_between_its_moments() {
    let path = fixture("harmonic.ink");
    let o = open(&path, &Options { motion_seconds: 0.0, ..Default::default() }).unwrap();
    let m = o.motion.as_ref().expect("the slider moves");
    assert_eq!(o.motion_off.1, 0, "spans left unmeasured: {:?}", o.motion_off);
    let mut worst = 0f64;
    for k in 0..=200 {
        let t = k as f64 / 200.0;
        worst = worst.max((m.at(t).1[0][3] as f64 - kernel_xf(&path, t)[3]).abs());
    }
    assert!(worst < 0.1, "the table is {worst} mm from the kernel's slider somewhere between its {} moments", m.times.len());
}

#[test]
fn a_turning_part_stays_in_its_bounds_between_moments() {
    for name in ["turning.ink", "pivot.ink"] {
        turning_part_in_bounds(&exact(&fixture(name)));
    }
}

fn turning_part_in_bounds(o: &Opened) {
    let m = o.motion.as_ref().unwrap();
    let b = o.dump.bodies[0];
    for k in 0..=1000 {
        let x = m.at(k as f64 / 1000.0).1[0];
        for c in 0..8 {
            let q: [f32; 3] = std::array::from_fn(|j| if c >> j & 1 == 0 { b.lo[j] } else { b.hi[j] });
            let p = place(&x, q.map(|v| v as f64));
            for j in 0..3 {
                assert!(
                    p[j] >= o.dump.lo[j] as f64 - 1e-4 && p[j] <= o.dump.hi[j] as f64 + 1e-4,
                    "at t = {}: a corner at {p:?}, out of {:?}..{:?}",
                    k as f64 / 1000.0,
                    o.dump.lo,
                    o.dump.hi
                );
            }
        }
    }
}

#[test]
fn a_long_motion_opens_within_its_windows() {
    let t = std::time::Instant::now();
    let o = open(&fixture("long.ink"), &Options::default()).unwrap();
    let windows = o.shapes.parts[0].windows.len();
    assert_eq!(windows, 64);
    o.scene().unwrap();
    eprintln!("long.ink: {windows} windows, opened in {:.2} s", t.elapsed().as_secs_f64());
}

#[test]
fn an_unbounded_body_is_said_to_be_cut_off() {
    let o = exact(&fixture("ground.ink"));
    assert_eq!(o.windowed, ["ground"]);
    assert_eq!(o.shapes.parts.len(), 2);
}

#[test]
fn files_in_two_catalogs_each_import_their_own_parts() {
    let root = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("ink-open-two-catalogs");
    let _ = std::fs::remove_dir_all(&root);
    let model = |name: &str, x: f64| {
        let catalog = root.join(name);
        std::fs::create_dir_all(catalog.join("parts/m")).unwrap();
        std::fs::create_dir_all(catalog.join("assemblies")).unwrap();
        std::fs::write(catalog.join("parts/m/block.ink"), format!("(import \"std\")\n(body block (shape (box {x} 2 2)))\n")).unwrap();
        let file = catalog.join("assemblies/one.ink");
        std::fs::write(&file, "(import \"parts/m/block.ink\")\n").unwrap();
        file
    };
    let (a, b) = (model("a", 10.0), model("b", 30.0));
    let ink_path = std::env::var_os("INK_PATH");
    for (file, x) in [(&a, 10.0f32), (&b, 30.0), (&a, 10.0)] {
        let o = exact(file);
        let body = o.dump.bodies[0];
        let width = body.hi[0] - body.lo[0];
        assert!(width >= x && width < x * 1.3, "{}: {width} mm wide, its own catalog's block is {x}", file.display());
        let part = file.parent().unwrap().parent().unwrap().join("parts/m/block.ink").canonicalize().unwrap();
        assert!(o.files.iter().any(|f| f.0.canonicalize().ok().as_ref() == Some(&part) && f.1.is_some()), "{}: its load rests on {part:?}: {:?}", file.display(), o.files);
    }
    assert_eq!(std::env::var_os("INK_PATH"), ink_path, "opening leaves INK_PATH as it was");
}

fn fitted(path: &std::path::Path, cache: Option<&BodyCache>) -> Opened {
    open_cached(path, &Options { fit_seconds: 0.0, fit_grid: 100.0, seconds: 0.0, boxes: 0, grid: 200.0, ..Default::default() }, cache)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[test]
fn still_bodies_are_fitted_and_the_rest_drawn_from_their_formula() {
    let o = fitted(&fixture("mixed.ink"), None);
    assert_eq!((o.dump.bodies.len(), o.dump.instances.len()), (4, 4));
    assert_eq!((o.fit.bodies, o.fit.unfit.len()), (2, 0), "{:?}", o.fit);
    assert!(o.fit.boxes > 0 && o.fit.refused * 20 < o.fit.boxes, "most fitted boxes solved as trees: {:?}", o.fit);
    let block = o.dump.bodies[0];
    let cells = &o.store(0).expect("the block fitted").cells;
    assert!(!cells.is_empty() && o.store(1).is_some_and(|t| std::ptr::eq(t, o.store(0).unwrap())), "the block and the twin: one store");
    assert!(o.store(2).is_none() && o.store(3).is_none(), "drawn from their formula: no fitted boxes");
    for c in cells {
        assert!((0..3).all(|a| c.lo[a] >= block.lo[a] && c.hi[a] <= block.hi[a] && c.lo[a] < c.hi[a]), "{c:?}");
    }
    for p in [[5.0f32, 0.0, 0.0], [-5.0, 0.0, 0.0], [0.0, 5.0, 0.0], [0.0, -5.0, 0.0], [0.0, 0.0, 5.0], [0.0, 0.0, -5.0]] {
        assert!(cells.iter().any(|c| (0..3).all(|a| c.lo[a] <= p[a] && p[a] <= c.hi[a])), "no fitted box at {p:?}");
    }
    let names: Vec<(&str, usize, bool)> = o.shapes.parts.iter().map(|p| (p.name.as_str(), p.windows.len(), p.paint.is_some())).collect();
    assert_eq!(names, [("block", 0, true), ("ball", 1, false), ("grows", 8, false)]);
    assert!(!o.shapes.grids.is_empty(), "the ball's grid is read");
    assert_eq!((o.looks[1][..3].to_vec(), o.looks[2][..3].to_vec()), (vec![0.0, 1.0, 0.0], vec![1.0, 1.0, 0.0]));
    let (mut s, tables, _) = o.scene().unwrap();
    assert_eq!(tables.looks[tables.irec[0][1] as usize][7].to_bits(), 1, "the block runs part 0's paint");
    assert_eq!(tables.looks[tables.irec[1][1] as usize][7].to_bits(), 0, "the twin's look is its own");
    let m = s.moving.as_ref().unwrap();
    assert!(m.parts[0].bodies.is_empty(), "the block's shape is its fitted boxes");
    let shown = s.shown[0];
    s.set_time(0.9);
    assert_eq!(s.shown[0], shown);
    assert!(s.interp.is_ok(), "{:?}", s.interp);
}

#[test]
fn a_fitted_bodys_refused_boxes_are_marched_with_its_formula() {
    let path = fixture("twisted-pieces.ink");
    let source = r#"
        (import "std")
        (t-span 0 1s)
        (body bar (shape (max (box 30 30 30)
                              (min (twist-z (box 4 4 16) 150)
                                   (move (sphere 2)  12  0  0)
                                   (move (sphere 2) -12  0  0)
                                   (move (sphere 2)   0 12  0)
                                   (move (sphere 2)   0 -12 0)
                                   (move (sphere 2)   0  0 12)
                                   (move (sphere 2)   0  0 -12)
                                   (move (sphere 1.5) 2.5 0 -7)
                                   (move (sphere 1.5) 2.5 0 -5)
                                   (move (sphere 1.5) 2.5 0 -3)
                                   (move (sphere 1.5) 2.5 0 -1)
                                   (move (sphere 1.5) 2.5 0 1)
                                   (move (sphere 1.5) 2.5 0 3)
                                   (move (sphere 1.5) 2.5 0 5)
                                   (move (sphere 1.5) 2.5 0 7)
                                   (move (sphere 1.5) 0 2.5 -7)
                                   (move (sphere 1.5) 0 2.5 -5)
                                   (move (sphere 1.5) 0 2.5 -3)
                                   (move (sphere 1.5) 0 2.5 -1)
                                   (move (sphere 1.5) 0 2.5 1)
                                   (move (sphere 1.5) 0 2.5 3)
                                   (move (sphere 1.5) 0 2.5 5)
                                   (move (sphere 1.5) 0 2.5 7)))))
        (body plate (shape (box 60 60 2)))
        (body post (shape (box 3 3 (+ 2 (* 4 (/ t 1s))))))
        (assembly root
          (instance bar bar (at (rot-x 90) (move 0 0 6)))
          (instance plate plate (at (move 0 0 -4)))
          (instance post post (at (move 20 20 0))))
    "#;
    let doc = ink::load_str(source, "twisted-pieces.ink", path.parent().unwrap()).unwrap();
    let opts = Options { fit_seconds: 0.0, fit_grid: 12.0, seconds: 0.0, boxes: 0, grid: 100.0, ..Default::default() };
    let o = ink_viewport::ink_open::open_doc(doc, &path, &opts).unwrap();
    assert_eq!((o.fit.bodies, o.fit.unfit.len()), (2, 0), "{:?}", o.fit);
    assert!(o.fit.refused > 0, "the bar's twist refused: {:?}", o.fit);
    let parts: Vec<(&str, usize, bool)> = o.shapes.parts.iter().map(|p| (p.name.as_str(), p.windows.len(), p.own.is_empty())).collect();
    assert_eq!(parts, [("bar", 0, false), ("post", 1, true)]);
    let bar = &o.shapes.parts[0];
    assert!(bar.own.iter().all(|f| f.code.len() <= bar.formula.code.len() / 2));
    assert!(bar.formula.at(0.0, [0.0; 3]) < 0.0 && bar.formula.at(0.0, [5.0, 0.0, 0.0]) > 0.0, "the bar's whole formula");
    let stores: Vec<_> = (0..o.dump.bodies.len()).map(|k| o.store(k)).collect();
    let raw = scene::Scene::build(&o.dump, &stores, scene::Anchor::Block(3)).unwrap();
    let &(omitted, _) = raw
        .fitted_refused
        .iter()
        .find(|&&(r, _)| (raw.meta[r + 1] & !scene::COMPILED) as usize > bar.own.len())
        .expect("a cached fitted box names a variant beyond the automatic cap");
    let refused = o.fit.refused;
    let (s, _, _) = o.scene().unwrap();
    assert!(s.interp.is_ok(), "{:?}", s.interp);
    let m = s.moving.as_ref().unwrap();
    let ids = m.parts[0].first..=m.parts[0].first + m.parts[0].own.len() as u32;
    assert_eq!(s.meta[omitted + 1], scene::COMPILED | m.parts[0].first);
    assert_eq!(s.meta[omitted + 2], raw.meta[omitted + 2], "the whole formula runs its original mask");
    assert!(!s.fitted_refused.is_empty() && s.marched >= refused, "{} records, {} marched", s.fitted_refused.len(), s.marched);
    let mut names_variant = false;
    for &(r, body) in &s.fitted_refused {
        let (w0, w1) = (s.meta[r], s.meta[r + 1]);
        assert_eq!((body, w0 & 0xffff, w1 & scene::COMPILED), (0, scene::REFUSED, scene::COMPILED), "record {r}");
        assert!(ids.contains(&(w1 & !scene::COMPILED)), "record {r} names formula {}, the bar's are {ids:?}", w1 & !scene::COMPILED);
        if w1 & !scene::COMPILED > m.parts[0].first {
            names_variant = true;
            assert_eq!(s.meta[r + 2], u32::MAX, "the variant runs all its pieces");
        }
        assert!(ink_viewport::shapes::steps_of(w0 >> 16) > 0, "record {r} charges nothing");
    }
    assert!(names_variant, "at least one fitted refused box names a pruned variant");
}

#[test]
fn the_cache_takes_unchanged_bodies_again() {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("ink-open-cache-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("mixed.ink");
    let text = std::fs::read_to_string(fixture("mixed.ink")).unwrap();
    std::fs::write(&file, &text).unwrap();
    let cache = BodyCache::new();
    let first = fitted(&file, Some(&cache));
    assert_eq!(first.fit.cache, Counts { reused: 0, made: 4 });
    assert_eq!(cache.len(), (1, 2));
    let again = fitted(&file, Some(&cache));
    assert_eq!(again.fit.cache, Counts { reused: 4, made: 0 });
    assert!(std::ptr::eq(again.store(0).unwrap(), first.store(0).unwrap()), "the block's boxes the cache's own");
    assert_eq!(again.boxes(), first.boxes());
    std::fs::write(&file, text.replace("(body twin (shape (box 10 10 10))", "(body twin (shape (box 10 10 12))")).unwrap();
    let edited = fitted(&file, Some(&cache));
    assert_eq!(edited.fit.cache, Counts { reused: 3, made: 1 });
    assert_eq!(cache.len(), (2, 2));
    let (block, twin) = (edited.dump.bodies[0], edited.dump.bodies[1]);
    assert!(!std::ptr::eq(edited.store(0).unwrap(), edited.store(1).unwrap()));
    assert!(twin.hi[2] >= 6.0 && block.hi[2] < 6.0);
    std::fs::write(&file, text.replace("(t-span 0 1s)", "(t-span 0 2s)")).unwrap();
    let respanned = fitted(&file, Some(&cache));
    assert_eq!(respanned.fit.cache, Counts { reused: 3, made: 1 }, "only the body that reads t");
    fitted(&fixture("solid.ink"), Some(&cache));
    assert_eq!(cache.len(), (1, 0));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_fit_past_its_budget_falls_back_to_stand_ins() {
    let o = open(&fixture("assembly.ink"), &Options { fit_seconds: 1e-9, seconds: 0.0, boxes: 0, grid: 200.0, ..Default::default() }).unwrap();
    assert_eq!((o.fit.bodies, o.fit.unfit.len(), o.fit.rough.len()), (0, 3, 3), "{:?}", o.fit);
    assert!(o.fit.unfit[0].contains("budget"), "{:?}", o.fit.unfit);
    let drawn = o.boxes();
    let (scene, ..) = o.scene().unwrap();
    assert!(drawn >= 3 && scene.boxes >= 3 && scene.marched == 0, "no formula is marched for a body yet to be fitted: {} boxes, {} marched", scene.boxes, scene.marched);
}

/// What is sent on past its budget (`ink share`) is drawn exactly, from its formulas, not by stand-ins.
#[test]
fn a_fit_past_its_budget_is_exact_where_stand_ins_are_off() {
    let o = open(&fixture("assembly.ink"), &Options { fit_seconds: 1e-9, stand_ins: false, seconds: 0.0, boxes: 0, grid: 200.0, ..Default::default() }).unwrap();
    assert_eq!((o.fit.bodies, o.fit.unfit.len(), o.fit.rough.len(), o.shapes.parts.len()), (0, 3, 0, 3), "{:?}", o.fit);
    let (scene, ..) = o.scene().unwrap();
    assert!(scene.marched > 0 && scene.marched == scene.boxes, "{} of {} boxes marched", scene.marched, scene.boxes);
}

#[test]
fn a_body_of_many_moments_is_interpreted() {
    // A spring under a press: its shape reads the press's travel at every moment.
    let o = open(&fixture("spring-press.ink"), &Options { seconds: 0.0, boxes: 0, grid: 60.0, fit: false, ..Default::default() }).unwrap();
    let belt = o.shapes.parts.iter().map(|p| p.formula.frontier.len()).max().unwrap();
    assert!(belt > ink_viewport::interp::REGS, "the most moment's numbers a formula reads: {belt}");
    let (s, _, _) = o.scene().unwrap();
    assert!(s.interp.is_ok() && !s.interp_text.wide, "{:?}", s.interp);
}

#[test]
fn the_widest_assemblies_are_interpreted() {
    use ink_viewport::interp;
    // (A body of more live values than the narrow file holds, which spills rather than widen; and
    // a union of many pieces, its formula indexed by piece.)
    for (name, wide, spills) in [("spill-narrow.ink", false, true), ("pieces-bumpy.ink", false, false)] {
        let path = fixture(name);
        let o = open(&path, &Options { seconds: 0.0, boxes: 0, grid: 10.0, fit: false, ..Default::default() }).unwrap();
        let formula = &o.shapes.parts[0].formula;
        assert_eq!(formula.indexed(), name == "pieces-bumpy.ink", "{name}");
        if formula.indexed() {
            // An indexed formula that fits the register file spills when given half of it.
            let regs = interp::REGS / 2;
            let code = interp::program_spilled(formula, 0, None, regs, false).unwrap();
            assert!(interp::slots(&code) > 0 && interp::registers(&code) as usize <= regs, "{name}");
        }
        let (s, _, _) = o.scene().unwrap();
        assert!(s.interp.is_ok(), "{name}: {:?}", s.interp);
        assert!(s.interp_text.wide == wide && (s.interp_text.slots > 0) == spills, "{name}: {:?}", s.interp_text);
    }
}

/// What a model costs to draw: its fitted boxes and those refused; marched from its
/// formulas instead, their boxes, the steps a box runs and the boxes of no slope bound;
/// and the steps of a paint's cell.
#[derive(Debug)]
struct Cost {
    boxes: usize,
    refused: usize,
    marched: usize,
    steps: f64,
    steep: usize,
    paint: f64,
}

fn cost(src: &str, name: &str) -> Cost {
    let path = fixture("repeats").join(name);
    let open = |o: Options| {
        let doc = ink::load_str(src, name, path.parent().unwrap()).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        ink_viewport::ink_open::open_doc(doc, &path, &o).unwrap_or_else(|e| panic!("{name}: {e}"))
    };
    let fit = open(Options { fit_seconds: 0.0, fit_grid: 400.0, seconds: 0.0, grid: 200.0, ..Default::default() });
    let drawn = open(Options { fit: false, seconds: 0.0, grid: 200.0, ..Default::default() });
    let (mut marched, mut steps, mut steep) = (0, 0, 0);
    for p in &drawn.shapes.parts {
        for (w, named) in p.windows.iter().zip(&p.named) {
            for (b, &j) in w.iter().zip(named) {
                marched += 1;
                steps += if j > 0 { p.own[j as usize - 1].emitted_steps() } else { p.formula.steps_in(&|k| runs(p, b.3, k)) };
                steep += !(b.2 > 0.0 && b.2 < 3.0e38) as usize;
            }
        }
    }
    let cells: Vec<usize> = fit
        .shapes
        .parts
        .iter()
        .filter_map(|p| p.paint.as_ref()?.cells.as_ref())
        .flat_map(|c| c.nodes.iter().filter_map(|n| if let ink_viewport::paint::Node::Leaf(i) = n { Some(c.leaves[*i as usize].0.paint_steps()) } else { None }))
        .collect();
    Cost {
        boxes: fit.fit.boxes,
        refused: fit.fit.refused,
        marched,
        steps: steps as f64 / marched.max(1) as f64,
        steep,
        paint: cells.iter().sum::<usize>() as f64 / cells.len().max(1) as f64,
    }
}

/// std's repeat-linear and repeat-polar draw their copies for the cost of one (repeat.rs):
/// fitted, in about the boxes of the copies written out; marched, in no more boxes, each
/// with a slope bound, and about the steps. (Before, as opened here: bolts.ink fitted in
/// 57,288 boxes for its copies' 248, and 640 of header.ink's 5,872 marched boxes and 960
/// of board.ink's 6,894, those on a seam, with no slope bound.)
#[test]
fn a_repeat_costs_no_more_than_its_copies_written_out() {
    for name in ["header.ink", "array.ink", "bolts.ink", "board.ink"] {
        let src = std::fs::read_to_string(fixture("repeats").join(name)).unwrap();
        let (repeat, copies) = (cost(&src, name), cost(&src.replace("repeat-linear", "pattern-linear").replace("repeat-polar", "pattern-polar"), name));
        eprintln!("{name}: repeated {repeat:?}\n{name}: written out {copies:?}");
        assert!(
            repeat.refused <= copies.refused && repeat.boxes * 4 <= copies.boxes * 5,
            "{name}: fitted in {} boxes, {} refused; its copies in {}",
            repeat.boxes,
            repeat.refused,
            copies.boxes
        );
        assert!(
            repeat.marched * 10 <= copies.marched * 11 && repeat.steep == 0,
            "{name}: marched in {} boxes, {} of no slope; its copies in {}",
            repeat.marched,
            repeat.steep,
            copies.marched
        );
        // (Rows nested share one formula, a floor a row: no box's own, as each copy written out is.)
        assert!(name == "array.ink" || repeat.steps <= copies.steps * 1.25, "{name}: {} steps a box marched, {} for its copies", repeat.steps, copies.steps);
        assert!(repeat.paint <= copies.paint, "{name}: {} steps a cell of its paint, {} for its copies", repeat.paint, copies.paint);
    }
}

fn box_steps(p: &ink_viewport::shapes::Part) -> Vec<usize> {
    let f = &p.formula;
    let mut steps: Vec<usize> = p.windows.iter().flatten().map(|b| f.steps_in(&|k| runs(p, b.3, k))).collect();
    steps.sort_unstable();
    steps
}

fn runs(p: &ink_viewport::shapes::Part, mask: u32, k: usize) -> bool {
    if p.formula.indexed() { p.sets.get(mask as usize).is_none_or(|w| ink_viewport::compiled::piece_in(w, k)) } else { mask & 1 << k.min(31) != 0 }
}

#[test]
fn a_union_of_many_pieces_runs_each_boxs_own() {
    let path = fixture("pieces.ink");
    let o = exact(&path);
    let p = &o.shapes.parts[0];
    let f = &p.formula;
    assert_eq!(p.own.len(), 16, "the default keeps the 16 most-used variants within the shader budget");
    assert!(p.own.iter().all(|own| own.code.len() <= f.code.len() / 2));
    let (op, roots) = f.pieces();
    assert_eq!((op, roots.len()), (19, 41));
    assert!(f.indexed() && f.owners().0 == 19, "the pieces are run apart");
    let steps = box_steps(p);
    assert!(steps[steps.len() / 2] * 5 < f.space_steps() && *steps.last().unwrap() < f.space_steps() / 3, "boxes run {steps:?} of {} steps", f.space_steps());
    for b in p.windows.iter().flatten() {
        let mid: [f64; 3] = std::array::from_fn(|a| 0.5 * (b.0[a] + b.1[a]) as f64);
        let v = f.values(0.0, mid);
        let own = roots.iter().enumerate().filter(|&(k, _)| runs(p, b.3, k)).map(|(_, &r)| v[r as usize]).fold(f64::INFINITY, f64::min);
        assert_eq!(own, *v.last().unwrap(), "a box {b:?}: its pieces' union against the whole's");
    }
    let (s, _, _) = o.scene().unwrap();
    assert!(s.interp.is_ok() && !s.interp_text.wide, "{:?}", s.interp);

    let all = open(&path, &Options { seconds: 0.0, boxes: 0, grid: 200.0, own: 1024, fit: false, ..Default::default() }).unwrap();
    assert!(all.shapes.parts[0].named.iter().flatten().any(|&j| j > 16), "an explicit limit still keeps variants beyond the default cap");
    let (s, _, _) = all.scene().unwrap();
    assert!(s.interp.is_ok() && !s.interp_text.wide, "{:?}", s.interp);
}

struct Gauge;

#[derive(Clone)]
struct Reading {
    owns: [usize; 1],
    at: fn(f64) -> f64,
}

impl ink::lang::Form for Reading {
    fn name(&self) -> &str {
        "gauge"
    }
    fn provider(&self, _: &ink::lang::Doc) -> Option<std::sync::Arc<dyn ink::lang::ParamProvider>> {
        Some(std::sync::Arc::new(self.clone()))
    }
}

impl ink::lang::ParamProvider for Reading {
    fn name(&self) -> &str {
        "gauge"
    }
    fn owns(&self) -> &[usize] {
        &self.owns
    }
    fn uses_t(&self) -> bool {
        true
    }
    fn provide(&self, params: &mut [f64], t: f64) -> Result<Option<String>, ink::lang::Refused> {
        params[self.owns[0]] = (self.at)(t);
        Ok(None)
    }
}

impl ink::lang::Package for Gauge {
    fn name(&self) -> &'static str {
        "gauge"
    }
    fn forms(&self) -> &'static [&'static str] {
        &[]
    }
    fn read(&self, r: &mut ink::lang::Reader, form: &ink::lang::sexp::Sexp, head: &str, _: &[ink::lang::sexp::Sexp]) -> Result<std::sync::Arc<dyn ink::lang::Form>, ink::InkError> {
        Err(r.err(form, format!("gauge reads no form '{head}'")))
    }
    fn values(&self) -> &'static [&'static str] {
        &["gauge", "pulse-gauge", "falling-gauge", "offset-gauge"]
    }
    fn value(&self, r: &mut ink::lang::Reader, e: &ink::lang::sexp::Sexp, head: &str, _: &[ink::lang::sexp::Sexp]) -> Result<ink::lang::Value, ink::InkError> {
        let head = self.values().iter().copied().find(|&name| name == head).unwrap();
        let at: fn(f64) -> f64 = match head {
            "gauge" => |t| t * t,
            "pulse-gauge" => |t| 1.0 - (2.0 * t - 1.0).abs(),
            "falling-gauge" => |t| (1.0 - t) * 1e16 + t,
            "offset-gauge" => |t| t - 1e16,
            _ => unreachable!(),
        };
        let k = r.derived(head);
        r.solved(k);
        r.keep("gauge", head, e, std::sync::Arc::new(Reading { owns: [k], at }))?;
        Ok(ink::lang::Value::Field(r.graph().var(ink::graph::Var::Param(k as u32)), None))
    }
}

fn gauge_path() -> std::path::PathBuf {
    fixture("gauge-test.ink")
}

fn load_gauge(src: &str) -> ink::lang::Doc {
    static REGISTRY: std::sync::OnceLock<ink::lang::Registry> = std::sync::OnceLock::new();
    let registry = REGISTRY.get_or_init(|| ink::registry_with(&[&Gauge]));
    ink::lang::Doc::load_str_in(registry, src, "gauge-test", gauge_path().parent().unwrap(), &[]).unwrap_or_else(|e| panic!("{e:?}"))
}

fn open_gauge(doc: ink::lang::Doc, windows_per_s: f64) -> Opened {
    ink_viewport::ink_open::open_doc(doc, &gauge_path(), &Options { windows_per_s, seconds: 0.0, boxes: 0, grid: 100.0, fit: false, ..Default::default() }).unwrap()
}

#[test]
fn a_solve_on_t_moves_the_shapes_and_paints_that_read_it() {
    let src = "(import \"std\")\n(t-span 0 1s)\n\
        (def g (gauge))\n\
        (body ball (shape (sphere (+ 2 g))))\n\
        (body gauged (shape (box 4 4 4)) (attr color (vec g 0 0)))\n\
        (body clocked (shape (box 4 4 4)) (attr color (vec (/ t 1s) 0 0)))\n\
        (assembly root (instance ball ball) (instance gauged gauged (at (move 10 0 0))) (instance clocked clocked (at (move -10 0 0))))";
    let doc = load_gauge(src);
    assert!(doc.solves.iter().any(|s| s.on_t), "the gauge is a solve on t");
    let o = open_gauge(doc, Options::default().windows_per_s);
    let part = |n: &str| o.shapes.parts.iter().find(|p| p.name == n).unwrap_or_else(|| panic!("no part {n}"));
    let ball = part("ball");
    assert_eq!(ball.windows.len(), 1);
    let mut kernel = load_gauge(src);
    let items = kernel.items("root").unwrap();
    let shape = ink::tape::Tape::new(&kernel.g, items.iter().find(|i| i.label.contains("ball")).unwrap().shape);
    for k in 0..=30 {
        let t = k as f64 / 30.0;
        let ctx = kernel.ctx(&[], t).unwrap();
        for p in [[2.5, 0.0, 0.0], [0.0, 1.0, 2.2], [0.3, -2.7, 0.0]] {
            let (ours, theirs) = (ball.formula.at(t, p), ink::eval::eval_point(&shape, &ctx, p));
            assert!((ours - theirs).abs() < 1e-9, "t {t}, {p:?}: {ours} against the kernel's {theirs}");
        }
    }
    assert!(ball.formula.at(0.0, [2.5, 0.0, 0.0]) > 0.0 && ball.formula.at(1.0, [2.5, 0.0, 0.0]) < 0.0, "the ball grows with the gauge");
    let top = |w: &Vec<ink_viewport::shapes::WindowBox>| w.iter().map(|b| b.1[2]).fold(f32::MIN, f32::max);
    assert!(top(&ball.windows[0]) >= 2.95, "the ball's boxes cover its grown height: {}", top(&ball.windows[0]));
    for n in ["gauged", "clocked"] {
        let paint = &part(n).paint.as_ref().unwrap_or_else(|| panic!("{n}'s paint is a field")).f;
        assert!(paint.moment(0.0) != paint.moment(1.0), "{n}'s paint changes with t");
        let red = |t: f64| paint.at(t, [0.0; 3]);
        assert!((red(0.5) - if n == "gauged" { 0.25 } else { 0.5 }).abs() < 1e-9, "{n} at t 0.5: {}", red(0.5));
    }
    let (s, _, _) = o.scene().unwrap();
    assert!(s.moving.as_ref().is_some_and(|m| m.moment_words() > 0 && m.t1 > m.t0), "the model's motion plays");
}

#[test]
fn a_solve_pulse_inside_one_window_moves_the_formula_and_its_boxes() {
    let src = "(import \"std\")\n(t-span 0 1s)\n(body ball (shape (sphere (+ 2 (pulse-gauge)))))";
    let mut doc = load_gauge(src);
    let shape = doc.items("ball").unwrap()[0].shape;
    let tape = ink::tape::Tape::new(&doc.g, shape);
    let times = [0.0, 0.125, 0.25, 0.5, 0.75, 0.875, 1.0];
    let radii = times.map(|t| -ink::eval::eval_point(&tape, &doc.ctx(&[], t).unwrap(), [0.0; 3]));
    assert_eq!([radii[0], radii[3], radii[6]], [2.0, 3.0, 2.0]);
    let o = open_gauge(doc, 1.0);
    let ball = &o.shapes.parts[0];
    assert_eq!(ball.windows.len(), 1);
    for (t, radius) in times.into_iter().zip(radii) {
        assert_eq!(ball.formula.at(t, [0.0; 3]), -radius, "radius at t = {t}");
        for direction in [[1.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, -1.0], [0.6, 0.8, 0.0]] {
            let p = direction.map(|d| d * radius);
            assert!(ball.formula.at(t, p).abs() < 1e-12, "surface at t = {t}, {p:?}");
            assert!(ball.windows[0].iter().any(|b| (0..3).all(|a| f64::from(b.0[a]) <= p[a] && p[a] <= f64::from(b.1[a]))), "no box at t = {t}, {p:?}");
        }
    }
}

#[test]
fn a_solve_line_preserves_both_endpoints() {
    let src = "(import \"std\")\n(t-span 0 1s)\n(body block (shape (box 4 4 4)) (attr color (vec (falling-gauge) 0 0)))";
    let o = open_gauge(load_gauge(src), 1.0);
    let paint = &o.shapes.parts[0].paint.as_ref().unwrap().f;
    assert_eq!(paint.at(0.0, [0.0; 3]), 1e16);
    assert_eq!(paint.at(1.0, [0.0; 3]), 1.0);
}

#[test]
fn a_solve_on_t_uses_distinct_times_at_a_large_offset() {
    let src = "(import \"std\")\n(t-span 10000000000000000s 10000000000000002s)\n(body ball (shape (sphere (+ 2 (offset-gauge)))))";
    let doc = load_gauge(src);
    let (start, end) = doc.t_span.unwrap();
    assert_eq!((start, end), (1e16, 1e16_f64.next_up()));
    let o = open_gauge(doc, 30.0);
    let ball = &o.shapes.parts[0];
    assert!(ball.formula.unprovable().is_none());
    assert_eq!(ball.formula.at(start, [0.0; 3]), -2.0);
    assert_eq!(ball.formula.at(end, [0.0; 3]), -4.0);
    assert_eq!(ball.windows.len(), 1);
    assert!(ball.windows[0].iter().any(|b| b.0[0] <= 4.0 && b.1[0] >= 4.0 && (1..3).all(|a| b.0[a] <= 0.0 && b.1[a] >= 0.0)));
}

#[test]
fn a_paint_of_many_registers_leaves_the_interpreter_on() {
    let o = exact(&fixture("wide-paint.ink"));
    let (s, _, _) = o.scene().unwrap();
    assert!(s.interp.is_ok() && s.interp_text.wide, "{:?}", s.interp);
}

#[test]
fn each_body_says_its_name_material_and_density() {
    let o = exact(&fixture("materials.ink"));
    let rows: Vec<(&str, &str, Option<&str>, Option<f64>)> = o
        .dump
        .instances
        .iter()
        .zip(&o.labels)
        .map(|(i, label)| {
            let b = &o.body_info[i.body as usize];
            (label.as_str(), b.name.as_str(), b.material.as_deref(), b.density_kg_m3.map(|d| (d * 1e6).round() / 1e6))
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("root/left_arm", "arm", Some("aluminum-6061"), Some(2700.0)),
            ("root/right_arm", "arm", Some("aluminum-6061"), Some(2700.0)),
            ("root/pin", "pin", None, Some(7850.0)),
            ("root/cap", "cap", Some("petg"), Some(1200.0)),
            ("root/weight", "weight", None, None),
            ("root/gradient", "gradient", None, None),
            ("root/block", "block", None, None),
        ]
    );
    assert_eq!(o.body_info.len(), 6, "the arms are one body");
}

#[test]
fn catalog_parts_say_their_materials() {
    let o = exact(&fixture("solid.ink"));
    assert_eq!(o.body_info.len(), 1);
    assert_eq!(o.body_info[0].name, o.labels[0]);
    // A design's own bodies, and those of the files it imports from beside it and beyond.
    let o = open(&fixture("gantry/gantry.ink"), &Options { seconds: 0.0, boxes: 0, grid: 60.0, fit: false, ..Default::default() }).unwrap();
    let of = |name: &str| o.body_info.iter().find(|b| b.name == name).unwrap_or_else(|| panic!("no body {name}: {:?}", o.body_info.iter().map(|b| &b.name).collect::<Vec<_>>()));
    let near = |d: Option<f64>, want: f64| d.is_some_and(|d| (d - want).abs() < 1e-6);
    assert!(of("toolplate").material.as_deref() == Some("aluminum-6061") && near(of("toolplate").density_kg_m3, 2700.0), "{:?}", of("toolplate"));
    assert!(of("end-left").material.as_deref() == Some("petg") && near(of("end-left").density_kg_m3, 1270.0), "{:?}", of("end-left"));
    assert!(of("custom.spacer-5").material.as_deref() == Some("petg") && near(of("custom.spacer-5").density_kg_m3, 1270.0), "{:?}", of("custom.spacer-5"));
    assert!(near(of("b5.bearing").density_kg_m3, 7800.0) && near(of("motor.housing").density_kg_m3, 2000.0), "{:?}", o.body_info);
    assert_eq!(o.body_info.iter().filter(|b| b.material.is_some()).count(), 4);
    assert_eq!(o.body_info.iter().filter(|b| b.density_kg_m3.is_some()).count(), o.body_info.len(), "{:?}", o.body_info);
}

#[test]
fn catalog_parts_say_their_numbers_and_interfaces() {
    let o = exact(&fixture("shelf/shelf.ink"));
    let of = |name: &str| o.body_info.iter().find(|b| b.name == name).unwrap_or_else(|| panic!("no body {name}: {:?}", o.body_info.iter().map(|b| &b.name).collect::<Vec<_>>()));
    let block = of("px.block").catalog.clone().expect("the block's record beside its file");
    assert_eq!((block.mpn.as_deref(), block.manufacturer.as_deref(), block.name.as_deref()), (Some("PX-100"), Some("Acme"), Some("PX-100 test block, 20 x 10 x 10 mm")));
    assert_eq!(of("px.block").frames, ["mount", "tap-0"]);
    let screw = of("s.screw").catalog.clone().expect("the screw's own spec");
    assert_eq!((screw.mpn, screw.name.as_deref()), (None, Some("ISO 4762 M3x8 socket head cap screw")), "its spec, not PX-100.json it also reads");
    assert_eq!(of("s.screw").frames, ["seat"]);
    assert_eq!((&of("plate").catalog, of("plate").frames.len()), (&None, 0), "the design's own plate");
    let on: Vec<(&str, &[String])> = o.labels.iter().zip(&o.placed_on).map(|(l, on)| (l.as_str(), on.as_slice())).collect();
    let none: &[String] = &[];
    assert_eq!(on, [("root/plate", none), ("root/left", none), ("root/right", none), ("root/screw", &["root/left".to_string()][..])]);
}

#[test]
fn a_designs_imported_parts_say_their_numbers() {
    let o = open(&fixture("gantry/gantry.ink"), &Options { seconds: 0.0, boxes: 0, grid: 60.0, fit: false, ..Default::default() }).unwrap();
    let of = |name: &str| o.body_info.iter().find(|b| b.name == name).unwrap_or_else(|| panic!("no body {name}"));
    let mpn = |name: &str| of(name).catalog.as_ref().and_then(|c| c.mpn.clone());
    assert_eq!(mpn("b5.bearing").as_deref(), Some("BEARING-1"));
    assert_eq!(of("b5.bearing").catalog.as_ref().and_then(|c| c.manufacturer.as_deref()), Some("Acme"));
    assert_eq!(mpn("motor.rotor").as_deref(), Some("STEPPER-1"));
    assert_eq!(mpn("motor.housing").as_deref(), Some("STEPPER-1"));
    assert_eq!(of("motor.housing").frames, ["mount", "tap-0", "tap-1", "tap-2", "tap-3"]);
    assert_eq!(of("s3.part").catalog.as_ref().map(|c| (c.mpn.is_none(), c.name.as_deref())), Some((true, Some("ISO 4762 M3×8 socket head cap screw"))));
    for own in ["toolplate", "custom.spacer-5"] {
        assert_eq!(of(own).catalog, None, "{own}: the design's own");
    }
    // A screw in the stepper's tap, through its drive's frame, is on the stepper's housing.
    let screw = o.labels.iter().position(|l| l == "root/xy/motor-screwB-0").unwrap();
    assert_eq!(o.placed_on[screw], ["root/xy/motorB/housing"]);
    assert_eq!(o.body_info.iter().filter(|b| b.catalog.as_ref().is_some_and(|c| c.mpn.is_some())).count(), 3);
}

#[test]
fn ink_path_probes_parametric_aliases_and_custom_config_json() {
    let dir = std::env::temp_dir().join(format!("ink-viewport-open-cat-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let cfg_ink = dir.join("config.ink");
    std::fs::write(dir.join("config.json"), r#"{"name": "my config"}"#).unwrap();
    std::fs::write(&cfg_ink, "(import \"std\")\n(def cfg (read-json \"config.json\"))\n(body plate (shape (box 10 10 2)))\n").unwrap();
    let o = exact(&cfg_ink);
    assert_eq!(o.body_info[0].catalog, None, "plain config json must not tag custom body as catalog");

    let pin_ink = dir.join("PIN-24.ink");
    std::fs::write(dir.join("PIN-24.json"), r#"{"mpn": "PIN-24", "manufacturer": "Acme", "name": "Dowel pin"}"#).unwrap();
    std::fs::write(&pin_ink, "(import \"std\")\n(def spec (read-json \"PIN-24.json\"))\n(body (pin (len 24)) (shape (cylinder-z 3 len)))\n").unwrap();
    let aliased = dir.join("aliased.ink");
    std::fs::write(
        &aliased,
        "(import \"std\")\n(import \"PIN-24.ink\" as p1)\n(import \"PIN-24.ink\" as p2)\n(assembly root\n  (instance a (p1.pin 24))\n  (instance b (p2.pin 24) (at (rot-z 45) (move 20 0 0)))\n  (instance c (p1.pin 30) (at (move 40 0 0))))\n",
    )
    .unwrap();
    let o = exact(&aliased);
    let keys: Vec<(&str, Option<&str>)> = o.body_info.iter().map(|b| (b.def_key.as_str(), b.catalog.as_ref().and_then(|c| c.mpn.as_deref()))).collect();
    assert_eq!(keys.len(), 3, "{keys:?}");
    assert_eq!(keys[0], keys[1], "same parametric args under two aliases share def_key and catalog");
    assert_ne!(keys[0].0, keys[2].0, "different parametric args keep distinct def_key");
    assert_eq!(keys[0].1, Some("PIN-24"));

    let motor_dir = dir.join("parts/test-motor");
    let asm_dir = dir.join("assemblies/roller");
    std::fs::create_dir_all(&motor_dir).unwrap();
    std::fs::create_dir_all(&asm_dir).unwrap();
    std::fs::write(motor_dir.join("WCP-0940.json"), r#"{"mpn": "WCP-0940", "manufacturer": "WCP", "name": "Kraken X60"}"#).unwrap();
    std::fs::write(
        motor_dir.join("WCP-0940.ink"),
        "(import \"std\")\n(def spec (read-json \"WCP-0940.json\"))\n(body housing (shape (cylinder-z 10 20)))\n(body rotor (shape (cylinder-z 4 24)) (attr spec spec))\n",
    )
    .unwrap();
    let probe_file = asm_dir.join("roller.ink");
    std::fs::write(&probe_file, "(import \"std\")\n(import \"parts/test-motor/WCP-0940.ink\" as m)\n(assembly root (instance h m.housing) (instance r m.rotor))\n").unwrap();
    let o = exact(&probe_file);
    let housing = o.body_info.iter().find(|b| b.name == "m.housing").expect("m.housing");
    let rotor = o.body_info.iter().find(|b| b.name == "m.rotor").expect("m.rotor");
    assert_eq!(housing.catalog.as_ref().and_then(|c| c.mpn.as_deref()), Some("WCP-0940"), "housing must keep WCP-0940 despite missing local probe");
    assert_eq!(rotor.catalog.as_ref().and_then(|c| c.mpn.as_deref()), Some("WCP-0940"));

    #[cfg(unix)]
    {
        let real_d = dir.join("sym/real");
        let alias_d = dir.join("sym/alias");
        std::fs::create_dir_all(&real_d).unwrap();
        std::fs::create_dir_all(&alias_d).unwrap();
        std::fs::write(real_d.join("part.ink"), "(import \"std\")\n(def s (read-json \"part.json\"))\n(body part (shape (box 10 10 10)))\n").unwrap();
        std::fs::write(real_d.join("part.json"), r#"{"mpn": "DIRECT", "manufacturer": "DirectCo", "name": "Direct"}"#).unwrap();
        std::os::unix::fs::symlink(real_d.join("part.ink"), alias_d.join("part.ink")).unwrap();
        std::fs::write(alias_d.join("part.json"), r#"{"mpn": "LINKED", "manufacturer": "LinkedCo", "name": "Linked"}"#).unwrap();
        let main_sym = dir.join("sym/main.ink");
        std::fs::write(
            &main_sym,
            "(import \"std\")\n(import \"real/part.ink\" as d)\n(import \"alias/part.ink\" as l)\n(assembly root (instance a d.part) (instance b l.part (at (move 20 0 0))))\n",
        )
        .unwrap();
        let o = exact(&main_sym);
        let d_mpn = o.body_info.iter().find(|b| b.name == "d.part").and_then(|b| b.catalog.as_ref()?.mpn.clone());
        let l_mpn = o.body_info.iter().find(|b| b.name == "l.part").and_then(|b| b.catalog.as_ref()?.mpn.clone());
        assert_eq!(d_mpn.as_deref(), Some("DIRECT"));
        assert_eq!(l_mpn.as_deref(), Some("LINKED"));
    }

    // A family's member (tests/ink/hub: HUB-2.ink is a member of HUB.ink's families.json) says its
    // record, and keeps the record it was read with when the table changes after.
    let hub = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink/hub/HUB-2.ink");
    let o = open(&hub, &Options { seconds: 0.0, boxes: 0, grid: 60.0, fit: false, ..Default::default() }).unwrap();
    assert!(!o.body_info.is_empty());
    let cat = o.body_info[0].catalog.as_ref().expect("HUB-2 family member must have catalog metadata");
    assert_eq!(cat.mpn.as_deref(), Some("2"));
    assert!(cat.name.as_deref().is_some_and(|n| n.contains("Acme")), "{cat:?}");

    let copied_hub = dir.join("preserved/parts/hub");
    std::fs::create_dir_all(&copied_hub).unwrap();
    for name in ["families.json", "HUB.ink"] {
        std::fs::write(copied_hub.join(name), std::fs::read(hub.parent().unwrap().join(name)).unwrap()).unwrap();
    }
    let idx = copied_hub.join("families.json");
    let member_path = copied_hub.join("HUB-2.ink");
    let doc = ink::load_file(&member_path).unwrap();
    let text = std::fs::read_to_string(&idx).unwrap();
    let changed = text.replace("4mm Shaft", "9mm Shaft (edited)");
    assert_ne!(changed, text);
    std::fs::write(&idx, changed).unwrap();
    let reopened = ink_viewport::ink_open::open_doc(doc, &member_path, &Options { seconds: 0.0, boxes: 0, grid: 60.0, fit: false, ..Default::default() }).unwrap();
    assert_eq!(reopened.body_info[0].catalog.as_ref().and_then(|c| c.mpn.as_deref()), Some("2"));
    assert!(reopened.body_info[0].catalog.as_ref().and_then(|c| c.name.as_deref()).is_some_and(|n| n.contains("4mm Shaft")));
    let fresh = open(&member_path, &Options { seconds: 0.0, boxes: 0, grid: 60.0, fit: false, ..Default::default() }).unwrap();
    assert!(fresh.body_info[0].catalog.as_ref().and_then(|c| c.name.as_deref()).is_some_and(|n| n.contains("9mm Shaft (edited)")));

    #[cfg(unix)]
    {
        let root = dir.join("collision-root");
        let local = root.join("assemblies/demo");
        let real = root.join("parts/real");
        let elsewhere = dir.join("elsewhere/parts/real");
        std::fs::create_dir_all(real.join("sub")).unwrap();
        std::fs::create_dir_all(&local).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        let body_src = "(import \"std\")\n(def s (read-json \"part.json\"))\n(body part (shape (box 10 10 10)))\n";
        std::fs::write(real.join("part.ink"), body_src).unwrap();
        std::fs::write(real.join("part.json"), r#"{"mpn": "DIRECT", "manufacturer": "RealCo"}"#).unwrap();
        std::fs::write(local.join("part.json"), r#"{"mpn": "LOCAL-DECOY", "manufacturer": "Decoy"}"#).unwrap();
        std::fs::write(elsewhere.join("part.ink"), body_src).unwrap();
        std::fs::write(elsewhere.join("part.json"), r#"{"mpn": "LOCAL-DECOY", "manufacturer": "Decoy"}"#).unwrap();
        std::os::unix::fs::symlink(real.join("sub"), local.join("jump")).unwrap();
        let asm = local.join("main.ink");
        std::fs::write(
            &asm,
            format!(
                "(import \"std\")\n(import \"jump/../part.ink\" as j)\n(import \"{}\" as e)\n(assembly root (instance a j.part) (instance b e.part (at (move 20 0 0))))\n",
                elsewhere.join("part.ink").display()
            ),
        )
        .unwrap();
        let o = exact(&asm);
        let j_mpn = o.body_info.iter().find(|b| b.name == "j.part").and_then(|b| b.catalog.as_ref()?.mpn.clone());
        let e_mpn = o.body_info.iter().find(|b| b.name == "e.part").and_then(|b| b.catalog.as_ref()?.mpn.clone());
        assert_eq!(j_mpn.as_deref(), Some("DIRECT"));
        assert_eq!(e_mpn.as_deref(), Some("LOCAL-DECOY"));
    }

    {
        let nearby = dir.join("nearby-catalog");
        let external = dir.join("configured-catalog");
        let near_part = nearby.join("parts/real");
        let ext_part = external.join("parts/real");
        let asm_dir = nearby.join("assemblies/demo");
        std::fs::create_dir_all(&near_part).unwrap();
        std::fs::create_dir_all(&ext_part).unwrap();
        std::fs::create_dir_all(&asm_dir).unwrap();
        let body_src = "(import \"std\")\n(def s (read-json \"part.json\"))\n(body part (shape (box 10 10 10)))\n";
        std::fs::write(near_part.join("part.ink"), body_src).unwrap();
        std::fs::write(near_part.join("part.json"), r#"{"mpn": "NEARBY-DECOY", "manufacturer": "Near"}"#).unwrap();
        std::fs::write(ext_part.join("part.ink"), body_src).unwrap();
        std::fs::write(ext_part.join("part.json"), r#"{"mpn": "CONFIGURED", "manufacturer": "Ext"}"#).unwrap();
        let asm = asm_dir.join("main.ink");
        std::fs::write(
            &asm,
            format!(
                "(import \"std\")\n(import \"parts/real/part.ink\" as r)\n(import \"{}\" as d)\n(assembly root (instance a r.part) (instance b d.part (at (move 20 0 0))))\n",
                near_part.join("part.ink").display()
            ),
        )
        .unwrap();
        let doc = ink::load_file_importing(&asm, &[], &[external]).unwrap();
        let o = ink_viewport::ink_open::open_doc(doc, &asm, &Options { seconds: 0.0, boxes: 0, grid: 60.0, fit: false, ..Default::default() }).unwrap();
        let r_mpn = o.body_info.iter().find(|b| b.name == "r.part").and_then(|b| b.catalog.as_ref()?.mpn.clone());
        let d_mpn = o.body_info.iter().find(|b| b.name == "d.part").and_then(|b| b.catalog.as_ref()?.mpn.clone());
        assert_eq!(r_mpn.as_deref(), Some("CONFIGURED"));
        assert_eq!(d_mpn.as_deref(), Some("NEARBY-DECOY"));
    }

    #[cfg(unix)]
    {
        let symj = dir.join("sym-json-post-load");
        std::fs::create_dir_all(&symj).unwrap();
        std::fs::write(symj.join("orig.json"), r#"{"mpn": "ORIGINAL", "manufacturer": "OrigCo"}"#).unwrap();
        std::fs::write(symj.join("decoy.json"), r#"{"mpn": "DECOY", "manufacturer": "DecoyCo"}"#).unwrap();
        std::os::unix::fs::symlink(symj.join("orig.json"), symj.join("part.json")).unwrap();
        let part_ink = symj.join("part.ink");
        std::fs::write(&part_ink, "(import \"std\")\n(def s (read-json \"part.json\"))\n(def d (read-json \"decoy.json\"))\n(body part (shape (box 10 10 10)))\n").unwrap();
        let doc = ink::load_file(&part_ink).unwrap();
        std::fs::remove_file(symj.join("part.json")).unwrap();
        std::os::unix::fs::symlink(symj.join("decoy.json"), symj.join("part.json")).unwrap();
        let o1 = ink_viewport::ink_open::open_doc(doc, &part_ink, &Options { seconds: 0.0, boxes: 0, grid: 60.0, fit: false, ..Default::default() }).unwrap();
        assert_eq!(o1.body_info[0].catalog.as_ref().and_then(|c| c.mpn.as_deref()), Some("ORIGINAL"), "retargeted symlink after load must not change Doc's record");

        let doc2 = ink::load_file(&part_ink).unwrap();
        std::fs::remove_file(symj.join("part.json")).unwrap();
        let o2 = ink_viewport::ink_open::open_doc(doc2, &part_ink, &Options { seconds: 0.0, boxes: 0, grid: 60.0, fit: false, ..Default::default() }).unwrap();
        assert_eq!(o2.body_info[0].catalog.as_ref().and_then(|c| c.mpn.as_deref()), Some("DECOY"), "removing symlink after load must not drop Doc's loaded record");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

type ProductOf<'a> = Option<(&'a str, Option<&'a str>)>;

fn products_of(o: &Opened) -> std::collections::BTreeMap<&str, ProductOf<'_>> {
    o.labels.iter().zip(&o.products).map(|(l, p)| (l.as_str(), p.as_ref().map(|p| (p.id.as_str(), p.catalog.mpn.as_deref())))).collect()
}

#[test]
fn catalog_products_are_counted_by_placement() {
    let o = exact(&fixture("products/design.ink"));
    let got = products_of(&o);
    let p = |id: &'static str, mpn: &'static str| Some((id, Some(mpn)));
    let want = [
        ("root/motorA/housing", p("root/motorA", "MOTOR-1")),
        ("root/motorA/rotor", p("root/motorA", "MOTOR-1")),
        ("root/motorB/housing", p("root/motorB", "MOTOR-1")),
        ("root/motorB/rotor", p("root/motorB", "MOTOR-1")),
        ("root/motor-0/housing", p("root/motor-0", "MOTOR-1")),
        ("root/motor-0/rotor", p("root/motor-0", "MOTOR-1")),
        ("root/motor-1/housing", p("root/motor-1", "MOTOR-1")),
        ("root/motor-1/rotor", p("root/motor-1", "MOTOR-1")),
        ("root/lone", p("root/lone", "MOTOR-1")),
        ("root/single", None),
        ("root/wheel-l/hex", p("product:root/wheel-l/(hex pin)", "HEX-1")),
        ("root/wheel-l/pin", p("product:root/wheel-l/(hex pin)", "HEX-1")),
        ("root/wheel-r/hex", p("product:root/wheel-r/(hex pin)", "HEX-1")),
        ("root/wheel-r/pin", p("product:root/wheel-r/(hex pin)", "HEX-1")),
        ("root/pair/hex-1", p("product:root/pair/(hex-1 pin-1)", "HEX-1")),
        ("root/pair/pin-1", p("product:root/pair/(hex-1 pin-1)", "HEX-1")),
        ("root/pair/hex-2", p("product:root/pair/(hex-2 pin-2)", "HEX-1")),
        ("root/pair/pin-2", p("product:root/pair/(hex-2 pin-2)", "HEX-1")),
        ("root/trans/case", p("product:root/trans/(case slipper y1 y2)", "BOX-1")),
        ("root/trans/slipper", p("product:root/trans/(case slipper y1 y2)", "BOX-1")),
        ("root/trans/y1", p("product:root/trans/(case slipper y1 y2)", "BOX-1")),
        ("root/trans/y2", p("product:root/trans/(case slipper y1 y2)", "BOX-1")),
        ("root/spares/h1", p("root/spares/h1", "MOTOR-1")),
        ("root/spares/h2", p("root/spares/h2", "MOTOR-1")),
        ("root/gb/shell", p("root/gb", "GEARBOX-1")),
        ("root/gb/bearing", p("root/gb", "GEARBOX-1")),
        ("root/bearing", None),
        ("root/shell", p("root/shell", "GEARBOX-1")),
        ("root/mine", None),
    ];
    assert_eq!(got, want.into_iter().collect());
    let of = |name: &str| o.body_info.iter().find(|b| b.name == name).unwrap();
    assert_eq!(of("b.bearing").catalog.as_ref().and_then(|c| c.mpn.as_deref()), Some("BEARING-1"));
    assert_eq!(of("my-case").catalog, None);

    for (file, mpn, n) in [("products/MOTOR-1.ink", "MOTOR-1", 1), ("products/BOX-1.ink", "BOX-1", 5), ("products/HEX-1.ink", "HEX-1", 2)] {
        let o = exact(&fixture(file));
        assert_eq!(o.products.len(), n, "{file}");
        assert!(o.products.iter().all(|p| p.as_ref().map(|p| (p.id.as_str(), p.catalog.mpn.as_deref())) == Some(("root", Some(mpn)))), "{file}: {:?}", o.products);
    }
}

#[test]
fn a_designs_imported_products_are_counted() {
    let opts = Options { seconds: 0.0, boxes: 0, grid: 60.0, fit: false, ..Default::default() };
    let o = open(&fixture("gantry/gantry.ink"), &opts).unwrap();
    let got: Vec<(&str, ProductOf)> = products_of(&o).into_iter().filter(|(_, p)| p.is_some()).collect();
    let motor = |id: &'static str| Some((id, Some("STEPPER-1")));
    assert_eq!(got, [("root/xy/motorB/housing", motor("root/xy/motorB")), ("root/xy/motorB/rotor", motor("root/xy/motorB"))]);
    assert!(o.motion.is_some());
}

fn open_written(name: &str, files: &[(&str, &str)]) -> (Opened, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("ink-viewport-products-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (f, src) in files {
        std::fs::write(dir.join(f), src).unwrap();
    }
    (exact(&dir.join("design.ink")), dir)
}

fn products_by_id(o: &Opened) -> std::collections::BTreeMap<&str, Vec<&str>> {
    let mut out: std::collections::BTreeMap<&str, Vec<&str>> = Default::default();
    for (l, p) in o.labels.iter().zip(&o.products) {
        if let Some(p) = p {
            out.entry(p.id.as_str()).or_default().push(l.as_str());
        }
    }
    out
}

fn motor_files(stem: &str, mpn: &str) -> [(String, String); 2] {
    [
        (
            format!("{stem}.ink"),
            format!(
                "(import \"std\")\n(def spec (read-json \"{stem}.json\"))\n(body housing (shape (box 12 12 8)) (attr density 1g/cm3) (frame bolt (at)))\n(body uniquely-named-rotor (shape (cylinder-x 1.2 10)) (attr density 1g/cm3) (frame spindle (at)))\n(assembly root (instance shell housing) (instance core uniquely-named-rotor (at (move 0 0 20))))\n"
            ),
        ),
        (format!("{stem}.json"), format!("{{\"mpn\": \"{mpn}\", \"manufacturer\": \"Workshop\"}}")),
    ]
}

fn with<'a>(files: &'a [(String, String)], more: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    files.iter().map(|(a, b)| (a.as_str(), b.as_str())).chain(more.iter().copied()).collect()
}

#[test]
fn loose_pieces_never_make_a_product_larger_than_their_file_places() {
    let motor = motor_files("motor", "MOTOR");
    let (o, dir) = open_written(
        "uneven",
        &with(
            &motor,
            &[(
                "design.ink",
                "(import \"std\")\n(import \"motor.ink\" as m)\n\
                 (assembly left (instance h1 m.housing) (instance r1 m.uniquely-named-rotor) (instance h2 m.housing (at (move 100 0 0))))\n\
                 (assembly right (instance h1 m.housing) (instance r1 m.uniquely-named-rotor)\n\
                   (instance r2 m.uniquely-named-rotor (at (move 100 0 0))) (instance r3 m.uniquely-named-rotor (at (move 200 0 0))))\n\
                 (assembly root (instance left left) (instance right right (at (move 300 0 0))))",
            )],
        ),
    );
    let want: std::collections::BTreeMap<&str, Vec<&str>> = [
        ("product:root/left/(h1 r1)", vec!["root/left/h1", "root/left/r1"]),
        ("root/left/h2", vec!["root/left/h2"]),
        ("product:root/right/(h1 r1)", vec!["root/right/h1", "root/right/r1"]),
        ("root/right/r2", vec!["root/right/r2"]),
        ("root/right/r3", vec!["root/right/r3"]),
    ]
    .into_iter()
    .collect();
    assert_eq!(products_by_id(&o), want);
    let _ = std::fs::remove_dir_all(&dir);

    let (o, dir) = open_written(
        "mounting",
        &with(
            &motor,
            &[(
                "design.ink",
                "(import \"std\")\n(import \"motor.ink\" as m)\n(assembly root\n  (instance h1 m.housing)\n  (instance h2 m.housing (at (move 100 0 0)))\n\
                 (instance r2 m.uniquely-named-rotor (frame-of h2 bolt))\n  (instance r1 m.uniquely-named-rotor (frame-of h1 bolt)))",
            )],
        ),
    );
    let want: std::collections::BTreeMap<&str, Vec<&str>> =
        [("product:root/(h1 r1)", vec!["root/h1", "root/r1"]), ("product:root/(h2 r2)", vec!["root/h2", "root/r2"])].into_iter().collect();
    assert_eq!(products_by_id(&o), want, "placed on {:?}", o.placed_on);
    let _ = std::fs::remove_dir_all(&dir);

    let (o, dir) = open_written(
        "overlap",
        &[
            ("set.json", r#"{"mpn": "SET"}"#),
            (
                "set.ink",
                "(import \"std\")\n(def spec (read-json \"set.json\"))\n(body housing (shape (box 10 10 10)))\n(body rotor (shape (box 5 5 5)))\n(body cover (shape (box 8 8 2)))\n\
                 (assembly motor (instance housing housing) (instance rotor rotor))\n(assembly covered (instance housing housing) (instance rotor rotor) (instance cover cover))",
            ),
            (
                "design.ink",
                "(import \"std\")\n(import \"set.ink\" as s)\n(assembly root\n  (instance h1 s.housing) (instance r1 s.rotor)\n  (instance h2 s.housing (at (move 100 0 0)))\n\
                 (instance r2 s.rotor (at (move 100 0 0)))\n  (instance cover s.cover (at (move 100 0 10))))",
            ),
        ],
    );
    let want: std::collections::BTreeMap<&str, Vec<&str>> =
        [("product:root/(h1 r1)", vec!["root/h1", "root/r1"]), ("product:root/(h2 r2 cover)", vec!["root/h2", "root/r2", "root/cover"])].into_iter().collect();
    assert_eq!(products_by_id(&o), want);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn product_ids_and_records_are_each_products_own() {
    let (alpha, beta) = (motor_files("alpha", "ALPHA"), motor_files("beta", "BETA"));
    let mut files = with(&alpha, &[]);
    files.extend(with(&beta, &[]));
    files.push((
        "design.ink",
        "(import \"std\")\n(import \"alpha.ink\" as a)\n(import \"beta.ink\" as b)\n(assembly root\n  (instance first+second a.housing)\n  (instance third a.uniquely-named-rotor)\n\
         (instance first b.housing (at (move 100 0 0)))\n  (instance second+third b.uniquely-named-rotor (at (move 100 0 10))))",
    ));
    let (o, dir) = open_written("collision", &files);
    let got = products_of(&o);
    let want = [
        ("root/first+second", Some(("product:root/(first+second third)", Some("ALPHA")))),
        ("root/third", Some(("product:root/(first+second third)", Some("ALPHA")))),
        ("root/first", Some(("product:root/(first second+third)", Some("BETA")))),
        ("root/second+third", Some(("product:root/(first second+third)", Some("BETA")))),
    ];
    assert_eq!(got, want.into_iter().collect());
    assert!(o.products.iter().flatten().all(|p| !o.labels.contains(&p.id)), "no product's id is a body's path");
    let _ = std::fs::remove_dir_all(&dir);

    let (o, dir) = open_written(
        "two-records",
        &[
            ("set.json", r#"{"mpn": "A"}"#),
            ("other.json", r#"{"mpn": "B"}"#),
            (
                "set.ink",
                "(import \"std\")\n(def a (read-json \"set.json\"))\n(def b (read-json \"other.json\"))\n\
                 (body a1 (shape (box 10 10 10)) (attr spec a))\n(body a2 (shape (box 5 5 5)) (attr spec a))\n\
                 (body b1 (shape (box 8 8 2)) (attr spec b))\n(body b2 (shape (box 4 4 2)) (attr spec b))\n\
                 (assembly one (instance a1 a1) (instance a2 a2))\n(assembly two (instance b1 b1) (instance b2 b2))",
            ),
            ("design.ink", "(import \"std\")\n(import \"set.ink\" as s)\n(assembly root (instance one s.one) (instance two s.two (at (move 100 0 0))))"),
        ],
    );
    let got = products_of(&o);
    let want = [
        ("root/one/a1", Some(("root/one", Some("A")))),
        ("root/one/a2", Some(("root/one", Some("A")))),
        ("root/two/b1", Some(("root/two", Some("B")))),
        ("root/two/b2", Some(("root/two", Some("B")))),
    ];
    assert_eq!(got, want.into_iter().collect());
    let _ = std::fs::remove_dir_all(&dir);

    let motor = motor_files("motor", "MOTOR");
    let (o, dir) = open_written(
        "user-config",
        &with(
            &motor,
            &[
                ("design.json", r#"{"name": "My garage build", "units": "mm", "motor-spacing": 100}"#),
                (
                    "design.ink",
                    "(import \"std\")\n(import \"motor.ink\" as m)\n(def config (read-json \"design.json\"))\n\
                     (assembly root (instance left m.root) (instance right m.root (at (move (get config \"motor-spacing\") 0 0))))",
                ),
            ],
        ),
    );
    let got: std::collections::BTreeMap<&str, Vec<&str>> = products_by_id(&o);
    let want: std::collections::BTreeMap<&str, Vec<&str>> =
        [("root/left", vec!["root/left/shell", "root/left/core"]), ("root/right", vec!["root/right/shell", "root/right/core"])].into_iter().collect();
    assert_eq!(got, want);
    assert!(o.products.iter().flatten().all(|p| p.catalog.mpn.as_deref() == Some("MOTOR")));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_product_says_which_of_its_bodies_are_not_drawn() {
    let (o, dir) = open_written(
        "undrawn",
        &[
            ("design.json", r#"{"mpn": "MOTOR"}"#),
            (
                "design.ink",
                "(import \"std\")\n(def spec (read-json \"design.json\"))\n(body shell (shape (box 10 10 10)) (attr density 1g/cm3))\n\
                 (body rotor (shape (box 5 5 5)) (attr density 1g/cm3))\n(body hidden (shape (max (box 4 4 4) (neg (box 20 20 20)))))\n\
                 (assembly root (instance shell shell) (instance rotor rotor (at (move 20 0 0))) (instance hidden hidden))",
            ),
        ],
    );
    assert_eq!(o.labels, ["root/shell", "root/rotor"]);
    assert_eq!(o.undrawn, ["root/hidden"]);
    assert_eq!((&o.said, &o.notes), (&vec!["Not shown: hidden (nothing of it to draw)".to_string()], &o.said));
    for p in &o.products {
        let p = p.as_ref().unwrap();
        assert_eq!((p.id.as_str(), p.undrawn.as_slice()), ("root", &["root/hidden".to_string()][..]));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

const DATUM_MOTOR: [(&str, &str); 2] = [
    (
        "motor.ink",
        "(import \"std\")\n(def spec (read-json \"motor.json\"))\n(body housing (shape (box 12 12 8)) (frame bolt (at)) (frame neighbor (at (move 100 0 0))))\n\
         (body uniquely-named-rotor (shape (cylinder-x 1.2 10)) (frame spindle (at)))\n\
         (assembly root (instance shell housing) (instance core uniquely-named-rotor (at (move 0 0 20))))",
    ),
    ("motor.json", r#"{"mpn": "MOTOR"}"#),
];

#[test]
fn a_housing_placed_by_another_keeps_its_own_rotor() {
    let shared = "(instance h1 m.housing)\n(instance h2 m.housing (frame-of h1 neighbor))\n\
                  (instance r2 m.uniquely-named-rotor (frame-of h2 bolt))\n(instance r1 m.uniquely-named-rotor (frame-of h1 bolt))";
    let chain = "(instance h1 m.housing)\n(instance r1 m.uniquely-named-rotor (frame-of h1 bolt))\n\
                 (instance h2 m.housing (frame-of r1 spindle))\n(instance r2 m.uniquely-named-rotor (frame-of h2 bolt))";
    for (name, placed) in [("shared-mount", shared), ("chain", chain)] {
        let design = format!("(import \"std\")\n(import \"motor.ink\" as m)\n(assembly root\n{placed})");
        let (o, dir) = open_written(name, &[DATUM_MOTOR[0], DATUM_MOTOR[1], ("design.ink", &design)]);
        let want: std::collections::BTreeMap<&str, Vec<&str>> =
            [("product:root/(h1 r1)", vec!["root/h1", "root/r1"]), ("product:root/(h2 r2)", vec!["root/h2", "root/r2"])].into_iter().collect();
        assert_eq!(products_by_id(&o), want, "{name}: placed on {:?}", o.placed_on);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_product_id_is_no_body_path_whatever_a_loop_names_it() {
    let (o, dir) = open_written(
        "shadow",
        &[
            DATUM_MOTOR[0],
            DATUM_MOTOR[1],
            (
                "design.ink",
                "(import \"std\")\n(import \"motor.ink\" as m)\n(body custom (shape (box 5 5 5)))\n(assembly root\n  (instance housing m.housing)\n\
                 (instance rotor m.uniquely-named-rotor (at (move 100 0 0)))\n  (instance housing+rotor custom (at (move 250 0 0)))\n\
                 (for id (vec \"(housing rotor)\") (instance $id custom (at (move 300 0 0)))))",
            ),
        ],
    );
    assert!(o.labels.iter().any(|l| l == "root/(housing rotor)"), "{:?}", o.labels);
    let products = products_by_id(&o);
    assert_eq!(products.len(), 1, "{products:?}");
    let (id, bodies) = products.iter().next().unwrap();
    assert_eq!(bodies, &["root/housing", "root/rotor"]);
    assert!(!o.labels.iter().any(|l| l == id), "{id} is a body's path too");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bodies_records_make_products_without_a_files_record() {
    let (o, dir) = open_written(
        "records-no-stem",
        &[
            ("a.json", r#"{"mpn": "A"}"#),
            ("b.json", r#"{"mpn": "B"}"#),
            (
                "set.ink",
                "(import \"std\")\n(def a (read-json \"a.json\"))\n(def b (read-json \"b.json\"))\n\
                 (body a1 (shape (box 10 10 10)) (attr spec a))\n(body a2 (shape (box 5 5 5)) (attr spec a))\n\
                 (body b1 (shape (box 8 8 2)) (attr spec b))\n(body b2 (shape (box 4 4 2)) (attr spec b))\n\
                 (assembly one (instance a1 a1) (instance a2 a2))\n(assembly two (instance b1 b1) (instance b2 b2))",
            ),
            ("design.ink", "(import \"std\")\n(import \"set.ink\" as s)\n(assembly root (instance one s.one) (instance two s.two (at (move 100 0 0))))"),
        ],
    );
    let want = [
        ("root/one/a1", Some(("root/one", Some("A")))),
        ("root/one/a2", Some(("root/one", Some("A")))),
        ("root/two/b1", Some(("root/two", Some("B")))),
        ("root/two/b2", Some(("root/two", Some("B")))),
    ];
    assert_eq!(products_of(&o), want.into_iter().collect());
    let _ = std::fs::remove_dir_all(&dir);

    let (o, dir) = open_written(
        "two-bearings",
        &[
            ("r.json", r#"{"mpn": "BRG"}"#),
            ("bearing.ink", "(import \"std\")\n(def r (read-json \"r.json\"))\n(body bearing (shape (box 10 10 4)) (attr spec r))"),
            ("design.ink", "(import \"std\")\n(import \"bearing.ink\" as b)\n(assembly root (instance b1 b.bearing) (instance b2 b.bearing (at (move 50 0 0))))"),
        ],
    );
    assert_eq!(o.products, [None, None]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_finish_is_read_from_its_attributes_and_shades_alone() {
    use ink_viewport::lit::looks::Finish;
    let o = exact(&fixture("finish.ink"));
    let brushed = Finish { grain: 1, axis: 1, steep: 150, glow: 0.0 };
    let glows = |glow| Finish { glow, ..Finish::default() };
    let blasted = Finish { grain: 3, axis: 2, steep: 110, glow: 0.0 };
    assert_eq!(o.finishes, [brushed, glows(2.5), glows(1.0), blasted, glows(2.5)], "a grain or glow written wrong leaves the other kept");
    let notes: Vec<&String> = o.notes.iter().filter(|n| n.starts_with("odd:") || n.starts_with("dim:")).collect();
    assert!(notes.len() == 2 && notes[0].starts_with("odd: grain \"knurled\"") && notes[1].starts_with("dim: glow is a "), "a note for each wrong one alone: {:?}", o.notes);
    assert_eq!(o.looks[0][3..], [1.0, 0.3, 0.0], "a finish leaves the look's numbers as they were");
    let (_, tables, _) = o.scene().unwrap();
    assert!(tables.grained());
    let word = |b: usize| tables.looks[tables.irec[b][1] as usize][6] as u32;
    assert_eq!([word(0), word(1), word(2), word(3)], [1 | 1 << 2 | 150 << 4, 160 << 12, 64 << 12, 3 | 2 << 2 | 110 << 4]);
    // A clear LED lens is drawn by the clear walls' pass (sheets.wgsl), which
    // reads its glow from the same word: lit.rs `a_clear_lens_glows_through_the_glass_pass`.
    assert_eq!((tables.irec[4][0], tables.looks[tables.irec[4][1] as usize][5], word(4)), (1, 0.9, 160 << 12), "the LED's lens is clear and glows");
}

#[test]
fn deforming_trapezoid_rope_bounds_stay_tight() {
    // Regression: a deforming rope driven by `trapezoid-position` over a 1.6 s span used to blow
    // up its interval Z bounds to [-12562, +16812] mm (29.4 m) when bounded over the undivided
    // time span, zooming the viewport camera ~50 m away.
    let src = r#"(import "std")
(t-span 0 1.6s)
(def TRAVEL 914.4)
(def RP (roller-chain-r 6.35 22))
(def MM-PER-MDEG (/ (* (/ pi 180) RP) 16))
(def FULL-MDEG (/ TRAVEL MM-PER-MDEG))
(def MOVE-DEG (trapezoid-position t 120000deg/s2 33000deg/s (* FULL-MDEG 1deg)))
(def S1 (* (/ MOVE-DEG 1deg) MM-PER-MDEG))
(def ZP (+ 88.9 S1 1222.4))
(def ZC (+ 88.9 31.75 (* 2 S1) 228.6))
(body rope
  (shape (min (rope-span (vec -265 -17 80) (vec -265 -17 ZP) 3)
              (rope-span (vec -265 17 ZC) (vec -265 17 ZP) 3)
              (max (move (rotate-y (torus-z 17 3) 90) -265 0 ZP) (- ZP z)))))
(assembly root (instance r rope))
"#;
    let (o, dir) = open_written("trapezoid-rope-bounds", &[("design.ink", src)]);
    let b = o.dump.bodies[0];
    // Physical envelope: X in [-268, -262], Y in [-20, 20], Z in [77, 2246].
    assert!(b.lo[2] <= 77.0 && b.hi[2] >= 2245.0, "must enclose full physical Z travel: lo={:?} hi={:?}", b.lo, b.hi);
    assert!(b.lo[2] >= 40.0 && b.hi[2] <= 2320.0, "must not suffer full-span interval blow-up: lo={:?} hi={:?}", b.lo, b.hi);
    assert!(b.hi[0] - b.lo[0] < 80.0 && b.hi[1] - b.lo[1] < 120.0, "XY bounds must stay tight: lo={:?} hi={:?}", b.lo, b.hi);
    assert!(o.dump.lo[2] >= 40.0 && o.dump.hi[2] <= 2320.0, "scene bounds must match tight body envelope: lo={:?} hi={:?}", o.dump.lo, o.dump.hi);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_chain_and_a_cable_drive_open_moving_and_are_interpreted() {
    // One (drive ...) each (std.ink, drives): a #25 chain of 48 links on two sprockets, every link drawn and
    // circulating, and a tendon from a drum over an idler square to it down to a weight. Each is one deforming
    // body drawn from its own formula: bounded tightly over the motion, and small enough to interpret.
    let chain = r#"(import "std")
(t-span 0 2s)
(fn wheel (n) (subtract (extrude-z (roller-sprocket-2d ANSI-25 n) -1.397 1.397) (cylinder-z 3 10)))
(body s16 (shape (wheel 16)) (attr density 7.85g/cm3))
(body s32 (shape (wheel 32)) (attr density 7.85g/cm3))
(def c (roller-chain-center-distance ANSI-25 16 32 48))
(assembly (stage (a 0))
  (instance motor s16 (at) (turn z (* (/ 180 pi) a)))
  (instance driven s32 (at (move c 0 0)))
  (drive chain (chain ANSI-25) (sprocket motor 16) (sprocket driven 32) (links 48) (advance (* a (sync-pitch-r 6.35 16)))))
(assembly root (instance stage (stage (* 3 (/ t 1s)))))
"#;
    let cable = r#"(import "std")
(t-span 0 1s)
(body drum (shape (subtract (cylinder-z 9 6) (cylinder-z 2.5 10))) (attr density 2.7g/cm3))
(body wheel (shape (subtract (cylinder-z 8 4) (cylinder-z 1.5 10))) (attr density 2.7g/cm3))
(body block (shape (box 10 10 4)) (attr density 2.7g/cm3))
(def rd 9.3) (def ri 8.3)
(assembly (arm (a 0))
  (instance drum drum (at) (turn z a))
  (instance idler wheel (at (rot-x 90) (move 60 (neg rd) (neg ri))))
  (instance weight block (at (move (+ 60 ri) (neg rd) -80)) (slide z (neg (* rd (/ pi 180) a))))
  (drive tendon (cable 0.6 wire-rope-7x19) (anchor drum (vec 0 9 0)) (capstan drum 9) (sheave idler -8) (anchor weight (vec 0 0 2))
    (attr density 7.85g/cm3)))
(assembly root (instance arm (arm (* 90 (/ t 1s)))))
"#;
    // (the member's label, the box its motion stays in, the least it must span)
    let cases = [
        ("drive-chain", chain, "chain", [[-45.0, -60.0, -20.0], [135.0, 60.0, 20.0]], [[-18.0, -30.0, -3.0], [105.0, 30.0, 3.0]]),
        ("drive-cable", cable, "tendon", [[-30.0, -30.0, -110.0], [90.0, 30.0, 25.0]], [[-8.0, -9.0, -75.0], [68.0, 8.0, 0.0]]),
    ];
    for (name, src, member, within, spans) in cases {
        let (o, dir) = open_written(name, &[("design.ink", src)]);
        let k = o.labels.iter().position(|l| l.ends_with(member)).unwrap_or_else(|| panic!("{name}: no {member} among {:?}", o.labels));
        let b = o.dump.bodies[k];
        for i in 0..3 {
            assert!(b.lo[i] >= within[0][i] && b.hi[i] <= within[1][i], "{name}: its bounds over the motion stay near it: lo={:?} hi={:?}", b.lo, b.hi);
            assert!(b.lo[i] <= spans[0][i] && b.hi[i] >= spans[1][i], "{name}: its bounds hold all of it: lo={:?} hi={:?}", b.lo, b.hi);
        }
        assert!(o.motion.is_some() && o.undrawn.is_empty(), "{name}: it moves and is drawn: {:?}", o.undrawn);
        let (s, _, _) = o.scene().unwrap();
        assert!(s.interp.is_ok(), "{name}: {:?}", s.interp);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
