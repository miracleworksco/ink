use super::store::{Item, Store, cell_slope, steps_lipschitz};
use super::stream::fit_and_store;
use super::*;
use crate::ink_open::program::{Node, Program};
use crate::scene::{self, Dump};
use ink_core::hash::MixHash;
use std::borrow::Cow;
use std::collections::HashMap;

const RUN: usize = 8192;

impl BodyIn {
    fn fit(&self, c: usize, o: &Options, t: &mut tree::Table) -> Cow<'_, [Part]> {
        if let Some(p) = self.fitted.get(c) {
            return Cow::Borrowed(std::slice::from_ref(p));
        }
        let cell = &self.cells[c];
        Cow::Owned(boxes::fit_cell(&self.programs[cell.program as usize], cell.lo, cell.hi, o, t))
    }
}

struct Run<'a> {
    items: Vec<Item<'a>>,
    cells: Vec<scene::Cell>,
}

fn gather<'a>(b: &BodyIn, cells: &[InCell], parts: &'a [impl AsRef<[Part]>]) -> Run<'a> {
    let mut r = Run { items: Vec::new(), cells: Vec::with_capacity(cells.len()) };
    let mut at: HashMap<Item, u32, MixHash> = HashMap::default();
    for (cell, parts) in cells.iter().zip(parts) {
        let mut slope = None;
        for part in parts.as_ref() {
            let item = match part.built.state {
                2 => continue,
                0 => Item::Refused,
                _ => Item::Tree(&part.built),
            };
            let program = *at.entry(item).or_insert_with(|| {
                r.items.push(item);
                r.items.len() as u32 - 1
            });
            // (Only a refused box is marched, by its slope: scene.rs.)
            let lipschitz = if part.built.state == 0 { *slope.get_or_insert_with(|| cell_slope(b, cell)) } else { 0.0 };
            r.cells.push(scene::Cell { lo: part.lo, hi: part.hi, program, lipschitz });
        }
    }
    r
}

/// A body stored whole, its fit given: what streaming it must store.
fn store_body(b: &BodyIn, fit: &BodyFit) -> Dump {
    use rayon::prelude::*;
    use std::hash::BuildHasher;
    assert_eq!(fit.parts.len(), b.cells.len(), "{}: a fit of another body", b.name);
    let runs: Vec<Run> = b.cells.par_chunks(RUN).zip(fit.parts.par_chunks(RUN)).map(|(cells, parts)| gather(b, cells, parts)).collect();
    let mut store = Store::new(b);
    let maps: Vec<Vec<u32>> = runs.iter().map(|r| store.number(r.items.iter().map(|&it| (it, MixHash::default().hash_one(it))))).collect();
    store.cells = runs.par_iter().zip(&maps).flat_map_iter(|(r, map)| r.cells.iter().map(|c| scene::Cell { program: map[c.program as usize], ..*c })).collect();
    store.finish()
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

fn cut(shapes: &[&str], s: f64, o: &Options, late: Option<&Late>) -> Vec<Option<BodyIn>> {
    cut_within(shapes, None, s, o, late)
}

fn cut_within(shapes: &[&str], within: Option<([f64; 3], [f64; 3])>, s: f64, o: &Options, late: Option<&Late>) -> Vec<Option<BodyIn>> {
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
            body_until(&it.label, &tape, &ctx, lo, hi, s, o, late, &Memo::default())
        })
        .collect()
}

fn dense(b: &BodyIn, part: &Part, tol: f64) -> (usize, usize) {
    let (lo, hi) = (part.lo, part.hi);
    let pts: Vec<[f64; 3]> = (0..729).map(|i| std::array::from_fn(|a| lo[a] as f64 + (hi[a] - lo[a]) as f64 * ((i / [1, 9, 81][a]) % 9) as f64 / 8.0)).collect();
    let (mut n, mut bad) = (0, 0);
    for ch in pts.chunks(27) {
        let p: [[f64; 3]; 27] = std::array::from_fn(|q| ch[q]);
        let v = algebra::values_at(&b.programs[b.full as usize], &p);
        for q in 0..27 {
            if v[q].is_nan() || v[q].abs() <= tol {
                continue;
            }
            n += 1;
            bad += (tree::run(&part.built.ops, &part.built.atoms, p[q]) != (v[q] < 0.0)) as usize;
        }
    }
    (n, bad)
}

fn longest(c: &InCell) -> f32 {
    (0..3).map(|a| c.hi[a] - c.lo[a]).fold(0.0, f32::max)
}

fn within(a: &InCell, b: &InCell) -> bool {
    (0..3).all(|k| a.lo[k] >= b.lo[k] && a.hi[k] <= b.hi[k])
}

fn check(b: &BodyIn, cells: &BodyIn, s: f64, o: &Options) -> (usize, usize) {
    let tol = o.tol * s;
    assert!(b.fitted.iter().all(|p| p.built.atoms.len() <= o.surfaces), "{}: a box above the cell of more than {} surfaces", b.name, o.surfaces);
    let mut parts = 0;
    let t = &mut tree::Table::default();
    for c in 0..b.cells.len() {
        for p in b.fit(c, o, t).iter() {
            if p.built.state == 1 {
                let (n, bad) = dense(b, p, tol);
                assert_eq!(bad, 0, "{}: a part of [{:?}, {:?}] wrong at {bad} of {n} points", b.name, p.lo, p.hi);
                parts += 1;
            }
        }
    }
    let o0 = Options { levels: 0, ..*o };
    for (c, cell) in cells.cells.iter().enumerate() {
        if cells.fit(c, &o0, t).iter().any(|p| p.built.state != 2) {
            assert!(b.cells.iter().any(|x| within(cell, x)), "{}: the surface in cell [{:?}, {:?}] lost", b.name, cell.lo, cell.hi);
        }
    }
    (b.fitted.len(), parts)
}

#[test]
fn flat_boxes_stop_above_the_cell() {
    let (s, o) = (0.25, Options::default());
    let shapes = ["(box 6 8 10)", "(rotate-z (box 12 3 5) 17)"];
    let fine = cut(&shapes, s, &Options { levels: 0, ..o }, None);
    for (b, f) in cut(&shapes, s, &o, None).into_iter().zip(fine) {
        let (b, f) = (b.unwrap(), f.unwrap());
        assert!(f.fitted.is_empty() && f.cells.iter().all(|c| longest(c) <= s as f32));
        let (fitted, _) = check(&b, &f, s, &o);
        let four = b.fitted.iter().filter(|p| (0..3).all(|a| p.hi[a] - p.lo[a] > 2.0 * s as f32)).count();
        assert!(
            four * 2 > fitted && b.cells.len() * 4 < f.cells.len(),
            "{}: {four} of {fitted} fitted four cells a side, {} boxes for {} cells",
            b.name,
            b.cells.len(),
            f.cells.len()
        );
    }
}

#[test]
fn curved_boxes_cut_to_the_cell() {
    let (s, o) = (0.5, Options::default());
    let b = cut(&["(torus-z 10 0.6)"], s, &o, None).pop().flatten().unwrap();
    let f = cut(&["(torus-z 10 0.6)"], s, &Options { levels: 0, ..o }, None).pop().flatten().unwrap();
    let (fitted, parts) = check(&b, &f, s, &o);
    let at_cell = b.cells[fitted..].iter().filter(|c| longest(c) <= s as f32).count();
    assert!(at_cell * 4 > b.cells.len() && parts > fitted, "{fitted} fitted, {at_cell} of {} boxes cells", b.cells.len());
}

/// Two walls worked out two ways, alike but for rounding, meeting in std's way of a rounding: which
/// is the farther out is nowhere sure, and nothing hangs on it. (A printer's joint was left with
/// 217,000 refused boxes, most by such pairs; 72,000 since they are told.)
#[test]
fn walls_that_differ_by_rounding_alone_are_fitted() {
    let (s, o) = (0.5, Options::default());
    let round = "(let ((u (+ (- (len3 x y z) 8) 1)) (v (- (sqrt (+ (* z z) (+ (* y y) (* x x)))) 7))) (- (+ (len2 (max u 0) (max v 0)) (min (max u v) 0)) 1))";
    let b = cut(&[round], s, &o, None).pop().flatten().unwrap();
    let f = cut(&[round], s, &Options { levels: 0, ..o }, None).pop().flatten().unwrap();
    check(&b, &f, s, &o);
    let t = &mut tree::Table::default();
    let refused = (0..b.cells.len()).flat_map(|c| b.fit(c, &o, t).iter().map(|p| p.built.state).collect::<Vec<_>>()).filter(|&s| s == 0).count();
    assert!(refused * 20 < b.cells.len(), "{refused} of {} boxes refused", b.cells.len());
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
    let b = cut(&[&roll], s, &o, None).pop().flatten().unwrap();
    let f = cut(&[&roll], s, &Options { levels: 0, ..o }, None).pop().flatten().unwrap();
    check(&b, &f, s, &o);
    let t = &mut tree::Table::default();
    let states: Vec<i32> = (0..b.cells.len()).flat_map(|c| b.fit(c, &o, t).iter().map(|p| p.built.state).collect::<Vec<_>>()).collect();
    let refused = states.iter().filter(|&&s| s == 0).count();
    assert!(refused * 10 < states.len(), "{refused} of {} boxes refused", states.len());
}

/// A fitted surface faces where the formula's does, not only lies where it does: a polished part
/// shows its normals.
#[test]
fn a_fitted_rounding_faces_as_its_formula_does() {
    let (s, o) = (0.5, Options::default());
    let edge = "(extrude-z-round (rounded-rect-2d 12 8 2) -3 3 1)";
    let b = cut(&[edge], s, &o, None).pop().flatten().unwrap();
    let (whole, t) = (b.programs[b.full as usize].clone(), &mut tree::Table::default());
    let (mut n, mut worst) = (0, 0.0f64);
    for p in (0..b.cells.len()).flat_map(|c| b.fit(c, &o, t).into_owned()).filter(|p| p.built.state == 1 && p.built.atoms.len() == 1) {
        for k in 0..27usize {
            let at: [f64; 3] = std::array::from_fn(|a| p.lo[a] as f64 + (p.hi[a] - p.lo[a]) as f64 * ((k / [1, 3, 9][a] % 3) as f64 * 0.4 + 0.1));
            let value = |d: [f64; 3]| algebra::values_at(&whole, &[std::array::from_fn(|a| at[a] + d[a]); 27])[0];
            if value([0.0; 3]).abs() > 0.02 {
                continue;
            }
            let unit = |g: [f64; 3]| g.map(|v| v / g.iter().map(|v| v * v).sum::<f64>().sqrt());
            let step = |a: usize, h: f64| std::array::from_fn(|k| if k == a { h } else { 0.0 });
            let own = unit(std::array::from_fn(|a| value(step(a, 1e-5)) - value(step(a, -1e-5))));
            let fit = unit(algebra::gradient(&p.built.atoms[0], at));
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
    let b = cut(&[wave], s, &o, None).pop().flatten().unwrap();
    let exact = b.programs[b.full as usize].clone();
    let made = streamed(std::slice::from_ref(&b), &o, &Late::new(None)).pop().flatten().unwrap();
    assert_eq!(made.refused, 0);
    assert!(made.boxes > 400 && made.store.cells.iter().all(|c| made.store.programs[c.program as usize].closed == 3), "{} boxes", made.boxes);
    let t = &mut tree::Table::default();
    let (mut n, mut off) = (0, 0);
    for p in (0..b.cells.len()).flat_map(|c| b.fit(c, &o, t).into_owned()).filter(|p| p.built.state == 1) {
        for k in 0..27usize {
            let at: [f64; 3] = std::array::from_fn(|a| p.lo[a] as f64 + (p.hi[a] - p.lo[a]) as f64 * ((k / [1, 3, 9][a] % 3) as f64 * 0.4 + 0.1));
            let v = algebra::values_at(&exact, &[at; 27])[0];
            n += 1;
            off += (v.abs() > 0.15 * s && tree::run(&p.built.ops, &p.built.atoms, at) != (v < 0.0)) as usize;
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
        let made = |shape: &str, o: &Options| cut(&[shape], s, o, None).pop().flatten().unwrap();
        let (b, f, c) = (made(&repeat, &o), made(&repeat, &Options { levels: 0, ..o }), made(&copies, &o));
        check(&b, &f, s, &o);
        let boxes = |b: &BodyIn| {
            let t = &mut tree::Table::default();
            let states: Vec<i32> = (0..b.cells.len()).flat_map(|c| b.fit(c, &o, t).iter().map(|p| p.built.state).collect::<Vec<_>>()).collect();
            (states.iter().filter(|&&s| s != 2).count(), states.iter().filter(|&&s| s == 0).count())
        };
        let ((ours, refused), (theirs, _)) = (boxes(&b), boxes(&c));
        assert!(refused == 0 && ours * 4 <= theirs * 5 + 16, "{what}: {ours} boxes ({refused} refused) for {theirs} of its copies written out");
        assert!(what == "a row" || b.fitted.len() * 10 >= b.cells.len() * 9, "{what}: {} of {} boxes fitted above the cell", b.fitted.len(), b.cells.len());
    }
}

/// A refused box's slope is made where it is stored (`gather`), over a thread's scratch: the
/// formula's own bound, to the bit, as before.
#[test]
fn a_cells_slope_is_its_formulas_to_the_bit() {
    let shapes = ["(torus-z 10 0.6)", "(min (sphere 4) (move (box 4 4 4) 2.5 0 0))", "(repeat-polar (move (cylinder-z 2.6 20) 30 0 0) 12)"];
    let mut seen = 0;
    for b in cut(&shapes, 0.5, &Options::default(), None).into_iter().map(Option::unwrap) {
        for c in b.cells.iter().step_by(7) {
            let (lo, hi) = (c.lo.map(f64::from), c.hi.map(f64::from));
            for s in [&b.programs[c.program as usize], &b.programs[c.raw_program as usize]] {
                let p = Program { code: s.iter().map(|x| Node { op: x.op, a: x.a as usize, b: x.b as usize, c: x.c as usize, v: x.v }).collect() };
                assert_eq!(steps_lipschitz(s, lo, hi).to_bits(), p.lipschitz(lo, hi).to_bits(), "{}: [{lo:?}, {hi:?}]", b.name);
                seen += 1;
            }
        }
    }
    assert!(seen > 100, "{seen} formulas compared");
}

/// `f` on a thread pool of its own. A cut splits its first box on the pool, and on the shared one
/// that half can wait behind other tests' work for seconds before it sees it is late: the tests
/// that time how soon a cut stops time the cut, not that queue.
fn alone<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    rayon::ThreadPoolBuilder::new().build().unwrap().install(f)
}

#[test]
fn a_late_cut_stops_above_the_cell() {
    let o = Options::default();
    let at = std::time::Instant::now();
    let late = Late::new(Some(at + std::time::Duration::from_millis(50)));
    assert!(alone(|| cut(&["(sphere 10)"], 1.0 / 512.0, &o, Some(&late)).pop().unwrap().is_none()));
    assert!(at.elapsed().as_secs_f64() < 10.0, "stopped after {:?}", at.elapsed());
    assert!(cut(&["(sphere 10)"], 0.25, &o, Some(&Late::new(Some(at)))).pop().unwrap().is_none());
}

#[test]
fn a_thin_wall_or_hollow_is_kept_above_the_cell() {
    let g = "(exp (* -64 (* (- x 1) (- x 1))))";
    let block = "(max (slab-x 0.5 3.5) (slab-y 0.5 3.5) (slab-z 0.5 3.5))";
    let (s, o) = (1.0, Options::default());
    let within = Some(([0.0; 3], [4.0; 3]));
    for (what, shape, wrong) in [("wall", format!("(max (- 0.1 {g}) {block})"), 2), ("hollow", format!("(max (- {g} 0.1) {block})"), 1)] {
        let b = cut_within(&[&shape], within, s, &o, None).pop().flatten().unwrap();
        let f = cut_within(&[&shape], within, s, &Options { levels: 0, ..o }, None).pop().flatten().unwrap();
        let whole = boxes::fit_whole(&b.programs[b.full as usize], [0.0; 3], [4.0; 3], o.tol * s, &mut tree::Table::default());
        assert_eq!(whole.state, wrong, "{what}: the box tried whole is no longer wrong, and this test no longer tests anything");
        check(&b, &f, s, &o);
    }
}

#[test]
fn a_cancel_stops_a_cut_above_the_cell() {
    let o = Options::default();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let late = Late::new(None).or_cancelled(Some(&cancel));
    let at = std::time::Instant::now();
    std::thread::scope(|sc| {
        sc.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        assert!(alone(|| cut(&["(sphere 10)"], 1.0 / 512.0, &o, Some(&late)).pop().unwrap().is_none()));
    });
    assert!(at.elapsed().as_secs_f64() < 10.0, "stopped after {:?}", at.elapsed());
    let bodies: Vec<BodyIn> = cut(&["(box 6 8 10)"], 0.25, &o, None).into_iter().map(Option::unwrap).collect();
    assert!(streamed(&bodies[..1], &o, &late).iter().all(Option::is_none));
}

/// The bodies through `fit_each`, in order: none where it stopped before it stored one.
fn streamed(bodies: &[BodyIn], o: &Options, late: &Late) -> Vec<Option<Stored>> {
    let at = std::sync::atomic::AtomicUsize::new(0);
    let next = || Some(at.fetch_add(1, std::sync::atomic::Ordering::Relaxed)).filter(|&k| k < bodies.len());
    let made = std::sync::Mutex::new((0..bodies.len()).map(|_| None).collect::<Vec<_>>());
    fit_each(bodies.len(), &next, &|k| Some(bodies[k].clone()), o, late, &Memo::default(), &|k, s| made.lock().unwrap()[k] = Some(s));
    made.into_inner().unwrap()
}

#[test]
fn bodies_streamed_are_stored_as_whole() {
    for (levels, s) in [(0, 0.25), (2, 0.125)] {
        let o = Options { levels, ..Options::default() };
        let bodies: Vec<BodyIn> =
            cut(&["(sphere 10)", "(min (torus-z 12 3) (box 6 8 10))", "(box 6 8 10)", "(torus-z 2.5 0.15)"], s, &o, None).into_iter().map(Option::unwrap).collect();
        assert!(bodies.iter().filter(|b| b.cells.len() > RUN).count() >= 2, "bodies of several runs: {:?}", bodies.iter().map(|b| b.cells.len()).collect::<Vec<_>>());
        assert!(
            levels == 0 || bodies.iter().any(|b| !b.fitted.is_empty() && b.fitted.len() < b.cells.len()),
            "{:?}",
            bodies.iter().map(|b| (b.fitted.len(), b.cells.len())).collect::<Vec<_>>()
        );
        let whole: Vec<Dump> = bodies
            .iter()
            .map(|b| {
                let t = &mut tree::Table::default();
                let fit = BodyFit { parts: (0..b.cells.len()).map(|c| b.fit(c, &o, t).into_owned()).collect() };
                store_body(b, &fit)
            })
            .collect();
        let never = Late::new(None);
        let waves = |wave| bodies.iter().map(|b| fit_and_store(b.clone(), &o, &never, wave, &Memo::default().tables)).collect();
        for (how, made) in [("together", streamed(&bodies, &o, &never)), ("a run a wave", waves(1)), ("one wave", waves(usize::MAX))] {
            for (k, m) in made.into_iter().enumerate() {
                let m = m.expect("fitted");
                assert_eq!(m.cells, bodies[k].cells.len());
                assert!(same(&m.store, &whole[k]), "{}: stored otherwise streamed (levels {levels}, {how})", bodies[k].name);
            }
        }
    }
    let o = Options::default();
    let bodies: Vec<BodyIn> = cut(&["(sphere 10)", "(box 6 8 10)"], 0.25, &o, None).into_iter().map(Option::unwrap).collect();
    let late = Late::new(Some(std::time::Instant::now()));
    assert!(streamed(&bodies, &o, &late).iter().all(Option::is_none));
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
