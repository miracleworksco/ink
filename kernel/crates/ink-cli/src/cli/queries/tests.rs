use super::budget::{READ_WORK, Refine, Rescue, TRIANGLE_WORK, VIEW_TRIANGLES, afford, cost_warnings, ladder, view_floor, work};
use super::mesh::{MeshHow, Meshed, Quality, mesh_items};
use super::mesh_output::blank;
use super::{SEEN, cmd_distance, make_meshes, paint_tapes, plan_meshes, tape_of};
use crate::{Args, CliView, Mesh, ModelView, Path, Tape, V3, json, mesh};
use rayon::prelude::*;
use std::sync::Arc;

const WORK_TOLERANCE: f64 = 1.4;

/// Counted on one Zen 5 thread, test build; refresh with scripts/view-budget-calibrate.sh.
const VIEW_CORPUS: [(&str, &str, &str, f64, f64); 5] = [
    ("block", "(subtract (box 40 30 20) (cylinder-z 5 30))", "", 0.5, 4.3324e9),
    ("sweep", "(sweep (rounded-rect-2d 6 3 0.8) (helix-points 15 10 1 30) (vec 0 0 1))", "", 0.5, 3.4740e10),
    ("gyroid", "(lattice-fill (box 20 20 20) (gyroid 10) 1)", "", 0.5, 1.3449e10),
    ("thread", "(max (thread-iso 8 1.25) (box 10 10 16))", "", 0.1, 2.0380e10),
    ("painted", "(sphere 15)", "(attr color (vec (clamp (/ (+ x 15) 30) 0 1) 0.5 0.5))", 0.3, 9.2696e9),
];

/// Many points read together, on tapes cut to where they lie, read what each reads alone.
#[test]
fn points_read_together_read_what_they_read_alone() {
    let holes: String = (0..64).map(|i| format!(" (move (cylinder-z 1 9) {} {} 0)", i % 8 * 4, i / 8 * 4)).collect();
    let doc = ink::load_str(&format!("(import \"std\")\n(body b (shape (subtract (box 70 70 3){holes})))"), "plate", Path::new(".")).unwrap();
    let ctx = doc.ctx(&[], 0.0).unwrap();
    let mut s = ModelView::new(doc, ctx);
    let it = s.doc.items("b").unwrap().remove(0);
    let (lo, hi, _) = s.item_bounds(&it).unwrap();
    let tape = tape_of(&mut s, &it, lo, hi, 0.5);
    // On faces, in the middle of holes and on the ties between them, as well as anywhere.
    let pts: Vec<V3> = (0..900).map(|i| [(i % 30) as f64 - 1.0, (i / 30) as f64 - 1.0, [1.5, 0.0, 0.3][i % 3]]).collect();
    let bits = |r: &(Vec<f64>, Option<ink::interval::I>)| (r.0.iter().map(|v| v.to_bits()).collect::<Vec<_>>(), r.1.map(|b| (b.lo.to_bits(), b.hi.to_bits())));
    let together = super::spatial::point_reads(&tape, &s.ctx, &pts, &[]);
    for (p, r) in pts.iter().zip(&together) {
        assert_eq!(bits(r), bits(&super::spatial::point_reads(&tape, &s.ctx, &[*p], &[])[0]), "{p:?}");
    }
}

fn corpus_mesh(shape: &str, attr: &str, h: f64, count: bool) -> (ink::seen::Viewed, Option<counted::Cost>) {
    let doc = ink::load_str(&format!("(import \"std\")\n(body b (shape {shape}) {attr})"), "work", Path::new(".")).unwrap();
    let ctx = doc.ctx(&[], 0.0).unwrap();
    let mut s = ModelView::new(doc, ctx);
    let it = s.doc.items("b").unwrap().remove(0);
    let (lo, hi, _) = s.item_bounds(&it).unwrap();
    let (tape, paint) = (tape_of(&mut s, &it, lo, hi, h), paint_tapes(&s, &it.attrs));
    let how = ink::seen::How {
        res: h,
        limit: mesh::Limit { bricks: usize::MAX, search: mesh::Limit::samples_for(1e6) },
        tol: None,
        tol_per_res: SEEN.tol_per_res,
        bend: None,
        export: false,
    };
    let make = || ink::seen::make(&tape, &paint, &s.ctx, lo, hi, how);
    match count {
        true => counted::instructions(make).map_or_else(|| (make(), None), |(v, c)| (v, Some(c))),
        false => (make(), None),
    }
}

#[test]
fn the_view_budget_charges_what_meshes_count() {
    let off: Vec<(&str, f64)> =
        VIEW_CORPUS.par_iter().map(|&(name, shape, attr, h, counted)| (name, counted / (TRIANGLE_WORK * work(&corpus_mesh(shape, attr, h, false).0)))).collect();
    assert!(off.iter().all(|o| o.1 < WORK_TOLERANCE && o.1 > 1.0 / WORK_TOLERANCE), "counted over charged: {off:?}");
}

#[test]
fn distance_to_a_body_with_no_inside_ends() {
    let src = "(import \"std\")
(body base (shape (box 10 10 2)))
(body flat (shape (move 0 0 5 (box 4 4 1))))
(assembly root (instance base base) (instance flat flat))";
    let doc = ink::load_str(src, "distance", Path::new(".")).unwrap();
    let ctx = doc.ctx(&[], 0.0).unwrap();
    let mut s = ModelView::new(doc, ctx);
    let args = Args::parse(&["distance", "unused.ink", "--a", "root/flat", "--b", "root/base"].map(str::to_string));
    let Err(e) = cmd_distance(&mut s, &args) else { panic!("a distance to no material") };
    assert!(e.message.contains("empty"), "{e:?}");
}

#[test]
fn a_view_floor_coarsens_the_finest_meshes_first_within_the_budget() {
    let mut parts = vec![(2e5, 0.6, 1.0), (1.8e5, 0.55, 1.0)];
    parts.extend((0..30).map(|k| (2e5 * (0.05 + 0.002 * k as f64).powi(2), 0.05 + 0.002 * k as f64, 1.0)));
    let sampled = |f: f64| parts.iter().map(|&(c, h, _)| c / h.max(f).powi(2)).sum::<f64>();
    assert!(sampled(0.0) > VIEW_TRIANGLES);
    let f = view_floor(&parts);
    assert!(sampled(f) <= VIEW_TRIANGLES && sampled(0.99 * f) > VIEW_TRIANGLES, "the least floor within it: {f}");
    assert!(f > 0.11 && f < 0.55, "small parts coarsened, the big ones not made finer: {f}");
    assert!(parts.iter().map(|&(c, h, _)| c / ladder(h.max(f)).powi(2)).sum::<f64>() <= VIEW_TRIANGLES);
    assert_eq!(view_floor(&parts[..3]), 0.0, "a few parts keep their own res");
    let small: Vec<(f64, f64, f64)> = (0..60).map(|k| (2e5 * (0.05 + 0.002 * k as f64).powi(2), 0.05 + 0.002 * k as f64, 1.0)).collect();
    let with = |p: (f64, f64, f64)| [small.clone(), vec![p]].concat();
    let n = 42.0f64;
    let flipbook = view_floor(&with((n * 1e6, 0.1, n)));
    let copies = view_floor(&with((n.cbrt() * 1e6, 0.1, 1.0)));
    assert!((flipbook / copies - 1.0).abs() < 1e-6, "{flipbook} {copies}");
    assert!(flipbook < 0.6 * view_floor(&with((n * 1e6, 0.1, 1.0))), "{flipbook}");
}

#[test]
fn a_mesh_that_alone_brings_the_others_coarser_is_named_on_the_ladder() {
    let small = vec![(2e4, 0.1, 1.0); 10];
    let all = [small.clone(), vec![(42.0 * 1e5, 0.1 * 42f64.sqrt(), 42.0)]].concat();
    let warned = |parts: &[(f64, f64, f64)]| {
        let floor = view_floor(parts);
        let boxes: Vec<(V3, V3, f64, Option<f64>)> = parts.iter().map(|p| ([0.0; 3], [100.0, 10.0, 10.0], ladder(p.1.max(floor * p.2.cbrt())), None)).collect();
        let made: Vec<(f64, f64)> = parts.iter().zip(&boxes).map(|(p, b)| (b.2, p.0 / (b.2 * b.2))).collect();
        cost_warnings(parts, &[], floor, &boxes, &made, |j| format!("'p{j}'"))
    };
    let w = warned(&all);
    assert!(w.len() == 1 && w[0].starts_with("'p10': its 41 frames at res 1.681792831 over 100.0 mm") && w[0].ends_with("up to res 0.5 (without it, res 0.2973017788)"), "{w:?}");
    assert!(warned(&small).is_empty());
    for (h, want) in [(0.25, 0.25), (0.2, 0.21022410381342863), (0.42, 0.42044820762685725), (0.43, 0.5), (1.0, 1.0), (1.19, std::f64::consts::SQRT_2), (0.0568, 0.0625)] {
        assert!((ladder(h) - want).abs() < 1e-12 && ladder(h) >= h * (1.0 - 1e-9), "{h}: {}", ladder(h));
    }
    assert_eq!(ladder(ladder(0.3)), ladder(0.3), "a rung is its own");
    assert_eq!(ladder(ladder(0.3) / 2.0), ladder(0.3) / 2.0, "half a rung is a rung");
}

fn refine(job: usize, cost: f64, blank: bool) -> Refine {
    Refine { job, res: 1.0, cost, drawn: 100.0, blank, rescued: false, cap: f64::INFINITY }
}

#[test]
fn a_blank_mesh_is_refined_past_a_spent_budget_within_one_more() {
    let jobs = |c: &[Refine]| c.iter().map(|r| (r.job, r.rescued)).collect::<Vec<_>>();
    let (mut room, mut rescue) = (-3e6, Rescue::new(1e6));
    let candidates = vec![refine(0, 7e5, true), refine(1, 10.0, false), refine(2, 4e5, true), refine(3, 2e6, true)];
    let chosen = afford(candidates, &mut room, &mut rescue);
    // The budget spent: only blank meshes, cheapest first, until the one more is spent.
    assert_eq!(jobs(&chosen), [(2, true)], "{chosen:?}");
    assert_eq!((room, rescue.left), (-3e6, 6e5));
    // Alone, it may sample all the rescue had: its cost and what is left.
    assert_eq!(chosen[0].cap, 1e6);
    let (mut room, mut rescue) = (5e5, Rescue::new(1e6));
    let chosen = afford(vec![refine(0, 5e5, true), refine(1, 10.0, false), refine(2, 4e5, true), refine(4, 3e5, true)], &mut room, &mut rescue);
    // With room, the room pays first; a blank mesh it cannot pay draws on the one more, and the
    // rescued meshes' caps share what the rescue had.
    assert_eq!(jobs(&chosen), [(1, false), (4, false), (2, true), (0, true)], "{chosen:?}");
    assert_eq!((room, rescue.left), (5e5 - 10.0 - 3e5, 1e5));
    let caps: f64 = chosen.iter().filter(|r| r.rescued).map(|r| r.cap).sum();
    assert!(chosen[0].cap.is_infinite() && (caps - 1e6).abs() < 1e-6, "{chosen:?}");
    // A prediction of nothing, negative, or non-finite is rejected whether paid from room or rescue.
    let mut pos_room = 1e6;
    let chosen = afford(vec![refine(0, 0.0, true), refine(1, f64::NAN, true), refine(2, -1.0, false), refine(3, f64::INFINITY, true)], &mut pos_room, &mut Rescue::new(1e6));
    assert!(chosen.is_empty() && pos_room == 1e6, "{chosen:?} room={pos_room}");
    let chosen = afford(vec![refine(0, 0.0, true), refine(1, f64::NAN, true), refine(2, -1.0, true), refine(3, f64::INFINITY, true)], &mut -10.0, &mut Rescue::new(1e6));
    assert!(chosen.is_empty(), "{chosen:?}");
}

#[test]
fn a_blank_mesh_retried_spends_what_its_meshes_did_not_what_was_predicted() {
    let mut rescue = Rescue::new(1e6);
    let mut caps = Vec::new();
    // A sheet still blank each pass, predicted at 1e5 and costing 4e5: after three, no rescue is left to pay.
    loop {
        let chosen = afford(vec![refine(0, 1e5, true)], &mut -1.0, &mut rescue);
        let Some(r) = chosen.first() else { break };
        caps.push(r.cap);
        rescue.settle(r, 4e5);
        assert!(caps.len() < 10, "{rescue:?}");
    }
    // Each pass may sample what the rescue has; the last, the 2e5 left, which its mesh is held to.
    assert_eq!(caps, [1e6, 6e5, 2e5]);
    assert_eq!((rescue.spent, rescue.left), (1.2e6, -2e5));
}

/// A 1.55 mm sheet as wide as a PC case's roof, coarser than its thickness at the view's first res, in
/// an assembly whose other meshes spend the view's budget first (Build F's vented roof drew nothing).
#[test]
fn a_thin_plate_is_drawn_though_the_rest_of_the_view_spent_its_budget() {
    // Bodies apart, each its own mesh: each spends about 1e5 of the budget, whatever its size.
    let balls: String = (0..4).map(|k| format!("(body ball{k} (shape (sphere {})))\n", 15 + k)).collect();
    let spheres: String = (0..4).map(|k| format!("(instance s{k} ball{k} (at (move {} 0 300)))", 40 * k)).collect();
    let src = format!(
        "(import \"std\")
(body plate (shape (extrude-z (rect-2d 333 338) 0 1.55)))
{balls}(assembly root (instance roof plate (at (move 0 0 216))) {spheres})"
    );
    let doc = ink::load_str(&src, "thin", Path::new(".")).unwrap();
    let ctx = doc.ctx(&[], 0.0).unwrap();
    let mut s = ModelView::new(doc, ctx);
    let a = Args::parse(&["render", "thin.ink"].map(str::to_string));
    let items = s.items(&a).unwrap();
    let budget = 4e5;
    let (meshed, made) = mesh_items(&mut s, &a, &items, MeshHow { budget, by_area: false, finest: 0.0, ..SEEN }).unwrap();
    let made = made.unwrap();
    let roof = meshed.iter().find(|m| m.label == "root/roof").unwrap();
    // The first meshes spend the budget; the plate's finer mesh is paid from the one more, within it.
    assert!(made.first > budget, "the spheres spend the budget: {}", made.first);
    assert!(made.rescued > 0.0 && made.rescued <= budget && made.spent == made.first + made.rescued, "{} {} {}", made.first, made.rescued, made.spent);
    assert!(!roof.mesh.tris.is_empty() && roof.quality.res < 1.55, "res {} drew {} triangles", roof.quality.res, roof.mesh.tris.len());
}

/// A picture alone seeks what its meshes missed only until that can change none of them: with less budget, some
/// are left unsought and a sheet too thin for its res is still drawn; with more, a tube's thin walls are too.
#[test]
fn a_picture_alone_draws_the_triangles_of_a_view_that_seeks_all_it_missed() {
    // Re-runs itself without the cache: what one view kept there, the other would not make.
    if std::env::var_os("INK_NO_CACHE").is_none() {
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "cli::queries::tests::a_picture_alone_draws_the_triangles_of_a_view_that_seeks_all_it_missed"])
            .env("INK_NO_CACHE", "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&result.stdout);
        assert!(result.status.success() && stdout.contains("1 passed"), "{stdout}{}", String::from_utf8_lossy(&result.stderr));
        return;
    }
    let pins: String = (0..4).map(|k| format!("(body pin{k} (shape (cylinder-z {} 9)))\n", 2 + k)).collect();
    let placed: String = (0..4).map(|k| format!("(instance p{k} pin{k} (at (move {} 60 0)))", 20 * k)).collect();
    let src = format!(
        "(import \"std\")
(body plate (shape (extrude-z (rect-2d 120 118) 0 .5)))
(body tube (shape (subtract (box 20 10 60) (box 19.6 9.6 70))))
{pins}(assembly root (instance roof plate (at (move 0 0 150))) (instance t tube) {placed})"
    );
    let a = Args::parse(&["render", "thin.ink"].map(str::to_string));
    let drawn = |budget: f64, picture: bool| {
        let doc = ink::load_str(&src, "thin", Path::new(".")).unwrap();
        let ctx = doc.ctx(&[], 0.0).unwrap();
        let mut s = ModelView::new(doc, ctx);
        let items = s.items(&a).unwrap();
        mesh_items(&mut s, &a, &items, MeshHow { budget, by_area: false, finest: 0.0, picture, ..SEEN }).unwrap().0
    };
    let [less, more] = [3.9e5, 9e5].map(|budget| {
        let (all, alone) = (drawn(budget, false), drawn(budget, true));
        for (x, y) in all.iter().zip(&alone) {
            let same = x.quality.res == y.quality.res && x.mesh.verts == y.mesh.verts && x.mesh.tris == y.mesh.tris && x.normals == y.normals;
            assert!(same && !y.mesh.tris.is_empty(), "{} at budget {budget}: res {} and {}", x.label, x.quality.res, y.quality.res);
        }
        alone
    });
    let unsought = |m: &[Meshed]| m.iter().filter(|m| m.quality.unresolved.unsought).count();
    assert!((1..4).contains(&unsought(&less)), "{} left unsought", unsought(&less));
    assert!(more[1].quality.res < less[1].quality.res, "the tube's res {} and {}", less[1].quality.res, more[1].quality.res);
}

#[test]
fn a_blank_mesh_says_how_thin_and_a_res_the_cli_takes_that_draws_it() {
    let blank_at = |thinnest: f64, res: f64, more: usize| {
        let unresolved = mesh::Unresolved { thinnest, ..Default::default() };
        let quality = Arc::new(Quality { res, tol: 0.0, uniform_triangles: 0, moved: 0.0, deviation: None, unresolved, bounds: ([0.0; 3], [333.0, 338.0, 1.55]) });
        let mesh = Arc::new(Mesh { verts: Vec::new(), tris: Vec::new() });
        let m = Meshed {
            label: "root/roof".into(),
            mesh,
            colors: Default::default(),
            normals: Default::default(),
            paint_at: Default::default(),
            paint: Default::default(),
            quality,
            place: None,
            off: 0.0,
            stl: None,
        };
        blank(&m, more)
    };
    let h = 1.681792830507429;
    let w = blank_at(1.55, h, 7);
    assert!(
        w.starts_with("'root/roof' (+ 7 more instances): not drawn: its mesh at res 1.68")
            && w.contains("1.55 across at the thinnest, thinner than res;")
            && w.ends_with("--target root/roof --res 0.775 draws it"),
        "{w}"
    );
    // Not thinner than res, said so; `t / 2 = 1` is still finer than res `1.68`.
    let w = blank_at(2.0, h, 0);
    assert!(w.starts_with("'root/roof': not drawn") && w.contains("across at the thinnest;") && w.ends_with("--res 1 draws it"), "{w}");
    // Never rounds above `t / 2`.
    let w = blank_at(1.5499999999999, h, 0);
    assert!(w.ends_with("--res 0.774 draws it"), "{w}");
    // Finer than --res takes across 338 mm (0.0169): no --res promised.
    let w = blank_at(0.01, h, 0);
    assert!(w.contains("needs res 0.005 or finer, more than the 20000 cells across its 338 mm") && !w.contains("--res 0"), "{w}");
    let w = blank_at(5e-324, h, 0);
    assert!(w.contains("more than the 20000 cells") && !w.contains("--target"), "{w}");
    assert!(blank_at(0.0, h, 0).contains("It is empty, or thinner than res everywhere"));
    assert!(blank_at(f64::INFINITY, h, 1).starts_with("'root/roof' (+ 1 more instance): its mesh at res 1.68"));
}

use crate::cli::counted;

#[test]
#[ignore = "a calibration's, run by hand"]
fn calibrate_view_work() {
    assert!(std::env::var_os("INK_NO_CACHE").is_some(), "meshes from the cache cost nothing");
    let none = "this system does not let a process count its instructions";
    let mut fit: Vec<(String, f64, f64, f64)> = Vec::new();
    let mut row = |name: String, v: &ink::seen::Viewed, c: counted::Cost| {
        let u = &v.unresolved;
        fit.push((name, v.uniform_triangles as f64, (u.sampled + u.read + v.field_work + v.paint_work) as f64, c.instructions as f64));
    };
    for (name, shape, attr, h, _) in VIEW_CORPUS {
        let (v, c) = counted::on_one_thread(|| corpus_mesh(shape, attr, h, true));
        let c = c.expect(none);
        println!("        ({name:?}, {shape:?}, {attr:?}, {h:?}, {:.4e}),", c.instructions as f64);
        row(name.to_string(), &v, c);
    }
    let models = std::env::var("INK_WORK_MODELS").unwrap_or_default();
    for path in models.split(':').filter(|p| !p.is_empty()) {
        let meshes: Vec<(String, ink::seen::Viewed, counted::Cost)> = counted::on_one_thread(|| {
            let doc = ink::load_file(Path::new(path)).unwrap();
            let ctx = doc.ctx(&[], 0.0).unwrap();
            let mut s = ModelView::new(doc, ctx);
            s.path = Some(path.into());
            let a = Args::parse(&["mesh", path].map(str::to_string));
            let items = s.items(&a).unwrap();
            let plan = plan_meshes(&mut s, &a, &items, &SEEN).unwrap();
            let fields: Vec<Arc<Tape>> = plan.jobs.iter().map(|(it, _)| Arc::new(Tape::new(&s.doc.g, it.shape))).collect();
            let boxes = plan.boxes.clone();
            let (_, surfaces) = counted::instructions(|| fields.iter().zip(&boxes).map(|(t, b)| ink::seen::surface(t, &s.ctx, b.0, b.1)).sum::<f64>()).expect(none);
            let ((_, budget), all) = counted::instructions(|| make_meshes(&mut s, &a, plan, &SEEN).unwrap()).unwrap();
            let budget = budget.unwrap();
            let instructions = all.instructions - surfaces.instructions;
            println!(
                "{}",
                json!({"model": path, "instructions": instructions, "spent": budget.spent, "per_triangle": instructions as f64 / budget.spent, "meshes": budget.boxes.len()})
            );
            let plan = plan_meshes(&mut s, &a, &items, &SEEN).unwrap();
            let mut meshes = Vec::new();
            for (j, (it, _)) in plan.jobs.iter().enumerate() {
                let (lo, hi, h, bend) = budget.boxes[j];
                let planned = budget.parts[j].0 / (h * h);
                let limit = mesh::Limit { bricks: mesh::Limit::bricks_for(SEEN.budget), search: mesh::Limit::samples_for(planned.min(SEEN.budget)) };
                let how = ink::seen::How { res: h, limit, tol: None, tol_per_res: SEEN.tol_per_res, bend, export: false };
                let (tape, paint) = (tape_of(&mut s, it, lo, hi, h), paint_tapes(&s, &it.attrs));
                let (v, c) = counted::instructions(|| ink::seen::make(&tape, &paint, &s.ctx, lo, hi, how)).unwrap();
                let u = &v.unresolved;
                let line = json!({"instructions": c.instructions, "cycles": c.cycles, "seconds": c.seconds, "work": work(&v), "uniform_triangles": v.uniform_triangles, "triangles": v.tris.len(),
                    "sampled": u.sampled, "read": u.read, "field_work": v.field_work, "paint_work": v.paint_work, "model": path, "mesh": it.label});
                println!("{line}");
                meshes.push((format!("{path} {}", it.label), v, c));
            }
            meshes
        });
        for (name, v, c) in meshes {
            row(name, &v, c);
        }
    }
    let (mut m, mut y) = ([[0.0; 2]; 2], [0.0; 2]);
    for &(_, t, r, i) in &fit {
        let x = [t / i, r / i];
        for j in 0..2 {
            y[j] += x[j];
            for k in 0..2 {
                m[j][k] += x[j] * x[k];
            }
        }
    }
    let det = m[0][0] * m[1][1] - m[0][1] * m[1][0];
    let (a, b) = ((y[0] * m[1][1] - y[1] * m[0][1]) / det, (m[0][0] * y[1] - m[1][0] * y[0]) / det);
    println!("fitted: TRIANGLE_WORK {a:.4e}, READ_WORK {b:.3} (in use: {TRIANGLE_WORK:.4e}, {READ_WORK})");
    for (name, t, r, i) in &fit {
        println!("counted over predicted at the fit {:.3}, as in use {:.3}: {name}", i / (a * t + b * r), i / (TRIANGLE_WORK * t + READ_WORK * r));
    }
}

/// Bodies placed every way a target is: turned, by a param, mirrored, in a sub-assembly, painted
/// by position, and one left where it is written.
const PLACED: &str = "(import \"std\") (param a 30)
(body plate (shape (subtract (box 40 30 4) (cylinder-z 3 10))) (attr color (vec (clamp (/ (+ x 20) 40) 0 1) 0.4 0.2)))
(body peg (shape (cylinder-z 2 12)))
(body loose (shape (move (sphere 5) 60 0 0)))
(assembly pair (instance p peg (at (move 5 0 0))) (instance q peg (at (move -5 0 0))))
(assembly root
  (instance base plate)
  (instance turned plate (at (rot-z 30) (move 0 0 20)))
  (instance slid peg (at (move a 0 0)))
  (instance mirrored plate (at (mirror-x)))
  (instance both pair (at (move 0 40 0)))
  (instance free loose))";

fn unique_salt() -> f64 {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let mix = (nanos as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (std::process::id() as u64);
    ((mix % 1_000_000) + 1) as f64 * 1e-6
}

fn placed(eps: f64) -> (ModelView, Vec<ink::lang::Item>) {
    // Unique geometry salt inside `ink::cache::trial` ensures cold-cache evaluation across
    // thread counts (no disk reads from prior runs, no disk writes between runs).
    let src = PLACED
        .replace("(box 40 30 4)", &format!("(box {} 30 4)", 40.0 + eps))
        .replace("(cylinder-z 2 12)", &format!("(cylinder-z {} 12)", 2.0 + eps))
        .replace("(sphere 5)", &format!("(sphere {})", 5.0 + eps));
    let doc = ink::load_str(&src, "placed", Path::new(".")).unwrap();
    let ctx = doc.ctx(&[], 0.0).unwrap();
    let mut s = ModelView::new(doc, ctx);
    let items = s.doc.items("root").unwrap();
    (s, items)
}

type Asked = Vec<(Option<(V3, V3, f64)>, Option<(V3, V3, f64)>, bool, Option<V3>)>;

/// What a command asks of each target one by one: its bounds, checked and not, whether it is whole, where a rigid placement puts its origin.
fn asked(s: &mut ModelView, items: &[ink::lang::Item]) -> Asked {
    items
        .iter()
        .map(|it| {
            let (checked, whole) = s.item_bounds_checked(it).unwrap();
            (s.item_bounds(it), checked, whole, s.rigid(it, &[]).map(|(_, rg)| rg.apply([0.0; 3])))
        })
        .collect()
}

#[test]
fn bounds_found_at_once_are_those_found_one_by_one() {
    let eps = unique_salt();
    ink::cache::trial(|| {
        let (mut one, items) = placed(eps);
        let alone = asked(&mut one, &items);
        assert!(alone.iter().all(|a| a.0.is_some() && a.2), "every target bounded: {alone:?}");
        let (mut all, _) = placed(eps);
        super::bound_all(&mut all, &items);
        assert_eq!(asked(&mut all, &items), alone);
        let (mut backward, _) = placed(eps);
        let reversed: Vec<_> = items.iter().rev().cloned().collect();
        super::bound_all(&mut backward, &reversed);
        assert_eq!(asked(&mut backward, &items), alone, "in any order");
        let mut expected_misses = None;
        for threads in [1, 7] {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
            let found = pool.install(|| {
                let (mut s, items) = placed(eps);
                super::bound_all(&mut s, &items);
                asked(&mut s, &items)
            });
            // `PLACED` has 3 unique bodies (each needs 1 reach + 1 bounds = 6 cold computations).
            // Any disk cache hit drops this pool's cumulative cold-computation count below 6 / baseline.
            let misses: usize = pool.broadcast(|_| ink::cache::here().0).into_iter().sum();
            let baseline = *expected_misses.get_or_insert(misses);
            assert!(misses >= 6 && misses == baseline, "on {threads} threads: misses={misses}, expected={baseline}");
            assert_eq!(found, alone, "on {threads} threads");
        }
    });
}

#[test]
fn meshes_and_their_colours_are_the_same_on_any_number_of_threads() {
    use std::sync::atomic::Ordering;
    let eps = unique_salt();
    ink::cache::trial(|| {
        let a = Args::parse(&["render", "placed.ink"].map(str::to_string));
        let made = |threads: usize, prefetch: bool| {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
            let made_before = ink::seen::MADE.load(Ordering::Relaxed);
            let out = pool.install(|| {
                let (mut s, items) = placed(eps);
                if prefetch {
                    super::bound_all(&mut s, &items);
                    // Measured before `mesh_items` so surface/mesh calls cannot mask cached bounds.
                    let bound_misses: usize = rayon::broadcast(|_| ink::cache::here().0).into_iter().sum();
                    assert_eq!(bound_misses, 6, "prefetch on {threads} threads must compute all 3 reaches + 3 bounds cold");
                }
                let meshed = mesh_items(&mut s, &a, &items, SEEN).unwrap().0;
                meshed.iter().map(|m| (m.label.clone(), m.world().verts, m.mesh.tris.clone(), (*m.colors).clone(), (*m.paint_at).clone())).collect::<Vec<_>>()
            });
            let misses: usize = pool.broadcast(|_| ink::cache::here().0).into_iter().sum();
            let meshes_made = ink::seen::MADE.load(Ordering::Relaxed) - made_before;
            (out, misses, meshes_made)
        };
        // Serial baseline (1 thread, no prefetch) vs parallel render path (8 threads + `bound_all`).
        // 3 unique bodies need >= 3 reaches + 3 bounds + 3 meshes = 9 cold computations.
        let (one, misses_one, made_one) = made(1, false);
        assert!(misses_one >= 9 && made_one >= 3, "1-thread baseline must compute cold: misses={misses_one} meshes_made={made_one}");
        assert_eq!(one.len(), 7);
        assert!(one.iter().all(|m| !m.2.is_empty()), "every target drawn");
        let shades = |m: &(String, Vec<V3>, Vec<[u32; 3]>, Vec<[f32; 3]>, Vec<V3>)| m.3.iter().map(|c| c[0].to_bits()).collect::<std::collections::BTreeSet<_>>().len();
        assert!(one.iter().filter(|m| m.0.contains("base") || m.0.contains("turned")).all(|m| shades(m) > 2), "the plate is painted by position");
        let (eight, misses_eight, made_eight) = made(8, true);
        assert!(misses_eight == misses_one && made_eight >= 3, "8-thread prefetch run must compute cold: misses={misses_eight}/{misses_one} meshes_made={made_eight}");
        assert_eq!(eight, one);
    });
}

#[test]
fn prefetch_skips_refused_and_unbounded_paths() {
    let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    let r = 5.0 + unique_salt();
    let load = |src: &str, t: f64| {
        let doc = ink::load_str(src, "skip-test", Path::new(".")).unwrap();
        let ctx = doc.ctx(&[], t).unwrap();
        ModelView::new(doc, ctx)
    };
    ink::cache::trial(|| {
        pool.install(|| {
            // 1. Unbounded first target in mesh planning & cut rendering must not box later targets.
            // A trial still reads the disk. Salt the half-space too, or another test
            // asking about x can warm its reach between the two calls.
            let half = format!("(import \"std\") (body inf (shape (- x {r})))");
            let one_inf = format!("{half} (assembly root (instance a inf))");
            let two_targets = format!("{half} (body ball (shape (sphere {r}))) (assembly root (instance a inf) (instance b ball (at (move 20 0 0))))");
            let mesh_misses = |src: &str| {
                let mut s = load(src, 0.0);
                let items = s.doc.items("root").unwrap();
                let a = Args::parse(&["export", "m.ink"].map(str::to_string));
                let before = ink::cache::here().0;
                let err = super::mesh::plan_meshes(&mut s, &a, &items, &SEEN).err().expect("unbounded target must fail");
                assert!(err.message.contains("not proven bounded"), "{err:?}");
                ink::cache::here().0 - before
            };
            assert_eq!(mesh_misses(&two_targets), mesh_misses(&one_inf), "plan_meshes must not box targets after an unbounded first target");

            let cut_misses = |src: &str| {
                let mut s = load(src, 0.0);
                let a = Args::parse(&["render", "m.ink", "--cut", "z=0"].map(str::to_string));
                let before = ink::cache::here().0;
                let err = super::render::cmd_render(&mut s, &a).expect_err("cut on unbounded target must fail");
                assert!(err.message.contains("not proven bounded"), "{err:?}");
                ink::cache::here().0 - before
            };
            assert_eq!(cut_misses(&two_targets), cut_misses(&one_inf), "cut_items must not box targets after an unbounded first target");

            // 1b. A body far from its local origin whose placement loses local-bounds eligibility
            // at `body.rs:104` (`moved > RIGID * max_extent`) while its placed field is outside
            // the window must still fail before boxing later targets.
            let far_one = "(import \"std\") (body far (shape (move (sphere 10) 400 0 0))) (assembly root (instance a far (at (rot-z 30) (move 1e20 0 0))))";
            let far_two = format!(
                "(import \"std\") (body far (shape (move (sphere 10) 400 0 0))) (body ball (shape (sphere {r}))) \
                 (assembly root (instance a far (at (rot-z 30) (move 1e20 0 0))) (instance b ball (at (move 20 0 0))))"
            );
            let perturb = |s: &mut ModelView, items: &mut [ink::lang::Item]| {
                let xf = &mut items[0].instance.as_mut().unwrap().1;
                let c = s.doc.scalar(xf.r[0][0], &s.ctx);
                xf.r[0][0] = s.doc.g.constant(c + 1e-6);
            };
            let mut probe = load(far_one, 0.0);
            let mut probe_items = probe.doc.items("root").unwrap();
            perturb(&mut probe, &mut probe_items);
            let probe_f = probe.doc.placed_field(&probe_items[0]);
            assert!(probe.local(&probe_items[0]).is_none(), "perturbed far placement must fall back from local bounds");
            assert!(!probe.reach(probe_f).whole, "placed field straddling the 1 m window must be unproven");
            let far_mesh_misses = |src: &str| {
                let mut s = load(src, 0.0);
                let mut items = s.doc.items("root").unwrap();
                perturb(&mut s, &mut items);
                let a = Args::parse(&["export", "m.ink"].map(str::to_string));
                let before = ink::cache::here().0;
                let err = super::mesh::plan_meshes(&mut s, &a, &items, &SEEN).err().expect("local-fallback target must fail");
                assert!(err.message.contains("not proven bounded"), "{err:?}");
                ink::cache::here().0 - before
            };
            let far_cut_misses = |src: &str| {
                let mut s = load(src, 0.0);
                let mut items = s.doc.items("root").unwrap();
                perturb(&mut s, &mut items);
                let before = ink::cache::here().0;
                let err = super::render::cut_items(&mut s, &mut items, "z=0", [1.0, 1.0, 1.0]).err().expect("cut on local-fallback target must fail");
                assert!(err.message.contains("not proven bounded"), "{err:?}");
                ink::cache::here().0 - before
            };
            assert_eq!(far_mesh_misses(&far_two), far_mesh_misses(far_one), "plan_meshes must stop on local-fallback refusal before boxing later targets");
            assert_eq!(far_cut_misses(&far_two), far_cut_misses(far_one), "cut_items must stop on local-fallback refusal before boxing later targets");

            // 2. Mass with an invalid named density fails before evaluating any geometry reach/bounds.
            let ball_src = format!("(import \"std\") (body ball (shape (sphere {r}))) (assembly root (instance b ball))");
            let mut s = load(&ball_src, 0.0);
            let a = Args::parse(&["mass", "m.ink", "--density", "missing_attr"].map(str::to_string));
            let before = ink::cache::here().0;
            assert!(super::mass::cmd_mass(&mut s, &a).is_err(), "missing named density must fail");
            assert_eq!(ink::cache::here().0 - before, 0, "cmd_mass must fail density validation before boxing geometry");

            // 3. Single-instance interfere fails before evaluating any geometry bounds.
            let mut s = load(&ball_src, 0.0);
            let a = Args::parse(&["interfere", "m.ink"].map(str::to_string));
            let before = ink::cache::here().0;
            assert!(crate::cli::claims::cmd_interfere(&mut s, &a).is_err(), "single-instance interfere must fail");
            assert_eq!(ink::cache::here().0 - before, 0, "cmd_interfere must reject single-instance target before boxing");

            // 4. Discontinuous speed input must be excluded from interfere prefetch even at a fixed moment.
            let speed_src = "(import \"std\") (t-span 0 1s)
                (def speed (diff (select (- (/ t 1s) 0.53125) 0 10) t))
                (body cube (shape (box 2 2 2)))
                (assembly root
                  (instance a cube (at (move (max speed 1) 0 0)))
                  (instance b cube (at (move 10 0 0)))
                  (instance c cube (at (move 1 0 0))))";
            let mut s = load(speed_src, 0.53125);
            let all = s.doc.items("root").unwrap();
            let labels = |s: &mut ModelView| crate::cli::claims::interfere_prefetch_items(s, &all).into_iter().map(|it| it.label).collect::<Vec<_>>();
            assert_eq!(labels(&mut s), vec!["root/b", "root/c"], "discontinuous-speed instance must not be prefetched at a fixed moment");
            s.motion = Some((0.0, 1.0));
            assert_eq!(labels(&mut s), vec!["root/b", "root/c"], "discontinuous-speed instance must not be prefetched over motion");
        });
    });
}
