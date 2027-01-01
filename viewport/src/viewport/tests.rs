use super::*;
use crate::frame;
use crate::viewer::draw::InstanceMode;
use crate::viewer::nav as nv;

/// The GPU lock held, and a device on this machine's GPU; None where it has none.
fn test_gpu() -> Option<(std::sync::MutexGuard<'static, ()>, Arc<Gpu>)> {
    let lock = crate::gpu_test_lock();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let gpu = Gpu::new(&instance, None).ok()?;
    Some((lock, Arc::new(gpu)))
}

#[test]
fn look_at_puts_the_eye_where_asked_and_keeps_the_target() {
    let near = |a: [f64; 3], b: [f64; 3], tol: f64| (0..3).all(|k| (a[k] - b[k]).abs() <= tol);
    let front = CameraPose::look_at([0.0, -50.0, 0.0], [0.0; 3], 30.0).unwrap();
    assert_eq!((front.yaw, front.pitch, front.distance, front.fov), (-90.0, 0.0, 50.0, 30.0));
    assert_eq!((front.yaw, front.pitch), ViewPreset::Front.angles());
    assert!(near(front.forward(), [0.0, 1.0, 0.0], 1e-12), "{:?}", front.forward());
    for (eye, target) in [([10.0, 20.0, 30.0], [1.0, -2.0, 3.0]), ([-5.0, 0.0, 0.0], [5.0, 0.0, 0.0]), ([3.0, 4.0, -12.0], [0.0; 3])] {
        let p = CameraPose::look_at(eye, target, 45.0).unwrap();
        assert!(near(p.eye(), eye, 1e-9) && p.target == target, "{eye:?} -> {target:?}: {p:?}");
    }
    for (z, pitch) in [(100.0, nv::STEEPEST), (-100.0, -nv::STEEPEST)] {
        let p = CameraPose::look_at([7.0, 8.0, z], [7.0, 8.0, 0.0], 30.0).unwrap();
        assert_eq!((p.yaw, p.pitch, p.distance, p.target), (-90.0, pitch, 100.0, [7.0, 8.0, 0.0]), "straight {z}");
        assert!(near(p.eye(), [7.0, 8.0, z], 1.0) && p.forward()[2].signum() == -z.signum(), "{:?}", p.eye());
    }
    assert_eq!(CameraPose::look_at([1.0; 3], [1.0; 3], 30.0), None);
    assert_eq!(CameraPose::look_at([f64::NAN, 0.0, 0.0], [0.0; 3], 30.0), None);
    assert_eq!(CameraPose::look_at([1.0, 0.0, 0.0], [0.0; 3], f64::INFINITY), None);
    assert_eq!(CameraPose::look_at([1.0, 0.0, 0.0], [0.0; 3], 0.0), None);
    assert_eq!(CameraPose::look_at([1.0, 0.0, 0.0], [0.0; 3], 179.5), None);
    assert!(CameraPose::look_at([1.0, 0.0, 0.0], [0.0; 3], CameraPose::FOV_MIN).is_some());
    assert!(CameraPose::look_at([1.0, 0.0, 0.0], [0.0; 3], CameraPose::FOV_MAX).is_some());
}

#[test]
fn dpi_is_kept_between_a_quarter_and_sixteen() {
    assert_eq!(dpi(f64::from_bits(1)), Some(0.25));
    assert_eq!(dpi(f64::MIN_POSITIVE), Some(0.25));
    assert_eq!(dpi(f64::MAX), Some(16.0));
    assert_eq!(dpi(2.0), Some(2.0));
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 0.0, -0.0, -1.0] {
        assert_eq!(dpi(bad), None, "{bad}");
    }
}

#[test]
fn an_opens_notes_are_said_once_a_revision() {
    let (mut said, mut out) = (Vec::new(), Vec::new());
    let notes = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    say_once(&mut said, &mut out, notes(&["a", "b"]), true);
    say_once(&mut said, &mut out, notes(&["a", "b", "c"]), false);
    assert_eq!(out, notes(&["a", "b", "c"]), "the refinement says only what the open did not");
    out.clear();
    say_once(&mut said, &mut out, notes(&["a"]), true);
    assert_eq!(out, notes(&["a"]), "a new revision says its own again");
}

#[test]
fn render_scale_and_dpi_that_are_not_numbers_are_ignored() {
    assert_eq!(render_scale(f64::NAN), None);
    assert_eq!(render_scale(f64::INFINITY), None);
    assert_eq!(render_scale(f64::NEG_INFINITY), None);
    assert_eq!(render_scale(0.5), Some(0.5));
    assert_eq!(render_scale(7.0), Some(1.0));
    assert_eq!(render_scale(0.0), Some(1e-3));
    let Some((_lock, gpu)) = test_gpu() else { return };
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8Unorm, (64, 48), f64::NAN);
    assert_eq!(vp.v.scale, 1.0);
    vp.input(Input::RenderScale(0.5));
    vp.input(Input::RenderScale(f64::NAN));
    vp.input(Input::RenderScale(f64::INFINITY));
    assert_eq!(vp.v.scale, 0.5);
    vp.input(Input::Dpi(f64::NAN));
    vp.input(Input::Dpi(-1.0));
    vp.input(Input::Dpi(0.0));
    vp.input(Input::Resize { width: 80, height: 60 });
    assert_eq!(vp.size(), (80, 60));
}

#[test]
fn dropping_a_viewport_stops_and_joins_active_and_retired_opens() {
    let Some((_lock, gpu)) = test_gpu() else { return };
    let mut vp = Viewport::new_in_memory(gpu.clone(), wgpu::TextureFormat::Rgba8Unorm, (64, 64), 1.0);
    let (stopped, cancellations) = mpsc::channel();
    fn worker<T: Send + 'static>(id: usize, stopped: &mpsc::Sender<usize>) -> (Pending<T>, mpsc::Sender<()>) {
        let (resume, paused) = mpsc::channel::<()>();
        let (entered, ready) = mpsc::channel();
        let stopped = stopped.clone();
        let pending = Pending::spawn(&Default::default(), Default::default(), false, move |stop, in_gpu| {
            in_gpu.store(true, Ordering::SeqCst);
            entered.send(()).unwrap();
            while !stop.load(Ordering::Relaxed) {
                std::thread::park_timeout(Duration::from_millis(1));
            }
            stopped.send(id).unwrap();
            let _ = paused.recv();
            Err(load::Failed { error: LoadError { path: PathBuf::new(), stage: Stage::Open, message: "cancelled".into() }, files: Vec::new() })
        });
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
        (pending, resume)
    }
    let (retired, resume_retired) = worker(0, &stopped);
    vp.pending = Some(retired);
    vp.retire_opens();
    assert_eq!(cancellations.recv_timeout(Duration::from_secs(5)).unwrap(), 0);
    assert_eq!(vp.retired.len(), 1, "live cancellation leaves the worker to exit off-thread");
    let (pending, resume_open) = worker(1, &stopped);
    vp.pending = Some(pending);
    let (refine, resume_refine) = worker(2, &stopped);
    vp.refine = Some((refine, load::Revision::empty_for_test()));
    let (dropped, done) = mpsc::channel();
    let dropper = std::thread::spawn(move || {
        drop(vp);
        dropped.send(()).unwrap();
    });
    let limit = Duration::from_secs(5);
    let mut active = [cancellations.recv_timeout(limit).unwrap(), cancellations.recv_timeout(limit).unwrap()];
    active.sort_unstable();
    assert_eq!(active, [1, 2], "both active workers are stopped before waiting for either to finish");
    assert!(matches!(done.recv_timeout(Duration::from_millis(600)), Err(mpsc::RecvTimeoutError::Timeout)), "GPU work is joined past the CPU deadline");
    resume_retired.send(()).unwrap();
    resume_open.send(()).unwrap();
    assert!(matches!(done.recv_timeout(Duration::from_millis(30)), Err(mpsc::RecvTimeoutError::Timeout)));
    resume_refine.send(()).unwrap();
    done.recv_timeout(limit).unwrap();
    dropper.join().unwrap();
}

#[test]
fn dropping_a_viewport_detaches_an_open_stuck_in_the_kernel() {
    let Some((_lock, gpu)) = test_gpu() else { return };
    let mut vp = Viewport::new_in_memory(gpu.clone(), wgpu::TextureFormat::Rgba8Unorm, (64, 64), 1.0);
    let (started, ready) = mpsc::channel();
    let (resume, paused) = mpsc::channel();
    let (exited, done) = mpsc::channel();
    vp.pending = Some(Pending::spawn(&Default::default(), Default::default(), false, move |stop, _| {
        started.send(()).unwrap();
        paused.recv().unwrap();
        exited.send(stop.load(Ordering::SeqCst)).unwrap();
        Err(load::Failed { error: LoadError { path: PathBuf::new(), stage: Stage::Open, message: "cancelled".into() }, files: Vec::new() })
    }));
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    let (dropped, returned) = mpsc::channel();
    let dropper = std::thread::spawn(move || {
        drop(vp);
        dropped.send(()).unwrap();
    });
    let bounded = returned.recv_timeout(Duration::from_secs(5));
    resume.send(()).unwrap();
    assert!(done.recv_timeout(Duration::from_secs(5)).unwrap(), "drop signalled cancellation");
    dropper.join().unwrap();
    bounded.expect("viewport drop waited for the blocked CPU load beyond its 500 ms deadline");
}

#[test]
fn a_veil_pick_has_its_own_certainty_and_uses_the_veil_stride() {
    use wgpu::util::DeviceExt;
    let Some((_lock, gpu)) = test_gpu() else { return };
    let mut vp = Viewport::new_in_memory(gpu.clone(), wgpu::TextureFormat::Rgba8Unorm, (2, 1), 1.0);
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink/assembly.ink");
    vp.load_ink_with(&file, OpenOptions { fit_in_background: false, ..Default::default() }).unwrap();
    vp.input(Input::Look(LookMode::Plain));
    vp.set_instance_modes(&[InstanceMode::Ghost]);
    let (_, frame) = vp.snapshot(1).unwrap();
    let frame = frame.unwrap();
    assert_eq!((frame.width, frame.height), (2, 1));

    let model = vp.v.model.as_mut().unwrap();
    assert_eq!(model.passes.veil.size(), 2 * 32);
    let veil = [[0, 0, 0, 2.0f32.to_bits(), 0, 0, 0, 0x40000000], [0, 0, 0, 3.0f32.to_bits(), 0, 0, 0, 0x40000000]];
    let make = |contents| gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents, usage: wgpu::BufferUsages::COPY_SRC });
    model.passes.veil = make(bytemuck::cast_slice(&veil));
    model.passes.gbuf = make(bytemuck::cast_slice(&[frame::Seen { flags: 1, inst: -1, ..Default::default() }, frame::Seen { flags: 1, t: 5.0, inst: 1, ..Default::default() }]));
    assert_eq!(model.pick_pixel(&gpu, 1).unwrap().veil, Some((3.0, 0, false)));
    let sheet = vp.pick(0.5, 0.5).unwrap();
    assert_eq!((sheet.instance, sheet.sure), (0, false));
    let solid = vp.pick(1.5, 0.5).unwrap();
    assert_eq!((solid.instance, solid.sure), (1, true));
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() <= 1e-9 * (1.0 + b.abs()), "{a} against {b}");
}

#[test]
fn a_camera_pose_is_an_eye_looking_at_its_target() {
    let c = CameraPose { target: [10.0, -20.0, 5.0], yaw: -55.0, pitch: 30.0, distance: 400.0, fov: 30.0 };
    let (eye, f) = (c.eye(), c.forward());
    close(nv::len(f), 1.0);
    close(nv::len(nv::sub(c.target, eye)), 400.0);
    let r = c.yaw.to_radians();
    let p = c.pitch.to_radians();
    let dir = [p.cos() * r.cos(), p.cos() * r.sin(), p.sin()];
    (0..3).for_each(|k| close(eye[k], c.target[k] + 400.0 * dir[k]));
    close(c.scale(), nv::lens_scale());
    let back = CameraPose::of(eye, c.yaw, c.pitch, c.distance, c.scale());
    (0..3).for_each(|k| close(back.target[k], c.target[k]));
    close(back.fov, 30.0);
}

#[test]
fn the_presets_are_the_cad_mouses_views() {
    use viewer::view::{Button, button};
    for (p, b) in [
        (ViewPreset::Top, 3),
        (ViewPreset::Left, 4),
        (ViewPreset::Right, 5),
        (ViewPreset::Front, 6),
        (ViewPreset::Bottom, 7),
        (ViewPreset::Back, 8),
        (ViewPreset::Iso, 11),
        (ViewPreset::Iso, 12),
    ] {
        assert_eq!(button(b), Button::View(p.angles().0, p.angles().1), "{p:?}");
    }
    let from = |p: ViewPreset| {
        let (yaw, pitch) = p.angles();
        CameraPose { target: [0.0; 3], yaw, pitch, distance: 1.0, fov: 30.0 }.eye()
    };
    assert!(from(ViewPreset::Front)[1] < -0.99 && from(ViewPreset::Back)[1] > 0.99);
    assert!(from(ViewPreset::Right)[0] > 0.99 && from(ViewPreset::Left)[0] < -0.99);
    assert!(from(ViewPreset::Top)[2] > 0.99 && from(ViewPreset::Bottom)[2] < -0.99);
    let iso = from(ViewPreset::Iso);
    assert!(iso[0] > 0.0 && iso[1] < 0.0 && iso[2] > 0.0, "from the front, right and above: {iso:?}");
}

#[test]
fn a_path_matches_itself_and_what_is_under_it() {
    for (path, query, yes) in [
        ("drive", "drive", true),
        ("root/drive/left/motor", "root/drive", true),
        ("root/drive/left/motor", "root/drive/left/", true),
        ("root/drive/left/motor", "root/drive/left/motor", true),
        ("root/drivetrain/motor", "root/drive", false),
        ("root/drive/leftover", "root/drive/left", false),
        ("root/arm", "root/arm/tip", false),
        ("root/a.b/c", "root/a", false),
        ("block", "", true),
        ("block", "/", true),
        ("block", "blo", false),
    ] {
        assert_eq!(path_matches(path, query), yes, "{path:?} under {query:?}");
    }
}

#[test]
fn a_background_fit_finishes_whatever_the_budget() {
    let Some((_lock, gpu)) = test_gpu() else { return };
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink/solid.ink");
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8Unorm, (64, 64), 1.0);
    let opts = OpenOptions { fit: true, fit_in_background: true, fit_seconds: 1e-9, grid: 40.0, fit_grid: 40.0, ..Default::default() };
    let info = vp.load_ink_with(&file, opts).unwrap();
    assert!(info.fit_pending > 0 && info.fitted_bodies == 0 && vp.refining());
    let mut last = None;
    let deadline = Instant::now() + Duration::from_secs(10);
    while vp.refining() {
        assert!(Instant::now() < deadline, "the background fit never finished");
        if let Some(Event::Refined(i)) = vp.poll_watch() {
            last = Some(i);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    // (`fit_seconds` holds an open that waits for its fits, not the ones after the first picture.)
    let last = last.expect("the fitted model shown");
    assert_eq!((last.fitted_bodies, last.fit_pending, last.unfit.len()), (last.bodies, 0, 0));
}

/// The last picture is shown at once, said to be unchecked until the load behind it comes to the same; and never to
/// who waits for the model itself (a snapshot, an export).
#[test]
fn a_kept_picture_is_checked_and_answers_for_nothing_meanwhile() {
    let Some((_lock, gpu)) = test_gpu() else { return };
    let dir = std::env::temp_dir().join(format!("ink-viewport-kept-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("model.ink");
    std::fs::write(&file, "(import \"std\")\n(body block (shape (box 10 8 6)))\n(assembly root (instance a block) (instance b block (at (move 20 0 0))))\n").unwrap();
    let opts = |fit_in_background| OpenOptions { fit_in_background, grid: 40.0, fit_grid: 40.0, ..Default::default() };
    let open = |background: bool| {
        let mut vp = Viewport::new_in_memory(gpu.clone(), wgpu::TextureFormat::Rgba8Unorm, (64, 64), 1.0);
        vp.cache = Arc::new(ink_open::BodyCache::with_disk(dir.join("cache").join("fit-v2")));
        let info = vp.load_ink_with(&file, opts(background)).unwrap();
        let mut events = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(20);
        while vp.refining() {
            assert!(Instant::now() < deadline, "the picture was never checked");
            events.extend(vp.poll_watch());
            std::thread::sleep(Duration::from_millis(5));
        }
        (info, events, vp.model().unwrap().clone())
    };
    let (first, ..) = open(false);
    assert!(!first.checking);
    let (kept, events, last) = open(true);
    assert!(kept.checking && kept.fit_pending == 0 && kept.fitted_bodies == first.fitted_bodies && kept.parts == first.parts);
    assert!(matches!(&events[..], [Event::Refined(i)] if !i.checking) && !last.checking);
    let (waited, ..) = open(false);
    assert!(!waited.checking, "a caller that waits for the model was given the picture kept of it");
    // Another build's: no picture is taken of it, and it says whose it is, until this build comes to the same.
    let mut vp = Viewport::new_in_memory(gpu.clone(), wgpu::TextureFormat::Rgba8Unorm, (64, 64), 1.0);
    vp.cache = Arc::new(ink_open::BodyCache::with_disk(dir.join("cache").join("fit-v2")));
    ink_open::kept::as_another_build_left_it(&vp.cache);
    let older = vp.load_ink_with(&file, opts(true)).unwrap();
    assert!(older.older && older.checking && vp.v.provisional.is_some_and(|w| w.contains("last drawn")));
    assert!(vp.snapshot(1).is_err_and(|e| e.contains("last drawn")));
    while vp.refining() {
        vp.poll_watch();
        std::thread::sleep(Duration::from_millis(5));
    }
    let now = vp.model().unwrap();
    assert!(!now.older && now.whole() && vp.v.provisional.is_none() && vp.snapshot(1).is_ok());
    assert!(!vp.busy() && vp.poll_watch().is_none(), "it is watched as this build read it");
    // Another window of this build may have it first: what is kept is then the model, and another build's picture is not.
    let behind = |of| vp.job(&file, vp.march).refine(of, &Arc::default(), &AtomicBool::new(false), &|| true, &|_| {}).unwrap_or_else(|e| panic!("{}", e.error));
    assert!(behind(load::Shown::Kept).is_none() && behind(load::Shown::Older).is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

/// Loose wires nobody has settled are a guess at first, said to be one, kept as nothing and in no snapshot, till they have.
#[test]
fn loose_wires_are_a_guess_until_they_settle() {
    let Some((_lock, gpu)) = test_gpu() else { return };
    let dir = std::env::temp_dir().join(format!("ink-viewport-guess-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("model.ink");
    // (A length no other run has settled: what is kept of wires is every model's.)
    let spare = 9. + std::process::id() as f64 / 1e7;
    let text = |spare: f64| {
        format!(
            "(import \"std\")\n(fn end (x e) (cable-port (vec x 0 0) (vec e 0 0) 3 (vec 0 1 0)))\n\
             (def leads (settle-wires (vec (loose-wire (end 0 1) (end 60 -1) (pvc-wire 16) (called \"a\") (spare {spare}))) (box-bounds -20 80 -20 20 -8 -5)))\n\
             (body wire (shape (cable-shape leads)))\n(body floor (shape (box-bounds -20 80 -20 20 -8 -5)))\n(assembly root (instance a wire) (instance b floor))\n"
        )
    };
    std::fs::write(&file, text(spare)).unwrap();
    // The raw guess goes through the floor. The viewer hides it until the wire is laid.
    let guess = ink::lang::Doc::load_guess(ink::registry(), &file, &[], &[], None, None, None, false).unwrap();
    let wire = Arc::new(ink::tape::Tape::new(&guess.g, guess.body("wire").unwrap().shape));
    let (lo, _, _) = ink::query::bounds(&wire, &ink::eval::Ctx::new(0., vec![]), [-20.; 3], [80.; 3]).unwrap();
    assert!(guess.guessed() == 1 && lo[2] < -12., "unsettled wire at {lo:?}");
    let open = |background: bool| {
        let mut vp = Viewport::new_in_memory(gpu.clone(), wgpu::TextureFormat::Rgba8Unorm, (64, 64), 1.0);
        vp.cache = Arc::new(ink_open::BodyCache::with_disk(dir.join("cache").join("fit-v2")));
        let options = OpenOptions { fit_in_background: background, grid: 40.0, fit_grid: 40.0, ..Default::default() };
        let info = vp.load_ink_with(&file, options).unwrap();
        (vp, info)
    };
    let (mut vp, first) = open(true);
    assert!(first.guessed == 1 && first.checking && vp.refining() && vp.v.provisional.is_some(), "{first:?}");
    assert!(matches!(&first.parts[..], [floor] if floor.path == "root/b"), "{:?}", first.parts);
    assert!(vp.snapshot(1).is_err());
    let mut last = first.clone();
    let deadline = Instant::now() + Duration::from_secs(60);
    while vp.refining() {
        assert!(Instant::now() < deadline, "they never settled");
        if let Some(Event::Refined(i)) = vp.poll_watch() {
            last = i;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(last.whole() && last.guessed == 0 && vp.v.provisional.is_none() && vp.snapshot(1).is_ok(), "{last:?}");
    let low = |i: &ModelInfo| i.parts.iter().find(|p| p.path == "root/a").expect("settled wire").lo[2];
    assert!(low(&last) > -7., "settled wire on the floor: {}", low(&last));
    // (Settled once, there is nothing to guess; and who waits for the model never is given one.)
    std::fs::write(&file, text(spare + 1.)).unwrap();
    let (_, waited) = open(false);
    let (_, again) = open(true);
    assert!(waited.guessed == 0 && again.guessed == 0 && low(&waited) > -7. && low(&again) > -7.);
    // Wires that cannot be laid are a failure, as they were with no picture to show: here through a wall.
    std::fs::write(&file, text(spare).replace("(box-bounds -20 80 -20 20 -8 -5)))\n(body wire", "(box-bounds 28 32 -900 900 -900 900)))\n(body wire")).unwrap();
    let (mut vp, first) = open(true);
    assert_eq!(first.guessed, 1);
    vp.start_snapshot(1).unwrap();
    let mut failed = None;
    while vp.refining() {
        failed = vp.poll_watch().or(failed);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(matches!(&failed, Some(Event::ReloadFailed(e)) if e.message.contains("wire 'a'")), "{failed:?}");
    assert!(vp.v.provisional.is_some() && !vp.refining() && vp.poll_snapshot().unwrap().is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn set_camera_rejects_infinite_and_nan_distance() {
    let Some((_lock, gpu)) = test_gpu() else { return };
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8Unorm, (64, 64), 1.0);
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink/solid.ink");
    vp.load_ink_with(&file, OpenOptions { fit_in_background: false, ..Default::default() }).unwrap();
    let before = vp.camera().unwrap();
    for bad_dist in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN, 0.0, -5.0] {
        vp.set_camera(CameraPose { distance: bad_dist, ..before });
        let after = vp.camera().unwrap();
        assert_eq!(after.target, before.target, "distance {bad_dist} should be rejected");
        assert!(after.eye().iter().all(|v| v.is_finite()), "distance {bad_dist} produced non-finite eye");
    }
}

#[test]
fn what_is_saved_just_after_a_reload_begins_begins_it_again_and_later_waits() {
    let Some((_lock, gpu)) = test_gpu() else { return };
    let dir = std::env::temp_dir().join(format!("ink-saves-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("model.ink");
    std::fs::write(&file, "(import \"std\")").unwrap();
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8Unorm, (64, 64), 1.0);
    let mut saved_after = |began: Instant, text: &str| {
        (vp.file, vp.watch) = (Some(file.clone()), Some(Watch::file(&file)));
        let mut reload = Pending::spawn(&Default::default(), Default::default(), true, |stop, _| {
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(load::Failed { error: LoadError { path: PathBuf::new(), stage: Stage::Open, message: "cancelled".into() }, files: Vec::new() })
        });
        reload.began = began;
        vp.pending = Some(reload);
        std::fs::write(&file, text).unwrap();
        let t = Instant::now();
        let mut again = false;
        while !again && t.elapsed() < Duration::from_secs(1) {
            again = matches!(vp.poll_watch(), Some(Event::Reloading));
            std::thread::sleep(Duration::from_millis(5));
        }
        let first = vp.pending.as_ref().map(|p| p.began);
        vp.retire_opens();
        (again, first)
    };
    // (Begun a while from now, so that a slow machine is still in time.)
    let soon = Instant::now() + Duration::from_secs(60);
    assert_eq!(saved_after(soon, "(import \"std\") "), (true, Some(soon)), "begun again, as one change");
    let (again, first) = saved_after(Instant::now() - SAVES, "(import \"std\")  ");
    assert!(!again && first.is_some(), "the reload on its way is shown first");
    drop(vp);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_readback_whose_answer_was_dropped_is_read_all_the_same() {
    // (As wgpu drops them where it refuses to set a surface up: `Gpu::configure`.)
    let Some((_one, gpu)) = test_gpu() else { return };
    let src = crate::readback::upload(&gpu.device, &gpu.queue, "eight", &[7u8; 8], wgpu::BufferUsages::COPY_SRC);
    let read = || {
        let dst = crate::readback::landing(&gpu.device, 8);
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(&src, 0, &dst, 0, 8);
        crate::readback::submit(&gpu.device, &gpu.queue, enc, &dst, 8).unwrap().unanswered()
    };
    assert_eq!(read().wait(&gpu.device).unwrap().0, [7; 8]);
    // (Not there yet, it is an error, not a wrong picture; there, it is read.)
    let later = read();
    gpu.wait();
    assert_eq!(later.poll(&gpu.device).unwrap().unwrap().0, [7; 8]);
}
