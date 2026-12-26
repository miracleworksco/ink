use super::store::steps_lipschitz;
use super::tree::Built;
use super::*;
use crate::ink_open::program::{Node, Program};
use crate::scene::{self, Dump};

type Within = ([f64; 3], [f64; 3]);

/// Each shape's body, to be fitted.
fn bodies(shapes: &[&str], within: Option<Within>) -> Vec<Source> {
    let mut src = String::from("(import \"std\")\n");
    for (k, shape) in shapes.iter().enumerate() {
        src += &format!("(body b{k} (shape {shape}))\n");
    }
    src += "(assembly root";
    for k in 0..shapes.len() {
        src += &format!(" (instance b{k} b{k} (at (move {} 0 0)))", 40 * k);
    }
    src += ")\n";
    let mut doc = ink::load_str(&src, "cut.ink", std::path::Path::new(".")).unwrap();
    let (items, _) = crate::ink_open::items(&mut doc).unwrap();
    let ctx = doc.ctx(&[], 0.0).unwrap();
    items
        .iter()
        .map(|it| {
            let tape = std::sync::Arc::new(ink::tape::Tape::new(&doc.g, it.shape));
            let reach = ink::lang::reach_of(&tape, doc.domain(), &ctx);
            let (lo, hi) = within.unwrap_or_else(|| {
                let (lo, hi, _) = ink::query::bounds_quick(&tape, &ctx, reach.lo, reach.hi).unwrap();
                (lo.map(|v| v - 0.1), hi.map(|v| v + 0.1))
            });
            Source { steps: std::sync::Arc::new(lowered(&tape, &ctx)), lo, hi }
        })
        .collect()
}

fn fit(b: &Source, s: f64, o: &Options) -> Stored {
    fit_body(b, s, o, &Late::new(None), &Memo::default()).unwrap()
}

/// A shape's body and its fit.
fn made(shape: &str, s: f64, o: &Options) -> (Source, Stored) {
    let b = bodies(&[shape], None).pop().unwrap();
    let f = fit(&b, s, o);
    (b, f)
}

/// The tree a box is drawn by, as it is stored: none for one refused.
fn tree_of(d: &Dump, c: &scene::Cell) -> Option<Built> {
    let p = &d.programs[c.program as usize];
    let quad = |q: i32| if q < 0 { [0.0; 10] } else { d.quads[q as usize].c };
    let atoms = d.atom_idx[p.qoffset as usize..][..p.qcount as usize].iter().map(|&a| {
        let a = &d.atoms[a as usize];
        algebra::Form { p: quad(a.p), q: quad(a.q), k: a.k }
    });
    (p.closed == 3).then(|| Built { state: 1, why: 0, atoms: atoms.collect(), ops: d.ops[p.offset as usize..][..p.count as usize].to_vec() })
}

/// How many points of the box are told, and how many of them on the wrong side of its tree by over `tol`.
fn dense(b: &Source, c: &scene::Cell, t: &Built, tol: f64) -> (usize, usize) {
    let (lo, hi) = (c.lo, c.hi);
    let pts: Vec<[f64; 3]> = (0..729).map(|i| std::array::from_fn(|a| lo[a] as f64 + (hi[a] - lo[a]) as f64 * ((i / [1, 9, 81][a]) % 9) as f64 / 8.0)).collect();
    let (mut n, mut bad) = (0, 0);
    for ch in pts.chunks(27) {
        let p: [[f64; 3]; 27] = std::array::from_fn(|q| ch[q]);
        let v = algebra::values_at(&b.steps, &p);
        for q in 0..27 {
            if v[q].is_nan() || v[q].abs() <= tol {
                continue;
            }
            n += 1;
            bad += (tree::run(&t.ops, &t.atoms, p[q]) != (v[q] < 0.0)) as usize;
        }
    }
    (n, bad)
}

fn longest(c: &scene::Cell) -> f32 {
    (0..3).map(|a| c.hi[a] - c.lo[a]).fold(0.0, f32::max)
}

fn within(a: &scene::Cell, b: &scene::Cell) -> bool {
    (0..3).all(|k| a.lo[k] >= b.lo[k] && a.hi[k] <= b.hi[k])
}

/// Points where the body's formula changes sign, found on lines across its box: a thousand or two.
fn on_surface(b: &Source) -> Vec<[f64; 3]> {
    let value = |p: [f64; 3]| algebra::values_at(&b.steps, &[p; 27])[0];
    const LINES: usize = 23;
    const ALONG: usize = 81;
    let mut out = Vec::new();
    for n in 0..3 * LINES * LINES {
        let (axis, i, j) = (n / (LINES * LINES), n / LINES % LINES, n % LINES);
        let at = |t: f64| -> [f64; 3] {
            let mut u = [0.0; 3];
            (u[axis], u[(axis + 1) % 3], u[(axis + 2) % 3]) = (t, (i as f64 + 0.37) / LINES as f64, (j as f64 + 0.61) / LINES as f64);
            std::array::from_fn(|a| b.lo[a] + u[a] * (b.hi[a] - b.lo[a]))
        };
        let v: Vec<f64> = (0..ALONG).step_by(27).flat_map(|k| algebra::values_at(&b.steps, &std::array::from_fn(|q| at((k + q) as f64 / (ALONG - 1) as f64)))).collect();
        for k in 1..ALONG {
            if (v[k - 1] < 0.0) != (v[k] < 0.0) {
                let (mut lo, mut hi) = ((k - 1) as f64 / (ALONG - 1) as f64, k as f64 / (ALONG - 1) as f64);
                for _ in 0..30 {
                    let mid = 0.5 * (lo + hi);
                    if (value(at(mid)) < 0.0) == (v[k - 1] < 0.0) { lo = mid } else { hi = mid }
                }
                out.push(at(lo));
            }
        }
    }
    out
}

/// Every box fitted is right at 729 points, and every box a fit cell by cell (`cells`) has is in one
/// of them: how many are above the cell, and how many are fitted.
fn check(b: &Source, f: &Stored, cells: &Stored, s: f64, o: &Options) -> (usize, usize) {
    let tol = o.tol * s;
    let (mut above, mut fitted) = (0, 0);
    for c in &f.store.cells {
        let t = tree_of(&f.store, c);
        if longest(c) > s as f32 {
            above += 1;
            assert!(t.as_ref().is_some_and(|t| t.atoms.len() <= o.surfaces), "a box above the cell of more than {} surfaces", o.surfaces);
        }
        if let Some(t) = t {
            let (n, bad) = dense(b, c, &t, tol);
            assert_eq!(bad, 0, "a box [{:?}, {:?}] wrong at {bad} of {n} points", c.lo, c.hi);
            fitted += 1;
        }
    }
    for c in &cells.store.cells {
        assert!(f.store.cells.iter().any(|x| within(c, x)), "the surface in [{:?}, {:?}] lost", c.lo, c.hi);
    }
    // (Two fits drop a box by the same bounds: that the surface is kept is for the formula to say.)
    let seen = on_surface(b);
    for p in &seen {
        for (what, f) in [("the fit", f), ("the fit by cells", cells)] {
            assert!(f.store.cells.iter().any(|c| (0..3).all(|a| p[a] >= c.lo[a] as f64 - 1e-4 && p[a] <= c.hi[a] as f64 + 1e-4)), "{what} has no box at {p:?}, on the surface");
        }
    }
    assert!(seen.len() > 100, "{} points of the surface found", seen.len());
    (above, fitted)
}

fn by_cell(o: &Options) -> Options {
    Options { levels: 0, ..*o }
}

fn same(a: &Dump, b: &Dump) -> bool {
    let bytes = |d: &Dump| {
        [
            bytemuck::cast_slice::<_, u8>(&d.cells).to_vec(),
            bytemuck::cast_slice(&d.programs).to_vec(),
            bytemuck::cast_slice(&d.quads).to_vec(),
            bytemuck::cast_slice(&d.atoms).to_vec(),
            bytemuck::cast_slice(&d.atom_idx).to_vec(),
            d.ops.clone(),
            bytemuck::cast_slice(&d.bodies).to_vec(),
        ]
    };
    bytes(a) == bytes(b)
}

#[test]
fn flat_boxes_stop_above_the_cell() {
    let (s, o) = (0.25, Options::default());
    for shape in ["(box 6 8 10)", "(rotate-z (box 12 3 5) 17)"] {
        let (b, f) = made(shape, s, &o);
        let cells = fit(&b, s, &by_cell(&o));
        assert!(cells.store.cells.iter().all(|c| longest(c) <= s as f32));
        let (above, _) = check(&b, &f, &cells, s, &o);
        let four = f.store.cells.iter().filter(|p| (0..3).all(|a| p.hi[a] - p.lo[a] > 2.0 * s as f32)).count();
        assert!(four * 2 > above && f.cells * 4 < cells.cells, "{shape}: {four} of {above} fitted four cells a side, {} boxes for {} cells", f.cells, cells.cells);
    }
}

#[test]
fn a_pointed_countersink_keeps_the_metal_around_its_tip() {
    for off in [0.0, 0.25] {
        let shape = format!("(subtract (extrude-z (circle-2d 30) 0 4) (- (len2 (- x {off}) y) z))");
        let b = bodies(&[&shape], None).pop().unwrap();
        let t = tree::TreeBuilder::new(&b.steps, [off - 0.1, -0.1, -0.2], [off + 0.1, 0.1, 0.2], 1e-3).build(&mut Default::default());
        assert_eq!(t.state, 1, "axis at {off}");
        for z in [-0.02, 0.02, 0.08] {
            assert_eq!(tree::run(&t.ops, &t.atoms, [off as f64 + 0.05, 0.0, z]), 0.0 < z && z < 0.05);
        }
    }
}

#[test]
fn curved_boxes_cut_to_the_cell() {
    let (s, o) = (0.5, Options::default());
    let (b, f) = made("(torus-z 10 0.6)", s, &o);
    let (above, fitted) = check(&b, &f, &fit(&b, s, &by_cell(&o)), s, &o);
    assert!((f.cells - above) * 4 > f.cells && fitted > above, "{above} fitted above, of {} boxes and cells", f.cells);
}

/// Two walls worked out two ways, alike but for rounding, meeting in std's way of a rounding: which
/// is the farther out is nowhere sure, and nothing hangs on it. (A printer's joint was left with
/// 217,000 refused boxes, most by such pairs; 72,000 since they are told.)
#[test]
fn walls_that_differ_by_rounding_alone_are_fitted() {
    let (s, o) = (0.5, Options::default());
    let round = "(let ((u (+ (- (len3 x y z) 8) 1)) (v (- (sqrt (+ (* z z) (+ (* y y) (* x x)))) 7))) (- (+ (len2 (max u 0) (max v 0)) (min (max u v) 0)) 1))";
    let (b, f) = made(round, s, &o);
    check(&b, &f, &fit(&b, s, &by_cell(&o)), s, &o);
    assert!(f.refused * 20 < f.cells, "{} of {} boxes refused", f.refused, f.cells);
}

/// A rounding worked out through a quotient, a clamp and a root of its own, as a ball rolled into a
/// leaning corner is: smooth as it comes out, so fitted, and near the formula at every point.
#[test]
fn a_smooth_rounding_is_fitted_however_it_is_worked_out() {
    let (s, o) = (0.5, Options::default());
    let c = "(clamp (/ (+ 3 (* 0.02 x)) 12) -0.95 0.95)";
    let roll = format!(
        "(let ((c {c}) (u (+ (- x 6) 2)) (v (+ (- (+ (* 0.25 x) (* 0.968 y)) 5) 2)))
           (max (select (max (- (* c v) u) (- (* c u) v) (neg u) (neg v)) (- (sqrt (max 0 (/ (- (+ (square u) (square v)) (* 2 c u v)) (- 1 (square c))))) 2) (max (- u 2) (- v 2)))
             (- -6 x) (- -6 y) (- (abs z) 3)))"
    );
    let (b, f) = made(&roll, s, &o);
    check(&b, &f, &fit(&b, s, &by_cell(&o)), s, &o);
    assert!(f.refused * 10 < f.boxes, "{} of {} boxes refused", f.refused, f.boxes);
}

/// A fitted surface faces where the formula's does, not only lies where it does: a polished part
/// shows its normals.
#[test]
fn a_fitted_rounding_faces_as_its_formula_does() {
    let (s, o) = (0.5, Options::default());
    let edge = "(extrude-z-round (rounded-rect-2d 12 8 2) -3 3 1)";
    let (b, f) = made(edge, s, &o);
    let (mut n, mut worst) = (0, 0.0f64);
    for p in &f.store.cells {
        let Some(t) = tree_of(&f.store, p).filter(|t| t.atoms.len() == 1) else { continue };
        for k in 0..27usize {
            let at: [f64; 3] = std::array::from_fn(|a| p.lo[a] as f64 + (p.hi[a] - p.lo[a]) as f64 * ((k / [1, 3, 9][a] % 3) as f64 * 0.4 + 0.1));
            let value = |d: [f64; 3]| algebra::values_at(&b.steps, &[std::array::from_fn(|a| at[a] + d[a]); 27])[0];
            if value([0.0; 3]).abs() > 0.02 {
                continue;
            }
            let unit = |g: [f64; 3]| g.map(|v| v / g.iter().map(|v| v * v).sum::<f64>().sqrt());
            let step = |a: usize, h: f64| std::array::from_fn(|k| if k == a { h } else { 0.0 });
            let own = unit(std::array::from_fn(|a| value(step(a, 1e-5)) - value(step(a, -1e-5))));
            let fit = unit(algebra::gradient(&t.atoms[0], at));
            (n, worst) = (n + 1, worst.max((0..3).map(|a| (own[a] - fit[a]).powi(2)).sum::<f64>().sqrt()));
        }
    }
    // (4 are of the jets' trees, whose normals are right at a point; judged by place alone, 9.)
    assert!(n > 500 && worst < 5.0 * boxes::LEAN, "a normal {worst:.4} radians out, of {n}");
}

/// What stands in for a body not fitted yet: every box has a surface to draw, none is left to the
/// formula, and it is near the body's own.
#[test]
fn a_stand_in_leaves_nothing_to_its_formula() {
    let (s, wave) = (1.0, "(max (- z (* 0.8 (sin x) (sin y))) (- -4 z) (rect-2d 20 20))");
    let o = Options { rough: true, cuts: 0, tol: 0.02, least: 0.02, ..Options::default() };
    let (b, f) = made(wave, s, &o);
    assert_eq!(f.refused, 0);
    assert!(f.boxes > 400 && f.store.cells.iter().all(|c| f.store.programs[c.program as usize].closed == 3), "{} boxes", f.boxes);
    let (mut n, mut off) = (0, 0);
    for p in &f.store.cells {
        let t = tree_of(&f.store, p).unwrap();
        for k in 0..27usize {
            let at: [f64; 3] = std::array::from_fn(|a| p.lo[a] as f64 + (p.hi[a] - p.lo[a]) as f64 * ((k / [1, 3, 9][a] % 3) as f64 * 0.4 + 0.1));
            let v = algebra::values_at(&b.steps, &[at; 27])[0];
            n += 1;
            off += (v.abs() > 0.15 * s && tree::run(&t.ops, &t.atoms, at) != (v < 0.0)) as usize;
        }
    }
    assert!(off * 200 < n, "{off} of {n} points on the wrong side by over a seventh of a cell");
}

/// std's repeats (a floor, clamped along a row; of an atan2 about an axis) are fitted a
/// box at a time as the copies there (repeat.rs): exactly, above the cell, in about
/// the boxes of the copies written out. (A ring of 12 took 31,524 cells before, each
/// fitted from samples: its atan2, sine and cosine are no plane or quadric.)
#[test]
fn a_repeat_is_fitted_as_its_copies_written_out() {
    let (s, o) = (0.5, Options::default());
    let post = "(extrude-z-chamfer-ends (rect-2d 0.64 0.64) -3 8.5 0.19 0.19)";
    let row = |way: &str| format!("(move ({way}-linear {post} 20 2.54 0 0) -24.13 0 0)");
    let holes = |way: &str| format!("(subtract (cylinder-z 40 6) ({way}-polar (move (cylinder-z 2.6 20) 30 0 0) 12))");
    // (Teeth on a rim: the rim crosses every seam, a tooth's flanks none.)
    let teeth = |way: &str| format!("(min (subtract (cylinder-z 27 2) (cylinder-z 20 4)) ({way}-polar (move (box 6 3 2) 28 0 0) 9))");
    for (what, repeat, copies) in [("a row", row("repeat"), row("pattern")), ("holes", holes("repeat"), holes("pattern")), ("teeth", teeth("repeat"), teeth("pattern"))] {
        let ((b, f), (_, c)) = (made(&repeat, s, &o), made(&copies, s, &o));
        let (above, _) = check(&b, &f, &fit(&b, s, &by_cell(&o)), s, &o);
        assert!(f.refused == 0 && f.boxes * 4 <= c.boxes * 5 + 16, "{what}: {} boxes ({} refused) for {} of its copies written out", f.boxes, f.refused, c.boxes);
        assert!(what == "a row" || above * 10 >= f.cells * 9, "{what}: {above} of {} boxes fitted above the cell", f.cells);
    }
}

/// A refused box's slope is made where it is stored, over a thread's scratch: the formula's own
/// bound, to the bit.
#[test]
fn a_cells_slope_is_its_formulas_to_the_bit() {
    let (mut seen, w) = (0, &mut tree::Table::default());
    for shape in ["(torus-z 10 0.6)", "(min (sphere 4) (move (box 4 4 4) 2.5 0 0))", "(repeat-polar (move (cylinder-z 2.6 20) 30 0 0) 12)"] {
        let (b, f) = made(shape, 0.5, &Options::default());
        for c in f.store.cells.iter().step_by(7) {
            // (The whole's, and as the box has it: what a cell is stored with.)
            let own = match w.shortened(&b.steps, &[(c.lo, c.hi)], 1) {
                [Some((own, true)), ..] => own,
                _ => b.steps.to_vec(),
            };
            let (lo, hi) = (c.lo.map(f64::from), c.hi.map(f64::from));
            for s in [&b.steps[..], &own] {
                let p = Program { code: s.iter().map(|x| Node { op: x.op, a: x.a as usize, b: x.b as usize, c: x.c as usize, v: x.v }).collect() };
                assert_eq!(steps_lipschitz(s, lo, hi).to_bits(), p.lipschitz(lo, hi).to_bits(), "{shape}: [{lo:?}, {hi:?}]");
                seen += 1;
            }
            let stored = if own.iter().any(|x| x.op == 14) { continue } else { super::store::cell_slope(&own, None, c.lo, c.hi) };
            assert_eq!(stored, steps_lipschitz(&own, lo, hi) as f32, "{shape}: [{lo:?}, {hi:?}]");
        }
    }
    assert!(seen > 100, "{seen} boxes compared");
}

/// `f` on a thread pool of its own. A cut splits its first box on the pool, and on the shared one
/// that half can wait behind other tests' work for seconds before it sees it is late: the tests
/// that time how soon a cut stops time the cut, not that queue.
fn alone<T: Send>(threads: usize, f: impl FnOnce() -> T + Send) -> T {
    rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap().install(f)
}

fn stopped(b: &Source, s: f64, late: &Late) -> bool {
    fit_body(b, s, &Options::default(), late, &Memo::default()).is_none()
}

#[test]
fn a_late_cut_stops_above_the_cell() {
    let ball = &bodies(&["(sphere 10)"], None)[0];
    let at = std::time::Instant::now();
    let late = Late::new(Some(at + std::time::Duration::from_millis(50)));
    assert!(alone(0, || stopped(ball, 1.0 / 512.0, &late)));
    assert!(at.elapsed().as_secs_f64() < 10.0, "stopped after {:?}", at.elapsed());
    assert!(stopped(ball, 0.25, &Late::new(Some(at))));
}

#[test]
fn a_thin_wall_or_hollow_is_kept_above_the_cell() {
    let g = "(exp (* -64 (* (- x 1) (- x 1))))";
    let block = "(max (slab-x 0.5 3.5) (slab-y 0.5 3.5) (slab-z 0.5 3.5))";
    let (s, o) = (1.0, Options::default());
    let all = Some(([0.0; 3], [4.0; 3]));
    for (what, shape, wrong) in [("wall", format!("(max (- 0.1 {g}) {block})"), 2), ("hollow", format!("(max (- {g} 0.1) {block})"), 1)] {
        let b = bodies(&[&shape], all).pop().unwrap();
        let whole = boxes::fit_whole(&b.steps, [0.0; 3], [4.0; 3], o.tol * s, &mut tree::Table::default());
        assert_eq!(whole.state, wrong, "{what}: the box tried whole is no longer wrong, and this test no longer tests anything");
        check(&b, &fit(&b, s, &o), &fit(&b, s, &by_cell(&o)), s, &o);
    }
}

#[test]
fn a_cancel_stops_a_cut_above_the_cell() {
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let late = Late::new(None).or_cancelled(Some(&cancel));
    let two = bodies(&["(sphere 10)", "(box 6 8 10)"], None);
    let at = std::time::Instant::now();
    std::thread::scope(|sc| {
        sc.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        assert!(alone(0, || stopped(&two[0], 1.0 / 512.0, &late)));
    });
    assert!(at.elapsed().as_secs_f64() < 10.0, "stopped after {:?}", at.elapsed());
    assert!(streamed(&two[1..], 0.25, &Options::default(), &late).iter().all(Option::is_none));
}

/// The bodies through `fit_each`, in order: none where it stopped before it stored one.
fn streamed(bodies: &[Source], s: f64, o: &Options, late: &Late) -> Vec<Option<Stored>> {
    let (at, memo) = (std::sync::atomic::AtomicUsize::new(0), Memo::default());
    let next = || Some(at.fetch_add(1, std::sync::atomic::Ordering::Relaxed)).filter(|&k| k < bodies.len());
    let made = std::sync::Mutex::new((0..bodies.len()).map(|_| None).collect::<Vec<_>>());
    fit_each(bodies.len(), &next, &|k| fit_body(&bodies[k], s, o, late, &memo), o, late, &|k, f| made.lock().unwrap()[k] = Some(f));
    made.into_inner().unwrap()
}

/// However many threads share it out, and beside whatever other bodies, a body is stored the same.
#[test]
fn a_body_is_stored_the_same_however_it_is_shared_out() {
    let all = bodies(&["(sphere 10)", "(min (torus-z 12 3) (box 6 8 10))", "(box 6 8 10)", "(torus-z 2.5 0.15)", "(repeat-polar (move (cylinder-z 2.6 20) 30 0 0) 12)"], None);
    for (levels, s) in [(0, 0.25), (2, 0.125)] {
        let o = Options { levels, ..Options::default() };
        let one: Vec<Stored> = all.iter().map(|b| alone(1, || fit(b, s, &o))).collect();
        assert!(one.iter().filter(|f| f.boxes > 8192).count() >= 2, "bodies of several runs: {:?}", one.iter().map(|f| f.boxes).collect::<Vec<_>>());
        let many = alone(8, || all.iter().map(|b| Some(fit(b, s, &o))).collect::<Vec<_>>());
        for (how, made) in [("many threads", many), ("together", streamed(&all, s, &o, &Late::new(None)))] {
            for (k, (m, one)) in made.into_iter().zip(&one).enumerate() {
                let m = m.expect("fitted");
                assert_eq!((m.cells, m.boxes, m.refused), (one.cells, one.boxes, one.refused));
                assert!(same(&m.store, &one.store), "body {k} stored otherwise by {how} (levels {levels})");
            }
        }
    }
    let late = Late::new(Some(std::time::Instant::now()));
    assert!(streamed(&all, 0.25, &Options::default(), &late).iter().all(Option::is_none));
}

#[test]
fn a_fit_ends_without_waiting_on_the_other_threads() {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(2).build().unwrap();
        let met = std::sync::Barrier::new(2);
        let waiting = std::sync::atomic::AtomicBool::new(false);
        pool.install(|| {
            rayon::join(
                || {
                    let memo = Memo::default();
                    drop(memo.tables.lend());
                    while !waiting.load(std::sync::atomic::Ordering::Acquire) {
                        std::thread::yield_now();
                    }
                    drop(memo);
                    met.wait();
                },
                || {
                    waiting.store(true, std::sync::atomic::Ordering::Release);
                    met.wait();
                },
            )
        });
        tx.send(()).unwrap();
    });
    rx.recv_timeout(std::time::Duration::from_secs(30)).expect("dropping a Memo waited on a thread that waited on it");
}

/// A formula's size says nothing of its surface: one scaled to where a square of it is no float at all
/// is cut alike.
#[test]
fn a_formula_of_tiny_values_keeps_its_surface() {
    let boxes = |k: f64| {
        let s = |op: u8, a: u32, b: u32, v: f64| Step { op, a, b, c: 0, v };
        let steps = vec![s(1, 0, 0, 0.0), s(0, 0, 0, 1.0), s(16, 0, 1, 0.0), s(8, 2, 0, 0.0), s(0, 0, 0, 0.01), s(16, 3, 4, 0.0), s(0, 0, 0, k), s(17, 5, 6, 0.0)];
        fit(&Source { steps: std::sync::Arc::new(steps), lo: [0.9, 0.0, 0.0], hi: [2.9, 2.0, 2.0] }, 0.5, &Options::default()).boxes
    };
    assert!(boxes(1.0) > 0);
    assert_eq!([1e-100, 1e-170, 1e-200].map(boxes), [boxes(1.0); 3]);
}
