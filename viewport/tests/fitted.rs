//! Skipped (said on stderr) where this machine shows no GPU. One test per program: shaders are counted per process.
use ink_viewport::{Event, Gpu, Image, OpenOptions, SharedGpu, Viewport};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn host_gpu() -> Option<Arc<Gpu>> {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    desc.backends = wgpu::Backends::PRIMARY;
    let instance = wgpu::Instance::new(desc);
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() })).ok()?;
    if adapter.get_info().device_type == wgpu::DeviceType::Cpu {
        return None;
    }
    let (device, queue) = pollster::block_on(adapter.request_device(&Gpu::device_descriptor(&adapter))).ok()?;
    Some(Arc::new(Gpu::from_shared(SharedGpu { device, queue, adapter: Some(adapter), info: None, pipeline_cache: None })))
}

const W: u32 = 480;
const H: u32 = 300;

fn colours(img: &Image) -> [usize; 5] {
    let mut n = [0; 5];
    for p in img.rgba.as_chunks::<4>().0 {
        let [r, g, b] = [p[0] as i32, p[1] as i32, p[2] as i32];
        let k = if r > g + 50 && r > b + 50 {
            0
        } else if g > r + 50 && g > b + 50 {
            1
        } else if b > r + 50 && b > g + 50 {
            2
        } else if r > b + 50 && g > b + 50 {
            3
        } else if r > g + 50 && b > g + 50 {
            4
        } else {
            continue;
        };
        n[k] += 1;
    }
    n
}

fn picked(vp: &mut Viewport) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for j in 1..30 {
        for i in 1..48 {
            if let Some(p) = vp.pick(i as f64 * W as f64 / 48.0, j as f64 * H as f64 / 30.0) {
                out.insert(p.part);
            }
        }
    }
    out
}

fn upgraded(vp: &mut Viewport) {
    let t = Instant::now();
    while vp.upgrading() {
        assert!(t.elapsed() < Duration::from_secs(60), "the formulas' shader code never came");
        vp.tick(0.0);
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn next_event(vp: &mut Viewport, most: Duration) -> Option<Event> {
    let t = Instant::now();
    while t.elapsed() < most {
        match vp.poll_watch() {
            Some(Event::Reloading) | None => std::thread::sleep(Duration::from_millis(50)),
            e => return e,
        }
    }
    None
}

#[test]
fn fitted_bodies_draw_as_their_formulas_and_saves_reuse_them() {
    let Some(gpu) = host_gpu() else {
        eprintln!("skipped: no GPU on this machine");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("viewport-fitted");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("mixed.ink");
    let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ink/mixed.ink")).unwrap();
    std::fs::write(&file, &text).unwrap();
    let fit = OpenOptions { fit_seconds: 0.0, seconds: 0.0, fit_in_background: false, ..Default::default() };
    let mut vp = Viewport::new_in_memory(gpu, wgpu::TextureFormat::Rgba8UnormSrgb, (W, H), 1.0);

    let i = vp.load_ink_with(&file, fit.clone()).unwrap();
    assert_eq!((i.bodies, i.fitted_bodies, i.unfit.len(), i.made_bodies, i.reused_bodies), (4, 2, 0, 4, 0), "{i:?}");
    assert!(i.fitted_boxes > 0 && i.boxes > i.fitted_boxes, "{i:?}");
    upgraded(&mut vp);
    let (fitted, f) = vp.snapshot(64).unwrap();
    assert!(f.is_some_and(|f| f.complete && !f.moving), "{f:?}");
    let n = colours(&fitted);
    assert!(n.iter().all(|&k| k > 150), "pixels red, green, blue, yellow, magenta: {n:?}");
    assert_eq!(picked(&mut vp), ["root/ball", "root/block", "root/grows", "root/twin"].map(String::from).into());

    let i = vp.load_ink_with(&file, OpenOptions { fit: false, ..fit.clone() }).unwrap();
    assert_eq!(i.fitted_bodies, 0);
    upgraded(&mut vp);
    let (formula, _) = vp.snapshot(64).unwrap();
    let off = fitted.rgba.as_chunks::<4>().0.iter().zip(formula.rgba.as_chunks::<4>().0).filter(|(a, b)| (0..3).any(|k| a[k].abs_diff(b[k]) > 24)).count();
    eprintln!("fitted against formulas: {off} of {} pixels differ by more than 24/255", W * H);
    assert!(off * 100 < (W * H) as usize, "{off} pixels differ");
    let m = colours(&formula);
    assert!((0..5).all(|k| m[k].abs_diff(n[k]) * 10 <= n[k].max(m[k])), "colours fitted {n:?}, from formulas {m:?}");

    let i = vp.load_ink_with(&file, fit.clone()).unwrap();
    assert_eq!((i.fitted_bodies, i.made_bodies, i.reused_bodies), (2, 2, 2), "{i:?}");
    upgraded(&mut vp);
    std::fs::write(&file, text.replace("(body twin (shape (box 10 10 10))", "(body twin (shape (box 10 10 16))")).unwrap();
    let i = vp.reload().unwrap();
    assert_eq!((i.fitted_bodies, i.made_bodies, i.reused_bodies, i.shaders_made), (2, 1, 3, 0), "{i:?}");
    assert!(i.hi[2] >= 8.0, "{i:?}");
    upgraded(&mut vp);
    let (img, _) = vp.snapshot(64).unwrap();
    assert!(colours(&img)[1] > n[1], "the twin taller, more green: {:?} against {n:?}", colours(&img));

    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&file, text.replace("(body twin (shape (box 10 10 10))", "(body twin (shape (box 10 10 16))").replace("(vec 0 0 1)", "(vec 1 0 0)")).unwrap();
    match next_event(&mut vp, Duration::from_secs(60)) {
        Some(Event::Reloaded(i)) => assert_eq!((i.fitted_bodies, i.made_bodies, i.reused_bodies, i.shaders_made), (2, 0, 4, 0), "{i:?}"),
        e => panic!("a save of the paint: {e:?}"),
    }
    upgraded(&mut vp);
    let (img, _) = vp.snapshot(64).unwrap();
    let k = colours(&img);
    assert!(k[2] * 20 < n[2] && k[0] > n[0], "the block all red now: {k:?} against {n:?}");
    vp.unload();
    assert_eq!(vp.cached_bodies(), 0);

    std::fs::write(&file, &text).unwrap();
    let later = OpenOptions { fit_in_background: true, save_fit_seconds: 60.0, ..fit.clone() };
    let i = vp.load_ink_with(&file, later.clone()).unwrap();
    assert_eq!((i.fitted_bodies, i.fit_pending), (0, 2), "{i:?}");
    assert!(vp.refining());
    match next_event(&mut vp, Duration::from_secs(60)) {
        Some(Event::Refined(i)) => assert_eq!((i.fitted_bodies, i.fit_pending, i.reused_bodies, i.shaders_made), (2, 0, 2, 0), "{i:?}"),
        e => panic!("fitted later: {e:?}"),
    }
    assert!(!vp.refining());
    upgraded(&mut vp);
    let (img, _) = vp.snapshot(64).unwrap();
    let k = colours(&img);
    assert!((0..5).all(|j| k[j].abs_diff(n[j]) * 50 <= n[j]), "the same picture as fitted at once: {k:?} against {n:?}");
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&file, text.replace("(body twin (shape (box 10 10 10))", "(body twin (shape (box 10 10 16))")).unwrap();
    match next_event(&mut vp, Duration::from_secs(60)) {
        Some(Event::Reloaded(i)) => assert_eq!((i.fitted_bodies, i.fit_pending, i.made_bodies, i.shaders_made), (2, 0, 1, 0), "{i:?}"),
        e => panic!("a save, fitted at once: {e:?}"),
    }
    assert!(!vp.refining(), "nothing left to fit after");
    let i = vp.load_ink_with(&file, OpenOptions { save_fit_seconds: 1e-9, ..later }).unwrap();
    assert_eq!((i.fitted_bodies, i.fit_pending), (2, 0), "{i:?}");
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&file, text.replace("(body twin (shape (box 10 10 10))", "(body twin (shape (box 10 10 12))")).unwrap();
    match next_event(&mut vp, Duration::from_secs(60)) {
        Some(Event::Reloaded(i)) => assert_eq!((i.fitted_bodies, i.fit_pending, i.made_bodies, i.shaders_made), (1, 1, 1, 0), "{i:?}"),
        e => panic!("a save, at once: {e:?}"),
    }
    match next_event(&mut vp, Duration::from_secs(60)) {
        Some(Event::Refined(i)) => assert_eq!((i.fitted_bodies, i.fit_pending, i.made_bodies, i.shaders_made), (2, 0, 1, 0), "{i:?}"),
        e => panic!("the save fitted: {e:?}"),
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
