use super::codec::{PAINT, decode_made, decode_motion, encode_made, encode_motion, key_path};
use super::*;
use crate::ink_open::{FitNow, Leaf, Made, Opened, Options, open_cached, open_unless, program};

#[test]
fn older_opens_cannot_undo_a_newer_open_or_a_clear() {
    let c = BodyCache::new();
    let key = [1; 32];
    let fit = || Arc::new(Fitted { store: Default::default(), boxes: 0, refused: 0, formulas: None });
    let formula = || Arc::new(Made { s: 1.0, whole: program::Program { code: vec![] }, grids: vec![], own: vec![], paint: None, leaves: vec![], sets: vec![] });
    let older = c.begin();
    let newer = c.begin();
    let (f, m) = (fit(), formula());
    std::thread::scope(|s| {
        let (done, wait) = std::sync::mpsc::channel();
        let c = &c;
        s.spawn(move || {
            wait.recv().unwrap();
            c.keep_fitted(key, older, fit());
            c.keep_formula(key, older, formula());
        });
        c.keep_fitted(key, newer, f.clone());
        c.keep_formula(key, newer, m.clone());
        done.send(()).unwrap();
    });
    c.end(newer);
    assert!(Arc::ptr_eq(&c.fitted(&key, newer).unwrap(), &f));
    assert!(Arc::ptr_eq(&c.formula(&key, newer).unwrap(), &m));
    let unused = [2; 32];
    c.keep_fitted(unused, older, fit());
    c.keep_formula(unused, older, formula());
    c.end(older);
    assert_eq!(c.len(), (1, 1));

    c.clear();
    c.keep_fitted(key, newer, fit());
    c.keep_formula(key, newer, formula());
    assert!(c.is_empty());
    let after_clear = c.begin();
    c.keep_fitted(key, after_clear, fit());
    c.keep_formula(key, after_clear, formula());
    assert!(c.fitted(&key, newer).is_none());
    assert!(c.formula(&key, newer).is_none());
    c.end(newer);
    assert_eq!(c.len(), (1, 1));
}

#[test]
fn a_body_a_cancelled_refine_finished_outlives_the_open_that_cancelled_it() {
    let c = BodyCache::new();
    let fit = || Arc::new(Fitted { store: Default::default(), boxes: 0, refused: 0, formulas: None });
    let (finished, plain) = ([1; 32], [2; 32]);
    let refine = c.begin();
    let save = c.begin();
    assert!(c.fitted(&finished, save).is_none(), "the save's open looks before the refine keeps it");
    c.keep_finished(finished, refine, fit());
    c.keep_fitted(plain, refine, fit());
    c.end(save);
    let next = c.begin();
    assert!(c.fitted(&finished, next).is_some(), "the save's refine takes the finished body");
    assert!(c.fitted(&plain, next).is_none(), "kept at its own generation, the end let it go");
    let late = c.begin();
    c.clear();
    c.keep_finished(plain, late, fit());
    assert!(c.is_empty(), "kept after a clear");

    let r2 = c.begin();
    let s2 = c.begin();
    c.end(s2);
    c.keep_fitted_if(finished, r2, fit(), || true);
    let n2 = c.begin();
    assert!(c.fitted(&finished, n2).is_some(), "cancel checked under lock still keeps finished body");
}

#[test]
fn a_fit_timeout_can_be_retried_with_a_larger_budget() {
    let c = BodyCache::new();
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink/solid.ink");
    let mut o = Options { grid: 50.0, fit_grid: 50.0, fit_seconds: 1e-9, ..Options::default() };
    let fast = open_cached(&file, &o, Some(&c)).unwrap();
    // (Drawn by a stand-in: no formula's boxes are made for it, and nothing of it is kept as a fit.)
    assert_eq!((fast.fit.bodies, fast.fit.unfit.len(), fast.fit.rough.len(), c.len()), (0, 1, 1, (0, 0)));
    o.fit_seconds = 0.0;
    let retried = open_cached(&file, &o, Some(&c)).unwrap();
    assert_eq!((retried.fit.bodies, retried.fit.unfit.len(), c.len()), (1, 0, (1, 0)));
}

#[test]
fn a_cancelled_open_leaves_the_cache_alone() {
    let c = BodyCache::new();
    let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let path = Path::new("absent.ink");
    let result = open_unless(path, &Default::default(), Some(&c), FitNow::All, Some(&cancelled));
    assert_eq!(result.err().as_deref(), Some("cancelled"));
    assert!(c.is_empty());
}

#[test]
fn disk_cache_roundtrips_and_self_heals_corrupt_files() {
    let dir = scratch("fit-disk");
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink/solid.ink");
    let o = Options { grid: 50.0, fit_grid: 50.0, fit_seconds: 0.0, ..Options::default() };
    let open = || open_cached(&file, &o, Some(&BodyCache::with_disk(dir.clone()))).unwrap();
    let first = open();
    assert_eq!(first.fit.cache, Counts { made: 1, reused: 0 });
    let warm = || {
        let hit = open();
        assert_eq!(hit.fit.cache, Counts { made: 0, reused: 1 });
        assert_eq!(hit.fit.boxes, first.fit.boxes);
    };
    warm();

    let key = first.keys.bodies[0].unwrap().0;
    let entries: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().flat_map(|d| std::fs::read_dir(d.path()).unwrap().flatten()).map(|f| f.path()).collect();
    let [path] = entries.as_slice() else { panic!("expected one fit, got {entries:?}") };
    let raw = std::fs::read(path).unwrap();
    assert!(FIT.body(&[0; 32], &raw).is_none(), "wrong key");
    let body = FIT.body(&key, &raw).unwrap();
    let header = raw.len() - body.len();
    let mut bit = raw.clone();
    // A low bit of the first bound, after the two counts. The fit still passes the structural checks.
    bit[header + 16] ^= 1;
    assert!(decode_fitted_disk(&bit[header..]).is_some());
    // Some runs of 64 bytes already contain only zeros. Check every offset, then take
    // a changed block near the middle through the full disk read and rebuild.
    for start in header..=raw.len() - 64 {
        let mut damaged = raw.clone();
        damaged[start..start + 64].fill(0);
        assert_eq!(FIT.body(&key, &damaged).is_some(), damaged == raw, "offset {start}");
    }
    let mut zeroed = raw.clone();
    let mid = raw.len() / 2;
    let start = mid + raw[mid..].iter().position(|&b| b != 0).unwrap();
    zeroed[start..start + 64].fill(0);
    assert!(decode_fitted_disk(&zeroed[header..]).is_some());
    let legacy = [b"INKFIT02".as_slice(), body].concat();
    for bad in [&bit[..], &zeroed, &legacy, b"corrupt", b"", &raw[..10], &raw[..raw.len() - 1]] {
        std::fs::write(path, bad).unwrap();
        assert_eq!(open().fit.cache, Counts { made: 1, reused: 0 });
        warm();
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_undrawable_cached_surface_is_refitted_and_replaced() {
    let dir = scratch("undrawable");
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink/solid.ink");
    let options = Options { grid: 50.0, fit_grid: 50.0, fit_seconds: 0.0, ..Options::default() };
    let open = || open_cached(&file, &options, Some(&BodyCache::with_disk(dir.clone()))).unwrap();
    let first = open();
    let (key, _) = first.keys.bodies[0].unwrap();
    let raw = std::fs::read(key_path(&dir, &key, FIT)).unwrap();
    let mut fit = decode_fitted_disk(FIT.body(&key, &raw).unwrap()).unwrap();
    let store = &mut fit.store;
    // p + sqrt(q) with p = q = x² + y². All indices and numbers are valid,
    // but p isn't a plane and q isn't a squared plane.
    let i = store.quads.len() as i32;
    store.quads.push(crate::scene::Quad { c: [0., 0., 0., 0., 1., 1., 0., 0., 0., 0.] });
    store.atoms[0] = crate::scene::Atom { p: i, q: i, k: 1.0 };
    std::fs::remove_file(key_path(&dir, &key, FIT)).unwrap();
    save_disk(&dir, &key, FIT, &encode_fitted(&fit).unwrap()).unwrap();

    let healed = open();
    let counts = healed.fit.cache;
    healed.scene().expect("the replacement fit builds a scene");
    assert_eq!(counts, Counts { made: 1, reused: 0 });
    let warm = open();
    assert_eq!(warm.fit.cache, Counts { made: 0, reused: 1 });
    assert_eq!(warm.fit.boxes, first.fit.boxes);
    warm.scene().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_projects_cache_and_a_pack_serve_an_empty_cache_and_a_pack_is_only_read() {
    let dir = scratch("layers");
    let (proj, user, pack) = (dir.join("proj"), dir.join("user"), dir.join("pack"));
    std::fs::create_dir_all(proj.join("sub")).unwrap();
    std::fs::create_dir_all(proj.join(".git")).unwrap();
    let file = proj.join("sub").join("model.ink");
    std::fs::write(&file, "(import \"std\")\n(body block (shape (box 20 10 4)) (attr color (select (- z 1) (vec 1 0 0) (vec 0 0 1))))\n").unwrap();
    let o = Options { grid: 50.0, fit_grid: 50.0, fit_seconds: 0.0, ..Options::default() };
    let fits = |d: &Path| -> Vec<PathBuf> {
        let mut all: Vec<PathBuf> =
            std::fs::read_dir(d).into_iter().flatten().flatten().flat_map(|e| std::fs::read_dir(e.path()).into_iter().flatten().flatten()).map(|f| f.path()).collect();
        all.sort();
        all
    };
    let made = |c: &BodyCache| {
        let x = open_cached(&file, &o, Some(c)).unwrap();
        (x.fit.cache.made, x.fit.cache.reused)
    };

    assert_eq!(Layers::of(&file).project, None, "no project folder until it has .ink/cache");
    assert_eq!(made(&BodyCache::with_disk(user.clone())), (1, 0));
    std::fs::create_dir_all(proj.join(".ink/cache")).unwrap();
    assert_eq!(Layers::of(&file).project, Some(proj.canonicalize().unwrap().join(".ink/cache/fits")));
    assert_eq!(made(&BodyCache::with_disk(user.clone())), (0, 1), "the cache's own fit, copied into the project");
    let names = |d: &Path| fits(d).iter().map(|f| f.file_name().unwrap().to_owned()).collect::<Vec<_>>();
    assert!(fits(&user).iter().any(|f| f.extension().is_some_and(|e| e == "paint")), "{:?}", fits(&user));
    assert_eq!(names(&proj.join(".ink/cache/fits")), names(&user), "its paint's cells too");
    std::fs::remove_dir_all(&user).unwrap();
    assert_eq!(made(&BodyCache::with_disk(user.clone())), (0, 1), "the project's fit, in a cache with none");
    assert!(fits(&user).is_empty(), "a project's fit is not copied out of it");
    assert_eq!(made(&BodyCache::new()), (1, 0), "a cache with no directory reads no layer");

    // A pack: read last, never written, and a file it cannot read left as it is.
    std::fs::rename(proj.join(".ink/cache/fits"), &pack).unwrap();
    std::fs::remove_dir_all(proj.join(".ink")).unwrap();
    let packed = Layers { project: None, packs: vec![pack.clone()] };
    let fit = fits(&pack).into_iter().find(|f| f.extension().is_some_and(|e| e == "fit")).unwrap();
    let key = fit.file_stem().unwrap().to_str().unwrap().to_owned();
    let key: Key = std::array::from_fn(|i| u8::from_str_radix(&key[2 * i..2 * i + 2], 16).unwrap());
    let c = BodyCache::with_disk(user.clone());
    assert!(c.fitted(&key, c.begin_in(packed.clone())).is_some());
    assert!(fits(&user).is_empty(), "a pack's fit is not copied out of it");
    std::fs::write(&fit, b"INKFIT99").unwrap();
    let c = BodyCache::with_disk(user.clone());
    assert!(c.fitted(&key, c.begin_in(packed)).is_none());
    assert_eq!(std::fs::read(&fit).unwrap(), b"INKFIT99");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A fresh directory under the system's temporary one, named for the test.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ink-fit-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn moving_windows_and_motion_come_back_from_disk_and_any_edit_misses() {
    let dir = scratch("moving");
    let file = dir.join("moving.ink");
    let model = |rate: &str, span: &str, travel: &str| {
        format!(
            "(import \"std\")\n(t-span 0 {span})\n(body slider (shape (box 4 4 4)))\n(body growing (shape (box 4 4 (+ 2 (* {rate} (/ t 1s))))))\n\
             (assembly root (instance slider slider (at (move (* {travel} (/ t 1s)) 0 0))) (instance growing growing (at (move 0 10 0))))\n"
        )
    };
    // (With all the time it needs for the motion: a table cut short is not kept.)
    let o = Options { grid: 40.0, fit_grid: 40.0, fit_seconds: 0.0, boxes: 0, seconds: 0.0, motion_seconds: 0.0, ..Options::default() };
    // Each open in a fresh process's cache: only the disk carries anything over.
    let open = |src: String| {
        std::fs::write(&file, src).unwrap();
        open_cached(&file, &o, Some(&BodyCache::with_disk(dir.join("cache")))).unwrap()
    };
    let windows = |x: &Opened| x.shapes.parts.iter().map(|p| p.windows.iter().map(|w| w.len()).collect::<Vec<_>>()).collect::<Vec<_>>();
    let first = open(model("4", "1s", "10"));
    assert!(!first.motion_kept);
    assert_eq!(first.fit.cache.reused, 0);
    let again = open(model("4", "1s", "10"));
    assert!(again.motion_kept, "the motion table comes back from disk");
    assert_eq!((again.fit.cache.made, again.fit.cache.reused), (0, first.fit.cache.made), "every body, still or growing, comes back from disk");
    assert_eq!(windows(&again), windows(&first));
    let (a, b) = (first.motion.as_ref().unwrap(), again.motion.as_ref().unwrap());
    assert_eq!(a, b);
    assert_eq!(a.group_xf.len(), a.n_frames() * a.groups.len());

    let faster = open(model("5", "1s", "10"));
    assert_eq!(faster.fit.cache.made, 1, "a new growth misses its windows, and only those");
    assert!(faster.motion_kept, "the placements and their bodies' bounds are as they were");
    let farther = open(model("4", "1s", "12"));
    assert!(!farther.motion_kept, "a new route misses the motion");
    assert_eq!(farther.fit.cache.made, 0, "and keeps every body");
    let longer = open(model("4", "2s", "10"));
    assert!(!longer.motion_kept, "a new span misses the motion");
    assert_eq!(longer.fit.cache.made, 1, "and the windows of the growing body");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn made_and_motion_files_read_back_whole_or_not_at_all() {
    let constant = || program::Program { code: vec![program::Node { op: 0, a: 0, b: 0, c: 0, v: 1.0 }] };
    let made = Made {
        s: 0.5,
        whole: constant(),
        grids: vec![],
        own: vec![(7, constant(), 3)],
        paint: Some(vec![(2, constant(), vec![])]),
        leaves: vec![vec![Leaf { lo: [0.0; 3], hi: [1.0; 3], hash: Some(7), slope: 2.0, mask: 1 }], vec![]],
        sets: vec![vec![1, 2]],
    };
    let bytes = encode_made(&made).unwrap();
    let back = decode_made(&bytes).unwrap();
    assert_eq!((back.s, back.own.len(), back.leaves.len(), back.leaves[0][0].hash, back.leaves[0][0].hi, back.sets.clone()), (0.5, 1, 2, Some(7), [1.0; 3], vec![vec![1, 2]]));
    assert!(decode_made(&bytes[..bytes.len() - 1]).is_none());
    let motion = Motion { table: crate::motion::Table::made(vec![0.0, 1.0], vec![vec![[1.0; 12]], vec![[2.0; 12]]]), off: (0.01, 0) };
    let bytes = encode_motion(&motion);
    let back = decode_motion(&bytes).unwrap();
    assert_eq!((&back.table, back.off), (&motion.table, motion.off));
    assert_eq!(back.table.frame_xf(1), vec![[2.0; 12]], "a singular track comes back bit for bit");
    assert!(decode_motion(&bytes[..bytes.len() - 1]).is_none());
    assert!(decode_motion(&[&bytes[..], &[0]].concat()).is_none());
}

#[test]
fn a_part_fitted_in_one_assembly_is_reused_in_another_of_another_size() {
    let dir = scratch("canonical");
    let o = Options { fit_seconds: 0.0, ..Options::default() };
    // The same bolt and block, 0.15 m apart and then 1.5 m: an eighth of a mm and a whole mm
    // to the assembly's own grid of 800.
    let open = |name: &str, apart: f64| {
        let file = dir.join(name);
        std::fs::write(
            &file,
            format!(
                "(import \"std\")\n(body bolt (shape (min (cylinder-z 3 20) (move (cylinder-z 5 3) 0 0 10))))\n(body block (shape (box 10 10 10)))\n\
                 (assembly root (instance bolt bolt) (instance block block (at (move {apart} 0 0))))\n"
            ),
        )
        .unwrap();
        open_cached(&file, &o, Some(&BodyCache::with_disk(dir.join("cache")))).unwrap()
    };
    let near = open("near.ink", 150.0);
    assert_eq!((near.fit.cache.made, near.fit.cache.reused), (2, 0));
    let far = open("far.ink", 1500.0);
    assert_eq!((far.fit.cache.made, far.fit.cache.reused), (0, 2), "both parts come back from the smaller assembly's fits");
    assert_eq!((far.fit.boxes, far.fit.mm), (near.fit.boxes, near.fit.mm));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn compact_motion_cache_deduplicates_static_and_rigid_groups() {
    let still = [1.0, 0.0, 0.0, 5.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let mut frames = Vec::new();
    let mut times = Vec::new();
    for f in 0..200 {
        times.push(f as f64 * 0.01);
        let a = [1.0, 0.0, 0.0, f as f32, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let b = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, f as f32 * 2.0, 0.0, 0.0, 1.0, 0.0];
        // 10 static instances + 8 instances sharing track `a` + 2 instances sharing track `b`
        let mut row = vec![still; 20];
        for r in &mut row[10..18] {
            *r = a;
        }
        for r in &mut row[18..20] {
            *r = b;
        }
        frames.push(row);
    }
    let motion = Motion { table: crate::motion::Table::made(times, frames.clone()), off: (0.005, 0) };
    let bytes = encode_motion(&motion);
    // Raw 200 * 20 * 48 = 192,000 B; compact 2 tracks = ~21 KB (nearly 10x smaller).
    assert!(bytes.len() < 30_000, "expected compact motion encoding, got {} bytes", bytes.len());
    let back = decode_motion(&bytes).unwrap();
    assert_eq!((&back.table, back.off), (&motion.table, motion.off));
    assert_eq!(back.table.groups.len(), 2);
    for f in [0, 99, 199] {
        assert_eq!(back.table.frame_xf(f), frames[f], "identical tracks come back bit for bit");
    }
}

#[test]
fn rigidly_coupled_moving_instances_keep_one_track_in_ram_and_on_disk() {
    // (A turning arm of 40 parts, each at its own offset from the hub, over 2,000 moments.)
    let turn = |a: f32, t: [f32; 3]| {
        let (s, c) = a.sin_cos();
        [c, -s, 0.0, t[0], s, c, 0.0, t[1], 0.0, 0.0, 1.0, t[2]]
    };
    let n = 2000;
    let times: Vec<f64> = (0..n).map(|f| f as f64 / n as f64).collect();
    let offsets: Vec<[f32; 12]> = (0..40).map(|i| turn(i as f32 * 0.1, [i as f32 * 3.0, -(i as f32), 0.5 * i as f32])).collect();
    let frames: Vec<Vec<[f32; 12]>> = times
        .iter()
        .map(|&t| {
            let hub = turn(t as f32 * 3.0, [100.0 * t as f32, 20.0, -5.0]);
            let mut row = vec![crate::motion::IDENTITY; 10];
            row.extend(offsets.iter().map(|o| crate::motion::mul34_f32(&hub, o)));
            row
        })
        .collect();
    let table = crate::motion::Table::made(times, frames.clone());
    assert_eq!(table.groups.len(), 1, "40 coupled parts are one rigid group");
    assert_eq!(table.moving(), (10..50).collect::<Vec<_>>());
    let dense = n * 50 * 48;
    assert!(table.heap_bytes() * 30 < dense, "{} B in RAM against {dense} B dense", table.heap_bytes());
    for f in [0, 777, n - 1] {
        for (got, want) in table.frame_xf(f).iter().zip(&frames[f]) {
            assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() <= 1e-3), "{got:?} against {want:?}");
        }
    }
    let motion = Motion { table, off: (0.0, 0) };
    let bytes = encode_motion(&motion);
    assert!(bytes.len() * 30 < dense, "{} B on disk against {dense} B dense", bytes.len());
    let back = decode_motion(&bytes).unwrap();
    assert_eq!(back.table, motion.table);
}

#[test]
fn paint_disk_cache_roundtrips_and_self_heals() {
    let dir = scratch("paint-disk");
    let c1 = BodyCache::with_disk(dir.clone());
    let g1 = c1.begin();
    let key = Keyed::new("paint-test").u64(42).done();
    let step = crate::compiled::Step { op: 0, a: 0, b: 0, c: 0, v: 0.5 };
    let changing = crate::compiled::Changing::read(vec![step], Arc::new(Vec::new())).unwrap();
    let cells = Some(Arc::new(crate::paint::Cells {
        nodes: vec![crate::paint::Node::Split { axis: 0, at: 1.0, left: 1 }, crate::paint::Node::Leaf(0), crate::paint::Node::Leaf(0)],
        leaves: vec![(changing, [0, 0, 0, -1, -1, -1])],
    }));
    c1.keep_paint(key, g1, Arc::new(cells.clone()));
    c1.end(g1);

    // Fresh process cache reloads paint cells from disk.
    let c2 = BodyCache::with_disk(dir.clone());
    let g2 = c2.begin();
    let loaded = c2.paint(&key, g2).expect("paint hit from disk");
    let got = loaded.as_ref().as_ref().expect("Some(Cells)");
    assert_eq!(got.nodes.len(), 3);
    assert_eq!(got.leaves.len(), 1);
    assert_eq!(got.leaves[0].1, [0, 0, 0, -1, -1, -1]);

    // Corrupt the disk file: next load returns None and removes the corrupt file.
    let p = key_path(&dir, &key, PAINT);
    assert!(p.exists());
    let mut raw = std::fs::read(&p).unwrap();
    *raw.last_mut().unwrap() ^= 1;
    std::fs::write(&p, raw).unwrap();
    let c3 = BodyCache::with_disk(dir.clone());
    let g3 = c3.begin();
    assert!(c3.paint(&key, g3).is_none());
    assert!(!p.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn paint_disk_reload_reuses_gpu_program_cache() {
    use crate::compiled::{Changing, Step};
    use crate::paint::{Cells, Node, Paint};
    use crate::shapes::{Moving, MovingPart};

    let dir = scratch("paint-gpu-reuse");
    let key = Keyed::new("paint-gpu-reuse").u64(7).done();
    // Leaf with a constant-folded subexpression (0.25 + 0.5) combined with x:
    // in-memory `Changing` records the folded step in `folded`, whereas reloading
    // from the `.paint` disk cache reconstructs from already-folded `code`.
    let leaf_code = vec![
        Step { op: 0, a: 0, b: 0, c: 0, v: 0.25 },
        Step { op: 0, a: 0, b: 0, c: 0, v: 0.5 },
        Step { op: 15, a: 0, b: 1, c: 0, v: 0.0 },
        Step { op: 1, a: 0, b: 0, c: 0, v: 0.0 },
        Step { op: 15, a: 3, b: 2, c: 0, v: 0.0 },
    ];
    let leaf = Changing::read(leaf_code, Arc::new(Vec::new())).unwrap();
    assert!(matches!(leaf.given(), std::borrow::Cow::Owned(_)), "leaf must carry a folded step");
    let roots = [4, 4, 4, -1, -1, -1];
    let cells = Some(Arc::new(Cells { nodes: vec![Node::Leaf(0)], leaves: vec![(leaf.clone(), roots)] }));

    let c1 = BodyCache::with_disk(dir.clone());
    let g1 = c1.begin();
    c1.keep_paint(key, g1, Arc::new(cells.clone()));
    c1.end(g1);

    let c2 = BodyCache::with_disk(dir.clone());
    let g2 = c2.begin();
    let reloaded = c2.paint(&key, g2).expect("paint hit from disk");
    let reloaded_cells = reloaded.as_ref().clone();
    assert!(matches!(reloaded_cells.as_ref().unwrap().leaves[0].0.given(), std::borrow::Cow::Borrowed(_)), "disk-reloaded leaf is already folded");

    let moving_with = |cells: Option<Arc<Cells>>| Moving {
        t0: 0.0,
        t1: 0.0,
        parts: vec![MovingPart {
            body: 0,
            bodies: Vec::new(),
            formula: Changing::new(vec![Step { op: 1, a: 0, b: 0, c: 0, v: 0.0 }]),
            name: "painted".into(),
            paint: Some(Paint { f: leaf.clone(), roots, cells }),
            own: Vec::new(),
            first: 0,
        }],
        grids: Arc::new(Vec::new()),
        boxed: Vec::new(),
    };
    let gpu_count = || {
        std::fs::read_dir(&dir).unwrap().flatten().flat_map(|d| std::fs::read_dir(d.path()).unwrap().flatten()).filter(|f| f.path().extension().is_some_and(|e| e == "gpu")).count()
    };

    let mut notes1 = Vec::new();
    let t1 = crate::interp::table_cached(&moving_with(cells), 0, &mut notes1, Some(&dir)).unwrap();
    let count_after_cold = gpu_count();
    assert_eq!(count_after_cold, 1, "cold run writes one gpu program blob");

    let mut notes2 = Vec::new();
    let t2 = crate::interp::table_cached(&moving_with(reloaded_cells), 0, &mut notes2, Some(&dir)).unwrap();
    assert_eq!(t2, t1);
    assert_eq!(gpu_count(), count_after_cold, "warm reload with disk-cached paint must hit existing gpu blob");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A body deforming over many moments beside a fitted one whose leaves list steps
/// (tests/ink/press-and-star.ink), and the designs INK_TEST_BELTS names (paths as PATH separates
/// them, relative to this crate: routed belts): the same test on a checkout's own.
#[test]
fn packed_bodies_and_routed_belts_match_an_uncached_scene() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let more = std::env::var_os("INK_TEST_BELTS").map(|v| std::env::split_paths(&v).map(|p| root.join(p)).collect::<Vec<_>>()).unwrap_or_default();
    for (k, file) in std::iter::once(root.join("tests/ink/press-and-star.ink")).chain(more).enumerate() {
        packed_and_routed_match_uncached(&file, &format!("gpu-belt-{k}"));
    }
}

fn packed_and_routed_match_uncached(file: &Path, name: &str) {
    let dir = scratch(name);
    let options = Options { grid: 240., fit_grid: 60., most_windows: 32, fit_seconds: 0., seconds: 0., boxes: 0, ..Default::default() };
    let scene = |cache: Option<BodyCache>| {
        let opened = open_cached(file, &options, cache.as_ref()).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        assert!(opened.fit.bodies > 1 && opened.fit.boxes > 0, "{}: {:?}", file.display(), opened.fit);
        assert!(
            opened.shapes.parts.iter().any(|p| p.formula.frontier.len() > crate::interp::REGS && p.windows.len() > 1),
            "{:?}",
            opened.shapes.parts.iter().map(|p| (&p.name, p.formula.frontier.len(), p.windows.len())).collect::<Vec<_>>()
        );
        let (s, t, _) = opened.scene().unwrap();
        assert!(s.interp.is_ok() && s.marched > 0);
        (s, t)
    };
    let size = |ext: &str| {
        std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .flat_map(|d| std::fs::read_dir(d.path()).unwrap().flatten())
            .filter(|f| f.path().extension().is_some_and(|e| e == ext))
            .map(|f| f.metadata().unwrap().len())
            .sum::<u64>()
    };
    let (mut reference, looks) = scene(None);
    let mut first_gpu = None;
    for _ in 0..2 {
        let (mut s, t) = scene(Some(BodyCache::with_disk(dir.clone())));
        let gpu_now = size("gpu");
        match first_gpu {
            None => first_gpu = Some(gpu_now),
            Some(prev) => assert_eq!(gpu_now, prev, "{}: warm reload wrote duplicate .gpu blobs", file.display()),
        }
        assert_eq!(s.tree, reference.tree);
        assert_eq!(bytemuck::cast_slice::<_, u32>(&s.surf), bytemuck::cast_slice::<_, u32>(&reference.surf));
        assert_eq!((s.meta_aidx, s.meta_ops, s.boxes, s.marched, s.refused), (reference.meta_aidx, reference.meta_ops, reference.boxes, reference.marched, reference.refused));
        assert_eq!(s.fitted_refused, reference.fitted_refused);
        assert_eq!(s.interp_text, reference.interp_text);
        let mut portable: Vec<u8> = bytemuck::cast_slice(&s.meta).to_vec();
        let mut upload = portable.clone();
        let writes = crate::scene::build_ops_reg64(&portable, s.meta_ops, s.meta.len() as u32, &[]).unwrap();
        assert!(!writes.is_empty());
        for (off, bytes) in writes {
            portable[off..off + bytes.len()].copy_from_slice(&bytes);
        }
        assert!(s.upload_reg64(&mut upload));
        assert_eq!(upload, portable);
        assert_eq!(t.irec, looks.irec);
        assert_eq!(bytemuck::cast_slice::<_, u32>(&t.looks), bytemuck::cast_slice::<_, u32>(&looks.looks));
        assert_eq!(bytemuck::cast_slice::<_, u32>(&s.tlas), bytemuck::cast_slice::<_, u32>(&reference.tlas));
        for time in [0., 6., 12.] {
            s.set_time(time);
            reference.set_time(time);
            assert_eq!(s.shown, reference.shown);
            assert_eq!(s.meta, reference.meta);
            assert_eq!(bytemuck::cast_slice::<_, u32>(&s.inst), bytemuck::cast_slice::<_, u32>(&reference.inst));
        }
    }
    assert!(size("gpu") > 0 && size("gpu") < size("fit") + size("made"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn packed_blobs_reject_damage_wrong_keys_and_other_versions() {
    let dir = scratch("gpu-file");
    let key = [9; 32];
    let blob = Blob::new(&dir, key);
    let read = || blob.read(|raw| Some(raw.to_vec()));
    let payload = b"body";
    blob.save(payload);
    assert_eq!(read().unwrap(), payload);
    let path = std::fs::read_dir(dir.join("09")).unwrap().next().unwrap().unwrap().path();
    let other = Blob::new(&dir, [8; 32]);
    other.save(payload);
    let swapped = std::fs::read_dir(dir.join("08")).unwrap().next().unwrap().unwrap().path();
    for bad in [std::fs::read(swapped).unwrap(), b"INKGPU00".to_vec(), {
        let mut damaged = std::fs::read(&path).unwrap();
        *damaged.last_mut().unwrap() ^= 1;
        damaged
    }] {
        std::fs::write(&path, bad).unwrap();
        assert!(read().is_none());
        blob.save(payload);
        assert_eq!(read().unwrap(), payload);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn batched_keyed_hashing_matches_elementwise_sha256() {
    let vals: Vec<f64> = (0..137).map(|i| (i as f64) * 0.375 - 12.25).collect();
    let mut batched = Keyed::new("f64s-test");
    batched.f64s(&vals);
    let mut elem = Keyed::new("f64s-test");
    elem.u64(vals.len() as u64);
    for &x in &vals {
        elem.f64(x);
    }
    assert_eq!(batched.done(), elem.done());

    let steps: Vec<crate::compiled::Step> = (0..41).map(|i| crate::compiled::Step { op: i % 24, a: i, b: i + 1, c: i + 2, v: (i as f64) * 1.25 }).collect();
    let mut batched_code = Keyed::new("code-test");
    batched_code.code(&steps);
    let mut elem_code = Keyed::new("code-test");
    elem_code.u64(steps.len() as u64);
    for s in &steps {
        elem_code.u64(s.op as u64).u64(s.a as u64).u64(s.b as u64).u64(s.c as u64).f64(s.v);
    }
    assert_eq!(batched_code.done(), elem_code.done());

    let folded: Vec<(u32, crate::compiled::Step)> = steps.iter().enumerate().step_by(2).map(|(i, &s)| (i as u32, s)).collect();
    let mut k1 = Keyed::new("folded-test");
    k1.folded_steps(&folded);
    let mut k2 = Keyed::new("folded-test");
    k2.folded_steps(&folded[..folded.len() - 1]);
    assert_ne!(k1.done(), k2.done());
}

#[test]
fn formula_cache_misses_when_boxes_budget_changes() {
    let dir = std::env::temp_dir().join(format!("ink-boxes-key-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("deform.ink");
    std::fs::write(&path, "(t-span 0 1s)\n(def u (/ t 1s))\n(body a (shape (- (sqrt (+ (* (- x (* 10 u)) (- x (* 10 u))) (* y y) (* z z))) 4)))").unwrap();
    let cache = BodyCache::new();
    let mut o1 = Options { boxes: 128, ..Options::default() };
    let r1 = open_cached(&path, &o1, Some(&cache)).unwrap();
    assert_eq!(r1.fit.cache.reused, 0);
    assert_eq!(r1.fit.cache.made, 1);

    // Same options -> formula cache hit.
    let r1_hit = open_cached(&path, &o1, Some(&cache)).unwrap();
    assert_eq!(r1_hit.fit.cache.reused, 1);
    assert_eq!(r1_hit.fit.cache.made, 0);

    // Changing `Options::boxes` must miss the formula cache rather than serving stale coarse boxes.
    o1.boxes = 8192;
    let r2 = open_cached(&path, &o1, Some(&cache)).unwrap();
    assert_eq!(r2.fit.cache.reused, 0, "changing Options::boxes must invalidate formula cache");
    assert_eq!(r2.fit.cache.made, 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn corrupt_disk_cache_huge_counts_return_none_without_oom() {
    // Huge u64 length prefixes must be rejected cleanly by every codec decoder without OOMing.
    let huge = u64::MAX.to_le_bytes();
    let mut bad_fit = Vec::new();
    bad_fit.extend_from_slice(&0u64.to_le_bytes()); // boxes
    bad_fit.extend_from_slice(&0u64.to_le_bytes()); // refused
    bad_fit.extend_from_slice(&[0u8; 28]); // lo, hi, cell
    bad_fit.extend_from_slice(&huge); // comp_len = u64::MAX
    assert!(decode_fitted_disk(&bad_fit).is_none());

    let mut bad_made = Vec::new();
    bad_made.extend_from_slice(&1.0f64.to_le_bytes()); // s
    bad_made.extend_from_slice(&huge); // whole.code.len = u64::MAX
    assert!(decode_made(&bad_made).is_none());

    let mut bad_paint = vec![1u8];
    bad_paint.extend_from_slice(&huge); // n_nodes = u64::MAX
    assert!(decode_paint(&bad_paint).is_none());

    let mut bad_motion = Vec::new();
    bad_motion.extend_from_slice(&huge); // times.len = u64::MAX
    assert!(decode_motion(&bad_motion).is_none());
}

/// A pack or a project's cache is anyone's: a file that decodes but could not have been made
/// (a step reading one after it, a paint tree that loops or names a missing leaf, a root past
/// its program's end) is a miss, not a panic later in a walk or an evaluation.
#[test]
fn unsound_programs_on_disk_are_misses() {
    let node = |op, a, b| program::Node { op, a, b, c: 0, v: 1.0 };
    let made = |whole: Vec<program::Node>| {
        let m = Made { s: 0.5, whole: program::Program { code: whole }, grids: vec![], own: vec![], paint: None, leaves: vec![], sets: vec![] };
        decode_made(&encode_made(&m).unwrap())
    };
    assert!(made(vec![node(1, 0, 0), node(2, 0, 0), node(15, 0, 1)]).is_some(), "a sound program reads back");
    assert!(made(vec![node(15, 0, 1), node(1, 0, 0)]).is_none(), "a step reading itself or later");
    assert!(made(vec![node(1, 0, 0), node(5, 7, 0)]).is_none(), "a step reading past the program");
    assert!(made(vec![node(26, 0, 0)]).is_none(), "a step of no known kind");
    assert!(made(vec![node(1, 0, 0), node(2, 0, 0), node(3, 0, 0), node(25, 0, 1)]).is_none(), "a grid read where none is kept");
    let paint_channel = |k| {
        let p = program::Program { code: vec![node(0, 0, 0)] };
        let m = Made { s: 0.5, whole: p.clone(), grids: vec![], own: vec![], paint: Some(vec![(k, p, vec![])]), leaves: vec![], sets: vec![] };
        decode_made(&encode_made(&m).unwrap())
    };
    assert!(paint_channel(5).is_some() && paint_channel(6).is_none(), "a paint has six channels");
}

/// Every program a made body keeps has a root (`Program::from_tape` keeps it): one on disk with
/// no steps is a miss, not a panic merging a paint's channels on every later open of the model.
#[test]
fn a_kept_program_with_no_steps_is_a_miss() {
    let dir = scratch("empty-program");
    let file = dir.join("model.ink");
    std::fs::write(&file, "(import \"std\")\n(body block (shape (box 20 10 4)) (attr color (select (- z 1) (vec 1 0 0) (vec 0 0 1))))\n").unwrap();
    let o = Options { grid: 50.0, fit: false, boxes: 0, seconds: 0.0, ..Options::default() };
    let open = || open_cached(&file, &o, Some(&BodyCache::with_disk(dir.join("cache"))));
    let first = open().unwrap();
    assert_eq!(first.fit.cache.made, 1);
    let key = first.keys.bodies[0].unwrap().0;
    let cache = dir.join("cache");
    let raw = std::fs::read(key_path(&cache, &key, MADE)).unwrap();
    let m = decode_made(MADE.body(&key, &raw).unwrap()).expect("a made body as it was kept");
    assert!(m.paint.as_ref().is_some_and(|p| !p.is_empty()), "a painted body keeps its channels");
    let none = || program::Program { code: vec![] };
    let emptied = [
        Made { paint: m.paint.as_ref().map(|p| p.iter().map(|(k, _, g)| (*k, none(), g.clone())).collect()), ..copy_made(&m) },
        Made { whole: none(), ..copy_made(&m) },
        Made { own: vec![(7, none(), 1)], ..copy_made(&m) },
    ];
    std::fs::remove_file(key_path(&cache, &key, MADE)).unwrap();
    save_disk(&cache, &key, MADE, &encode_made(&emptied[0]).unwrap()).unwrap();
    let healed = open().expect("a model opens whatever its cache holds");
    assert_eq!(healed.fit.cache.made, 1, "the body made again");
    for e in &emptied {
        assert!(decode_made(&encode_made(e).unwrap()).is_none(), "a program with no root");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

fn copy_made(m: &Made) -> Made {
    Made {
        s: m.s,
        whole: m.whole.clone(),
        grids: m.grids.clone(),
        own: m.own.clone(),
        paint: m.paint.clone(),
        leaves: m.leaves.iter().map(|w| w.iter().map(|l| Leaf { lo: l.lo, hi: l.hi, hash: l.hash, slope: l.slope, mask: l.mask }).collect()).collect(),
        sets: m.sets.clone(),
    }
}

#[test]
fn unsound_paint_trees_on_disk_are_misses() {
    let constant = crate::compiled::Step { op: 0, a: 0, b: 0, c: 0, v: 0.5 };
    let paint = |nodes: Vec<crate::paint::Node>, roots: [i32; 6]| {
        let leaf = (crate::compiled::Changing::read(vec![constant], Arc::new(Vec::new())).unwrap(), roots);
        let cells = Some(Arc::new(crate::paint::Cells { nodes, leaves: vec![leaf] }));
        decode_paint(&encode_paint(&cells).unwrap())
    };
    use crate::paint::Node::{Leaf as L, Split};
    let split = |axis, left| Split { axis, at: 1.0, left };
    assert!(paint(vec![split(0, 1), L(0), L(0)], [0, -1, -1, -1, -1, -1]).is_some(), "a sound tree reads back");
    assert!(paint(vec![split(0, 0), L(0), L(0)], [0; 6]).is_none(), "a split that is its own child loops");
    assert!(paint(vec![split(0, 2), L(0), L(0)], [0; 6]).is_none(), "a split's right child past the tree");
    assert!(paint(vec![split(3, 1), L(0), L(0)], [0; 6]).is_none(), "a split on no axis");
    assert!(paint(vec![L(1)], [0; 6]).is_none(), "a leaf naming no program");
    assert!(paint(vec![], [0; 6]).is_none(), "a tree with no root");
    assert!(paint(vec![L(0)], [1, -1, -1, -1, -1, -1]).is_none(), "a root past its program");
}

/// A fitted store as `fit::Store::finish` makes one: in an 8 mm body, two boxes of a truth table
/// over six planes, one of steps over two of them, and one refused box the body's formula marches.
fn sound_store() -> (crate::scene::Dump, Option<Refused>) {
    use crate::scene::{Atom, Body, Cell, Dump, Program, Quad};
    let plane = |k: usize, s: f64| {
        let mut c = [0.0; 10];
        c[0] = -s * 6.0;
        c[1 + k] = s;
        Quad { c }
    };
    let quads: Vec<Quad> = (0..6).map(|i| plane(i / 2, if i % 2 == 0 { 1.0 } else { -1.0 })).collect();
    let atoms = (0..6).map(|p| Atom { p, q: -1, k: 0.0 }).collect();
    let mut ops = vec![255, 0, 0, 0, 0, 0, 0, 0, 0x80];
    ops.extend([254, 3, 2, 0, 0, 2, 1, 0, 3, 0, 1]);
    let tree = |offset, count, qcount| Program { offset, count, slots: 0, root: 0, qoffset: 0, qcount, closed: 3 };
    let programs = vec![tree(0, 9, 6), tree(9, 11, 2), bytemuck::Zeroable::zeroed()];
    let cell = |lo: [f32; 3], s: f32, program, lipschitz| Cell { lo, hi: lo.map(|v| v + s), program, lipschitz };
    let cells = vec![cell([0.0; 3], 4.0, 0, 0.0), cell([4.0; 3], 4.0, 1, 0.0), cell([0.0, 4.0, 0.0], 4.0, 2, 1.0), cell([4.0, 0.0, 0.0], 2.0, 0, 0.0)];
    let (lo, hi) = ([0.0; 3], [8.0; 3]);
    let body = Body { start: 0, count: cells.len() as u32, full: 0, lo, hi };
    let store = Dump {
        lo,
        hi,
        cell: 0.0,
        compiled: HashMap::from([(2, (0, u32::MAX))]),
        bodies: vec![body],
        instances: vec![],
        cells,
        programs,
        quads,
        atoms,
        atom_idx: (0..6).collect(),
        ops,
    };
    let whole = program::Program { code: vec![program::Node { op: 0, a: 0, b: 0, c: 0, v: 1.0 }] };
    (store, Some(Refused { whole, own: vec![], sets: vec![] }))
}

fn fit_bytes(store: crate::scene::Dump, formulas: Option<Refused>, boxes: usize, refused: usize) -> Vec<u8> {
    encode_fitted(&Fitted { store: Box::new(store), boxes, refused, formulas }).unwrap()
}

/// A fit kept in a project's `.ink/cache` or a catalog's pack is anyone's: one that decodes but
/// could not have been fitted (a table index past its end, a number not finite, a box overlapping
/// another or not one of its body's halvings, a blob cut short) is a miss, never a panic, a loop or
/// a failed open when its scene is built.
#[test]
fn unsound_fits_on_disk_are_misses() {
    use crate::scene::{Anchor, Atom, Cell, Dump, Instance};
    let read = |s: Dump, f: Option<Refused>| {
        let n = s.cells.len();
        decode_fitted_disk(&fit_bytes(s, f, n, 1))
    };
    let (store, formulas) = sound_store();
    let good = fit_bytes(store, formulas, 4, 1);
    let Some(Fitted { store, .. }) = decode_fitted_disk(&good) else { panic!("a sound fit reads back") };
    let built = crate::scene::build_body(&store, &store.bodies[0], Anchor::Block(3)).expect("and builds");
    assert_eq!((built.boxes, built.marched), (4, 1));
    for n in 0..good.len() {
        assert!(decode_fitted_disk(&good[..n]).is_none(), "cut short at byte {n}");
    }
    let mut longer = good.clone();
    longer.push(0);
    assert!(decode_fitted_disk(&longer).is_none(), "a byte past its end");

    let unsound = |why: &str, edit: &dyn Fn(&mut Dump, &mut Option<Refused>)| {
        let (mut s, mut f) = sound_store();
        edit(&mut s, &mut f);
        if s.cells.len() != 4 {
            s.bodies[0].count = s.cells.len() as u32;
        }
        assert!(read(s, f).is_none(), "{why}");
    };
    let cell = |i: usize, edit: fn(&mut Cell)| move |s: &mut Dump, _: &mut Option<Refused>| edit(&mut s.cells[i]);
    unsound("a box naming no program", &cell(0, |c| c.program = 3));
    unsound("a box bound not a number", &cell(0, |c| c.lo[1] = f32::NAN));
    unsound("a box bound infinite", &cell(1, |c| c.hi[2] = f32::INFINITY));
    unsound("a box inside out", &cell(1, |c| (c.lo, c.hi) = (c.hi, c.lo)));
    unsound("a box past its body", &cell(1, |c| c.hi[0] = 16.0));
    unsound("a slope not a number", &cell(2, |c| c.lipschitz = f32::NAN));
    unsound("a slope below zero", &cell(2, |c| c.lipschitz = -1.0));
    unsound("a box not one of its body's halvings", &cell(3, |c| c.hi[0] = 7.0));
    unsound("a box cut unevenly", &cell(3, |c| c.hi[2] = 4.0));
    unsound("a box more halvings deep than the tree's 7 levels", &cell(3, |c| c.hi = c.lo.map(|v| v + 8.0 / (1 << 15) as f32)));
    unsound("a box on another", &|s, _| s.cells.push(s.cells[1]));
    unsound("a box inside another", &|s, _| s.cells.push(Cell { lo: [1.0; 3], hi: [2.0; 3], ..s.cells[0] }));
    unsound("a refused box inside a fitted one", &|s, _| s.cells.push(Cell { lo: [5.0; 3], hi: [6.0; 3], ..s.cells[2] }));
    unsound("a program's atom past the atoms", &|s, _| s.atom_idx[3] = 6);
    unsound("an atom's surface past the surfaces", &|s, _| s.atoms[2].p = 6);
    unsound("an atom's root surface below none", &|s, _| s.atoms[2] = Atom { q: -2, ..s.atoms[2] });
    unsound("a surface not finite", &|s, _| s.quads[4].c[7] = f64::INFINITY);
    unsound("a root's factor not a number", &|s, _| s.atoms[0].k = f64::NAN);
    unsound("more than 32 atoms", &|s, _| s.programs[0].qcount = 33);
    unsound("atoms past the list", &|s, _| s.programs[1].qoffset = 5);
    unsound("an ops blob past the ops", &|s, _| s.programs[1].offset = 10);
    unsound("an ops blob below zero", &|s, _| s.programs[1].offset = -1);
    unsound("a truth table cut short", &|s, _| s.programs[0].count = 8);
    unsound("a truth table over fewer atoms than its bytes", &|s, _| s.programs[0].qcount = 5);
    unsound("steps past the blob", &|s, _| s.ops[10] = 4);
    unsound("a step reading itself", &|s, _| s.ops[18] = 2);
    unsound("a step reading an atom past its own", &|s, _| s.ops[12] = 2);
    unsound("a step of no known kind", &|s, _| s.ops[17] = 7);
    unsound("a blob of no known kind", &|s, _| s.ops[9] = 253);
    unsound("a refused box's program past the programs", &|s, _| s.compiled = HashMap::from([(2, (0, u32::MAX)), (3, (0, 0))]));
    unsound("a refused box marched by a formula it lacks", &|s, _| s.compiled = HashMap::from([(2, (1, u32::MAX))]));
    unsound("refused boxes and no formula", &|_, f| *f = None);
    unsound("a formula with no steps", &|_, f| f.as_mut().unwrap().whole.code.clear());
    unsound("a formula reading a grid it does not keep", &|_, f| {
        let node = |op, a, b, c, v| program::Node { op, a, b, c, v };
        f.as_mut().unwrap().whole.code = vec![node(1, 0, 0, 0, 0.0), node(2, 0, 0, 0, 0.0), node(3, 0, 0, 0, 0.0), node(25, 0, 1, 2, 0.0)];
    });
    unsound("two bodies", &|s, _| s.bodies.push(s.bodies[0]));
    unsound("a body counting other boxes", &|s, _| s.bodies[0].count = 3);
    unsound("a body bound not a number", &|s, _| s.bodies[0].lo[0] = f32::NAN);
    unsound("an instance", &|s, _| s.instances.push(Instance { body: 0, xf: [0.0; 12] }));
    let (s, f) = sound_store();
    assert!(decode_fitted_disk(&fit_bytes(s, f, 5, 1)).is_none(), "more boxes than it keeps");
    let (s, f) = sound_store();
    assert!(decode_fitted_disk(&fit_bytes(s, f, 4, 5)).is_none(), "more refused boxes than boxes");
}

/// What the fitter makes of real shapes reads back whole:
/// the checks above refuse nothing it makes.
#[test]
fn fits_of_real_shapes_read_back() {
    let dir = std::env::temp_dir().join(format!("ink-fit-sound-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("shapes.ink");
    std::fs::write(
        &file,
        "(import \"std\")\n(body a (shape (min (sphere 3) (move (box 4 4 4) 2.5 0 0))))\n(body b (shape (torus-z 5 1.2)))\n\
         (body d (shape (fillet-intersect (box 8 6 4) (neg (move (cylinder-z 1.5 8) 1 1 0)) 0.5 90)))\n\
         (assembly root (instance a a) (instance b b (at (move 12 0 0))) (instance d d (at (move 12 12 0))))\n",
    )
    .unwrap();
    let opened = crate::ink_open::open(&file, &Options { grid: 60.0, fit_grid: 60.0, fit_seconds: 0.0, ..Options::default() }).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let fits: Vec<_> = opened.fitted.iter().flatten().collect();
    assert_eq!(fits.len(), 3);
    for f in fits {
        let store = &f.store;
        let Some(Fitted { store: back, .. }) = decode_fitted_disk(&encode_fitted(f.as_ref()).unwrap()) else { panic!("a real fit of {} boxes refused", store.cells.len()) };
        assert_eq!(back.geometry_key(0..back.cells.len()), store.geometry_key(0..store.cells.len()));
    }
}
