use super::codec::{PAINT, decode_made, decode_motion, encode_made, encode_motion, key_path};
use super::*;
use crate::ink_open::{FitNow, Leaf, Made, Opened, Options, open_cached, open_unless, program};

#[test]
fn older_opens_cannot_undo_a_newer_open_or_a_clear() {
    let c = BodyCache::new();
    let key = [1; 32];
    let fit = || Arc::new(Fitted::Unfit(String::new()));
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
    let fit = || Arc::new(Fitted::Unfit(String::new()));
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
    assert_eq!((fast.fit.bodies, fast.fit.unfit.len(), c.len()), (0, 1, (0, 1)));
    o.fit_seconds = 0.0;
    let retried = open_cached(&file, &o, Some(&c)).unwrap();
    assert_eq!((retried.fit.bodies, retried.fit.unfit.len(), c.len()), (1, 0, (1, 0)));
}

#[test]
fn a_cancelled_open_leaves_the_cache_alone() {
    let c = BodyCache::new();
    let cancelled = std::sync::atomic::AtomicBool::new(true);
    let path = Path::new("absent.ink");
    let result = open_unless(path, &Default::default(), Some(&c), FitNow::All, Some(&cancelled));
    assert_eq!(result.err().as_deref(), Some("cancelled"));
    assert!(c.is_empty());
}

#[test]
fn disk_cache_roundtrips_and_self_heals_corrupt_files() {
    let dir = std::env::temp_dir().join(format!("ink-fit-disk-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink/solid.ink");
    let o = Options { grid: 50.0, fit_grid: 50.0, fit_seconds: 0.0, ..Options::default() };

    let c1 = BodyCache::with_disk(dir.clone());
    let first = open_cached(&file, &o, Some(&c1)).unwrap();
    assert_eq!((first.fit.cache.made, first.fit.cache.reused), (1, 0));

    // Fresh in-memory cache backed by the same disk directory hits the disk cache.
    let c2 = BodyCache::with_disk(dir.clone());
    let warm = open_cached(&file, &o, Some(&c2)).unwrap();
    assert_eq!((warm.fit.cache.made, warm.fit.cache.reused), (0, 1));
    assert_eq!(warm.fit.boxes, first.fit.boxes);

    // Corrupt the cached file; next load self-heals by deleting it and re-fitting cleanly.
    let mut entries: Vec<PathBuf> = Vec::new();
    for d in std::fs::read_dir(&dir).unwrap().flatten() {
        if d.path().is_dir() {
            for f in std::fs::read_dir(d.path()).unwrap().flatten() {
                entries.push(f.path());
            }
        }
    }
    assert_eq!(entries.len(), 1);
    std::fs::write(&entries[0], b"corrupt").unwrap();
    let c3 = BodyCache::with_disk(dir.clone());
    let healed = open_cached(&file, &o, Some(&c3)).unwrap();
    assert_eq!((healed.fit.cache.made, healed.fit.cache.reused), (1, 0));
    let c4 = BodyCache::with_disk(dir.clone());
    let after_heal = open_cached(&file, &o, Some(&c4)).unwrap();
    assert_eq!((after_heal.fit.cache.made, after_heal.fit.cache.reused), (0, 1));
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
    let o = Options { grid: 40.0, fit_grid: 40.0, fit_seconds: 0.0, boxes: 0, seconds: 0.0, ..Options::default() };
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
    let made = Made {
        s: 0.5,
        whole: program::Program { code: vec![program::Node { op: 0, a: 0, b: 0, c: 0, v: 1.0 }] },
        grids: vec![],
        own: vec![(7, program::Program { code: vec![] }, 3)],
        paint: Some(vec![(2, program::Program { code: vec![] }, vec![])]),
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
    std::fs::write(&p, b"INKPNT01corrupt").unwrap();
    let c3 = BodyCache::with_disk(dir.clone());
    let g3 = c3.begin();
    assert!(c3.paint(&key, g3).is_none());
    assert!(!p.exists());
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
    let (mut reference, looks) = scene(None);
    for _ in 0..2 {
        let (mut s, t) = scene(Some(BodyCache::with_disk(dir.clone())));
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
    let size = |ext: &str| {
        std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .flat_map(|d| std::fs::read_dir(d.path()).unwrap().flatten())
            .filter(|f| f.path().extension().is_some_and(|e| e == ext))
            .map(|f| f.metadata().unwrap().len())
            .sum::<u64>()
    };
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
