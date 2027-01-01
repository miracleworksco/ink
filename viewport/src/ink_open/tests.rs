use super::cells::{FrontierCell, TapeMemo, refused_formulas, subdivide_cell, subdivide_cell_par};
use super::fit_pass::{CANCEL_AT_CUT, UPDATE_AT_ONCE};
use super::motion::{initial_times, table_moments};
use super::parts::limit_variants;
use super::*;
use crate::compiled::{Changing, Step};
use crate::shapes::Part;
use bytemuck::Zeroable;
use ink::tape::Tape;
use std::collections::HashMap;

/// What the fitter makes of a few shapes (sqrt alone, so any machine's the same): a change to
/// it must bump FIT_VERSION, or fits kept on disk, in projects and in prebaked packs, made by
/// the fitter before would be taken for this one's. (A fillet too: its `corner-reach` is
/// lowered long, and a fitter that prunes it otherwise fits it otherwise.)
#[test]
fn fit_version_pins_its_output() {
    use sha2::{Digest, Sha256};
    let dir = std::env::temp_dir().join(format!("ink-fit-version-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("pinned.ink");
    std::fs::write(
        &file,
        "(import \"std\")\n(body a (shape (min (sphere 3) (move (box 4 4 4) 2.5 0 0))))\n(body b (shape (torus-z 5 1.2)))\n\
         (body c (shape (max (box 8 6 2) (- (move (cylinder-z 1.5 4) 1 1 0)))))\n\
         (body d (shape (fillet-intersect (box 8 6 4) (neg (move (cylinder-z 1.5 8) 1 1 0)) 0.5 90)))\n\
         (assembly root (instance a a) (instance b b (at (move 12 0 0))) (instance c c (at (move 0 12 0))) (instance d d (at (move 12 12 0))))\n",
    )
    .unwrap();
    let opened = open(&file, &Options { grid: 60.0, fit_grid: 60.0, fit_seconds: 0.0, ..Options::default() }).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let mut h = Sha256::new();
    h.update(FIT_VERSION);
    for d in (0..opened.dump.bodies.len()).filter_map(|k| opened.store(k)) {
        h.update(bytemuck::cast_slice(&d.cells));
        h.update(bytemuck::cast_slice(&d.programs));
        h.update(bytemuck::cast_slice(&d.quads));
        h.update(bytemuck::cast_slice(&d.atoms));
        h.update(bytemuck::cast_slice(&d.atom_idx));
        h.update(&d.ops);
    }
    let got: String = h.finalize()[..8].iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(opened.fit.bodies, 4);
    assert_eq!(got, "01cc4e0d8000a024", "the fitter's output changed: bump FIT_VERSION, then pin {got} here");
}

#[test]
fn the_studies_offered_are_ink_solves_names_with_imports_own_first() {
    let dir = std::env::temp_dir().join(format!("ink-open-studies-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let study = |name: &str| format!("(study {name} (shape (shape-of bar)) (elastic (E 1000MPa) (nu 0.3)) (fix wall (- x -4.5)) (load tip (force 0 0 -1N) (region (- 4.5 x))))\n");
    std::fs::write(dir.join("lib.ink"), format!("(import \"std\")\n(body bar (shape (box 10 2 2)))\n{}{}", study("bend"), study("twist"))).unwrap();
    std::fs::write(dir.join("mid.ink"), format!("(import \"lib.ink\" as x)\n(body bar (shape (shape-of x.bar)))\n{}", study("own"))).unwrap();
    let names = |file: &str, text: &str| {
        let path = dir.join(file);
        std::fs::write(&path, text).unwrap();
        studies(&ink::load_file_importing(&path, &[], &[]).unwrap())
    };
    assert_eq!(
        names(
            "top.ink",
            "(import \"mid.ink\" as y)\n(import \"std\")\n(body bar (shape (box 1 1 1)))\n(study mine (shape (shape-of bar)) (elastic (E 1MPa) (nu 0.3)) (fix f (- x)) (load l (force 0 0 1N) (region (- x))))\n"
        ),
        ["mine", "y.x.bend", "y.x.twist", "y.own"]
    );
    assert_eq!(names("bare.ink", "(import \"mid.ink\")\n"), ["x.bend", "x.twist", "own"]);
    assert_eq!(names("sub/deep.ink", "(import \"../lib.ink\" as q)\n"), ["q.bend", "q.twist"]);
    // A debug build's reader recurses deeper than a test thread's stack on the car's files.
    let real = |f: &str| {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(f);
        let load = move || studies(&ink::load_file_importing(&path, &[], &import_root(&path).into_iter().collect::<Vec<_>>()).unwrap());
        std::thread::Builder::new().stack_size(256 << 20).spawn(load).unwrap().join().unwrap()
    };
    assert_eq!(real("sim/examples/beam.ink"), ["press"]);
    assert_eq!(real("sim/examples/field-driven.ink"), ["pass-1", "pass-2"]);
    // Files in a catalog's tree: a part under parts/, imported from its root (`import_root`), and
    // studies of an assembly beside its model, each importing that model and offering its own.
    let tree = dir.join("catalog");
    std::fs::create_dir_all(tree.join("parts/arm")).unwrap();
    std::fs::create_dir_all(tree.join("assemblies/car")).unwrap();
    std::fs::write(tree.join("parts/arm/link.ink"), "(import \"std\")\n(body link (shape (box 60 8 4)))\n").unwrap();
    std::fs::write(
        tree.join("assemblies/car/front-arm.ink"),
        "(import \"std\")\n(import \"parts/arm/link.ink\" as l)\n(body arm (shape (shape-of l.link)))\n(assembly root (instance arm arm))\n",
    )
    .unwrap();
    let fea = |names: &[&str]| {
        let own: String = names
            .iter()
            .map(|n| format!("(study {n} (shape (shape-of arm.arm)) (elastic (E 70GPa) (nu 0.33)) (fix f (- x -29)) (load l (force 0 0 -1N) (region (- 29 x))))\n"))
            .collect();
        format!("(import \"std\")\n(import \"front-arm.ink\" as arm)\n{own}")
    };
    std::fs::write(tree.join("assemblies/car/arm-fea.ink"), fea(&["landing"])).unwrap();
    std::fs::write(tree.join("assemblies/car/rear-structure-fea.ink"), fea(&["landing", "reverse-shock"])).unwrap();
    let tree = tree.to_string_lossy().into_owned();
    assert_eq!(real(&format!("{tree}/assemblies/car/arm-fea.ink")), ["landing"]);
    assert_eq!(real(&format!("{tree}/assemblies/car/rear-structure-fea.ink")), ["landing", "reverse-shock"]);
    assert_eq!(names("twice.ink", "(import \"lib.ink\" as a)\n(import \"lib.ink\" as b)\n"), ["a.bend", "a.twist", "b.bend", "b.twist"]);
    let _ = std::fs::remove_dir_all(&dir);
}

fn model(test: &str, text: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("ink-open-{test}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("model.ink");
    std::fs::write(&file, text).unwrap();
    file
}

#[test]
fn a_transmission_field_clear_anywhere_puts_its_body_with_the_clear_ones() {
    let text = "(import \"std\")\n\
        (body shell (shape (box 10 10 4)) (attr transmission (select (- x) 0 0.7)))\n\
        (body dim (shape (box 10 10 4)) (attr transmission (select (- x) 0 0.2)))\n\
        (assembly root (instance shell shell) (instance dim dim (at (move 20 0 0))))\n";
    let file = model("clear-field", text);
    let o = open_cached(&file, &Options { grid: 50.0, fit_grid: 50.0, ..Options::default() }, None).unwrap();
    assert!((0.3..=0.7).contains(&o.looks[0][5]), "the shell, clear where x > 0: {:?}", o.looks[0]);
    assert!(o.looks[1][5] < 0.3, "never clear enough anywhere: {:?}", o.looks[1]);
    let (_, tables, _) = o.scene().unwrap();
    assert_eq!((tables.irec[0][0] & 1, tables.irec[1][0] & 1, tables.clear_instances), (1, 0, 1));
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

#[test]
fn a_save_fits_what_it_can_in_its_own_seconds_and_leaves_the_rest() {
    let text = |n: u32| {
        format!(
            "(import \"std\")\n(body a (shape (box 4 4 4)))\n(body b (shape (box 6 4 4)))\n(body c (shape (box {n} 4 4)))\n(assembly root (instance a a) (instance b b (at (move 10 0 0))) (instance c c (at (move -12 0 0))))\n"
        )
    };
    let file = model("save-fit", &text(8));
    let o = Options { fit_grid: 100.0, fit_seconds: 0.0, ..Options::default() };
    let cache = BodyCache::new();
    let first = open_unless(&file, &o, Some(&cache), FitNow::All, None).unwrap();
    assert_eq!((first.fit.bodies, first.fit.pending, first.fit.cache.made), (3, 0, 3), "{:?}", first.fit);
    std::fs::write(&file, text(9)).unwrap();
    let past = open_unless(&file, &o, Some(&cache), FitNow::For(1e-9), None).unwrap();
    assert_eq!((past.fit.bodies, past.fit.pending, past.fit.cache.reused), (2, 1, 2), "{:?}", past.fit);
    assert!(past.fit.unfit.is_empty(), "left for the open after, not unfit: {:?}", past.fit);
    let after = open_unless(&file, &o, Some(&cache), FitNow::All, None).unwrap();
    assert_eq!((after.fit.bodies, after.fit.pending, after.fit.cache.made), (3, 0, 1), "the body left is fitted after: {:?}", after.fit);
    std::fs::write(&file, text(10)).unwrap();
    let save = open_unless(&file, &o, Some(&cache), FitNow::For(60.0), None).unwrap();
    assert_eq!((save.fit.bodies, save.fit.pending, save.fit.cache.made, save.fit.cache.reused), (3, 0, 1, 2), "{:?}", save.fit);
    assert!(save.fit.unfit.is_empty(), "{:?}", save.fit);
    let again = open_unless(&file, &o, Some(&cache), FitNow::For(0.0), None).unwrap();
    assert_eq!((again.fit.bodies, again.fit.pending, again.fit.cache.made), (3, 0, 0), "the save's fit kept: {:?}", again.fit);
    std::fs::write(&file, text(11)).unwrap();
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0] {
        let r = open_unless(&file, &o, Some(&cache), FitNow::For(bad), None).unwrap();
        assert_eq!((r.fit.bodies, r.fit.pending), (2, 1), "bad budget {bad} should defer: {:?}", r.fit);
    }
    let capped = Options { fit_seconds: 1e-9, ..o.clone() };
    let term = open_unless(&file, &capped, Some(&cache), FitNow::For(0.35), None).unwrap();
    assert_eq!((term.fit.bodies, term.fit.pending, term.fit.unfit.len()), (2, 0, 1), "full finite cap reached: {:?}", term.fit);
    let huge = open_unless(&file, &o, Some(&cache), FitNow::For(1e30), None).unwrap();
    assert_eq!((huge.fit.bodies, huge.fit.pending), (3, 0), "{:?}", huge.fit);
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

fn cancel_cut_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[test]
fn a_cancelled_refine_keeps_the_bodies_it_finished() {
    let _guard = cancel_cut_lock();
    let file = model(
        "cancel",
        "(import \"std\")\n(body pin (shape (box 1 1 1)))\n(body bar1 (shape (box 40 40 80)))\n(body bar2 (shape (box 42 42 82)))\n(assembly root (instance pin pin (at (move 80 0 0))) (instance bar1 bar1) (instance bar2 bar2 (at (move -80 0 0))))\n",
    );
    let o = Options { fit_grid: 800.0, fit_seconds: 0.0, ..Options::default() };
    let cache = BodyCache::new();
    let other = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink/solid.ink");
    open_cached(&other, &Options { grid: 50.0, fit_grid: 50.0, ..Options::default() }, Some(&cache)).unwrap();
    let before = cache.len();
    assert_eq!(before.0, 1);

    let cancel = Arc::new(AtomicBool::new(false));
    CANCEL_AT_CUT.store(2, Ordering::Relaxed);
    let r = open_unless(&file, &o, Some(&cache), FitNow::All, Some(&cancel));
    CANCEL_AT_CUT.store(usize::MAX, Ordering::Relaxed);
    assert_eq!(r.err().as_deref(), Some("cancelled"));
    assert_eq!(cache.len().0, before.0 + 2, "the two it finished kept, the third not");
    let save = open_unless(&file, &o, Some(&cache), FitNow::For(0.0), None).unwrap();
    assert!(save.fit.bodies >= 1 && save.fit.pending >= 1, "save sees pin fitted and remaining body pending: {:?}", save.fit);
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

#[test]
fn bounded_refit_prioritizes_clear_and_heavy_bodies_over_tiny_ones() {
    use super::fit_pass::refit_priority;

    // Clear bodies must always outrank opaque bodies regardless of formula size or cell count
    // so `lean_sheets` stays active even if a budget expires mid-refit.
    let clear_small = refit_priority(true, 20, 100.0);
    let opaque_huge = refit_priority(false, 25_000, 4_000_000.0);
    assert!(clear_small > opaque_huge, "clear body should outrank heavy opaque body: {clear_small:?} vs {opaque_huge:?}");

    // Among opaque bodies, heavy formulas outrank tiny simple parts.
    let opaque_heavy = refit_priority(false, 10_000, 100_000.0);
    let opaque_tiny = refit_priority(false, 23, 500.0);
    assert!(opaque_heavy > opaque_tiny, "heavy opaque body should outrank tiny opaque body: {opaque_heavy:?} vs {opaque_tiny:?}");

    // End-to-end ordering check: under a cancelled full refit (`FitNow::All`), the clear glass
    // sheet and the large heavy plate are taken on before the tiny simple opaque pin.
    let _guard = cancel_cut_lock();
    let file = model(
        "refit-priority",
        "(import \"std\")\n\
         (body pin (shape (box 1 1 1)))\n\
         (body heavy (shape (subtract (box 42 42 82) (cylinder-z 8 90))))\n\
         (body glass (shape (box 40 40 80)) (attr transmission 0.7))\n\
         (assembly root (instance pin pin (at (move 120 0 0))) (instance heavy heavy) (instance glass glass (at (move -120 0 0))))\n",
    );
    let o = Options { fit_grid: 800.0, fit_seconds: 20.0, ..Options::default() };
    let cache = BodyCache::new();
    let cancel = Arc::new(AtomicBool::new(false));
    // Stopped once the first two taken on are kept, the third never cut: it is the pin.
    CANCEL_AT_CUT.store(2, Ordering::Relaxed);
    let r = open_unless(&file, &o, Some(&cache), FitNow::All, Some(&cancel));
    CANCEL_AT_CUT.store(usize::MAX, Ordering::Relaxed);
    assert_eq!(r.err().as_deref(), Some("cancelled"));

    let check = open_unless(&file, &o, Some(&cache), FitNow::For(0.0), None).unwrap();
    let by_name = |name: &str| !check.fit.rough.iter().any(|b| b == name);
    assert!(by_name("glass") && by_name("heavy"), "the clear body and the heavy one are taken on first");
    assert!(!by_name("pin"), "tiny opaque pin must be scheduled last and left pending on cancellation");
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

#[test]
fn a_preview_leaves_out_what_it_has_not_fitted_without_poisoning_the_cache() {
    let file = model(
        "preview-proxy",
        "(import \"std\")\n(body pin (shape (box 4 4 4)))\n(body ball (shape (sphere 8)))\n(assembly root (instance pin pin) (instance ball ball (at (move 20 0 0))))\n",
    );
    let o = Options { fit_grid: 60.0, fit_seconds: 0.0, ..Options::default() };
    let cache = BodyCache::new();

    // Phase 1: 0s preview budget draws nothing of pending bodies, neither the box of their bounds nor
    // their unfitted formulas, and never inserts what stands for them into BodyCache.
    let prev = open_unless(&file, &o, Some(&cache), FitNow::PreviewFor(0.0), None).unwrap();
    assert_eq!(prev.fit.bodies, 0, "0s budget fits nothing: {:?}", prev.fit);
    assert_eq!(prev.fit.pending, 2, "both still bodies pending: {:?}", prev.fit);
    assert_eq!(cache.len(), (0, 0), "proxies must never be saved to BodyCache");
    let names = prev.labels.clone();
    let (scene, tables, motion) = prev.scene().unwrap();
    assert_eq!(scene.marched, 0, "preview proxies must not emit marched formulas");
    assert_eq!(scene.boxes, 0, "the box of its bounds would pass for the ball");
    let wide: Vec<f32> = scene.placing.iter().map(|p| p.bounds.1[0] - p.bounds.0[0]).collect();
    assert!(wide[0] > 4.0 && wide[1] > 16.0, "{wide:?}: the picture is of the whole model's size all the same");
    let (bundle, _geo) = crate::bundle::encode("preview", &names, &scene, &tables, motion.as_ref(), crate::bundle::Frame::Gzipped).unwrap();
    assert_eq!(&bundle[0..4], b"INKB");

    // Phase 2: exact open fits both bodies cleanly into cache.
    let exact = open_unless(&file, &o, Some(&cache), FitNow::All, None).unwrap();
    assert_eq!((exact.fit.bodies, exact.fit.pending), (2, 0), "{:?}", exact.fit);
    assert_eq!(cache.len().0, 2);
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

/// An app's first picture may lack every body: what follows gives each its own shape while the model is still being
/// fitted, however small that picture was, a painted one too, in its own colours from the first. And where they go.
/// The last ones too are shown before the model's paints are worked out, however soon they were all fitted.
#[test]
fn an_apps_bodies_all_get_their_shapes_before_the_model_is_whole() {
    // (It may be cancelled, and takes on three bodies: the tests that cancel an open at its third would stop this one.)
    let _guard = cancel_cut_lock();
    let file = model(
        "preview-shapes",
        "(import \"std\")\n(t-span 0 1s)\n(body ring (shape (torus-z 9 2)))\n(body wide (shape (torus-z 12 3)))\n(body painted (shape (torus-z 6 2)) (attr color (vec (* 0.1 x) 0.5 0.5)))\n\
         (assembly root (instance ring ring) (instance wide wide (at (move 30 (* 9 (/ t 1s)) 0))) (instance painted painted (at (move 60 0 0))))\n",
    );
    for (at_once, over_whole) in [(true, false), (false, false), (true, true)] {
        let o = Options { fit_grid: 60.0, fit_seconds: 0.0, over_whole, ..Options::default() };
        let (mut shown, mut motion) = (None, None);
        let mut changed = 0;
        UPDATE_AT_ONCE.store(at_once, Ordering::Relaxed);
        let last = open_progressive(&file, &o, &BodyCache::new(), 0.0, &Arc::default(), &|_| {}, |frame| {
            match frame {
                PreviewFrame::First(p) => {
                    let keys = p.keys.clone();
                    motion = p.motion.clone();
                    let (scene, looks, _) = p.scene().unwrap();
                    let painted: Vec<bool> = looks.irec.iter().map(|i| looks.looks[i[1] as usize][7] != 0.0).collect();
                    assert_eq!(painted, [false, false, true]);
                    // (Over the model's own span: the finished model may be patched onto this scene, and plays by it.)
                    assert_eq!(scene.moving.as_ref().map(|m| (m.t0, m.t1)), Some((0.0, 1.0)));
                    shown = Some((scene, keys));
                }
                PreviewFrame::Fitted(batch) => {
                    let (scene, keys) = shown.as_mut().unwrap();
                    // (As far as it moves by now, say.)
                    scene.hi[2] = 99.0;
                    let before = keys.bodies.clone();
                    assert!(batch.append(scene, keys).is_some(), "a patch onto {} boxes", scene.boxes);
                    changed += before.iter().zip(&keys.bodies).filter(|(a, b)| a != b).count();
                    assert_eq!(scene.hi[2], 99.0, "it keeps the room it moves in");
                }
                PreviewFrame::Moving(moving) => {
                    let hi = moving.bounds[1];
                    assert!(motion.is_none() && hi[1] > 20.0, "{hi:?}: it moves in what is drawn");
                    motion = Some(moving.motion);
                }
            }
            Ok(())
        });
        UPDATE_AT_ONCE.store(false, Ordering::Relaxed);
        let (scene, keys) = shown.expect("a first picture");
        let boxes: Vec<usize> = scene.placing.iter().map(|p| p.boxes).collect();
        assert!(boxes.len() == 3 && boxes.iter().all(|&n| n > 8), "{boxes:?}: bodies not shown yet");
        let last = last.unwrap();
        if over_whole {
            assert_eq!(changed, 3, "each stand-in was already drawn and needs only its exact shape");
        }
        assert_eq!(last.fit.pending, 0);
        for (k, key) in last.fit_keys.iter().enumerate() {
            assert!(keys.bodies[k] == key.map(|key| (key, true)), "body {k} is drawn as it was fitted");
        }
        assert!(motion.is_some() && motion == last.motion, "the motion is known before the shapes are, and is the model's");
    }
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

/// A part saved again before it was fitted is drawn by the stand-in it had, not as a box.
#[test]
fn a_save_does_not_turn_parts_back_into_boxes() {
    let source = |x: u32| format!("(import \"std\")\n(body ring (shape (torus-z 9 2)))\n(assembly root (instance ring ring (at (move {x} 0 0))))\n");
    let file = model("saved-again", &source(0));
    let (o, cache) = (Options { fit_grid: 60.0, fit_seconds: 0.0, ..Options::default() }, BodyCache::new());
    open_unless(&file, &o, Some(&cache), FitNow::For(0.0), None).unwrap();
    std::fs::write(&file, source(5)).unwrap();
    let again = open_unless(&file, &o, Some(&cache), FitNow::PreviewFor(0.0), None).unwrap();
    assert_eq!(again.fit.pending, 1);
    assert!(again.scene().unwrap().0.placing[0].boxes > 8);
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

/// A body with boxes no quadric fits is shown before their formula can be: each such box as the body's stand-in has it there.
#[test]
fn a_fits_refused_boxes_are_filled_in_by_its_stand_in() {
    let file = model("filled", "(import \"std\")\n(body root (shape (max (cylinder-z 3 17) (twist-z (box 4 4 16) 300))))\n");
    let o = Options { fit_grid: 12.0, ..Options::default() };
    let of = |now| open_unless(&file, &o, None, now, None).unwrap().fitted;
    let (exact, rough) = (of(FitNow::All), of(FitNow::For(0.0)));
    let refused: Vec<usize> = exact.iter().map(|f| f.as_ref().map_or(0, |f| f.refused)).collect();
    let k = refused.iter().position(|&n| n > 0).unwrap_or_else(|| panic!("a body with refused boxes: {refused:?}"));
    let (exact, rough) = (exact[k].clone().unwrap(), rough[k].clone().unwrap());
    assert_eq!(rough.refused, 0);
    let f = super::fit_pass::filled(&exact, &rough);
    let refused = |d: &Dump| d.cells.iter().filter(|c| d.programs[c.program as usize].closed != 3).map(|c| (c.lo, c.hi)).collect::<Vec<_>>();
    assert!(refused(&f.store).is_empty());
    // Every other box as it was, and most of those it refused with something in them, inside them.
    let kept = exact.store.cells.len() - exact.refused;
    let is = |a: &Dump, b: &Dump| a.cells.iter().filter(|c| b.cells.iter().any(|q| (q.lo, q.hi) == (c.lo, c.hi) && q.program == c.program)).count();
    assert!(is(&exact.store, &f.store) >= kept);
    let gaps = refused(&exact.store);
    let has = |(lo, hi): &([f32; 3], [f32; 3])| f.store.cells.iter().any(|c| (0..3).all(|a| lo[a] <= c.lo[a] && c.hi[a] <= hi[a]));
    let filled = gaps.iter().filter(|g| has(g)).count();
    assert!(2 * filled > gaps.len(), "{filled} of {} filled", gaps.len());
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

#[test]
fn a_cancelled_open_stops_among_the_refused_boxes() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink/twisted.ink");
    let mut doc = ink::load_file_importing(&path, &[], &[]).map_err(|e| e.message).unwrap();
    let (items, _) = items(&mut doc).unwrap();
    let tape = Tape::new(&doc.g, items[0].shape);
    let ctx = doc.ctx(&[], 0.0).unwrap();
    let n = 20_000;
    let cell = |k: usize| {
        let x = -2.0 + 4.0 * k as f32 / n as f32;
        crate::scene::Cell { lo: [x, -2.0, -8.0], hi: [x + 4.0 / n as f32, 2.0, 8.0], program: 0, lipschitz: 1.0 }
    };
    let mut store =
        Dump { lo: [-2.0, -2.0, -8.0], hi: [2.0, 2.0, 8.0], cell: 1.0, cells: (0..n).map(cell).collect(), programs: vec![crate::scene::Program::zeroed()], ..Dump::default() };
    let seen = std::sync::atomic::AtomicUsize::new(0);
    assert!(refused_formulas(&mut store, &tape, &ctx, 4, &|| seen.fetch_add(1, Ordering::Relaxed) >= 50).is_none());
    assert!(seen.load(Ordering::Relaxed) < n, "stopped among the boxes, not after all {n}");
    assert!(store.compiled.is_empty(), "cancelled store left untouched");
    assert!(refused_formulas(&mut store, &tape, &ctx, 4, &|| false).is_some());
    assert!(!store.compiled.is_empty(), "uncancelled store marked");
}

#[test]
fn motion_cache_keys_window_options_and_skips_incomplete_tables() {
    let text =
        "(import \"std\")\n(t-span 0 1s)\n(body slider (shape (box 4 4 4)))\n(assembly root (instance slider slider (at (move (* 20 (sin (* 25.1327412287 (/ t 1s)))) 0 0))))\n";
    let file = model("motion-opts", text);
    let cache = BodyCache::new();
    let timed_out = Options { grid: 50.0, fit_grid: 50.0, motion_seconds: 1e-9, ..Options::default() };
    let first = open_cached(&file, &timed_out, Some(&cache)).unwrap();
    assert!(first.motion_off.1 > 0, "expected unmeasured spans under 1 ns budget");
    let second = open_cached(&file, &timed_out, Some(&cache)).unwrap();
    assert!(!second.motion_kept, "incomplete timed-out motion table must not be cached");

    let o1 = Options { grid: 50.0, fit_grid: 50.0, most_windows: 2, ..Options::default() };
    let o2 = Options { grid: 50.0, fit_grid: 50.0, most_windows: 1, ..Options::default() };
    let a = open_cached(&file, &o1, Some(&cache)).unwrap();
    assert!(!a.motion_kept && a.motion_off.1 == 0);
    let a2 = open_cached(&file, &o1, Some(&cache)).unwrap();
    assert!(a2.motion_kept);
    let b = open_cached(&file, &o2, Some(&cache)).unwrap();
    assert!(!b.motion_kept, "different most_windows must not hit the previous motion table");
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

#[test]
fn a_reopen_takes_the_motion_table_its_files_made() {
    let text = "(import \"std\")\n(t-span 0 1s)\n(def reach 10)\n(body slider (shape (box 4 4 4)))\n(assembly root (instance slider slider (at (move (* reach (/ t 1s)) 0 0))))\n";
    let file = model("motion", text);
    let (o, cache) = (Options { grid: 50.0, fit_grid: 50.0, ..Options::default() }, BodyCache::new());
    let open = || open_cached(&file, &o, Some(&cache)).unwrap();
    let end = |m: &Opened| m.motion.as_ref().unwrap().at(1.0).1[0];
    let first = open();
    let again = open();
    assert!(!first.motion_kept && again.motion_kept);
    let (a, b) = (first.motion.as_ref().unwrap(), again.motion.as_ref().unwrap());
    assert_eq!((a, first.motion_off), (b, again.motion_off));
    assert_eq!(end(&again)[3], 10.0);
    std::fs::write(&file, text.replace("(def reach 10)", "(def reach 12)")).unwrap();
    let read = open();
    assert!(!read.motion_kept);
    assert_eq!(end(&read)[3], 12.0);
    std::fs::write(&file, text.replace("(move (* reach (/ t 1s)) 0 0)", "(move 0 (* reach (/ t 1s)) 0)")).unwrap();
    let placed = open();
    assert!(!placed.motion_kept);
    assert_eq!((end(&placed)[3], end(&placed)[7]), (0.0, 10.0));
    assert!(open().motion_kept);
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

#[test]
fn shared_placements_keep_their_initial_pose_and_track_after_an_edit() {
    let text = r#"(import "std")
        (t-span 1s 2s)
        (def d (* 3 (/ t 1s)))
        (body pin (shape (box 2 2 2)))
        (assembly root
          (instance base pin (at (move 11 0 0)))
          (instance a pin (at (move d 7 0)))
          (instance b pin (at (move d 7 0)))
          (instance c pin (at (move 0 d (* 2 d)))))"#;
    let file = model("shared-placements", text);
    let cache = BodyCache::new();
    let opts = Options { fit_grid: 50., ..Default::default() };
    let open = || open_cached(&file, &opts, Some(&cache)).unwrap();
    for x in [11, 13] {
        std::fs::write(&file, text.replace("move 11", &format!("move {x}"))).unwrap();
        let first = open();
        let again = open();
        assert!(!first.motion_kept && again.motion_kept);
        assert_eq!(first.motion, again.motion);
        assert_eq!(first.motion, open_cached(&file, &opts, None).unwrap().motion);
        let table = again.motion.unwrap();
        assert_eq!(table.moving(), [1, 2, 3]);
        assert_eq!(table.frame_xf(0), again.dump.instances.iter().map(|i| i.xf).collect::<Vec<_>>());
        let at_end: Vec<_> = table.at(2.).1.iter().map(|t| [t[3], t[7], t[11]]).collect();
        assert_eq!(at_end, [[x as f32, 0., 0.], [6., 7., 0.], [6., 7., 0.], [0., 6., 12.]]);
    }
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

#[test]
fn automatic_variant_limit_matches_native_budget() {
    use crate::shapes::{SPEED_UP_FORMULAS, SPEED_UP_STEPS, can_speed_up};

    let x = Step { op: 1, a: 0, b: 0, c: 0, v: 0.0 };
    let small = Changing::new(vec![x]);
    let part = |formula| Part {
        body: 0,
        name: "body".into(),
        lo: [0.0; 3],
        hi: [1.0; 3],
        formula,
        paint: None,
        own: vec![small.clone(); NATIVE_VARIANTS + 1],
        named: vec![vec![0, NATIVE_VARIANTS as u32, NATIVE_VARIANTS as u32 + 1]],
        windows: Vec::new(),
        sets: Vec::new(),
    };
    let mut code = vec![x];
    code.extend((1..=SPEED_UP_STEPS).map(|i| Step { op: 15, a: i as u32 - 1, ..x }));
    for (mut parts, fits) in [
        (vec![part(small.clone())], true),
        ((0..=SPEED_UP_FORMULAS / (NATIVE_VARIANTS + 1)).map(|_| part(small.clone())).collect(), false),
        (vec![part(Changing::new(code.clone()))], false),
    ] {
        assert_eq!(!limit_variants(&mut parts, usize::MAX).is_empty(), fits);
        assert_eq!(can_speed_up(parts.iter().flat_map(|p| std::iter::once(&p.formula).chain(&p.own))), fits);
        for p in parts {
            let last = if fits { 0 } else { NATIVE_VARIANTS as u32 + 1 };
            assert_eq!(p.own.len(), NATIVE_VARIANTS + usize::from(!fits));
            assert_eq!(p.named[0], [0, NATIVE_VARIANTS as u32, last]);
        }
    }
    // (A whole formula past one shader is no formula to fall back on.)
    let mut parts = vec![part(Changing::new(code[..crate::shapes::SHADER_STEPS + 2].to_vec())), Part { body: 1, ..part(small.clone()) }];
    assert_eq!(limit_variants(&mut parts, usize::MAX), [1]);
    assert_eq!(parts[0].own.len(), NATIVE_VARIANTS + 1);
    assert_eq!(parts[1].own.len(), NATIVE_VARIANTS);
}

#[test]
fn a_motion_table_asks_each_span_once() {
    let asked = std::cell::RefCell::new(HashMap::<u64, usize>::new());
    let x = |t: f64| 20.0 * (8.0 * std::f64::consts::PI * t).sin();
    let at = |t: f64| {
        *asked.borrow_mut().entry(t.to_bits()).or_default() += 1;
        (vec![[1., 0., 0., x(t), 0., 1., 0., 0., 0., 0., 1., 0.]], true)
    };
    let off = |a: &[[f64; 12]], b: &[[f64; 12]], s: f64, truth: &[[f64; 12]]| (a[0][3] + (b[0][3] - a[0][3]) * s - truth[0][3]).abs();
    let (times, xfs, (worst, unchecked)) = table_moments(initial_times(0.0, 1.0, 4), 0.01, 0.0, Instant::now(), &at, &off);
    assert!(times.len() > 100 && xfs.len() == times.len() && unchecked == 0 && worst <= 0.01, "{} moments, {worst} mm off, {unchecked} unmeasured", times.len());
    let asked = asked.into_inner();
    let total: usize = asked.values().sum();
    assert_eq!(total, 2 * times.len() - 1, "placements asked for {} moments", times.len());
    for (t, x0) in times.iter().zip(&xfs) {
        assert_eq!(asked.get(&t.to_bits()), Some(&1), "moment {t} asked once");
        assert_eq!(x0[0][3], x(*t));
    }
    const ASKED: f64 = 0.381_966_011_250_105_2;
    for w in times.windows(2) {
        let m = w[0] + (w[1] - w[0]) * ASKED;
        assert_eq!(asked.get(&m.to_bits()), Some(&1), "span ({}, {}) probed once", w[0], w[1]);
    }
}

#[test]
fn an_unsplittable_span_stops_and_reports_unmeasured() {
    let t0 = 1.0f64;
    let t1 = t0.next_up();
    let at = |t: f64| (vec![[1., 0., 0., if t == t0 { 0.0 } else { 1.0 }, 0., 1., 0., 0., 0., 0., 1., 0.]], true);
    let off = |a: &[[f64; 12]], b: &[[f64; 12]], s: f64, truth: &[[f64; 12]]| (a[0][3] + (b[0][3] - a[0][3]) * s - truth[0][3]).abs();
    let (_, _, (_, unchecked)) = table_moments(initial_times(t0, t1, 4), 0.01, 0.0, Instant::now(), &at, &off);
    assert_eq!(unchecked, 1);
}

#[test]
fn a_failed_point_asked_is_unmeasured_once_and_never_measured() {
    let first = std::cell::Cell::new(true);
    let at = |t: f64| {
        let interior = ![0.0, 0.25, 0.5, 0.75, 1.0].contains(&t);
        let fails = interior && first.replace(false);
        (vec![[1., 0., 0., if fails { 0.0 } else { t }, 0., 1., 0., 0., 0., 0., 1., 0.]], !fails)
    };
    let off = |a: &[[f64; 12]], b: &[[f64; 12]], s: f64, truth: &[[f64; 12]]| (a[0][3] + (b[0][3] - a[0][3]) * s - truth[0][3]).abs();
    let (times, _, (worst, unchecked)) = table_moments(initial_times(0.0, 1.0, 4), 1.0, 0.0, Instant::now(), &at, &off);
    assert!(!first.get(), "a point was asked");
    assert_eq!((worst, unchecked), (0.0, 1), "{times:?}");
    assert_eq!(times, vec![0.0, 0.25, 0.5, 0.75, 1.0]);

    let at_mid = |t: f64| {
        let fails = t == 0.5;
        (vec![[1., 0., 0., if fails { 0.0 } else { t }, 0., 1., 0., 0., 0., 0., 1., 0.]], !fails)
    };
    let (_, _, (worst, unchecked)) = table_moments(initial_times(0.0, 1.0, 4), 1.0, 0.0, Instant::now(), &at_mid, &off);
    assert_eq!((worst, unchecked), (0.0, 2));
}

#[test]
fn a_small_body_far_from_the_origin_opens() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink");
    for (far, fit) in [(1e6, false), (1e6, true), (1e7, false), (1e7, true), (1e8, false), (10000000.5, false), (10000000.5, true), (-10000000.5, false)] {
        let src = format!("(import \"std\")\n(body far (shape (move (sphere 1) {far} 0 0)))");
        let doc = ink::load_str(&src, "far.ink", &dir).unwrap();
        let o = Options { fit, fit_seconds: 0.0, seconds: 0.0, boxes: 0, grid: 100.0, ..Default::default() };
        let opened = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| open_doc(doc, &dir.join("far.ink"), &o)));
        let opened = opened.unwrap_or_else(|_| panic!("the open panicked ({far} mm, fit {fit})")).unwrap();
        assert!(opened.boxes() > 0, "{far} mm, fit {fit}: no boxes");
        if fit {
            assert_eq!((opened.fit.bodies, opened.fit.unfit.len()), (1, 0), "{far} mm: {:?}", opened.fit);
        }
        assert!(f64::from(opened.dump.lo[0]) <= far - 1.0 && f64::from(opened.dump.hi[0]) >= far + 1.0, "{far} mm: {:?} {:?}", opened.dump.lo, opened.dump.hi);
        if let Err(e) = opened.scene() {
            panic!("{far} mm, fit {fit}: no scene: {e}");
        }
    }
    assert!(crate::scene::far_cut([9_999_984.0, 0.0, 0.0], [10_000_017.0, 4.0, 4.0], 8.0).is_some());
    assert!(crate::scene::far_cut([-10_000_017.0, 0.0, 0.0], [-9_999_984.0, 4.0, 4.0], 8.0).is_some());
    for cx in [10_000_000.5, -10_000_000.5] {
        let src = format!("(import \"std\")\n(body bar (shape (move (box 32 2 2) {cx} 0 0)))");
        let doc = ink::load_str(&src, "bar.ink", &dir).unwrap();
        let o = Options { fit: false, fit_seconds: 0.0, seconds: 0.0, boxes: 0, grid: 4.0, ..Default::default() };
        let opened = open_doc(doc, &dir.join("bar.ink"), &o).unwrap();
        if let Err(e) = opened.scene() {
            panic!("far bar at {cx}: no scene: {e}");
        }
    }
}

pub(super) struct Cliff;

#[derive(Clone)]
struct CliffReading([usize; 1]);

impl ink::lang::Form for CliffReading {
    fn name(&self) -> &str {
        "cliff"
    }
    fn provider(&self, _: &ink::lang::Doc) -> Option<Arc<dyn ink::lang::ParamProvider>> {
        Some(Arc::new(self.clone()))
    }
}

impl ink::lang::ParamProvider for CliffReading {
    fn name(&self) -> &str {
        "cliff"
    }
    fn owns(&self) -> &[usize] {
        &self.0
    }
    fn uses_t(&self) -> bool {
        true
    }
    fn provide(&self, params: &mut [f64], t: f64) -> Result<Option<String>, ink::lang::Refused> {
        if t > 0.5 {
            return Err(ink::lang::Refused::outside(format!("no solution at t = {t}")));
        }
        params[self.0[0]] = t;
        Ok(None)
    }
}

impl ink::lang::Package for Cliff {
    fn name(&self) -> &'static str {
        "cliff"
    }
    fn forms(&self) -> &'static [&'static str] {
        &[]
    }
    fn read(&self, r: &mut ink::lang::Reader, form: &ink::lang::sexp::Sexp, head: &str, _: &[ink::lang::sexp::Sexp]) -> Result<Arc<dyn ink::lang::Form>, ink::InkError> {
        Err(r.err(form, format!("cliff reads no form '{head}'")))
    }
    fn values(&self) -> &'static [&'static str] {
        &["cliff"]
    }
    fn value(&self, r: &mut ink::lang::Reader, e: &ink::lang::sexp::Sexp, _: &str, _: &[ink::lang::sexp::Sexp]) -> Result<ink::lang::Value, ink::InkError> {
        let k = r.derived("cliff");
        r.solved(k);
        r.keep("cliff", "cliff", e, Arc::new(CliffReading([k])))?;
        Ok(ink::lang::Value::Field(r.graph().var(ink::graph::Var::Param(k as u32)), None))
    }
}

#[test]
fn a_failed_solve_at_a_moment_is_said_not_silent() {
    static REGISTRY: std::sync::OnceLock<ink::lang::Registry> = std::sync::OnceLock::new();
    let registry = REGISTRY.get_or_init(|| ink::registry_with(&[&Cliff]));
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink");
    let open_src = |src: &str| {
        let doc = ink::lang::Doc::load_str_in(registry, src, "cliff-test", &dir, &[]).unwrap_or_else(|e| panic!("{e:?}"));
        assert!(doc.solves.iter().any(|s| s.on_t), "the cliff is a solve on t");
        open_doc(doc, &dir.join("cliff-test.ink"), &Options { seconds: 0.0, boxes: 0, grid: 100.0, fit: false, ..Default::default() }).unwrap()
    };
    let moved = |span: &str| {
        format!(
            "(import \"std\")\n(t-span 0 {span})\n(def c (cliff))\n\
            (body ball (shape (sphere (+ 2 c))))\n\
            (body block (shape (box 4 4 4)))\n\
            (assembly root (instance ball ball) (instance block block (at (move (* 10 c) 0 0))))"
        )
    };
    let fine = open_src(&moved("0.5s"));
    assert!(fine.notes.is_empty(), "{:?}", fine.notes);
    assert!(fine.motion.is_some() && fine.motion_off.1 == 0, "{:?}", fine.motion_off);
    let cliff = open_src(&moved("1s"));
    assert!(cliff.motion.is_some());
    assert!(cliff.motion_off.1 > 0, "the failed moments counted unmeasured: {:?}", cliff.motion_off);
    assert!(cliff.notes.iter().any(|n| n.starts_with("the motion table: the kernel's solve failed at")), "{:?}", cliff.notes);
    assert!(cliff.notes.iter().any(|n| n.starts_with("the shapes and paints that read a solve on t: the kernel's solve failed at")), "{:?}", cliff.notes);
    assert!(cliff.notes.iter().all(|n| n.contains("no solution at t =")), "{:?}", cliff.notes);
}

#[test]
fn table_moments_keeps_exact_declared_endpoints() {
    let (t0, t1) = (-1.0_f64, 0.0002_f64);
    assert_ne!(t0 + (t1 - t0) * 1.0, t1, "floating-point cancellation case");
    let id = vec![[1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]];
    let at = |_t: f64| (id.clone(), true);
    let off = |_a: &[[f64; 12]], _b: &[[f64; 12]], _s: f64, _truth: &[[f64; 12]]| 0.0;
    let (times, _, _) = table_moments(initial_times(t0, t1, 4), 0.1, 0.0, Instant::now(), &at, &off);
    assert_eq!(times[0], t0);
    assert_eq!(*times.last().unwrap(), t1);
}

#[test]
fn adaptive_windows_collapses_stationary_envelope_and_keeps_sweeping_tight() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink");
    // Stationary-envelope deforming body (surface phase shifts in place over 2s).
    let stationary_src = "(import \"std\")\n(t-span 0 2s)\n\
        (body ripple (shape (+ (box 24 6 4) (* 0.25 (sin (+ (* 2 x) (* 12 (/ t 1s))))))))";
    let doc = ink::load_str(stationary_src, "ripple.ink", &dir).unwrap();
    let o = Options { fit: false, fit_seconds: 0.0, seconds: 0.5, grid: 80.0, ..Default::default() };
    let opened = open_doc(doc, &dir.join("ripple.ink"), &o).unwrap();
    assert_eq!(opened.shapes.parts.len(), 1);
    let p = &opened.shapes.parts[0];
    assert_eq!(p.windows.len(), 1, "stationary-envelope body should collapse to 1 window");
    assert!(!p.windows[0].is_empty());
    assert!(p.windows[0].iter().all(|b| b.2.is_finite() && b.2 > 0.0 && b.2 <= 64.0), "expected finite Lipschitz bounds on all leaves");

    // Spatially sweeping body (moves 60 mm across space over 2s).
    let sweeping_src = "(import \"std\")\n(t-span 0 2s)\n\
        (body glider (shape (move (sphere 4) (* 30 (/ t 1s)) 0 0)))";
    let doc = ink::load_str(sweeping_src, "glider.ink", &dir).unwrap();
    let opened = open_doc(doc, &dir.join("glider.ink"), &o).unwrap();
    assert_eq!(opened.shapes.parts.len(), 1);
    assert!(opened.shapes.parts[0].windows.len() > 4, "spatially sweeping body must retain tight time windows, got {}", opened.shapes.parts[0].windows.len());
}

#[test]
fn on_of_resolves_structured_rest_paths() {
    let src = "(import \"std\")\n\
        (body b (shape (box 4 4 4)) (frame top (at (move 0 0 2))))\n\
        (assembly (sub (base (at (move 0 0 0))))\n\
          (instance child b (at base)))\n\
        (assembly root\n\
          (instance anchor b)\n\
          (instance sibling b (at (frame-of anchor top)))\n\
          (instance nested (sub (frame-of anchor top))))";
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink");
    let mut doc = ink::load_str(src, "rest.ink", &dir).unwrap();
    let items = doc.items("root").unwrap();
    let by_label = |label: &str| on_of(items.iter().find(|it| it.label == label).unwrap());
    assert_eq!(by_label("root/sibling"), vec!["root/anchor".to_owned()]);
    assert_eq!(by_label("root/nested/child"), vec!["root/anchor".to_owned()]);
}

#[test]
fn parallel_subdivide_and_heavy_body_refinement_pack_cleanly() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink");
    // Non-cubic heavy body with `repeat-polar` + `fillet-union` (CornerReach + jump ops)
    // alongside a simple box body: verifies `subdivide_cell_par` matches serial `subdivide_cell`
    // cell-for-cell and that uniform heavy-body refinement packs cleanly into `scene.rs`
    // (`lg[0] == lg[1] == lg[2]`) even when global refinement stops early on a tight budget.
    let src = "(import \"std\")\n\
        (body block (shape (box 20 8 4)))\n\
        (body hub (shape (fillet-union (cylinder-z 12 6) (repeat-polar 6 (move (box 18 3 6) 10 0 0)) 1.0 90)))\n\
        (assembly root (instance block block (at (move -30 0 0))) (instance hub hub))";
    let mut doc = ink::load_str(src, "heavy.ink", &dir).unwrap();
    let (items, _) = items(&mut doc).unwrap();
    let ctx = doc.ctx(&[], 0.0).unwrap();
    let hub = items.iter().find(|it| it.label == "root/hub").unwrap();
    let tape = Arc::new(Tape::new(&doc.g, hub.shape));
    let lo = [-20.0, -20.0, -4.0];
    let hi = [20.0, 20.0, 4.0];
    let memo = TapeMemo::new();
    let mut serial = Vec::new();
    subdivide_cell(&tape, FrontierCell { lo, hi, tape: None, depth: 0 }, &ctx, 4.0, &memo, &|| false, &mut serial);
    let parallel = subdivide_cell_par(&tape, FrontierCell { lo, hi, tape: None, depth: 0 }, &ctx, 4.0, 8, &memo, &|| false);
    assert!(!serial.is_empty());
    assert_eq!(
        serial.iter().map(|c| (c.lo, c.hi, c.depth)).collect::<Vec<_>>(),
        parallel.iter().map(|c| (c.lo, c.hi, c.depth)).collect::<Vec<_>>(),
        "parallel subdivide must match serial subdivide cell-for-cell"
    );
    assert!(subdivide_cell_par(&tape, FrontierCell { lo, hi, tape: None, depth: 0 }, &ctx, 4.0, 8, &memo, &|| true).is_empty(), "cancelled subdivide must exit immediately");

    // With `seconds: 1e-9` (exhausted immediately), both global refinement and heavy refinement
    // stop cleanly and produce a packable scene without panicking or breaking leaf alignment.
    let doc = ink::load_str(src, "heavy.ink", &dir).unwrap();
    let tiny = Options { fit: false, fit_seconds: 0.0, seconds: 1e-9, grid: 64.0, ..Default::default() };
    let opened_tiny = open_doc(doc, &dir.join("heavy.ink"), &tiny).unwrap();
    assert!(opened_tiny.boxes() > 0);
    opened_tiny.scene().expect("tiny-budget open must pack cleanly into Scene");

    // With `boxes` small enough to stop global refinement early, staged heavy-body refinement
    // refines `hub` uniformly without exceeding `o.boxes` and packs cleanly into `Scene`.
    let doc = ink::load_str(src, "heavy.ink", &dir).unwrap();
    let o = Options { fit: false, fit_seconds: 0.0, seconds: 10.0, boxes: 4000, grid: 64.0, ..Default::default() };
    let opened = open_doc(doc, &dir.join("heavy.ink"), &o).unwrap();
    assert!(opened.boxes() > 0 && opened.boxes() <= o.boxes, "heavy refinement must respect box cap: {} > {}", opened.boxes(), o.boxes);
    assert!(opened.box_mm <= 4.0, "expected refined boxes <= 4 mm, got {}", opened.box_mm);
    opened.scene().expect("heavy-body refined open must pack cleanly into Scene");
}

/// A model of a painted plate (its scene `moving`, as a large robot's), a pin placed twice and a
/// ball; `pin` and `plate` its pin's and plate's shapes.
fn plate_pin_ball(pin: &str, plate: &str) -> String {
    format!(
        "(import \"std\")\n(body plate (shape {plate}) (attr color (mix (vec 1 0 0) (vec 0 0 1) (clamp (+ 0.5 (* 0.1 x)) 0 1))))\n(body pin (shape {pin}))\n(body ball (shape (sphere 3)))\n(assembly root (instance plate plate) (instance pin pin (at (move 0 0 6))) (instance pin2 pin (at (move 8 0 6))) (instance ball ball (at (move -8 0 6))))\n"
    )
}

#[test]
fn bodies_open_in_the_order_first_named_and_reopen_alike() {
    let file = model("order", &plate_pin_ball("(cylinder-z 2 12)", "(box 20 10 4)"));
    let o = Options { grid: 60.0, fit_grid: 60.0, ..Options::default() };
    let (a, b) = (open(&file, &o).unwrap(), open(&file, &o).unwrap());
    let names = |o: &Opened| o.body_info.iter().map(|b| b.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&a), names(&b));
    assert_eq!((a.dump.bodies.len(), a.dump.instances.len()), (3, 4), "{:?}", names(&a));
    assert_eq!(a.dump.instances.iter().map(|i| i.body).collect::<Vec<_>>(), [0, 1, 1, 2]);
    // (No colour of its own: the palette's for its index.)
    let palette = ink::lang::look::PALETTE[1];
    assert_eq!(a.looks[1][..3], palette[..3]);
    assert_eq!(a.looks, b.looks);
    assert_eq!(a.keys, b.keys);
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

#[test]
fn a_reopen_takes_its_paints_cells_from_the_cache() {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink/wide-paint.ink");
    let (o, cache) = (Options { grid: 50.0, fit_grid: 50.0, ..Options::default() }, BodyCache::new());
    let cells = |o: &Opened| o.shapes.parts.iter().find_map(|p| p.paint.as_ref()?.cells.clone()).expect("a paint split into cells");
    let (a, b) = (open_cached(&file, &o, Some(&cache)).unwrap(), open_cached(&file, &o, Some(&cache)).unwrap());
    assert!(Arc::ptr_eq(&cells(&a), &cells(&b)), "the second open's cells are the first's");
    cache.clear();
    assert!(!Arc::ptr_eq(&cells(&a), &cells(&open_cached(&file, &o, Some(&cache)).unwrap())));
}

#[test]
fn a_small_cut_in_a_large_scene_appends_the_changed_shape_even_with_the_same_bounds() {
    let text = |r| plate_pin_ball(&format!("(subtract (cylinder-z 3 12) (cylinder-z {r} 16))"), "(box 20 10 4)");
    let file = model("patch-cut", &text(1));
    let options = Options { grid: 60.0, fit_grid: 60.0, ..Options::default() };
    let cache = BodyCache::new();
    let before = open_cached(&file, &options, Some(&cache)).unwrap();
    let keys = before.keys.clone();
    let (mut scene, _, _) = before.scene().unwrap();
    // Pad the unused end to the former 64 MiB bank limit.
    scene.surf.resize(1 << 24, 0.0);
    let tail = scene.meta.len() + scene.tree.len() + scene.surf.len();
    let pin = scene.placing[1];
    std::fs::write(&file, text(2)).unwrap();
    let after = open_cached(&file, &options, Some(&cache)).unwrap();
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    assert_eq!(keys.changed(&after.keys), Some(vec![1]));
    let (patched, _, _, patch) = after.scene_after(Some((scene, &keys))).unwrap();
    let patch = patch.expect("a small change fits above 64 MiB");
    assert_eq!(patch.at as usize, tail);
    assert!(!patch.words.is_empty());
    assert_eq!(patched.placing[1].bounds, pin.bounds);
    assert_ne!(patched.placing[1].root, pin.root);
}

#[test]
fn a_reload_patches_the_bodies_it_changed_alone() {
    let text = plate_pin_ball("(cylinder-z 2 12)", "(box 20 10 4)");
    let file = model("patch", &text);
    let (o, cache) = (Options { grid: 60.0, fit_grid: 60.0, ..Options::default() }, BodyCache::new());
    let open = || open_cached(&file, &o, Some(&cache)).unwrap();
    let first = open();
    let keys = first.keys.clone();
    assert_eq!(keys.bodies.iter().map(|b| b.map(|b| b.1)).collect::<Vec<_>>(), [Some(false), Some(true), Some(true)], "the painted plate is not boxes alone");
    let (s, first_t, _) = first.scene().unwrap();
    assert!(s.moving.is_some());

    // The same again: nothing built, the words as they were.
    let again = open();
    assert_eq!(keys.changed(&again.keys), Some(vec![]));
    let (same, _, _, patch) = again.scene_after(Some((s.clone(), &keys))).unwrap();
    let patch = patch.expect("patched");
    assert!(patch.words.is_empty() && patch.at as usize == s.meta.len() + s.tree.len() + s.surf.len());
    assert_eq!((same.boxes, same.surf.len()), (s.boxes, s.surf.len()));

    // The pin longer: the pin alone built again, its words after all the scene's.
    std::fs::write(&file, plate_pin_ball("(cylinder-z 2 14)", "(box 20 10 4)")).unwrap();
    let edited = open();
    assert_eq!(keys.changed(&edited.keys), Some(vec![1]));
    let edited_keys = edited.keys.clone();
    let (patched, t, motion, patch) = edited.scene_after(Some((s.clone(), &keys))).unwrap();
    let patch = patch.expect("patched");
    let (whole, whole_t, _) = open().scene().unwrap();
    assert!(!patch.words.is_empty());
    assert_eq!(patched.meta, s.meta, "the words before are kept");
    assert_eq!(patched.tree, s.tree);
    assert_eq!(patched.surf[..s.surf.len()], s.surf[..]);
    assert_eq!(patched.surf.len(), s.surf.len() + patch.words.len());
    assert_eq!(patched.boxes, whole.boxes);
    assert_eq!((patched.lo, patched.hi), (whole.lo, whole.hi));
    assert_eq!(patched.placing.len(), whole.placing.len());
    for k in [0, 2] {
        assert_eq!(patched.placing[k].root, s.placing[k].root, "body {k} unchanged");
    }
    let p = patched.placing[1];
    assert!(p.root as usize >= s.tree.len() + s.surf.len(), "the pin's tree in the patch");
    assert_eq!((p.n, p.anchor, p.depth, p.la), (whole.placing[1].n, whole.placing[1].anchor, whole.placing[1].depth, whole.placing[1].la));
    assert_eq!(t.looks, whole_t.looks);
    assert_eq!(t.irec, whole_t.irec);
    // A delta a client takes: the patch's words, no shader code.
    let names: Vec<String> = (0..patched.inst_body.len()).map(|i| format!("part {i}")).collect();
    let delta = crate::bundle::encode_delta(3, 4, &patch, "patch", &names, &patched, &t, motion.as_ref(), None, crate::bundle::Frame::Gzipped).unwrap();
    let (whole_bundle, _) = crate::bundle::encode("patch", &names, &patched, &t, motion.as_ref(), crate::bundle::Frame::Gzipped).unwrap();
    assert!(delta.len() < whole_bundle.len() / 2, "{} of {}", delta.len(), whole_bundle.len());
    let (magic, version, manifest, bin) = crate::bundle::decode(&delta).unwrap();
    assert_eq!((&magic, version), (b"INKD", 2));
    assert_eq!((manifest["base_revision"].as_u64(), manifest["revision"].as_u64(), manifest["base_geo_words"].as_u64()), (Some(3), Some(4), Some(patch.at as u64)));
    assert_eq!(manifest["geo_mode"], "append");
    assert_eq!(manifest["patch_geo_bytes"], patch.words.len() * 4);
    assert!(manifest.get("compiled_groups").is_none() && manifest.get("interp").is_none(), "no shader code in a delta");
    assert_eq!(manifest["geo_bytes"].as_u64(), Some((patch.at as u64 + patch.words.len() as u64) * 4));
    assert_eq!(bin[..patch.words.len() * 4], *bytemuck::cast_slice::<u32, u8>(&patch.words));
    if let Some(picture) = render(&patched, &t) {
        assert!(Some(&picture) == render(&whole, &whole_t).as_ref(), "the patched scene draws as the one built whole");
        assert!(Some(&picture) != render(&s, &first_t).as_ref(), "(the pin's edit in the picture)");
    }

    // The plate changed (painted: not boxes alone): built whole.
    std::fs::write(&file, plate_pin_ball("(cylinder-z 2 14)", "(box 22 10 4)")).unwrap();
    let plate = open();
    assert_eq!(edited_keys.changed(&plate.keys), None);
    assert!(plate.scene_after(Some((patched.clone(), &edited_keys))).unwrap().3.is_none());
    // A body more: built whole.
    std::fs::write(&file, text.replace("(instance ball ball", "(instance cube cube) (instance ball ball").replace("(body ball", "(body cube (shape (box 2 2 2)))\n(body ball"))
        .unwrap();
    assert_eq!(edited_keys.changed(&open().keys), None);
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

/// A scene's picture on this machine's GPU, if it has one.
fn render(s: &Scene, t: &Tables) -> Option<Vec<u8>> {
    use crate::lit::shots;
    let _gpu = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
        eprintln!("SKIPPED: no GPU here");
        return None;
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor { required_limits: adapter.limits(), ..Default::default() })).unwrap();
    let (w, h) = (64u32, 64u32);
    let mut s = s.clone();
    let eye = [40.0, -40.0, 30.0];
    let cam = shots::Cam {
        eye: [40.0, -40.0, 30.0, 0.0],
        right: [std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2, 0.0, 0.0],
        up: [-0.3, 0.3, 0.905, 0.0],
        fwd: [-0.64, 0.64, -0.42, 0.0],
        scale: 0.5,
        aspect: 1.0,
        width: w,
        height: h,
    };
    let shot = shots::Shot { flags: shots::LOOKS | shots::SHADOW | shots::GROUND | shots::CLEAR, ..Default::default() };
    let light = shots::light(&shot, s.lo, s.hi, 35.0, w, t.roots);
    let p =
        crate::lit::Passes::new_with_geo_cap(&device, &queue, &s, t, (w * h) as u64, 0, false, crate::shapes::March::Sampling, true, crate::frame::GEO_BANK0_MAX_WORDS).unwrap();
    p.set(&queue, &mut s, eye, &cam, &light);
    let mut enc = device.create_command_encoder(&Default::default());
    p.encode(&mut enc, w, h, &light, true, &mut |_, _, _| None);
    queue.submit([enc.finish()]);
    Some(crate::readback::read(&device, &queue, &p.image, 0, (w * h * 4) as u64))
}

#[test]
fn a_spinning_plate_frames_the_diagonal_without_phantom_vertical_travel() {
    let file = model(
        "spinning-plate",
        r#"(import "std")
        (t-span 0 6s)
        (body plate (shape (box 120 120 6)))
        (assembly root (instance disk plate (at) (turn z (* 60deg/s t))))"#,
    );
    let o = open_cached(&file, &Options::default(), None).unwrap();
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    assert!(o.motion.is_some());
    let (lo, hi) = (o.dump.lo, o.dump.hi);
    for axis in [0, 1] {
        let r = 60.0 * std::f32::consts::SQRT_2;
        assert!(lo[axis] <= -r && hi[axis] >= r, "lost a rotating corner: {lo:?} {hi:?}");
        assert!(hi[axis] - lo[axis] < 190.0, "oversized frame: {lo:?} {hi:?}");
    }
    assert!(lo[2] <= -3.0 && hi[2] >= 3.0 && hi[2] - lo[2] < 24.0, "vertical extent: {lo:?} {hi:?}");
}

#[test]
fn thin_parts_keep_both_faces_in_a_large_scene() {
    let file = model(
        "thin",
        r#"(import "std")
(body frame (shape (box 300 300 20)))
(body washer (shape (subtract (cylinder-z 3.5 0.5) (cylinder-z 1.6 2))))
(body sheet (shape (box 200 150 0.5)))
(body housing (shape (box 13 6 7)))
(body blade (shape (box 16.7 4 0.6)))
(assembly root (instance base frame) (instance left washer (at (move 20 0 11))) (instance right washer (at (move -20 0 11))) (instance shim sheet (at (move 0 0 12))) (instance switch housing (at (move 0 0 18))) (instance lever blade (at (move 0 0 22))))"#,
    );
    let opened = open(&file, &Options { fit_seconds: 0.0, ..Options::default() }).unwrap();
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    assert!(opened.undrawn.is_empty() && opened.left_out.is_empty());
    assert_eq!(opened.dump.instances.iter().map(|i| i.body).collect::<Vec<_>>(), [0, 1, 1, 2, 3, 4]);
    // The viewport intersects fitted surfaces directly. At a point in the material,
    // both face planes must be present in the cells traversed by a vertical ray.
    for (body, x, half) in [(0, 0., 10.), (1, 2.5, 0.25), (2, 0., 0.25), (3, 0., 3.5), (4, 0., 0.3)] {
        let d = opened.store(body).unwrap();
        for z in [-half, half] {
            assert!(
                d.cells.iter().any(|c| {
                    if !(0..3).all(|i| (c.lo[i]..=c.hi[i]).contains(&[x, 0., z as f32][i])) {
                        return false;
                    }
                    let p = d.programs[c.program as usize];
                    d.atom_idx[p.qoffset as usize..][..p.qcount as usize].iter().any(|&a| {
                        let atom = d.atoms[a as usize];
                        if atom.p < 0 || atom.k != 0.0 {
                            return false;
                        }
                        let q = d.quads[atom.p as usize].c;
                        q[3] != 0. && q[1] == 0. && q[2] == 0. && q[4..].iter().all(|&v| v == 0.) && (-q[0] / q[3] - z).abs() < 1e-6
                    })
                }),
                "body {body}, z={z}, {:?}",
                d.quads
            );
        }
    }
}

#[test]
fn stopping_the_default_field_search_does_not_select_an_earlier_shape() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink");
    let mut doc = ink::load_str(include_str!("../../tests/ink/defs.ink"), "defs.ink", &dir).unwrap();
    // Start with the unbounded ground. A stop in its proof or before the next field ends selection.
    let started = AtomicBool::new(false);
    let result = bodies::items_until(&mut doc, None, &|| started.swap(true, Ordering::Relaxed));
    assert!(matches!(result, Err(e) if e == "cancelled"));
    assert_eq!(items(&mut doc).unwrap().1, "definition ring");
}

#[test]
fn a_body_past_the_window_is_opened_again_once_however_late_its_proof() {
    // A rail to 0.8 m, its formula too long to be proved as it is bounded: taken to end within the kernel's window, then
    // proved not to. Opened again for that, it is to be the last time, though no proof is ever back in time.
    let links: String = (0..120).map(|k| format!(" (move (box 9 4 4) {} 0 0)", 7 * k)).collect();
    let file = model("proved-late", &format!("(import \"std\")\n(body rail (shape (min{links})))\n(assembly root (instance rail rail))\n"));
    let o = Options { grid: 100.0, fit: false, ..Options::default() };
    let mut shown = Vec::new();
    bodies::PROVE_LATE.store(true, Ordering::Relaxed);
    let last = open_refining(&file, &o, &BodyCache::new(), false, &Arc::default(), |m| {
        shown.push(m.dump.bodies[0].hi[0]);
        if shown.len() < 4 { Ok(()) } else { Err("opened again and again".into()) }
    });
    bodies::PROVE_LATE.store(false, Ordering::Relaxed);
    let last = last.map_err(|e| e.message).unwrap();
    assert_eq!(last.fit.pending, 0);
    assert!(last.dump.bodies[0].hi[0] > 830.0, "drawn as far as it goes: {:?}", last.dump.bodies[0].hi);
    // (Shown once, cut at the window, while its proof was on its way.)
    assert!(shown.len() == 1 && shown[0] < 510.0, "{shown:?}");
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

#[test]
fn an_apps_first_picture_waits_on_no_proof() {
    // As the viewer's, its proof never back at once: a rail that ends in the window; one that goes on past it; and one that
    // ends in it, with a piece of it far outside. Whatever is shown on the way, the open comes to what one that proves
    // first makes.
    let rail = |n: usize| (0..n).map(|k| format!(" (move (rotate-x (box 9 4 4) {k}) {} 0 0)", 7 * k)).collect::<String>();
    // Whether each first picture goes as far as the model; none where the time a picture is given is enough for the proof too.
    let cases = [(rail(20), 0.0, vec![true]), (rail(20), 30.0, vec![]), (rail(120), 0.0, vec![true]), (rail(120), 30.0, vec![])];
    let apart = rail(20) + " (move (box 9 4 4) 800 0 0)";
    for (links, budget, reach) in cases.into_iter().chain([(apart.clone(), 0.0, vec![false, true]), (apart, 30.0, vec![])]) {
        let file =
            model("app-proved-late", &format!("(import \"std\")\n(body rail (shape (min{links})) (attr color (vec (* 0.001 x) 0.5 0.5)))\n(assembly root (instance rail rail))\n"));
        let o = Options { grid: 100.0, fit_grid: 100.0, fit_seconds: 0.0, ..Options::default() };
        let whole = open_cached(&file, &o, Some(&BodyCache::new())).unwrap();
        let mut firsts = Vec::new();
        bodies::PROVE_LATE.store(true, Ordering::Relaxed);
        let opened = open_progressive(&file, &o, &BodyCache::new(), budget, &Arc::default(), &|_| {}, |f| {
            if let PreviewFrame::First(p) = f {
                assert!(p.fit.pending > 0, "a first picture is not the last");
                firsts.push(p.dump.bodies[0].hi == whole.dump.bodies[0].hi);
            }
            if firsts.len() < 4 { Ok(()) } else { Err("opened again and again".into()) }
        });
        bodies::PROVE_LATE.store(false, Ordering::Relaxed);
        let opened = opened.unwrap();
        assert_eq!(firsts, reach, "{links}, {budget} s");
        assert_eq!((opened.fit.pending, opened.windowed.clone()), (0, whole.windowed.clone()));
        let bytes = |m: Opened| {
            let names = m.labels.clone();
            let (s, t, motion) = m.scene().unwrap();
            crate::bundle::encode("m", &names, &s, &t, motion.as_ref(), crate::bundle::Frame::Plain).unwrap().0
        };
        assert!(bytes(opened) == bytes(whole), "{reach:?}, {budget} s");
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }
}

#[test]
fn a_first_picture_waits_on_no_moving_shapes_bounds() {
    // A shape that reads t is boxed where the span starts for the first picture. Its bounds over
    // the span (seconds of proof on a turning pulley) settle after it, and what is made from them
    // is what an open that never deferred them makes, byte for byte.
    let text = "(import \"std\")\n(t-span 0 1s)\n(body pin (shape (box 4 4 4)))\n(body slide (shape (move (box 4 4 4) (* 40 (/ t 1s)) 0 0)))\n(assembly root (instance pin pin) (instance slide slide (at (move 0 20 0))))\n";
    let file = model("deferred-bounds", text);
    let o = Options { grid: 50.0, fit_grid: 50.0, fit_seconds: 0.0, ..Options::default() };
    let bundle = |m: Opened| {
        let names = m.labels.clone();
        let (s, t, motion) = m.scene().unwrap();
        crate::bundle::encode("m", &names, &s, &t, motion.as_ref(), crate::bundle::Frame::Plain).unwrap().0
    };
    let exact = open_cached(&file, &o, Some(&BodyCache::new())).unwrap();
    let wide = |m: &Opened| m.dump.bodies.iter().map(|b| b.hi[0] - b.lo[0]).fold(0f32, f32::max);
    assert!(wide(&exact) > 40.0, "the slide is bounded over its whole travel: {:?}", exact.dump.bodies);

    let exact = bundle(exact);
    // Unsettled, the slide is boxed where it starts. The pin is fitted within the budget or not:
    // either way the exact pass after the picture keys it again from its own tape.
    SETTLE_LATE.store(true, Ordering::Relaxed);
    let cache = BodyCache::new();
    for seconds in [0.0, 30.0] {
        let cancel = Arc::new(AtomicBool::new(false));
        let mut first = None;
        let opened = open_progressive(&file, &o, &cache, seconds, &cancel, &|_| {}, |f| {
            if let PreviewFrame::First(p) = f {
                first = Some(p);
            }
            Ok(())
        })
        .unwrap();
        let first = first.expect("a picture before the slide's bounds settle");
        assert!(first.fit.pending > 0 && first.motion.is_none(), "{seconds} s: {:?}", first.fit);
        assert_eq!(first.fit.bodies, if seconds > 0.0 { 1 } else { 0 }, "{seconds} s: the pin fitted within the budget");
        assert!(wide(&first) < 10.0, "{seconds} s: the slide boxed where it starts: {:?}", first.dump.bodies);
        assert!(opened.windowed.is_empty());
        assert!(bundle(opened) == exact, "{seconds} s: settled bounds draw what an undeferred open draws");
    }
    SETTLE_LATE.store(false, Ordering::Relaxed);
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

#[test]
fn motion_cache_keeps_deterministic_unsplittable_spans_and_skips_timeouts() {
    use super::motion::table_moments_par;

    // A step jump cannot be refined below `min_span`, leaving `unchecked > 0` even when it
    // completes cleanly within the time budget: `timed_out` must be `false` so the table is kept.
    let step_at = |ts: &[f64]| ts.iter().map(|&t| vec![[if t < 0.5 { 0.0 } else { 10.0 }, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]]).collect();
    let diff = |a: &[[f64; 12]], b: &[[f64; 12]], u: f64, m: &[[f64; 12]]| {
        let interp = a[0][0] + (b[0][0] - a[0][0]) * u;
        (m[0][0] - interp).abs()
    };
    let (_, _, (_, unchecked), timed_out) = table_moments_par(vec![0.0, 1.0], 0.01, &|_| false, &step_at, &diff);
    assert!(unchecked > 0, "step discontinuity should leave an unsplittable span");
    assert!(!timed_out, "deterministic unsplittable span must not mark table timed_out");

    // With its time already up, refinement stops early and must report `timed_out = true`.
    let (_, _, _, timed_out) = table_moments_par(vec![0.0, 1.0], 0.01, &|_| true, &step_at, &diff);
    assert!(timed_out, "expired budget must report timed_out so partial tables are not cached");
}

#[test]
fn late_excursion_outside_the_three_probes_is_bounded() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink");
    let src = r#"(import "std") (t-span 0 1s)
        (body pulse (shape (move (sphere 2) (select (- (abs (- (/ t 1s) 0.875)) 0.001) 100 0) 0 0)))"#;
    let doc = ink::load_str(src, "pulse.ink", &dir).unwrap();
    let o = Options { fit: false, seconds: 0.0, grid: 80.0, ..Default::default() };
    let opened = open_doc(doc, &dir.join("pulse.ink"), &o).unwrap();
    assert!(opened.dump.lo[0] <= -2.0 && opened.dump.hi[0] >= 102.0);
}

#[test]
fn coarse_slab_bounds_falls_back_when_moving_body_exceeds_domain() {
    // Default domain is [-500, 500]^3: the body stays near the origin for most slabs and spikes
    // to x = 650 (well outside the 500 mm domain) in one late slab, exercising SlabReach::Fallback.
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink");
    let src = r#"(import "std") (t-span 0 1s)
        (body spike (shape (move (sphere 2) (select (- (abs (- (/ t 1s) 0.9)) 0.01) 650 0) 0 0)))"#;
    let doc = ink::load_str(src, "spike.ink", &dir).unwrap();
    let o = Options { fit: false, seconds: 0.0, grid: 80.0, ..Default::default() };
    let opened = open_doc(doc, &dir.join("spike.ink"), &o).unwrap();
    assert!(opened.dump.lo[0] <= -2.0 && opened.dump.hi[0] >= 652.0, "got bounds {:?}..{:?}", opened.dump.lo, opened.dump.hi);
}

#[test]
fn scene_bounds_and_motion_bounds_ignore_non_finite_transforms() {
    let dummy = bodies::dummy_tape();
    let b = bodies::Source {
        name: "b".into(),
        tape: dummy,
        timed: false,
        lo: [-1.0, -2.0, -3.0],
        hi: [1.0, 2.0, 3.0],
        look: [0.5; 6],
        finish: looks::Finish::default(),
        paint: Vec::new(),
        info: BodyInfo { name: "b".into(), def_key: "b".into(), material: None, density_kg_m3: None, catalog: None, frames: Vec::new(), guess: None },
    };
    let ok = [1.0f32, 0.0, 0.0, 10.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let inf_xf = [1.0f32, 0.0, 0.0, f32::INFINITY, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let nan_xf = [f32::NAN, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let instances = vec![crate::scene::Instance { body: 0, xf: ok }, crate::scene::Instance { body: 0, xf: inf_xf }, crate::scene::Instance { body: 0, xf: nan_xf }];
    let (mut lo, mut hi) = bodies::scene_bounds(&instances, &[b]);
    assert_eq!(lo, [9.0, -2.0, -3.0]);
    assert_eq!(hi, [11.0, 2.0, 3.0]);

    // Motion bounds expansion must likewise preserve finite bounds if a frame carries a non-finite transform.
    let b2 = bodies::Source {
        name: "b".into(),
        tape: bodies::dummy_tape(),
        timed: false,
        lo: [-1.0, -2.0, -3.0],
        hi: [1.0, 2.0, 3.0],
        look: [0.5; 6],
        finish: looks::Finish::default(),
        paint: Vec::new(),
        info: BodyInfo { name: "b".into(), def_key: "b".into(), material: None, density_kg_m3: None, catalog: None, frames: Vec::new(), guess: None },
    };
    let moved_ok = [1.0f32, 0.0, 0.0, 20.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let table = Table::from_tracks(vec![0.0, 1.0], vec![ok, inf_xf], vec![(vec![0], vec![ok, moved_ok]), (vec![1], vec![inf_xf, nan_xf])]);
    motion::expand_motion_bounds(&table, &|_| (b2.lo, b2.hi), &mut lo, &mut hi);
    assert!(lo.iter().chain(&hi).all(|v| v.is_finite()), "motion bounds poisoned: lo={lo:?} hi={hi:?}");
    assert!(hi[0] >= 21.0 && lo[0] <= 9.0, "expected swept finite bounds to include [9, 21], got lo={lo:?} hi={hi:?}");
}

/// The fit and formula keys hash a tape lowered, which drops what the kernel's bounds read of a
/// `Within`'s range and a `Lipschitz`'s slope: tapes alike but there must not share a kept fit or
/// kept windows (each made from bounds the other's tape does not give), while the same tape keys
/// alike, and a tape promising neither keys as it did (no kept fit or pack is missed for it).
#[test]
fn keys_tell_apart_tapes_lowered_alike_but_promising_otherwise() {
    use ink::graph::{BinOp, Graph, Var};
    let source = |range: [f64; 2], slope: Option<f64>| {
        let mut g = Graph::new();
        let x = g.var(Var::X);
        let w = g.within(range[0], range[1], 1.5, 7);
        let mut f = g.bin(BinOp::Sub, x, w);
        if let Some(k) = slope {
            let k = g.constant(k);
            f = g.lipschitz(f, k);
        }
        let info = BodyInfo { name: "b".into(), def_key: "b".into(), material: None, density_kg_m3: None, catalog: None, frames: Vec::new(), guess: None };
        let tape = Arc::new(Tape::new(&g, f));
        bodies::Source { name: "b".into(), tape, timed: false, lo: [-4.0; 3], hi: [4.0; 3], look: [0.5; 6], finish: looks::Finish::default(), paint: Vec::new(), info }
    };
    let o = Options::default();
    let ctx = ink::eval::Ctx::new(0.0, vec![]);
    let cx = OpenCtx {
        o: &o,
        sweep: None,
        ctx0: ctx.clone(),
        all: ctx.clone(),
        t0: 0.0,
        t1: 1.0,
        windows: 1,
        cache: None,
        generation: None,
        cancel: None,
        abandoned: Arc::default(),
        on_progress: None,
        phase: Phases::new(Instant::now()),
    };
    let lowered = |b: &bodies::Source| cache::Keyed::new("lowered").program(&program::Program::from_tape(&b.tape, &ctx)).steps(&crate::fit::lowered(&b.tape, &ctx)).done();
    let keys = |b: &bodies::Source| (fit_pass::fit_key(b, &crate::fit::lowered(&b.tape, &ctx), &ctx, 1.0, &crate::fit::Options::default(), 0), refine::formula_key(b, &cx));
    let base = source([1.0, 2.0], Some(1.0));
    for (other, what) in [(source([0.0, 3.0], Some(1.0)), "a wider range"), (source([1.0, 2.0], Some(2.0)), "a steeper slope"), (source([1.0, 2.0], None), "no slope")] {
        assert_eq!(lowered(&other), lowered(&base), "{what}: lowered alike");
        let (fit, formula) = keys(&other);
        assert_ne!(fit, keys(&base).0, "{what}: the fit key");
        assert_ne!(formula, keys(&base).1, "{what}: the formula key");
    }
    assert_eq!(keys(&source([1.0, 2.0], Some(1.0))), keys(&base), "the same tape keys alike");
    let plain = source([1.5, 1.5], None);
    assert!(plain.tape.ssa.iter().all(|i| !matches!(i.op, ink::tape::Op::Within(_) | ink::tape::Op::Lipschitz)));
    assert_eq!(cache::Keyed::new("k").promises(&plain.tape, &ctx).done(), cache::Keyed::new("k").done(), "a tape promising neither adds nothing");
}
